//! winit application: window, input, event-driven frame pacing.
//!
//! Rendering only happens when something changed (new engine frame, camera
//! move, strobe animation, fly movement) and never faster than the FPS cap.
//! Between frames the loop blocks in the OS (`ControlFlow::Wait` /
//! `WaitUntil`); while occluded or minimized nothing is rendered at all.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::Vec3;
use ld_core::{FixtureVizState, Id, PreviewSource, Project, VizFrame};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

use crate::args::{Args, QualitySettings};
use crate::math::{self, Camera, FramePacer};
use crate::renderer::{FrameInputs, RenderStatus, Renderer};
use crate::scene::{self, DynamicParams, FixtureInfo, Mesh};

/// No frames for this long = "waiting for engine".
pub const STALE_AFTER: Duration = Duration::from_secs(2);
/// GPU rebuilds allowed before giving up (exit non-zero).
const MAX_GPU_REBUILDS: u32 = 3;
/// After this long rendering fine since the last rebuild, the rebuild budget
/// is restored (a long service may see several unrelated GPU resets).
const GPU_REBUILD_FORGIVE: Duration = Duration::from_secs(120);

pub const EXIT_GPU_INIT: u8 = 4;
pub const EXIT_GPU_LOST: u8 = 5;

pub enum UserEvent {
    Frame(Box<VizFrame>),
}

struct Received {
    frame: VizFrame,
    at: Instant,
}

pub fn title_for(source: PreviewSource, waiting: bool) -> String {
    let src = match source {
        PreviewSource::Live => "LIVE",
        PreviewSource::Blind => "BLIND",
    };
    if waiting {
        format!("LightDesk Visualizer — {src} — waiting for engine…")
    } else {
        format!("LightDesk Visualizer — {src}")
    }
}

pub fn border_color(source: PreviewSource) -> [f32; 3] {
    match source {
        PreviewSource::Live => [0.85, 0.06, 0.05],
        PreviewSource::Blind => [0.10, 0.35, 0.95],
    }
}

fn source_index(s: PreviewSource) -> usize {
    match s {
        PreviewSource::Live => 0,
        PreviewSource::Blind => 1,
    }
}

pub struct App {
    args: Args,
    quality: QualitySettings,
    project: Project,
    static_mesh: Mesh,
    static_dirty: bool,
    infos: Vec<FixtureInfo>,
    opaque: Mesh,
    additive: Mesh,

    source: PreviewSource,
    frames: [Option<Received>; 2],
    states: HashMap<Id, FixtureVizState>,

    camera: Camera,
    left: bool,
    right: bool,
    cursor: Option<PhysicalPosition<f64>>,
    modifiers: ModifiersState,
    held: HashSet<KeyCode>,
    last_fly: Option<Instant>,

    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    gpu_rebuilds: u32,
    last_rebuild: Option<Instant>,
    pacer: FramePacer,
    dirty: bool,
    occluded: bool,
    minimized: bool,
    shown_waiting: Option<bool>,
    title: String,
    pub exit_code: u8,
}

impl App {
    pub fn new(args: Args, project: Project) -> Self {
        let quality = args.quality.settings();
        let camera = Camera::default_for_stage(project.stage.size);
        Self {
            quality,
            static_mesh: scene::build_static(&project),
            static_dirty: true,
            infos: scene::fixture_infos(&project),
            opaque: Mesh::default(),
            additive: Mesh::default(),
            source: args.source,
            frames: [None, None],
            states: HashMap::new(),
            camera,
            left: false,
            right: false,
            cursor: None,
            modifiers: ModifiersState::empty(),
            held: HashSet::new(),
            last_fly: None,
            window: None,
            renderer: None,
            gpu_rebuilds: 0,
            last_rebuild: None,
            pacer: FramePacer::new(args.fps, Instant::now()),
            dirty: true,
            occluded: false,
            minimized: false,
            shown_waiting: None,
            title: String::new(),
            exit_code: 0,
            project,
            args,
        }
    }

    fn active(&self) -> Option<&Received> {
        self.frames[source_index(self.source)].as_ref()
    }

    fn waiting(&self, now: Instant) -> bool {
        math::is_stale(self.active().map(|r| r.at), now, STALE_AFTER)
    }

