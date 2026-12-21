//! Pure math for the visualizer: camera, fixture orientation, beam geometry,
//! strobe gating and frame pacing. No GPU or window types in here.
//!
//! World coordinates follow `PatchedFixture::position`: metres, x right,
//! y up, z towards the audience. The stage floor is the y = 0 plane, centred
//! on x = 0 and spanning z = 0 (back wall) to z = depth (downstage edge).
//! This matches the stage plot in ld-ui and the bundled demo project.
//!
//! Fixture convention: with mount rotation (0,0,0) and pan/tilt at the centre
//! of their ranges the beam points straight down (-y), i.e. a fixture hanging
//! from a truss. Positive tilt swings the beam towards +z (the audience) at
//! pan centre; positive pan turns it counter-clockwise seen from above.

use std::time::{Duration, Instant};

use glam::{EulerRot, Mat4, Quat, Vec3};
use ld_core::Physical;

/// Fraction of each strobe period the light is on.
pub const STROBE_DUTY: f32 = 0.3;
/// Engine time is extrapolated from the last frame by at most this much.
pub const MAX_TIME_EXTRAPOLATION: f64 = 0.5;
/// Smallest drawable beam angle (degrees), so a 0-degree profile still shows.
pub const MIN_BEAM_ANGLE: f32 = 0.5;

// ---------------------------------------------------------------- fixtures

/// Pan/tilt angles in radians from normalized values. Missing axes (fixtures
/// without a pan or tilt channel) sit at the centre (0 rad).
pub fn pan_tilt_angles(
    pan: Option<f32>,
    tilt: Option<f32>,
    phys: &Physical,
    invert_pan: bool,
    invert_tilt: bool,
) -> (f32, f32) {
    let axis = |v: Option<f32>, range: f32, invert: bool| match v {
        Some(v) => {
            let v = v.clamp(0.0, 1.0);
            let v = if invert { 1.0 - v } else { v };
            ((v - 0.5) * range).to_radians()
        }
        None => 0.0,
    };
    (
        axis(pan, phys.pan_range, invert_pan),
        axis(tilt, phys.tilt_range, invert_tilt),
    )
}

/// Beam direction in the fixture's local frame for pan/tilt angles (radians).
pub fn local_beam_direction(pan: f32, tilt: f32) -> Vec3 {
    Vec3::new(tilt.sin() * pan.sin(), -tilt.cos(), tilt.sin() * pan.cos())
}

/// Mounting rotation from `PatchedFixture::rotation` (yaw, pitch, roll
/// degrees), applied yaw (about +y) then pitch then roll. Positive pitch
/// swings a hanging fixture's beam towards the audience (+z), matching the
/// tilt convention; e.g. a front-truss wash at pitch -30 aims upstage.
pub fn mount_rotation(rotation_deg: [f32; 3]) -> Quat {
    Quat::from_euler(
        EulerRot::YXZ,
        rotation_deg[0].to_radians(),
        -rotation_deg[1].to_radians(),
        rotation_deg[2].to_radians(),
    )
}

/// World-space unit beam direction.
pub fn beam_direction(
    rotation_deg: [f32; 3],
    pan: Option<f32>,
    tilt: Option<f32>,
    phys: &Physical,
    invert_pan: bool,
    invert_tilt: bool,
) -> Vec3 {
    let (p, t) = pan_tilt_angles(pan, tilt, phys, invert_pan, invert_tilt);
    (mount_rotation(rotation_deg) * local_beam_direction(p, t)).normalize_or(Vec3::NEG_Y)
}

