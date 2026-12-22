//! The 2D top-down stage plot: trusses, fixtures in live/blind colour,
//! diffuse light fields, and click / shift-click / box selection.

use eframe::egui::{self, vec2, Align2, Color32, FontId, Pos2, Sense, Stroke, StrokeKind};
use ld_core::{Attribute, FixtureKind, PreviewSource};

use crate::app::LightDeskApp;
use crate::geometry::{
    beam_wedge, box_select, hit_test, world_bounds, PlotTransform, FIXTURE_RADIUS,
};
use crate::logic::{apply_box, apply_click};
use crate::panels::{BLIND_BLUE, LIVE_RED};

/// Linear RGB * intensity -> display colour.
pub(crate) fn fixture_color(rgb: [f32; 3], intensity: f32) -> Color32 {
    let k = intensity.clamp(0.0, 1.0);
    egui::Rgba::from_rgb(
        rgb[0].clamp(0.0, 1.0) * k,
        rgb[1].clamp(0.0, 1.0) * k,
        rgb[2].clamp(0.0, 1.0) * k,
    )
    .into()
}

// Sample the light across and along its axis. Additive blending lets adjacent
// washes overlap, with zero energy at both side edges and at the far end.
fn light_field(
    painter: &egui::Painter,
    origin: Pos2,
    axis: egui::Vec2,
    width: [f32; 2],
    color: Color32,
    strength: f32,
) {
    const STEPS: u32 = 20;
    let normal = axis.normalized().rot90();
    let mut mesh = egui::Mesh::default();
    for row in 0..=STEPS {
        let t = row as f32 / STEPS as f32;
        let radius = egui::lerp(width[0]..=width[1], t);
        let fade = (1.0 - t).powi(2) * (1.0 + 2.0 * t);
        for col in 0..=STEPS {
            let x = 2.0 * col as f32 / STEPS as f32 - 1.0;
            let weight = (1.0 - x * x).powi(3) * fade * strength;
            let point = origin + axis * t + normal * (x * radius);
            mesh.colored_vertex(point, color.additive().gamma_multiply(weight));
            if row > 0 && col > 0 {
                let i = row * (STEPS + 1) + col;
                let j = i - STEPS - 1;
                mesh.add_triangle(j - 1, j, i);
                mesh.add_triangle(j - 1, i, i - 1);
            }
        }
    }
    painter.add(mesh);
}

fn halo(painter: &egui::Painter, center: Pos2, radius: f32, color: Color32, strength: f32) {
    for sign in [-1.0, 1.0] {
        light_field(
            painter,
            center,
            vec2(0.0, sign * radius),
            [radius * 1.35; 2],
            color,
            strength,
        );
    }
}

fn truss(painter: &egui::Painter, a: Pos2, b: Pos2, radius: f32, ink: Color32) {
    let delta = b - a;
    let normal = delta.normalized().rot90() * radius * 0.62;
    let count = (delta.length() / radius).round().clamp(1.0, 256.0) as usize;
    let rail = Stroke::new(2.0, ink);
    for side in [-normal, normal] {
        painter.line_segment([a + side, b + side], rail);
    }
    for i in 0..count {
        let start = a + delta * (i as f32 / count as f32);
        let end = a + delta * ((i + 1) as f32 / count as f32);
        let side = if i % 2 == 0 { normal } else { -normal };
        painter.line_segment(
            [start + side, end - side],
            Stroke::new(1.2, rail.color.gamma_multiply(0.72)),
        );
    }
}

// Leave room for the light to dissipate even when aimed along a truss.
fn beam_length(c: Pos2, axis: egui::Vec2, rect: egui::Rect) -> f32 {
    let direction = axis.normalized();
    let bounds = rect.shrink(4.0);
    let edge = |p: f32, d: f32, min: f32, max: f32| {
        if d.abs() < 0.0001 {
            f32::INFINITY
        } else if d > 0.0 {
            (max - p) / d
        } else {
            (min - p) / d
        }
    };
    axis.length()
        .min(edge(c.x, direction.x, bounds.left(), bounds.right()))
        .min(edge(c.y, direction.y, bounds.top(), bounds.bottom()))
        .min(rect.height() * 0.48)
        .max(0.0)
}