    fn rebuild_states(&mut self) {
        self.states.clear();
        if let Some(r) = &self.frames[source_index(self.source)] {
            self.states
                .extend(r.frame.fixtures.iter().map(|s| (s.fixture, s.clone())));
        }
    }

    fn set_source(&mut self, s: PreviewSource) {
        if self.source != s {
            log::info!("switching source to {s:?}");
            self.source = s;
            self.rebuild_states();
            self.dirty = true;
            self.update_title(Instant::now());
        }
    }

    fn update_title(&mut self, now: Instant) {
        let waiting = self.waiting(now);
        if self.shown_waiting != Some(waiting) {
            self.shown_waiting = Some(waiting);
            self.dirty = true; // dim / undim fixtures
        }
        let t = title_for(self.source, waiting);
        if t != self.title {
            if let Some(w) = &self.window {
                w.set_title(&t);
            }
            self.title = t;
        }
    }

    fn fly_active(&self) -> bool {
        self.held.contains(&KeyCode::KeyF)
    }

    fn fly_moving(&self) -> bool {
        self.fly_active()
            && [
                KeyCode::KeyW,
                KeyCode::KeyA,
                KeyCode::KeyS,
                KeyCode::KeyD,
                KeyCode::KeyQ,
                KeyCode::KeyE,
            ]
            .iter()
            .any(|k| self.held.contains(k))
    }

    /// Something on screen changes by itself (needs frames at the cap).
    fn animating(&self, now: Instant) -> bool {
        if self.fly_moving() {
            return true;
        }
        !self.waiting(now)
            && self.states.values().any(|s| {
                math::strobe_animates(s.strobe_hz, self.args.fps) && s.intensity > scene::DARK
            })
    }

    fn apply_fly(&mut self, now: Instant) {
        if !self.fly_moving() {
            self.last_fly = None;
            return;
        }
        let dt = self.last_fly.map_or(0.0, |t| {
            now.saturating_duration_since(t).as_secs_f32().min(0.1)
        });
        self.last_fly = Some(now);
        let k = |c: KeyCode| if self.held.contains(&c) { 1.0 } else { 0.0 };
        let dir = Vec3::new(
            k(KeyCode::KeyD) - k(KeyCode::KeyA),
            k(KeyCode::KeyE) - k(KeyCode::KeyQ),
            k(KeyCode::KeyW) - k(KeyCode::KeyS),
        );
        let speed = if self.modifiers.shift_key() {
            12.0
        } else {
            4.0
        };
        self.camera.fly_move(dir * speed * dt);
    }

    fn recall_camera(&mut self, index: usize) {
        if let Some(c) = self.project.cameras.get(index) {
            if c.eye.iter().chain(c.target.iter()).all(|v| v.is_finite()) {
                self.camera =
                    Camera::from_eye_target(Vec3::from(c.eye), Vec3::from(c.target), c.fov_deg);
                self.dirty = true;
                log::info!("camera {} '{}'", index + 1, c.name);
            }
        }
    }

    fn create_renderer(&mut self, event_loop: &ActiveEventLoop) {
        let Some(window) = self.window.clone() else {
            return;
        };
        match Renderer::new(window, self.quality) {
            Ok(r) => {
                log::info!("renderer ready (MSAA x{})", r.msaa_samples());
                self.renderer = Some(r);
                self.static_dirty = true;
                self.dirty = true;
            }
            Err(e) => {
                log::error!("{e}");
                self.renderer = None;
                self.exit_code = if self.gpu_rebuilds == 0 {
                    EXIT_GPU_INIT
                } else {
                    EXIT_GPU_LOST
                };
                event_loop.exit();
            }
        }
    }

    fn rebuild_gpu(&mut self, event_loop: &ActiveEventLoop, why: &str) {
        self.gpu_rebuilds += 1;
        self.last_rebuild = Some(Instant::now());
        log::warn!(
            "rebuilding GPU state ({why}), attempt {}",
            self.gpu_rebuilds
        );
        self.renderer = None;
        if self.gpu_rebuilds > MAX_GPU_REBUILDS {
            log::error!("GPU unrecoverable after {MAX_GPU_REBUILDS} attempts; exiting");
            self.exit_code = EXIT_GPU_LOST;
            event_loop.exit();
            return;
        }
        self.create_renderer(event_loop);
    }