/// Full beam angle (degrees) for a normalized zoom value.
pub fn beam_angle_deg(zoom: f32, phys: &Physical) -> f32 {
    let z = if zoom.is_finite() {
        zoom.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let a = phys.beam_angle_min + (phys.beam_angle_max - phys.beam_angle_min) * z;
    a.clamp(MIN_BEAM_ANGLE, 170.0)
}

/// Half-angle of the cone in radians.
pub fn cone_half_angle(zoom: f32, phys: &Physical) -> f32 {
    (beam_angle_deg(zoom, phys) * 0.5).to_radians()
}

/// Colour actually emitted, `rgb * intensity`, clamped to 0..=1.
pub fn beam_color(rgb: [f32; 3], intensity: f32) -> Vec3 {
    let i = if intensity.is_finite() {
        intensity.clamp(0.0, 1.0)
    } else {
        0.0
    };
    Vec3::from(rgb).clamp(Vec3::ZERO, Vec3::ONE) * i
}

// ---------------------------------------------------------------- strobe

/// Intensity multiplier for a strobing fixture at engine time `time` (s).
///
/// Evaluated against engine time, not render time, so at any FPS a frame
/// shows the state the real fixture has at that moment. Strobes faster than
/// half the render rate cannot be shown faithfully (aliasing would draw a
/// slow pulse) so they are drawn at their average level as a steady flicker
/// indicator.
pub fn strobe_gate(time: f64, strobe_hz: f32, render_fps: u32) -> f32 {
    if !strobe_hz.is_finite() || strobe_hz <= 0.0 {
        return 1.0;
    }
    if strobe_hz > render_fps as f32 * 0.5 {
        return STROBE_DUTY;
    }
    let phase = (time * strobe_hz as f64).rem_euclid(1.0);
    if phase < STROBE_DUTY as f64 {
        1.0
    } else {
        0.0
    }
}

/// True when a strobe actually blinks on screen at `render_fps` (slower
/// strobes are drawn as real flashes; faster ones as a steady average, so
/// they need no per-frame redraw).
pub fn strobe_animates(strobe_hz: f32, render_fps: u32) -> bool {
    strobe_hz.is_finite() && strobe_hz > 0.0 && strobe_hz <= render_fps as f32 * 0.5
}

/// Reordered/duplicate datagrams within this window of the last accepted
/// frame are dropped; after it, a lower tick is taken as an engine restart.
pub const REORDER_WINDOW: Duration = Duration::from_millis(250);

/// Whether a frame with `tick` arriving at `now` should replace the last one
/// (`prev` = its tick and arrival time). Drops stale out-of-order frames but
/// recovers immediately-ish when the engine restarts with ticks from 0.
pub fn accept_frame(prev: Option<(u64, Instant)>, tick: u64, now: Instant) -> bool {
    match prev {
        None => true,
        Some((prev_tick, at)) => {
            tick >= prev_tick || now.saturating_duration_since(at) >= REORDER_WINDOW
        }
    }
}

/// Engine time "now": last frame's time advanced by the wall time since it
/// arrived, capped so a stalled engine does not make strobes run on forever.
pub fn engine_time_now(frame_time: f64, received: Instant, now: Instant) -> f64 {
    let dt = now.saturating_duration_since(received).as_secs_f64();
    frame_time + dt.min(MAX_TIME_EXTRAPOLATION)
}

/// True when no frame has arrived for `timeout` (or ever).
pub fn is_stale(last_rx: Option<Instant>, now: Instant, timeout: Duration) -> bool {
    match last_rx {
        Some(t) => now.saturating_duration_since(t) >= timeout,
        None => true,
    }
}

// ---------------------------------------------------------------- beams

/// An infinite plane `dot(n, p) = d`, with optional rectangular bounds
/// checked by `contains`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plane {
    pub point: Vec3,
    pub normal: Vec3,
    /// Half extents along the two in-plane axes (None = unbounded).
    pub bounds: Option<(Vec3, f32, Vec3, f32)>,
}

impl Plane {
    pub fn floor() -> Self {
        Self {
            point: Vec3::ZERO,
            normal: Vec3::Y,
            bounds: None,
        }
    }

    /// Back wall of a stage of `size` = (width, depth, height).
    pub fn back_wall(size: [f32; 3]) -> Self {
        let [w, _d, h] = size;
        Self {
            point: Vec3::new(0.0, h * 0.5, 0.0),
            normal: Vec3::Z,
            bounds: Some((Vec3::X, w * 0.5, Vec3::Y, h * 0.5)),
        }
    }

    pub fn contains(&self, p: Vec3) -> bool {
        match self.bounds {
            None => true,
            Some((a, ea, b, eb)) => {
                let r = p - self.point;
                r.dot(a).abs() <= ea + 1e-4 && r.dot(b).abs() <= eb + 1e-4
            }
        }
    }

