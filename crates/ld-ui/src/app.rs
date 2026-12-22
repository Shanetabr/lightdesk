//! Application state and lifecycle: engine/outputs, project files,
//! autosave, MIDI worker, visualizer supervision and the repaint policy.
//! Drawing lives in `panels.rs` and `plot.rs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui;
use ld_core::{Command, EngineState, Id, OutputConfig, PreviewSource, Project, VizFrame};
use ld_engine::EngineHandle;
use ld_persist::{Autosaver, DeviceInfo, OutputMatch};

use crate::logic;
use crate::midi::MidiWorker;
use crate::outputs::{self, output_key};
use crate::visualizer::{Quality, Visualizer};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Live,
    Program,
    ColorEffect,
    Position,
    Gobo,
    Patch,
}

/// Local mirror of the programmer controls (the engine does not report the
/// programmer back, so the UI remembers what it sent).
#[derive(Debug, Clone)]
pub struct ProgrammerUi {
    pub intensity: f32,
    pub rgb: [f32; 3],
    pub pan: f32,
    pub tilt: f32,
    pub zoom: f32,
    pub record_name: String,
    pub record_frame: Option<Id>,
}

impl Default for ProgrammerUi {
    fn default() -> Self {
        Self {
            intensity: 0.0,
            rgb: [1.0, 1.0, 1.0],
            pan: 0.5,
            tilt: 0.5,
            zoom: 0.5,
            record_name: String::new(),
            record_frame: None,
        }
    }
}

/// "Reassign devices" dialog state.
pub struct ReassignDialog {
    pub devices: Vec<DeviceInfo>,
    pub matches: Vec<OutputMatch>,
    /// Chosen device index per project output (None = keep as is).
    pub choice: Vec<Option<usize>>,
}

impl ReassignDialog {
    pub fn scan(outputs_cfg: &[OutputConfig]) -> Self {
        let devices: Vec<DeviceInfo> = ld_dmx::enttec::list_usb_dmx_devices()
            .iter()
            .map(outputs::device_info)
            .collect();
        let matches = ld_persist::match_outputs(outputs_cfg, &devices);
        let mut choice = vec![None; outputs_cfg.len()];
        for m in &matches {
            if let OutputMatch::Matched {
                output,
                device: Some(d),
                ..
            } = m
            {
                if let Some(c) = choice.get_mut(*output) {
                    *c = Some(*d);
                }
            }
        }
        Self {
            devices,
            matches,
            choice,
        }
    }

    pub fn unmatched(&self) -> usize {
        self.matches
            .iter()
            .filter(|m| matches!(m, OutputMatch::Unmatched { .. }))
            .count()
    }
}

pub struct LightDeskApp {
    pub engine: Option<Arc<EngineHandle>>,
    pub engine_key: Option<(Vec<OutputConfig>, Vec<u16>)>,
    pub universes: Vec<u16>,
    pub output_errors: Vec<String>,
    pub no_output: bool,

    pub project: Arc<Project>,
    /// Last engine project Arc we looked at (to spot RecordCue updates).
    pub seen_engine_project: Arc<Project>,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    pub autosave: Option<Autosaver>,

    pub state: EngineState,
    pub viz: Option<VizFrame>,
    pub preview: PreviewSource,
    pub page: usize,

    pub selection: Vec<Id>,
    pub drag_start: Option<egui::Pos2>,
    pub tab: Tab,
    pub protect_wheels: bool,
    pub confirm_disable_wheels: bool,
    pub live_wheels_open: bool,
    sent_wheel_protection: bool,
    pub color_editors: [crate::color_effect::Editor; 2],
    pub motion: [crate::position::Editor; 2],
    pub patch: crate::patch::PatchUi,
    pub stage_tint: egui::Color32,
    pub prog: ProgrammerUi,
    pub dmx_universe: u16,
    pub show_dmx: bool,

    pub visualizer: Visualizer,
    pub viz_confirm: bool,
    pub viz_quality: Quality,
    pub viz_fps: u32,