impl LightDeskApp {
    pub fn stage_plot(&mut self, ui: &mut egui::Ui) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let rect = resp.rect;
        let project = std::sync::Arc::clone(&self.project);
        let t = PlotTransform::fit(world_bounds(&project).shrink(0.85), rect.shrink(16.0));
        let radius = (t.scale * 0.36).clamp(8.0, FIXTURE_RADIUS * 1.4);
        let editing = matches!(
            self.tab,
            crate::app::Tab::ColorEffect | crate::app::Tab::Position
        );
        let stage = egui::Rect::from_two_pos(
            t.to_screen(-project.stage.size[0] * 0.5, 0.0),
            t.to_screen(project.stage.size[0] * 0.5, project.stage.size[1]),
        );
        crate::stage::backdrop(&painter, rect, self.stage_tint);
        let truss_ink = if editing {
            Color32::BLACK
        } else {
            Color32::from_rgb(174, 153, 193)
        };
        for tr in &project.stage.trusses {
            truss(
                &painter,
                t.to_screen(tr.start[0], tr.start[2]),
                t.to_screen(tr.end[0], tr.end[2]),
                radius,
                truss_ink,
            );
        }
        let viz = self.viz_map();
        let centres: Vec<Pos2> = project
            .fixtures
            .iter()
            .map(|f| t.to_screen(f.position[0], f.position[2]))
            .collect();

        // Beams first so fixture bodies draw on top.
        for f in &project.fixtures {
            let Some(v) = viz.get(&f.id) else { continue };
            let Some(profile) = project.profile(f.profile) else {
                continue;
            };
            let is_mover = profile
                .mode(&f.mode)
                .is_some_and(|m| m.channels.iter().any(|ch| ch.attribute == Attribute::Pan));
            let level = v.intensity.clamp(0.0, 1.0);
            if level <= 0.0 {
                continue;
            }
            let c = t.to_screen(f.position[0], f.position[2]);
            let mut tint = fixture_color(v.rgb, 1.0);
            if profile.kind == FixtureKind::Dimmer {
                tint = Color32::from_rgb(255, 203, 118);
                halo(&painter, c, radius * 3.7, tint, level * 0.93);
            }
            halo(&painter, c, radius * 3.1, tint, level * 0.52);
            if editing && is_mover {
                let pan = (v.pan - 0.5)
                    * profile.physical.pan_range.to_radians()
                    * if f.invert_pan { -1.0 } else { 1.0 };
                let tilt = (v.tilt - 0.5)
                    * profile.physical.tilt_range.to_radians()
                    * if f.invert_tilt { -1.0 } else { 1.0 };
                let direction = vec2(-pan.sin() * tilt.sin(), tilt.cos().max(0.1)).normalized();
                let length = beam_length(c, direction * stage.height() * 0.64, rect);
                light_field(
                    &painter,
                    c,
                    direction * length,
                    [radius * 0.8, length * (0.29 + 0.28 * v.zoom)],
                    tint,
                    level * 0.82,
                );
                light_field(
                    &painter,
                    c,
                    direction * length,
                    [radius * 1.7, length * 0.63],
                    tint,
                    level * 0.21,
                );
                continue;
            }
            if !is_mover {
                if profile.kind == FixtureKind::Bar {
                    continue;
                }
                if matches!(
                    profile.kind,
                    FixtureKind::Par | FixtureKind::Wash | FixtureKind::Spot | FixtureKind::Beam
                ) {
                    let pitch = f.rotation[1].to_radians();
                    let reach = (f.position[1] * pitch.sin().abs()).clamp(1.5, 5.0);
                    let yaw = f.rotation[0].to_radians();
                    let direction =
                        vec2(-yaw.sin(), yaw.cos()) * if pitch < 0.0 { -1.0 } else { 1.0 };
                    light_field(
                        &painter,
                        c,
                        direction * beam_length(c, direction * reach * t.scale, rect),
                        [radius * 1.95, reach * t.scale * 0.74],
                        tint,
                        level * 0.94,
                    );
                }
                continue;
            }
            let mut pan = v.pan;
            let mut tilt = v.tilt;
            if f.invert_pan {
                pan = 1.0 - pan;
            }
            if f.invert_tilt {
                tilt = 1.0 - tilt;
            }
            let wedge = beam_wedge(
                f.position,
                f.rotation[0],
                pan,
                tilt,
                v.zoom,
                &profile.physical,
            );
            let left = t.to_screen(wedge[1].0, wedge[1].1);
            let right = t.to_screen(wedge[2].0, wedge[2].1);
            let axis = left.lerp(right, 0.5) - c;
            let direction = axis.normalized();
            let length = beam_length(c, axis, rect);
            let spread = left.distance(right) / axis.length().max(1.0);
            let width = length * (0.30 + spread * 0.7).min(1.0);
            light_field(
                &painter,
                c,
                direction * length,
                [radius * 0.65, width],
                tint,
                level * 0.59,
            );
            light_field(
                &painter,
                c,
                direction * length,
                [radius * 1.6, width * 1.65],
                tint,
                level * 0.13,
            );
        }

