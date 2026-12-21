//! Pure layout math for the 2D stage plot: world <-> screen mapping, hit
//! testing, box selection and beam wedges. No egui state, only its vector
//! types, so everything here is unit-tested.

use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};
use ld_core::{Physical, Project};

/// Fixture circle radius on the plot, in points.
pub const FIXTURE_RADIUS: f32 = 13.0;

/// Maps top-down world coordinates (x right, z towards the audience) onto a
/// screen rectangle. Audience is at the bottom of the plot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlotTransform {
    /// World-space bounds: min = (x_min, z_min), max = (x_max, z_max).
    pub world: Rect,
    pub screen: Rect,
    /// Points per metre (uniform on both axes).
    pub scale: f32,
    /// Screen position of world (x_min, z_min).
    pub origin: Pos2,
}

impl PlotTransform {
    /// Fit `world` into `screen` with uniform scale, centred.
    pub fn fit(world: Rect, screen: Rect) -> Self {
        let w = world.width().max(0.01);
        let h = world.height().max(0.01);
        let scale = (screen.width() / w).min(screen.height() / h).max(0.01);
        let used = vec2(w * scale, h * scale);
        let origin = screen.center() - used / 2.0;
        Self {
            world,
            screen,
            scale,
            origin,
        }
    }

    pub fn to_screen(self, x: f32, z: f32) -> Pos2 {
        pos2(
            self.origin.x + (x - self.world.min.x) * self.scale,
            self.origin.y + (z - self.world.min.y) * self.scale,
        )
    }

    #[cfg(test)]
    pub fn to_world(self, p: Pos2) -> (f32, f32) {
        (
            (p.x - self.origin.x) / self.scale + self.world.min.x,
            (p.y - self.origin.y) / self.scale + self.world.min.y,
        )
    }
}

/// Top-down world bounds of a project: the stage footprint plus every
/// fixture and truss end, padded by one metre.
pub fn world_bounds(project: &Project) -> Rect {
    // Stage::size is [width, depth, height].
    let [w, d, _] = project.stage.size;
    let mut r = Rect::from_min_max(pos2(-w / 2.0, 0.0), pos2(w / 2.0, d.max(0.1)));
    let pts = project
        .fixtures
        .iter()
        .map(|f| f.position)
        .chain(project.stage.trusses.iter().flat_map(|t| [t.start, t.end]));
    for p in pts {
        if p[0].is_finite() && p[2].is_finite() {
            r.extend_with(pos2(p[0], p[2]));
        }
    }
    r.expand(1.0)
}

/// Index of the topmost fixture whose circle contains `p` (later fixtures
/// draw on top, so search from the end).
pub fn hit_test(centres: &[Pos2], p: Pos2, radius: f32) -> Option<usize> {
    centres
        .iter()
        .rposition(|c| c.distance_sq(p) <= radius * radius)
}

/// Indices of fixtures whose centre lies inside the drag box.
pub fn box_select(centres: &[Pos2], a: Pos2, b: Pos2) -> Vec<usize> {
    let r = Rect::from_two_pos(a, b);
    centres
        .iter()
        .enumerate()
        .filter(|(_, c)| r.contains(**c))
        .map(|(i, _)| i)
        .collect()
}