    pub midi: Option<MidiWorker>,
    pub ctx: egui::Context,
    pub reassign: Option<ReassignDialog>,
    pub message: Option<String>,
    /// A command was sent this frame: repaint soon to show its effect.
    pub kick: bool,
    pub title: String,
    pub shut_down: bool,
}

pub fn autosave_path(path: Option<&Path>) -> PathBuf {
    match path {
        Some(p) => {
            let stem = p
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "show".into());
            p.with_file_name(format!("{stem}.autosave.{}", ld_persist::FILE_EXTENSION))
        }
        None => std::env::temp_dir().join(format!(
            "lightdesk-untitled.autosave.{}",
            ld_persist::FILE_EXTENSION
        )),
    }
}

impl LightDeskApp {
    pub fn new(
        ctx: egui::Context,
        project: Project,
        path: Option<PathBuf>,
        no_output: bool,
        message: Option<String>,
    ) -> Self {
        let empty = Arc::new(Project::new("Untitled"));
        let mut app = Self {
            engine: None,
            engine_key: None,
            universes: vec![],
            output_errors: vec![],
            no_output,
            project: Arc::clone(&empty),
            seen_engine_project: empty,
            path: None,
            dirty: false,
            autosave: None,
            state: EngineState::default(),
            viz: None,
            preview: PreviewSource::Live,
            page: 0,
            selection: vec![],
            drag_start: None,
            tab: Tab::Live,
            protect_wheels: true,
            confirm_disable_wheels: false,
            live_wheels_open: false,
            sent_wheel_protection: true,
            color_editors: Default::default(),
            motion: Default::default(),
            patch: Default::default(),
            stage_tint: crate::stage::NEUTRAL,
            prog: ProgrammerUi::default(),
            dmx_universe: 0,
            show_dmx: false,
            visualizer: Visualizer::default(),
            viz_confirm: false,
            viz_quality: Quality::Medium,
            viz_fps: 30,
            midi: None,
            ctx,
            reassign: None,
            message,
            kick: true,
            title: String::new(),
            shut_down: false,
        };
        app.load_project(project, path);
        app
    }

    pub fn protecting_wheels(&self) -> bool {
        self.tab == Tab::Live && self.protect_wheels
    }

    fn sync_wheel_protection(&mut self) {
        let enabled = self.protecting_wheels();
        if enabled != self.sent_wheel_protection {
            if let Some(engine) = &self.engine {
                engine.send(Command::SetWheelProtection(enabled));
                self.sent_wheel_protection = enabled;
            }
        }
    }

    pub fn send(&mut self, cmd: Command) {
        self.sync_wheel_protection();
        if let Some(e) = &self.engine {
            e.send(cmd);
        }
        self.kick = true;
    }

    /// Replace the show. Restarts the engine only if the output set changed
    /// (the engine's universes are fixed when it starts).
    pub fn load_project(&mut self, project: Project, path: Option<PathBuf>) {
        if self.visualizer.is_running() {
            // The visualizer read the old project file; it would show stale fixtures.
            self.close_visualizer();
        }
        let key = output_key(&project);
        if self.engine.is_none() || self.engine_key.as_ref() != Some(&key) {
            self.restart_engine(&project);
            self.sent_wheel_protection = true;
            self.engine_key = Some(key);
        }
        self.sync_wheel_protection();
        if let Some(e) = &self.engine {
            e.send(Command::LoadProject(Box::new(project.clone())));
            self.seen_engine_project = e.project();
        }
        self.project = Arc::new(project);
        self.path = path;
        self.dirty = false;
        self.selection.clear();
        self.color_editors = Default::default();
        self.motion = Default::default();
        self.patch = Default::default();
        self.prog = ProgrammerUi::default();
        self.page = 0;
        self.autosave = Some(Autosaver::new(
            autosave_path(self.path.as_deref()),
            Duration::from_secs(10),
        ));
        self.dmx_universe = self.universes.first().copied().unwrap_or(0);
        self.kick = true;
        // A dialog open for the previous show indexes its outputs: drop it.
        self.reassign = None;

        let has_usb = self.project.outputs.iter().any(|o| {
            matches!(
                o,
                OutputConfig::EnttecUsbPro { .. } | OutputConfig::OpenDmx { .. }
            )
        });
        if has_usb {
            let dlg = ReassignDialog::scan(&self.project.outputs);
            if dlg.unmatched() > 0 {
                self.reassign = Some(dlg);
            }
        }
    }