        if editing && !project.fixtures.is_empty() {
            crate::stage::performer(&painter, stage);
        }
        let bar_size = vec2((radius * 0.58).max(6.0), t.scale * 2.56);
        let is_bar = |i: usize| {
            project
                .profile(project.fixtures[i].profile)
                .is_some_and(|p| p.kind == FixtureKind::Bar)
        };
        for (f, &c) in project.fixtures.iter().zip(&centres) {
            let v = viz.get(&f.id);
            let kind = project.profile(f.profile).map(|p| p.kind);
            let fill = v
                .map(|v| {
                    fixture_color(
                        if kind == Some(FixtureKind::Dimmer) {
                            [1.0, 0.78, 0.46]
                        } else {
                            v.rgb
                        },
                        v.intensity,
                    )
                })
                .unwrap_or(Color32::BLACK);
            let selected = self.selection.contains(&f.id);
            if kind == Some(FixtureKind::Bar) {
                let bar = egui::Rect::from_center_size(c, bar_size);
                painter.rect_filled(bar, 1.0, Color32::BLACK);
                if selected {
                    painter.rect_stroke(
                        bar.expand(2.0),
                        2.0,
                        Stroke::new(1.5, Color32::WHITE),
                        StrokeKind::Outside,
                    );
                }
                for i in 0..20 {
                    let y = bar.top() + bar.height() * (i as f32 + 0.5) / 20.0;
                    painter.circle_filled(egui::pos2(c.x, y), bar.width() * 0.19, fill);
                }
                painter.text(
                    bar.left_top() - vec2(5.0, 0.0),
                    Align2::RIGHT_TOP,
                    &f.name,
                    FontId::proportional(12.5),
                    Color32::WHITE,
                );
                continue;
            }
            let rim = Color32::from_rgb(214, 198, 228);
            let metal = Color32::BLACK;
            if selected {
                painter.circle_stroke(
                    c,
                    radius + 4.0,
                    Stroke::new(2.5, Color32::from_rgb(113, 244, 237)),
                );
            }
            painter.circle(c, radius, metal, Stroke::new(1.5, rim));
            if matches!(kind, Some(FixtureKind::Par | FixtureKind::Wash)) {
                for i in 0..6 {
                    let offset = egui::Vec2::angled(i as f32 * std::f32::consts::TAU / 6.0);
                    painter.circle_filled(c + offset * radius * 0.53, radius * 0.235, fill);
                }
                painter.circle_filled(c, radius * 0.235, fill);
            } else {
                painter.circle_filled(c, radius * 0.72, fill);
                if kind == Some(FixtureKind::MovingHead) {
                    for side in [-1.0, 1.0] {
                        painter.rect_filled(
                            egui::Rect::from_center_size(
                                c + vec2(side * radius, 0.0),
                                vec2(4.0, radius),
                            ),
                            2.0,
                            rim,
                        );
                    }
                }
            }
            if v.is_some_and(|v| v.strobe_hz > 0.0) {
                painter.text(
                    c,
                    Align2::CENTER_CENTER,
                    "S",
                    FontId::monospace(11.0),
                    Color32::WHITE,
                );
            }
            let label = c - vec2(0.0, radius + 6.0);
            let font = FontId::proportional(if editing { 14.5 } else { 12.0 });
            let galley = painter.layout_no_wrap(f.name.clone(), font, Color32::WHITE);
            let area = Align2::CENTER_BOTTOM.anchor_size(label, galley.size());
            painter.rect_filled(
                area.expand2(vec2(4.0, 1.0)),
                4.0,
                if selected {
                    BLIND_BLUE
                } else {
                    Color32::from_black_alpha(100)
                },
            );
            painter.galley(area.min, galley, Color32::WHITE);
        }
        if self.tab == crate::app::Tab::Patch {
            self.patch_drop(&resp, &painter, t, stage);
            if egui::DragAndDrop::has_any_payload(ui.ctx()) {
                self.drag_start = None;
                return;
            }
        }
        // Selection interaction.
        let shift = ui.input(|i| i.modifiers.shift);
        if resp.drag_started() {
            self.drag_start = resp.interact_pointer_pos();
        }
        if let (Some(a), Some(b)) = (self.drag_start, resp.interact_pointer_pos()) {
            if resp.dragged() {
                let r = egui::Rect::from_two_pos(a, b);
                painter.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(255, 196, 0, 20));
                painter.rect_stroke(
                    r,
                    0.0,
                    Stroke::new(1.0, Color32::from_rgb(255, 196, 0)),
                    StrokeKind::Inside,
                );
            }
            if resp.drag_stopped() {
                let ids: Vec<_> = box_select(&centres, a, b)
                    .into_iter()
                    .map(|i| project.fixtures[i].id)
                    .collect();
                apply_box(&mut self.selection, &ids, shift);
                self.drag_start = None;
            }
        }
        if resp.drag_stopped() {
            self.drag_start = None;
        }
        if resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                let hit = centres
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(i, c)| {
                        is_bar(*i)
                            && egui::Rect::from_center_size(**c, bar_size)
                                .expand(4.0)
                                .contains(p)
                    })
                    .map(|(i, _)| i)
                    .or_else(|| hit_test(&centres, p, radius + 3.0))
                    .map(|i| project.fixtures[i].id);
                apply_click(&mut self.selection, hit, shift);
            }
        }

        if project.fixtures.is_empty() {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "No fixtures patched",
                FontId::proportional(16.0),
                Color32::GRAY,
            );
        }

        let (label, color) = match self.preview {
            PreviewSource::Live => ("LIVE", LIVE_RED),
            PreviewSource::Blind => ("BLIND", BLIND_BLUE),
        };
        let badge = egui::Rect::from_min_size(rect.min + vec2(14.0, 14.0), vec2(67.0, 25.0));
        painter.rect_filled(badge, 7.0, Color32::from_black_alpha(115));
        painter.circle_filled(badge.left_center() + vec2(13.0, 0.0), 4.0, color);
        painter.text(
            badge.center() + vec2(6.0, 0.0),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.0),
            Color32::WHITE,
        );
        if self.state.freeze {
            painter.text(
                badge.right_center() + vec2(10.0, 0.0),
                Align2::LEFT_CENTER,
                "FROZEN",
                FontId::proportional(13.0),
                Color32::WHITE,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_beams_end_inside_the_plot_in_both_directions() {
        let plot = egui::Rect::from_center_size(Pos2::ZERO, vec2(800.0, 400.0));
        for sign in [-1.0, 1.0] {
            let start = egui::pos2(sign * 360.0, 0.0);
            let axis = vec2(sign * 2000.0, 0.0);
            assert_eq!(beam_length(start, axis, plot), 36.0);
            assert_eq!(beam_length(start, -axis, plot), 192.0);
            assert_eq!(beam_length(start, vec2(0.0, 20.0), plot), 20.0);
        }
    }

    #[test]
    fn color_scales_with_intensity() {
        assert_eq!(fixture_color([1.0, 0.0, 0.0], 0.0), Color32::BLACK);
        let full = fixture_color([1.0, 0.0, 0.0], 1.0);
        assert_eq!(full, Color32::from_rgb(255, 0, 0));
        let half = fixture_color([1.0, 0.0, 0.0], 0.5);
        assert!(half.r() > 0 && half.r() < 255);
        // Out-of-range input is clamped.
        assert_eq!(
            fixture_color([2.0, -1.0, 0.0], 3.0),
            Color32::from_rgb(255, 0, 0)
        );
    }
}