/// Top-down beam wedge for a moving head: apex at the fixture, two far
/// corners. Pan rotates around the vertical axis (plus mounting yaw); tilt
/// away from straight down pushes the beam out horizontally. `height` is the
/// fixture's height above the floor in metres; returns world (x, z) points.
pub fn beam_wedge(
    pos: [f32; 3],
    yaw_deg: f32,
    pan: f32,
    tilt: f32,
    zoom: f32,
    phys: &Physical,
) -> [(f32, f32); 3] {
    let pan_deg = (pan.clamp(0.0, 1.0) - 0.5) * phys.pan_range + yaw_deg;
    let tilt_deg = (tilt.clamp(0.0, 1.0) - 0.5) * phys.tilt_range;
    let height = pos[1].max(0.5);
    // Horizontal reach; past ~80 degrees the beam goes to the horizon, so cap.
    let reach = (height * tilt_deg.abs().min(80.0).to_radians().tan()).clamp(0.6, 10.0);
    // Negative tilt points the other way.
    let dir_deg = if tilt_deg < 0.0 {
        pan_deg + 180.0
    } else {
        pan_deg
    };
    let beam =
        phys.beam_angle_min + (phys.beam_angle_max - phys.beam_angle_min) * zoom.clamp(0.0, 1.0);
    let half = (beam.clamp(1.0, 120.0) / 2.0).to_radians();
    // Screen "forward" for pan 0 is towards the audience (+z).
    let dir = dir_deg.to_radians();
    let corner = |a: f32| {
        let d = Vec2::angled(a + std::f32::consts::FRAC_PI_2);
        (pos[0] + d.x * reach, pos[2] + d.y * reach)
    };
    [(pos[0], pos[2]), corner(dir - half), corner(dir + half)]
}

/// Map a point inside the pan/tilt pad rect to normalized (pan, tilt).
pub fn pad_to_pan_tilt(rect: Rect, p: Pos2) -> (f32, f32) {
    let x = ((p.x - rect.min.x) / rect.width().max(1.0)).clamp(0.0, 1.0);
    let y = ((p.y - rect.min.y) / rect.height().max(1.0)).clamp(0.0, 1.0);
    (x, 1.0 - y)
}

pub fn pan_tilt_to_pad(rect: Rect, pan: f32, tilt: f32) -> Pos2 {
    pos2(
        rect.min.x + pan.clamp(0.0, 1.0) * rect.width(),
        rect.min.y + (1.0 - tilt.clamp(0.0, 1.0)) * rect.height(),
    )
}