    /// Ray parameter where `origin + t * dir` meets the (bounded) plane,
    /// only for rays travelling towards the lit side of the plane.
    pub fn intersect(&self, origin: Vec3, dir: Vec3) -> Option<f32> {
        let denom = self.normal.dot(dir);
        if denom > -1e-5 {
            return None; // parallel or hitting the back side
        }
        let t = self.normal.dot(self.point - origin) / denom;
        (t > 1e-4 && self.contains(origin + dir * t)).then_some(t)
    }
}

/// Where a beam ends: its length and the surface it lands on (if any).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeamHit {
    pub length: f32,
    pub surface: Option<Plane>,
}

/// Trace a beam against the floor and back wall, capped at `max_len`.
pub fn trace_beam(origin: Vec3, dir: Vec3, stage_size: [f32; 3], max_len: f32) -> BeamHit {
    let mut best = BeamHit {
        length: max_len,
        surface: None,
    };
    for plane in [Plane::floor(), Plane::back_wall(stage_size)] {
        if let Some(t) = plane.intersect(origin, dir) {
            if t < best.length {
                best = BeamHit {
                    length: t,
                    surface: Some(plane),
                };
            }
        }
    }
    best
}

/// Two unit vectors perpendicular to `dir` and to each other.
pub fn orthonormal_basis(dir: Vec3) -> (Vec3, Vec3) {
    let d = dir.normalize_or(Vec3::NEG_Y);
    let helper = if d.y.abs() < 0.99 { Vec3::Y } else { Vec3::X };
    let u = d.cross(helper).normalize();
    let v = d.cross(u);
    (u, v)
}

/// Unit direction on the surface of a cone around `dir` at `angle` (radians
/// around the axis) and `half_angle` from the axis.
pub fn cone_edge_direction(dir: Vec3, half_angle: f32, angle: f32) -> Vec3 {
    let (u, v) = orthonormal_basis(dir);
    let d = dir.normalize_or(Vec3::NEG_Y);
    (d * half_angle.cos() + (u * angle.cos() + v * angle.sin()) * half_angle.sin()).normalize()
}

/// Outline of the light pool a cone projects onto `plane`: `segments` points
/// (an ellipse for oblique beams). None if any edge ray misses the plane
/// (beam grazes or partly leaves the surface) or is longer than `max_len`.
pub fn light_pool(
    origin: Vec3,
    dir: Vec3,
    half_angle: f32,
    plane: &Plane,
    segments: u32,
    max_len: f32,
) -> Option<Vec<Vec3>> {
    let unbounded = Plane {
        bounds: None,
        ..*plane
    };
    (0..segments.max(3))
        .map(|i| {
            let a = i as f32 / segments.max(3) as f32 * std::f32::consts::TAU;
            let e = cone_edge_direction(dir, half_angle, a);
            let t = unbounded.intersect(origin, e)?;
            (t <= max_len).then(|| origin + e * t)
        })
        .collect()
}

// ---------------------------------------------------------------- camera

/// Orbit camera around `target`; also used for free-fly by moving both the
/// eye and the target together.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub target: Vec3,
    /// Rotation around +y (radians); 0 = eye on +z looking towards -z.
    pub yaw: f32,
    /// Elevation (radians); positive = eye above target.
    pub pitch: f32,
    pub distance: f32,
    pub fov_deg: f32,
}

pub const PITCH_LIMIT: f32 = 1.55; // just under 90 degrees
pub const MIN_DISTANCE: f32 = 0.2;
pub const MAX_DISTANCE: f32 = 500.0;

impl Camera {
    /// Default view: from the audience, slightly above, whole stage in view.
    pub fn default_for_stage(size: [f32; 3]) -> Self {
        let [w, d, h] = size;
        let extent = w.max(h).max(1.0);
        Self {
            target: Vec3::new(0.0, h * 0.35, d * 0.5),
            yaw: 0.0,
            pitch: 0.28,
            distance: extent * 1.3,
            fov_deg: 50.0,
        }
    }