    fn stop_engine(&mut self) {
        if let Some(mut m) = self.midi.take() {
            m.stop();
        }
        if let Some(engine) = self.engine.take() {
            engine.set_viz_publishing(false);
            match Arc::try_unwrap(engine) {
                Ok(e) => e.shutdown(),
                // Someone still holds it; the last drop stops the threads.
                Err(_) => log::warn!("engine still referenced at shutdown"),
            }
        }
    }

    fn restart_engine(&mut self, project: &Project) {
        self.stop_engine();
        let built = outputs::build_outputs(project, self.no_output);
        self.output_errors = built.errors;
        let mut us: Vec<u16> = built.outputs.iter().map(|(u, _)| *u).collect();
        us.sort_unstable();
        us.dedup();
        self.universes = us;
        let engine = Arc::new(EngineHandle::start(built.outputs));
        self.midi = Some(MidiWorker::start(Arc::clone(&engine), self.ctx.clone()));
        self.engine = Some(engine);
    }

    pub fn new_project(&mut self) {
        self.load_project(Project::new("Untitled Show"), None);
    }

    pub fn open_path(&mut self, path: PathBuf) {
        match ld_persist::load(&path) {
            Ok(p) => {
                self.message = None;
                self.load_project(p, Some(path));
            }
            Err(e) => self.message = Some(format!("Could not open {}: {e}", path.display())),
        }
    }