    fn render(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if self.occluded || self.minimized {
            return;
        }
        self.apply_fly(now);
        let waiting = self.waiting(now);
        let time = self
            .active()
            .map_or(0.0, |r| math::engine_time_now(r.frame.time, r.at, now));
        scene::build_dynamic(
            &self.infos,
            &self.states,
            &DynamicParams {
                stage_size: self.project.stage.size,
                quality: &self.quality,
                time,
                render_fps: self.args.fps,
                waiting,
            },
            &mut self.opaque,
            &mut self.additive,
        );
        let Some(r) = self.renderer.as_mut() else {
            return;
        };
        let inputs = FrameInputs {
            view_proj: self.camera.view_proj(r.aspect()),
            eye: self.camera.eye(),
            border_color: border_color(self.source),
            dim: if waiting { 0.6 } else { 1.0 },
            static_mesh_changed: self.static_dirty.then_some(&self.static_mesh),
            opaque: &self.opaque,
            additive: &self.additive,
        };
        match r.render(&inputs) {
            Ok(RenderStatus::Ok) => {
                self.static_dirty = false;
                self.dirty = false;
                self.pacer.rendered(now);
                if self.gpu_rebuilds > 0
                    && self
                        .last_rebuild
                        .is_some_and(|t| now.saturating_duration_since(t) >= GPU_REBUILD_FORGIVE)
                {
                    self.gpu_rebuilds = 0;
                    self.last_rebuild = None;
                }
            }
            Ok(RenderStatus::Skipped) => {
                // Try again at the next pacing deadline.
                self.pacer.rendered(now);
            }
            Ok(RenderStatus::DeviceLost) => self.rebuild_gpu(event_loop, "device lost"),
            Err(e) => self.rebuild_gpu(event_loop, &e.to_string()),
        }
    }

