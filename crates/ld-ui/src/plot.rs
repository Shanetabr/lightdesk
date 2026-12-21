//! The 2D top-down stage plot: trusses, fixtures in live/blind colour,
//! beam wedges for movers, and click / shift-click / box selection.

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, FontId, Pos2, RichText, Sense, Stroke, StrokeKind,
};
use ld_core::{Attribute, PreviewSource};

use crate::app::LightDeskApp;
use crate::geometry::{
    beam_wedge, box_select, hit_test, world_bounds, PlotTransform, FIXTURE_RADIUS,
};
use crate::logic::{apply_box, apply_click};
use crate::panels::{BLIND_BLUE, LIVE_RED};

/// Linear RGB * intensity -> display colour.
fn fixture_color(rgb: [f32; 3], intensity: f32) -> Color32 {
    let k = intensity.clamp(0.0, 1.0);
    egui::Rgba::from_rgb(
        rgb[0].clamp(0.0, 1.0) * k,
        rgb[1].clamp(0.0, 1.0) * k,
        rgb[2].clamp(0.0, 1.0) * k,
    )
    .into()
}

impl LightDeskApp {
    pub fn stage_plot(&mut self, ui: &mut egui::Ui) {
        let source_color = match self.preview {
            PreviewSource::Live => LIVE_RED,
            PreviewSource::Blind => BLIND_BLUE,
        };
        ui.horizontal(|ui| {
            ui.label("Preview");
            let before = self.preview;
            ui.selectable_value(
                &mut self.preview,
                PreviewSource::Live,
                RichText::new("Live").color(LIVE_RED).strong(),
            );
            ui.selectable_value(
                &mut self.preview,
                PreviewSource::Blind,
                RichText::new("Blind").color(BLIND_BLUE).strong(),
            );
            if before != self.preview {
                self.kick = true;
            }
            ui.separator();
            ui.label(RichText::new(format!("{} selected", self.selection.len())).weak());
            if !self.selection.is_empty() && ui.small_button("Select none").clicked() {
                self.selection.clear();
            }
            if ui.small_button("Select all").clicked() {
                self.selection = self.project.fixtures.iter().map(|f| f.id).collect();
            }
        });

        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let rect = resp.rect;
        painter.rect_filled(rect, 4.0, Color32::from_gray(16));

        let project = std::sync::Arc::clone(&self.project);
        let t = PlotTransform::fit(world_bounds(&project), rect.shrink(28.0));

        // Stage footprint and audience edge.
        let [w, d, _] = project.stage.size; // [width, depth, height]
        let stage = egui::Rect::from_two_pos(t.to_screen(-w / 2.0, 0.0), t.to_screen(w / 2.0, d));
        painter.rect_filled(stage, 2.0, Color32::from_gray(26));
        painter.rect_stroke(
            stage,
            2.0,
            Stroke::new(1.0, Color32::from_gray(55)),
            StrokeKind::Inside,
        );
        painter.text(
            pos2(stage.center().x, stage.max.y + 4.0),
            Align2::CENTER_TOP,
            "AUDIENCE",
            FontId::proportional(10.0),
            Color32::from_gray(90),
        );

        for truss in &project.stage.trusses {
            let a = t.to_screen(truss.start[0], truss.start[2]);
            let b = t.to_screen(truss.end[0], truss.end[2]);
            painter.line_segment([a, b], Stroke::new(7.0, Color32::from_gray(58)));
            painter.line_segment([a, b], Stroke::new(1.0, Color32::from_gray(100)));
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
            if !is_mover || v.intensity <= 0.01 {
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
            let pts: Vec<Pos2> = wedge.iter().map(|(x, z)| t.to_screen(*x, *z)).collect();
            let col =
                fixture_color(v.rgb, 1.0).gamma_multiply(0.25 + 0.35 * v.intensity.clamp(0.0, 1.0));
            painter.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
        }

        for (f, c) in project.fixtures.iter().zip(&centres) {
            let v = viz.get(&f.id);
            let fill = v
                .map(|v| fixture_color(v.rgb, v.intensity))
                .unwrap_or(Color32::from_gray(40));
            let selected = self.selection.contains(&f.id);
            let stroke = if selected {
                Stroke::new(3.0, Color32::from_rgb(255, 196, 0))
            } else {
                Stroke::new(1.0, Color32::from_gray(130))
            };
            painter.circle(*c, FIXTURE_RADIUS, fill, stroke);
            if v.is_some_and(|v| v.strobe_hz > 0.0) {
                painter.text(
                    *c,
                    Align2::CENTER_CENTER,
                    "S",
                    FontId::monospace(10.0),
                    Color32::BLACK,
                );
            }
            painter.text(
                *c + vec2(0.0, FIXTURE_RADIUS + 2.0),
                Align2::CENTER_TOP,
                &f.name,
                FontId::proportional(11.0),
                if selected {
                    Color32::WHITE
                } else {
                    Color32::from_gray(170)
                },
            );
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
                let hit =
                    hit_test(&centres, p, FIXTURE_RADIUS + 2.0).map(|i| project.fixtures[i].id);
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

        // Always-visible source badge and border.
        painter.rect_stroke(
            rect,
            4.0,
            Stroke::new(2.0, source_color),
            StrokeKind::Inside,
        );
        let label = match self.preview {
            PreviewSource::Live => "LIVE",
            PreviewSource::Blind => "BLIND",
        };
        let badge = egui::Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(64.0, 22.0));
        painter.rect_filled(badge, 4.0, source_color);
        painter.text(
            badge.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(13.0),
            Color32::WHITE,
        );
        if self.state.freeze {
            let fb =
                egui::Rect::from_min_size(badge.right_top() + vec2(6.0, 0.0), vec2(70.0, 22.0));
            painter.rect_filled(fb, 4.0, Color32::from_rgb(0, 150, 170));
            painter.text(
                fb.center(),
                Align2::CENTER_CENTER,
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