    pub fn open_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Open show")
            .add_filter("LightDesk show", &[ld_persist::FILE_EXTENSION, "json"])
            .pick_file()
        {
            self.open_path(path);
        }
    }

    /// Import a show archive from another console format (fixture profiles and
    /// patch only). The result is an unsaved, untitled show.
    pub fn import_dialog(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Import show")
            .add_filter("Show archive", &["lightkeyproj"])
            .pick_file()
        else {
            return;
        };
        match ld_import::import_lightkeyproj(&path) {
            Ok((p, report)) => {
                self.load_project(p, None);
                self.dirty = true;
                self.message = Some(format!(
                    "Imported {} ({} warning(s)). Save it as a LightDesk show.",
                    path.display(),
                    report.warnings.len()
                ));
            }
            Err(e) => self.message = Some(format!("Could not import {}: {e}", path.display())),
        }
    }

    pub fn save(&mut self) {
        match self.path.clone() {
            Some(p) => self.save_to(p),
            None => self.save_as(),
        }
    }

    pub fn save_as(&mut self) {
        let name = format!("{}.{}", self.project.name, ld_persist::FILE_EXTENSION);
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Save show as")
            .set_file_name(name)
            .add_filter("LightDesk show", &[ld_persist::FILE_EXTENSION])
            .save_file()
        {
            self.save_to(path);
        }
    }

    fn save_to(&mut self, path: PathBuf) {
        match ld_persist::save(&path, &self.project) {
            Ok(()) => {
                self.dirty = false;
                self.message = Some(format!("Saved {}", path.display()));
                if self.path.as_deref() != Some(path.as_path()) {
                    self.autosave = Some(Autosaver::new(
                        autosave_path(Some(&path)),
                        Duration::from_secs(10),
                    ));
                }
                self.path = Some(path);
            }
            Err(e) => self.message = Some(format!("Save failed: {e}")),
        }
    }

    /// Apply the reassign dialog's choices and restart outputs.
    pub fn apply_reassign(&mut self, dlg: &ReassignDialog) {
        let mut p = (*self.project).clone();
        for (i, cfg) in p.outputs.iter_mut().enumerate() {
            if let Some(Some(d)) = dlg.choice.get(i) {
                if let Some(dev) = dlg.devices.get(*d) {
                    *cfg = outputs::reassign(cfg, dev);
                }
            }
        }
        let path = self.path.clone();
        let dirty = p.outputs != self.project.outputs;
        self.load_project(p, path);
        self.dirty = dirty;
    }

    // ---- visualizer ----

    pub fn enable_visualizer(&mut self) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        engine.set_viz_publishing(true);
        let file = std::env::temp_dir().join(format!(
            "lightdesk-viz-{}.{}",
            std::process::id(),
            ld_persist::FILE_EXTENSION
        ));
        if let Err(e) = ld_persist::save(&file, &self.project) {
            engine.set_viz_publishing(false);
            self.message = Some(format!("Could not write project for visualizer: {e}"));
            return;
        }
        if let Err(e) =
            self.visualizer
                .spawn(file.clone(), self.preview, self.viz_quality, self.viz_fps)
        {
            engine.set_viz_publishing(false);
            let _ = std::fs::remove_file(&file);
            self.message = Some(e);
        }
    }

    pub fn close_visualizer(&mut self) {
        self.visualizer.kill();
        if let Some(e) = &self.engine {
            e.set_viz_publishing(false);
        }
    }

    // ---- per-frame ----

    /// Pull engine snapshots and background status. Returns whether anything
    /// visible changed since the last frame.
    pub fn refresh(&mut self) -> bool {
        let Some(engine) = self.engine.clone() else {
            return false;
        };
        let mut changed = false;

        let st = engine.state();
        changed |= logic::state_visibly_changed(&self.state, &st);
        self.state = st;

        let viz = engine.viz(self.preview);
        changed |= logic::viz_visibly_changed(self.viz.as_ref(), viz.as_ref());
        self.viz = viz;

        let ep = engine.project();
        if !Arc::ptr_eq(&ep, &self.seen_engine_project) {
            self.seen_engine_project = Arc::clone(&ep);
            // Adopt the engine's copy once it holds our show (it may still
            // be publishing the previous one right after LoadProject).
            if ep.name == self.project.name
                && ep.fixtures == self.project.fixtures
                && *ep != *self.project
            {
                let structural = ep.cues != self.project.cues || ep.frames != self.project.frames;
                self.project = ep;
                if structural {
                    self.dirty = true;
                    if let Some(a) = &self.autosave {
                        a.submit((*self.project).clone());
                    }
                }
                changed = true;
            }
        }

        if let Some(m) = &mut self.midi {
            changed |= m.poll_status();
        }
        if self.visualizer.poll() {
            engine.set_viz_publishing(false);
            changed = true;
        }
        changed
    }

    pub fn frame_level(&self, frame: Id) -> f32 {
        self.state
            .frame_levels
            .iter()
            .find(|(f, _)| *f == frame)
            .map(|(_, l)| *l)
            .or_else(|| self.project.frame(frame).map(|f| f.level))
            .unwrap_or(1.0)
    }

    pub fn viz_map(&self) -> HashMap<Id, &ld_core::FixtureVizState> {
        self.viz
            .iter()
            .flat_map(|v| v.fixtures.iter())
            .map(|f| (f.fixture, f))
            .collect()
    }

    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.close_visualizer();
        self.autosave = None; // flushes pending autosave
        self.stop_engine();
    }
}

impl eframe::App for LightDeskApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) {
            self.shutdown();
            return;
        }
        let changed = self.refresh();

        let title = format!(
            "LightDesk - {}{}",
            self.project.name,
            if self.dirty { " *" } else { "" }
        );
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        self.draw(ui);
        self.sync_wheel_protection();

        // Repaint policy: no continuous repaint. ~30 fps only while fades,
        // effects or state changes are visible; otherwise a 1 s poll.
        let delay = logic::next_repaint(&self.state, self.preview, self.kick || changed);
        self.kick = false;
        ctx.request_repaint_after(delay);
    }

    fn on_exit(&mut self) {
        self.shutdown();
    }
}

impl Drop for LightDeskApp {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autosave_path_sits_next_to_show() {
        let p = autosave_path(Some(Path::new("/shows/easter.ldshow")));
        assert_eq!(p, PathBuf::from("/shows/easter.autosave.ldshow"));
        let u = autosave_path(None);
        assert!(u.starts_with(std::env::temp_dir()));
    }
}