    fn on_key(&mut self, code: KeyCode, pressed: bool, repeat: bool) {
        if pressed {
            self.held.insert(code);
        } else {
            self.held.remove(&code);
        }
        if !pressed || repeat {
            if !pressed && self.fly_moving() {
                self.dirty = true;
            }
            return;
        }
        match code {
            KeyCode::KeyL => self.set_source(PreviewSource::Live),
            KeyCode::KeyB => self.set_source(PreviewSource::Blind),
            KeyCode::KeyR => {
                self.camera = Camera::default_for_stage(self.project.stage.size);
                self.dirty = true;
            }
            KeyCode::Digit1 => self.recall_camera(0),
            KeyCode::Digit2 => self.recall_camera(1),
            KeyCode::Digit3 => self.recall_camera(2),
            KeyCode::Digit4 => self.recall_camera(3),
            KeyCode::Digit5 => self.recall_camera(4),
            KeyCode::Digit6 => self.recall_camera(5),
            KeyCode::Digit7 => self.recall_camera(6),
            KeyCode::Digit8 => self.recall_camera(7),
            KeyCode::Digit9 => self.recall_camera(8),
            KeyCode::F11 => {
                if let Some(w) = &self.window {
                    let fs = if w.fullscreen().is_some() {
                        None
                    } else {
                        Some(Fullscreen::Borderless(None))
                    };
                    w.set_fullscreen(fs);
                }
            }
            KeyCode::Escape => {
                if let Some(w) = &self.window {
                    if w.fullscreen().is_some() {
                        w.set_fullscreen(None);
                    }
                }
            }
            KeyCode::KeyW
            | KeyCode::KeyA
            | KeyCode::KeyS
            | KeyCode::KeyD
            | KeyCode::KeyQ
            | KeyCode::KeyE
                if self.fly_active() =>
            {
                self.dirty = true;
            }
            _ => {}
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let monitor = self.args.monitor.and_then(|n| {
            let m = event_loop.available_monitors().nth(n);
            if m.is_none() {
                log::warn!("monitor {n} not found; using the primary monitor");
            }
            m
        });
        let mut attrs = Window::default_attributes()
            .with_title(title_for(self.source, true))
            .with_inner_size(LogicalSize::new(1280.0, 720.0))
            .with_min_inner_size(LogicalSize::new(320.0, 200.0));
        if self.args.fullscreen {
            attrs = attrs.with_fullscreen(Some(Fullscreen::Borderless(monitor.clone())));
        } else if let Some(m) = &monitor {
            let p = m.position();
            attrs = attrs.with_position(PhysicalPosition::new(p.x + 80, p.y + 80));
        }
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                log::error!("cannot create window: {e}");
                self.exit_code = EXIT_GPU_INIT;
                event_loop.exit();
                return;
            }
        };
        self.window = Some(window);
        self.update_title(Instant::now());
        self.create_renderer(event_loop);
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Frame(frame) => {
                let now = Instant::now();
                let idx = source_index(frame.source);
                let prev = self.frames[idx].as_ref().map(|r| (r.frame.tick, r.at));
                if !math::accept_frame(prev, frame.tick, now) {
                    log::debug!("dropping out-of-order frame tick {}", frame.tick);
                    return;
                }
                let changed = self.frames[idx]
                    .as_ref()
                    .is_none_or(|r| r.frame.fixtures != frame.fixtures);
                self.frames[idx] = Some(Received {
                    frame: *frame,
                    at: now,
                });
                if idx == source_index(self.source) {
                    if changed {
                        self.rebuild_states();
                        self.dirty = true;
                    }
                    self.update_title(now);
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                self.minimized = size.width == 0 || size.height == 0;
                if let Some(r) = self.renderer.as_mut() {
                    r.resize(size.width, size.height);
                }
                self.dirty = true;
            }
            WindowEvent::Occluded(occ) => {
                self.occluded = occ;
                if !occ {
                    self.dirty = true;
                }
            }
            WindowEvent::Focused(false) => {
                self.held.clear();
                self.left = false;
                self.right = false;
            }
            WindowEvent::ModifiersChanged(m) => self.modifiers = m.state(),
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    self.on_key(code, event.state == ElementState::Pressed, event.repeat);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let down = state == ElementState::Pressed;
                match button {
                    MouseButton::Left => self.left = down,
                    MouseButton::Right => self.right = down,
                    _ => {}
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(prev) = self.cursor {
                    let dx = (position.x - prev.x) as f32;
                    let dy = (position.y - prev.y) as f32;
                    let h = self
                        .window
                        .as_ref()
                        .map_or(720.0, |w| w.inner_size().height as f32);
                    if self.right || (self.left && self.modifiers.shift_key()) {
                        self.camera.pan(dx, dy, h);
                        self.dirty = true;
                    } else if self.left {
                        if self.fly_active() {
                            self.camera.fly_look(dx, dy);
                        } else {
                            self.camera.orbit(dx, dy);
                        }
                        self.dirty = true;
                    }
                }
                self.cursor = Some(position);
            }
            WindowEvent::CursorLeft { .. } => self.cursor = None,
            WindowEvent::MouseWheel { delta, .. } => {
                let steps = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                };
                if steps != 0.0 {
                    self.camera.zoom(steps);
                    self.dirty = true;
                }
            }
            WindowEvent::RedrawRequested => self.render(event_loop),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        self.update_title(now);

        if self.occluded || self.minimized || self.renderer.is_none() {
            // Nothing to draw: block until the OS wakes us. Frames still
            // arrive (and are stored) via user events.
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        if self.animating(now) {
            self.dirty = true;
        }

        let mut wake: Option<Instant> = None;
        if self.dirty {
            if self.pacer.ready(now) {
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            } else {
                wake = Some(self.pacer.next);
            }
        }
        // Wake when the stream would go stale, to show "waiting for engine".
        if let Some(r) = self.active() {
            let stale_at = r.at + STALE_AFTER;
            if stale_at > now {
                wake = Some(wake.map_or(stale_at, |w| w.min(stale_at)));
            }
        }
        event_loop.set_control_flow(match wake {
            Some(t) => ControlFlow::WaitUntil(t),
            None => ControlFlow::Wait,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_and_colours() {
        assert_eq!(
            title_for(PreviewSource::Live, false),
            "LightDesk Visualizer — LIVE"
        );
        assert_eq!(
            title_for(PreviewSource::Blind, false),
            "LightDesk Visualizer — BLIND"
        );
        assert!(title_for(PreviewSource::Live, true).contains("waiting for engine"));
        let live = border_color(PreviewSource::Live);
        let blind = border_color(PreviewSource::Blind);
        assert!(live[0] > live[2], "live is red");
        assert!(blind[2] > blind[0], "blind is blue");
    }
}