    pub fn from_eye_target(eye: Vec3, target: Vec3, fov_deg: f32) -> Self {
        let off = eye - target;
        let distance = off.length().clamp(MIN_DISTANCE, MAX_DISTANCE);
        let (yaw, pitch) = if off.length_squared() < 1e-8 {
            (0.0, 0.0)
        } else {
            let o = off.normalize();
            (
                o.x.atan2(o.z),
                o.y.clamp(-1.0, 1.0).asin().clamp(-PITCH_LIMIT, PITCH_LIMIT),
            )
        };
        let fov_deg = if fov_deg.is_finite() {
            fov_deg.clamp(5.0, 150.0)
        } else {
            50.0
        };
        Self {
            target,
            yaw,
            pitch,
            distance,
            fov_deg,
        }
    }

    /// Unit vector from target to eye.
    pub fn offset_dir(&self) -> Vec3 {
        Vec3::new(
            self.pitch.cos() * self.yaw.sin(),
            self.pitch.sin(),
            self.pitch.cos() * self.yaw.cos(),
        )
    }

    pub fn eye(&self) -> Vec3 {
        self.target + self.offset_dir() * self.distance
    }

    pub fn forward(&self) -> Vec3 {
        -self.offset_dir()
    }

    pub fn right(&self) -> Vec3 {
        self.forward().cross(Vec3::Y).normalize_or(Vec3::X)
    }

    pub fn up(&self) -> Vec3 {
        self.right().cross(self.forward())
    }

    pub fn view(&self) -> Mat4 {
        Mat4::look_at_rh(self.eye(), self.target, Vec3::Y)
    }

    /// wgpu-style projection (depth 0..1).
    pub fn proj(&self, aspect: f32) -> Mat4 {
        let near = 0.05;
        let far = 1000.0;
        Mat4::perspective_rh(self.fov_deg.to_radians(), aspect.max(1e-3), near, far)
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.proj(aspect) * self.view()
    }

    /// Orbit by mouse delta in pixels.
    pub fn orbit(&mut self, dx: f32, dy: f32) {
        const SENS: f32 = 0.008;
        self.yaw -= dx * SENS;
        self.pitch = (self.pitch + dy * SENS).clamp(-PITCH_LIMIT, PITCH_LIMIT);
    }

    /// Pan the target in the view plane; drag follows the cursor at the
    /// target depth for a viewport `viewport_h` pixels high.
    pub fn pan(&mut self, dx: f32, dy: f32, viewport_h: f32) {
        let world_per_px =
            2.0 * self.distance * (self.fov_deg.to_radians() * 0.5).tan() / viewport_h.max(1.0);
        self.target += (-self.right() * dx + self.up() * dy) * world_per_px;
    }

    /// Zoom by wheel steps (positive = closer).
    pub fn zoom(&mut self, steps: f32) {
        self.distance = (self.distance * 0.9f32.powf(steps)).clamp(MIN_DISTANCE, MAX_DISTANCE);
    }

    /// Free-fly look: rotate around the eye instead of the target.
    pub fn fly_look(&mut self, dx: f32, dy: f32) {
        let eye = self.eye();
        const SENS: f32 = 0.004;
        self.yaw -= dx * SENS;
        self.pitch = (self.pitch + dy * SENS).clamp(-PITCH_LIMIT, PITCH_LIMIT);
        self.target = eye - self.offset_dir() * self.distance;
    }

    /// Free-fly move in camera space: x = right, y = world up, z = forward.
    pub fn fly_move(&mut self, local: Vec3) {
        let fwd = self.forward();
        self.target += self.right() * local.x + Vec3::Y * local.y + fwd * local.z;
    }
}

// ---------------------------------------------------------------- pacing

/// Deadline-based frame cap. The event loop sleeps until `next` (OS wait,
/// no spinning) and only renders when something changed.
#[derive(Debug, Clone, Copy)]
pub struct FramePacer {
    pub period: Duration,
    pub next: Instant,
}

impl FramePacer {
    pub fn new(fps: u32, now: Instant) -> Self {
        Self {
            period: Duration::from_secs_f64(1.0 / fps.max(1) as f64),
            next: now,
        }
    }