/// Grid layout for the DMX monitor: columns that fit `width` given a cell
/// width, at least 1, at most 32 (and a divisor-friendly 8 step).
pub fn monitor_columns(width: f32, cell: f32) -> usize {
    let n = (width / cell.max(1.0)).floor() as usize;
    let n = n.clamp(1, 32);
    if n >= 8 {
        n - n % 8
    } else {
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn transform_roundtrip_and_aspect() {
        let world = Rect::from_min_max(pos2(-5.0, 0.0), pos2(5.0, 5.0));
        let screen = Rect::from_min_size(pos2(100.0, 50.0), vec2(400.0, 400.0));
        let t = PlotTransform::fit(world, screen);
        assert!(approx(t.scale, 40.0));
        // Width-limited: horizontally fills, vertically centred.
        let tl = t.to_screen(-5.0, 0.0);
        assert!(approx(tl.x, 100.0) && approx(tl.y, 150.0));
        let br = t.to_screen(5.0, 5.0);
        assert!(approx(br.x, 500.0) && approx(br.y, 350.0));
        let (x, z) = t.to_world(t.to_screen(1.25, 3.5));
        assert!(approx(x, 1.25) && approx(z, 3.5));
    }

    #[test]
    fn bounds_cover_fixtures_and_trusses() {
        let mut p = Project::new("t");
        p.stage.size = [10.0, 4.0, 0.0];
        p.stage.trusses.push(ld_core::Truss {
            id: ld_core::new_id(),
            name: "T".into(),
            start: [-8.0, 5.0, 6.0],
            end: [0.0, 5.0, 6.0],
        });
        let b = world_bounds(&p);
        assert!(approx(b.min.x, -9.0) && approx(b.max.x, 6.0));
        assert!(approx(b.min.y, -1.0) && approx(b.max.y, 7.0));
    }

    #[test]
    fn hit_test_prefers_topmost_and_respects_radius() {
        let c = [pos2(0.0, 0.0), pos2(5.0, 0.0), pos2(100.0, 100.0)];
        assert_eq!(hit_test(&c, pos2(3.0, 0.0), 10.0), Some(1));
        assert_eq!(hit_test(&c, pos2(-9.0, 0.0), 10.0), Some(0));
        assert_eq!(hit_test(&c, pos2(50.0, 50.0), 10.0), None);
        assert_eq!(hit_test(&[], pos2(0.0, 0.0), 10.0), None);
    }

    #[test]
    fn box_select_any_drag_direction() {
        let c = [pos2(0.0, 0.0), pos2(10.0, 10.0), pos2(30.0, 5.0)];
        assert_eq!(
            box_select(&c, pos2(-1.0, -1.0), pos2(11.0, 11.0)),
            vec![0, 1]
        );
        assert_eq!(
            box_select(&c, pos2(11.0, 11.0), pos2(-1.0, -1.0)),
            vec![0, 1]
        );
        assert_eq!(box_select(&c, pos2(20.0, 0.0), pos2(40.0, 6.0)), vec![2]);
    }

    #[test]
    fn wedge_points_toward_audience_at_centre_pan() {
        let phys = Physical {
            pan_range: 540.0,
            tilt_range: 270.0,
            beam_angle_min: 10.0,
            beam_angle_max: 30.0,
        };
        // Tilt up from straight down by +45 degrees: reach = height.
        let tilt = 0.5 + 45.0 / 270.0;
        let [apex, a, b] = beam_wedge([0.0, 4.0, 2.0], 0.0, 0.5, tilt, 0.0, &phys);
        assert_eq!(apex, (0.0, 2.0));
        let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        assert!(mid.1 > 2.0 + 3.5, "beam should point to +z, got {mid:?}");
        assert!(mid.0.abs() < 1e-3);
        // Narrow zoom gives a narrower wedge than wide zoom.
        let [_, wa, wb] = beam_wedge([0.0, 4.0, 2.0], 0.0, 0.5, tilt, 1.0, &phys);
        let narrow = ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
        let wide = ((wa.0 - wb.0).powi(2) + (wa.1 - wb.1).powi(2)).sqrt();
        assert!(wide > narrow);
    }

    #[test]
    fn wedge_pan_rotates_and_negative_tilt_flips() {
        let phys = Physical::default();
        let tilt = 0.5 + 45.0 / 270.0;
        // +90 degrees of pan: from +z towards -x.
        let pan = 0.5 + 90.0 / 540.0;
        let [_, a, b] = beam_wedge([0.0, 4.0, 0.0], 0.0, pan, tilt, 0.0, &phys);
        let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        assert!(mid.0 < -3.0 && mid.1.abs() < 0.5, "{mid:?}");
        let [_, a, b] = beam_wedge([0.0, 4.0, 0.0], 0.0, 0.5, 1.0 - tilt, 0.0, &phys);
        assert!((a.1 + b.1) / 2.0 < -3.0);
    }

    #[test]
    fn wedge_straight_down_has_min_length() {
        let [apex, a, _] = beam_wedge([1.0, 6.0, 1.0], 0.0, 0.5, 0.5, 0.0, &Physical::default());
        let d = ((a.0 - apex.0).powi(2) + (a.1 - apex.1).powi(2)).sqrt();
        assert!(d >= 0.59);
    }

    #[test]
    fn pad_mapping_roundtrip() {
        let r = Rect::from_min_size(pos2(10.0, 20.0), vec2(100.0, 50.0));
        let (pan, tilt) = pad_to_pan_tilt(r, pos2(35.0, 30.0));
        assert!(approx(pan, 0.25) && approx(tilt, 0.8));
        let p = pan_tilt_to_pad(r, pan, tilt);
        assert!(approx(p.x, 35.0) && approx(p.y, 30.0));
        // Clamped outside the pad.
        assert_eq!(pad_to_pan_tilt(r, pos2(-100.0, 999.0)), (0.0, 0.0));
    }

    #[test]
    fn monitor_columns_snap_to_eight() {
        assert_eq!(monitor_columns(10.0, 20.0), 1);
        assert_eq!(monitor_columns(100.0, 20.0), 5);
        assert_eq!(monitor_columns(250.0, 20.0), 8);
        assert_eq!(monitor_columns(10_000.0, 20.0), 32);
    }
}