    pub fn ready(&self, now: Instant) -> bool {
        now >= self.next
    }

    /// Record a rendered frame. Keeps a steady cadence but never schedules
    /// in the past after a stall (no burst of catch-up frames).
    pub fn rendered(&mut self, now: Instant) {
        let next = self.next + self.period;
        self.next = if next <= now { now + self.period } else { next };
    }
}

/// Scaled render-target size, at least 1x1.
pub fn scaled_size(width: u32, height: u32, scale: f32) -> (u32, u32) {
    let s = |v: u32| ((v as f32 * scale).round() as u32).max(1);
    (s(width), s(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phys(pan: f32, tilt: f32, a: f32, b: f32) -> Physical {
        Physical {
            pan_range: pan,
            tilt_range: tilt,
            beam_angle_min: a,
            beam_angle_max: b,
        }
    }

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-4
    }

    #[test]
    fn centre_points_down() {
        let p = phys(540.0, 270.0, 10.0, 40.0);
        let d = beam_direction([0.0; 3], Some(0.5), Some(0.5), &p, false, false);
        assert!(close(d, Vec3::NEG_Y));
        // Fixtures without pan/tilt channels also point straight down.
        let d = beam_direction([0.0; 3], None, None, &p, false, false);
        assert!(close(d, Vec3::NEG_Y));
    }

    #[test]
    fn tilt_towards_audience_and_pan_rotates() {
        // tilt range 180: tilt=1 -> +90 deg -> horizontal towards +z.
        let p = phys(360.0, 180.0, 10.0, 10.0);
        let d = beam_direction([0.0; 3], Some(0.5), Some(1.0), &p, false, false);
        assert!(close(d, Vec3::Z), "{d:?}");
        // pan +90 deg (0.75 of 360) swings that to +x.
        let d = beam_direction([0.0; 3], Some(0.75), Some(1.0), &p, false, false);
        assert!(close(d, Vec3::X), "{d:?}");
        // Inverted tilt mirrors.
        let d = beam_direction([0.0; 3], Some(0.5), Some(1.0), &p, false, true);
        assert!(close(d, Vec3::NEG_Z), "{d:?}");
        // Inverted pan mirrors.
        let d = beam_direction([0.0; 3], Some(0.75), Some(1.0), &p, true, false);
        assert!(close(d, Vec3::NEG_X), "{d:?}");
    }

    #[test]
    fn pan_range_scales() {
        let p = phys(540.0, 270.0, 10.0, 10.0);
        let (pan, tilt) = pan_tilt_angles(Some(1.0), Some(0.0), &p, false, false);
        assert!((pan - 270f32.to_radians()).abs() < 1e-5);
        assert!((tilt + 135f32.to_radians()).abs() < 1e-5);
        // Out-of-range input is clamped.
        let (pan, _) = pan_tilt_angles(Some(7.0), None, &p, false, false);
        assert!((pan - 270f32.to_radians()).abs() < 1e-5);
    }

    #[test]
    fn mount_rotation_floor_fixture() {
        // A floor-standing fixture (pitch 180) points up.
        let p = Physical::default();
        let d = beam_direction([0.0, 180.0, 0.0], None, None, &p, false, false);
        assert!(close(d, Vec3::Y), "{d:?}");
        // Positive pitch aims towards the audience, negative upstage.
        let d = beam_direction([0.0, 90.0, 0.0], None, None, &p, false, false);
        assert!(close(d, Vec3::Z), "{d:?}");
        let d = beam_direction([0.0, -30.0, 0.0], None, None, &p, false, false);
        assert!(d.z < -0.49 && d.y < -0.86, "{d:?}");
        // Yaw 90 turns a pitched beam from +z to +x.
        let d = beam_direction([90.0, 90.0, 0.0], None, None, &p, false, false);
        assert!(close(d, Vec3::X), "{d:?}");
    }

    #[test]
    fn zoom_to_angle() {
        let p = phys(540.0, 270.0, 10.0, 40.0);
        assert_eq!(beam_angle_deg(0.0, &p), 10.0);
        assert_eq!(beam_angle_deg(1.0, &p), 40.0);
        assert_eq!(beam_angle_deg(0.5, &p), 25.0);
        assert_eq!(beam_angle_deg(-3.0, &p), 10.0);
        assert_eq!(beam_angle_deg(f32::NAN, &p), 10.0);
        // Zero-degree profiles still draw a thin beam.
        assert_eq!(
            beam_angle_deg(0.0, &phys(0.0, 0.0, 0.0, 0.0)),
            MIN_BEAM_ANGLE
        );
        assert!((cone_half_angle(1.0, &p) - 20f32.to_radians()).abs() < 1e-6);
    }

    #[test]
    fn colour_times_intensity() {
        assert_eq!(beam_color([1.0, 0.5, 0.0], 0.5), Vec3::new(0.5, 0.25, 0.0));
        assert_eq!(beam_color([2.0, -1.0, 1.0], 2.0), Vec3::new(1.0, 0.0, 1.0));
        assert_eq!(beam_color([1.0; 3], f32::NAN), Vec3::ZERO);
    }

    #[test]
    fn strobe_gating() {
        assert_eq!(strobe_gate(123.4, 0.0, 15), 1.0);
        // 5 Hz at 15 FPS: on for the first 30% of each 200 ms period.
        assert_eq!(strobe_gate(10.00, 5.0, 15), 1.0);
        assert_eq!(strobe_gate(10.05, 5.0, 15), 1.0);
        assert_eq!(strobe_gate(10.10, 5.0, 15), 0.0);
        assert_eq!(strobe_gate(10.19, 5.0, 15), 0.0);
        assert_eq!(strobe_gate(10.21, 5.0, 15), 1.0);
        // Sampling a 5 Hz strobe at 15 FPS over 1 s shows on and off frames
        // with roughly the duty cycle.
        let on = (0..15)
            .filter(|i| strobe_gate(*i as f64 / 15.0, 5.0, 15) > 0.5)
            .count();
        assert!((4..=6).contains(&on), "{on}");
        // Faster than Nyquist: steady average instead of a fake slow pulse.
        assert_eq!(strobe_gate(0.0, 20.0, 15), STROBE_DUTY);
        assert_eq!(strobe_gate(0.37, 20.0, 15), STROBE_DUTY);
        // But at 60 FPS 20 Hz is drawn as real flashes.
        assert_eq!(strobe_gate(0.0, 20.0, 60), 1.0);
        assert_eq!(strobe_gate(0.03, 20.0, 60), 0.0);
    }

    #[test]
    fn strobe_animation_needs_redraw_only_when_visible() {
        assert!(!strobe_animates(0.0, 30));
        assert!(!strobe_animates(f32::NAN, 30));
        assert!(strobe_animates(5.0, 15));
        assert!(strobe_animates(7.5, 15));
        assert!(!strobe_animates(8.0, 15), "drawn as a steady average");
        assert!(strobe_animates(8.0, 30));
    }

    #[test]
    fn out_of_order_frames_dropped_restart_accepted() {
        let t0 = Instant::now();
        assert!(accept_frame(None, 0, t0));
        assert!(accept_frame(Some((10, t0)), 11, t0));
        assert!(
            accept_frame(Some((10, t0)), 10, t0),
            "duplicate is harmless"
        );
        assert!(!accept_frame(
            Some((10, t0)),
            9,
            t0 + Duration::from_millis(5)
        ));
        // Engine restarted: ticks begin again from 0 after a gap.
        assert!(accept_frame(Some((10_000, t0)), 0, t0 + REORDER_WINDOW));
    }

    #[test]
    fn camera_bad_fov_falls_back() {
        let c = Camera::from_eye_target(Vec3::new(0.0, 2.0, 10.0), Vec3::ZERO, f32::NAN);
        assert_eq!(c.fov_deg, 50.0);
        assert!(c.view_proj(1.5).is_finite());
        assert_eq!(
            Camera::from_eye_target(Vec3::Z, Vec3::ZERO, 1000.0).fov_deg,
            150.0
        );
    }

    #[test]
    fn time_extrapolation_and_staleness() {
        let t0 = Instant::now();
        let later = t0 + Duration::from_millis(100);
        assert!((engine_time_now(5.0, t0, later) - 5.1).abs() < 1e-6);
        let much_later = t0 + Duration::from_secs(10);
        assert!((engine_time_now(5.0, t0, much_later) - 5.5).abs() < 1e-6);
        assert!(is_stale(None, t0, Duration::from_secs(2)));
        assert!(!is_stale(Some(t0), later, Duration::from_secs(2)));
        assert!(is_stale(
            Some(t0),
            t0 + Duration::from_secs(2),
            Duration::from_secs(2)
        ));
    }

    #[test]
    fn beam_trace_floor_wall_and_distance() {
        let size = [12.0, 8.0, 6.0];
        // Straight down from 5 m: hits the floor at 5 m.
        let h = trace_beam(Vec3::new(0.0, 5.0, 0.0), Vec3::NEG_Y, size, 30.0);
        assert!((h.length - 5.0).abs() < 1e-4);
        assert_eq!(h.surface.unwrap().normal, Vec3::Y);
        // Horizontal towards the back wall (z = 0) from z = 4.
        let h = trace_beam(Vec3::new(0.0, 3.0, 4.0), Vec3::NEG_Z, size, 30.0);
        assert!((h.length - 4.0).abs() < 1e-4);
        assert_eq!(h.surface.unwrap().normal, Vec3::Z);
        // Towards the audience horizontally: nothing to hit, capped.
        let h = trace_beam(Vec3::new(0.0, 3.0, 0.0), Vec3::Z, size, 30.0);
        assert_eq!(
            h,
            BeamHit {
                length: 30.0,
                surface: None
            }
        );
        // Pointing up: capped.
        let h = trace_beam(Vec3::new(0.0, 3.0, 0.0), Vec3::Y, size, 30.0);
        assert!(h.surface.is_none());
        // Wall is bounded: above the wall height it misses.
        let h = trace_beam(Vec3::new(0.0, 9.0, 4.0), Vec3::NEG_Z, size, 30.0);
        assert!(h.surface.is_none());
        // Floor further than the render distance is ignored.
        let h = trace_beam(Vec3::new(0.0, 50.0, 0.0), Vec3::NEG_Y, size, 30.0);
        assert!(h.surface.is_none() && h.length == 30.0);
    }

    #[test]
    fn pool_is_circle_when_straight_down() {
        let half = 15f32.to_radians();
        let pts = light_pool(
            Vec3::new(1.0, 4.0, 0.0),
            Vec3::NEG_Y,
            half,
            &Plane::floor(),
            16,
            30.0,
        )
        .unwrap();
        assert_eq!(pts.len(), 16);
        let r = 4.0 * half.tan();
        for p in &pts {
            assert!(p.y.abs() < 1e-4);
            assert!(((Vec3::new(p.x - 1.0, 0.0, p.z)).length() - r).abs() < 1e-3);
        }
    }

    #[test]
    fn oblique_pool_is_elongated_and_grazing_fails() {
        let half = 10f32.to_radians();
        let dir = Vec3::new(0.0, -1.0, 1.0).normalize();
        let pts = light_pool(
            Vec3::new(0.0, 4.0, 0.0),
            dir,
            half,
            &Plane::floor(),
            32,
            100.0,
        )
        .unwrap();
        let zs: Vec<f32> = pts.iter().map(|p| p.z).collect();
        let xs: Vec<f32> = pts.iter().map(|p| p.x).collect();
        let span = |v: &[f32]| {
            v.iter().cloned().fold(f32::MIN, f32::max) - v.iter().cloned().fold(f32::MAX, f32::min)
        };
        assert!(
            span(&zs) > span(&xs) * 1.2,
            "ellipse along the throw direction"
        );
        // A beam almost parallel to the floor: upper edge never lands.
        let dir = Vec3::new(0.0, -0.05, 1.0).normalize();
        assert!(light_pool(
            Vec3::new(0.0, 4.0, 0.0),
            dir,
            half,
            &Plane::floor(),
            16,
            1000.0
        )
        .is_none());
    }

    #[test]
    fn basis_is_orthonormal() {
        for d in [
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::X,
            Vec3::new(1.0, 2.0, 3.0).normalize(),
        ] {
            let (u, v) = orthonormal_basis(d);
            assert!(u.dot(d).abs() < 1e-5 && v.dot(d).abs() < 1e-5 && u.dot(v).abs() < 1e-5);
            assert!((u.length() - 1.0).abs() < 1e-5 && (v.length() - 1.0).abs() < 1e-5);
            let e = cone_edge_direction(d, 0.3, 1.0);
            assert!((e.dot(d) - 0.3f32.cos()).abs() < 1e-4);
        }
    }

    #[test]
    fn camera_round_trip_and_matrices() {
        let eye = Vec3::new(3.0, 4.0, 10.0);
        let target = Vec3::new(0.0, 1.0, 0.0);
        let c = Camera::from_eye_target(eye, target, 45.0);
        assert!(close(c.eye(), eye), "{:?}", c.eye());
        assert!(close(c.forward(), (target - eye).normalize()));
        // Target projects to the centre of the screen.
        let clip = c.view_proj(16.0 / 9.0) * target.extend(1.0);
        let ndc = clip.truncate() / clip.w;
        assert!(ndc.x.abs() < 1e-4 && ndc.y.abs() < 1e-4 && (0.0..=1.0).contains(&ndc.z));
        // Points behind the eye are behind the camera (w < 0).
        let behind = c.view_proj(1.0) * (eye - c.forward()).extend(1.0);
        assert!(behind.w < 0.0);
    }

    #[test]
    fn camera_controls() {
        let mut c = Camera::default_for_stage([12.0, 8.0, 6.0]);
        let d0 = c.distance;
        c.zoom(1.0);
        assert!(c.distance < d0);
        c.zoom(-1000.0);
        assert_eq!(c.distance, MAX_DISTANCE);
        c.zoom(1000.0);
        assert_eq!(c.distance, MIN_DISTANCE);

        let mut c = Camera::default_for_stage([12.0, 8.0, 6.0]);
        c.orbit(0.0, 100_000.0);
        assert_eq!(c.pitch, PITCH_LIMIT);
        let t = c.target;
        c.orbit(50.0, -20.0);
        assert_eq!(c.target, t, "orbit keeps the target");

        let mut c = Camera::default_for_stage([12.0, 8.0, 6.0]);
        let e = c.eye();
        c.pan(100.0, 0.0, 800.0);
        assert!(
            (c.eye() - e).dot(c.right()) < 0.0,
            "drag right moves the scene right"
        );

        let mut c = Camera::default_for_stage([12.0, 8.0, 6.0]);
        let e = c.eye();
        c.fly_look(40.0, 10.0);
        assert!(close(c.eye(), e), "fly look keeps the eye");
        let f = c.forward();
        c.fly_move(Vec3::new(0.0, 0.0, 2.0));
        assert!(close(c.eye(), e + f * 2.0));
        c.fly_move(Vec3::new(0.0, 1.0, 0.0));
        assert!(close(c.eye(), e + f * 2.0 + Vec3::Y));
    }

    #[test]
    fn pacer_caps_and_does_not_burst() {
        let t0 = Instant::now();
        let mut p = FramePacer::new(30, t0);
        assert!(p.ready(t0));
        p.rendered(t0);
        assert!(!p.ready(t0 + Duration::from_millis(10)));
        assert!(p.ready(t0 + Duration::from_millis(34)));
        // Steady cadence: rendering a bit late keeps the grid.
        p.rendered(t0 + Duration::from_millis(40));
        assert_eq!(p.next, t0 + p.period * 2);
        // After a long stall the next deadline is one period from now.
        let late = t0 + Duration::from_secs(5);
        p.rendered(late);
        assert_eq!(p.next, late + p.period);
    }

    #[test]
    fn scaled_sizes() {
        assert_eq!(scaled_size(1920, 1080, 0.5), (960, 540));
        assert_eq!(scaled_size(1, 1, 0.5), (1, 1));
        assert_eq!(scaled_size(1000, 800, 0.75), (750, 600));
    }
}
