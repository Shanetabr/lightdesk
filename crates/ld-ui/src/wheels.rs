//! Selection-scoped wheel controls. Keep slot values in the patched profile.
use crate::{app::LightDeskApp, theme::ACCENT};
use eframe::egui::{self, vec2, Color32, RichText, Ui};
use ld_core::{Attribute as A, Command, Id, Mode, Range};

const COLORS: &[(&str, [u8; 3])] = &[
    ("Red", [255, 0, 0]),
    ("Green", [0, 255, 0]),
    ("Blue", [0, 0, 255]),
    ("White", [255, 255, 255]),
    ("Purple", [170, 0, 255]),
    ("Cyan", [0, 255, 255]),
    ("Pink", [255, 55, 170]),
    ("Neon", [155, 255, 0]),
    ("Yellow", [255, 255, 0]),
    ("Orange", [255, 105, 0]),
    ("Amber", [255, 170, 0]),
    ("Magenta", [255, 0, 255]),
];

fn tile(ui: &mut Ui, name: &str, rgb: Option<[u8; 3]>, selected: bool) -> egui::Response {
    let mut text = RichText::new(name).size(12.0);
    let fill = rgb.map(|[r, g, b]| Color32::from_rgb(r, g, b));
    if let Some(color) = fill {
        text = text.strong().color(if color.intensity() > 0.52 {
            Color32::BLACK
        } else {
            Color32::WHITE
        });
    }
    let mut button = egui::Button::new(text)
        .min_size(vec2(73., 40.))
        .selected(selected);
    if let Some(color) = fill {
        button = button.fill(color);
    }
    if selected {
        button = button.stroke((2., ACCENT));
    }
    ui.add(button)
}

fn panel(ui: &mut Ui, width: f32, title: &str, body: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(ui.visuals().panel_fill.lerp_to_gamma(Color32::WHITE, 0.068))
        .inner_margin(10)
        .corner_radius(11)
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.set_min_height(158.);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(9., 9.), egui::Sense::hover());
                    ui.painter()
                        .circle_filled(r.center(), 4., Color32::from_rgb(29, 166, 255));
                    ui.label(RichText::new(title).strong().size(13.));
                });
                ui.add_space(4.);
                body(ui);
            });
        });
}

fn pattern(p: &egui::Painter, center: egui::Pos2, r: f32, name: &str, index: usize) {
    use std::f32::consts::TAU;
    let white = Color32::WHITE;
    let black = Color32::from_gray(18);
    let ray = |a: f32| egui::Vec2::angled(a) * r;
    p.circle_filled(center, r, black);
    match name {
        "Open" => {
            p.circle_filled(center, r * 0.79, white);
        }
        "Rings" => {
            for i in 1..=3 {
                p.circle_stroke(center, r * i as f32 * 0.25, (1., white));
            }
        }
        "Dots" | "Speckle" | "Stars" => {
            let count = match name {
                "Dots" => 5,
                "Stars" => 6,
                _ => 17,
            };
            for i in 0..count {
                let c = center
                    + ray(i as f32 * TAU / count as f32)
                        * (if count == 17 {
                            0.23 + (i % 4) as f32 * 0.17
                        } else {
                            0.56
                        });
                if name == "Stars" {
                    for k in 0..3 {
                        let v = ray(k as f32 * TAU / 6.) * 0.21;
                        p.line_segment([c - v, c + v], (1., white));
                    }
                } else {
                    p.circle_filled(c, if count == 5 { r * 0.22 } else { r * 0.095 }, white);
                }
            }
        }
        "Sunburst" | "Segments" | "Pinwheel" | "Spiral" | "Swirl" => {
            let n = match name {
                "Sunburst" => 12,
                "Pinwheel" => 4,
                "Spiral" => 9,
                _ => 6,
            };
            let twist = match name {
                "Sunburst" | "Segments" => 0.,
                _ => 1.1,
            };
            for i in 0..n {
                let a = i as f32 * TAU / n as f32;
                let pts = (0..=8)
                    .map(|j| {
                        let t = j as f32 / 8.;
                        center + ray(a + t * twist) * (0.19 + t * 0.64)
                    })
                    .collect();
                p.add(egui::Shape::line(pts, (if n < 7 { 2. } else { 1. }, white)));
            }
        }
        _ => {
            p.text(
                center,
                egui::Align2::CENTER_CENTER,
                index.to_string(),
                egui::FontId::proportional(r * 1.18),
                white,
            );
        }
    }
}

fn wheel(ui: &mut Ui, slots: &[Range], current: Option<u8>, colors: bool) -> Option<usize> {
    use std::f32::consts::{FRAC_PI_2, TAU};
    let (rect, response) = ui.allocate_exact_size(vec2(132., 132.), egui::Sense::click());
    let p = ui.painter();
    let center = rect.center();
    let black = Color32::from_gray(13);
    let white = Color32::WHITE;
    p.circle_filled(center, 65., black);
    p.circle_stroke(center, 65., (1., Color32::from_white_alpha(150)));
    let mut selection = None;
    let mut active = None;
    let angle = TAU / slots.len() as f32;
    for (i, slot) in slots.iter().enumerate() {
        let a = i as f32 * angle - FRAC_PI_2;
        let dir = egui::Vec2::angled(a);
        let pos = center + dir * 46.;
        let selected =
            current.is_some_and(|b| (slot.from.min(slot.to)..=slot.from.max(slot.to)).contains(&b));
        if selected {
            active = Some(i);
        }
        let radius = (44. * (angle / 2.).sin()).clamp(3., 15.);
        let over = response.hover_pos().is_some_and(|pointer| {
            let delta = pointer - center;
            if colors {
                (27.0..65.0).contains(&delta.length())
                    && dir.dot(delta.normalized()) >= (angle / 2.).cos()
            } else {
                pointer.distance(pos) < radius + 2.
            }
        });
        if colors {
            let col = slot.color.unwrap_or([0.4; 3]).map(|v| (v * 255.) as u8);
            let fill = Color32::from_rgb(col[0], col[1], col[2]);
            let mut mesh = egui::Mesh::default();
            for j in 0..=16 {
                let ray = egui::Vec2::angled(a + angle * (j as f32 / 16. - 0.5) * 0.986);
                mesh.colored_vertex(center + ray * 28., fill);
                mesh.colored_vertex(center + ray * 64., fill);
                if j > 0 {
                    let k = 2 * j;
                    mesh.add_triangle(k - 2, k - 1, k);
                    mesh.add_triangle(k, k - 1, k + 1);
                }
            }
            p.add(egui::Shape::mesh(mesh));
        } else {
            pattern(p, pos, radius, &slot.label, i);
        }
        if selected || over {
            p.circle_stroke(pos, radius, (3., black));
            p.circle_stroke(pos, radius, (1.6, if selected { white } else { ACCENT }));
        }
        if over {
            response
                .clone()
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(&slot.label);
            if response.clicked() {
                selection = Some(i);
            }
        }
    }
    p.circle_filled(center, 25., ui.visuals().panel_fill);
    if let Some(i) = active {
        if colors {
            if let Some([r, g, b]) = slots[i].color {
                p.circle_filled(
                    center,
                    16.,
                    Color32::from_rgb((r * 255.) as u8, (g * 255.) as u8, (b * 255.) as u8),
                );
            }
        } else {
            pattern(p, center, 19., &slots[i].label, i);
        }
    }
    selection
}

fn midpoint(r: &Range) -> f32 {
    ((r.from as u16 + r.to as u16) / 2) as f32 / 255.
}

fn closest(mode: &Mode, rgb: [u8; 3]) -> Option<&Range> {
    let target = rgb.map(|v| v as f32 / 255.);
    mode.channels
        .iter()
        .find(|c| c.attribute == A::ColorWheel)?
        .ranges
        .iter()
        .filter(|r| r.color.is_some() && !r.label.contains('+'))
        .min_by_key(|r| {
            let c = r.color.unwrap();
            // Prefer a chromatic slot over an equally distant open wheel.
            let mut distance = if c[0] == c[1] && c[1] == c[2] && rgb != [255; 3] {
                1.0
            } else {
                0.0
            };
            for i in 0..3 {
                distance += (c[i] - target[i]).powi(2);
            }
            (distance * 100000.) as u32
        })
}

fn supports(mode: &Mode, attrs: [A; 3]) -> bool {
    attrs
        .iter()
        .all(|a| mode.channels.iter().any(|c| c.attribute == *a))
}

impl LightDeskApp {
    fn send_slot(&mut self, ids: &[Id], attribute: A, value: f32) {
        self.send(Command::SetProgrammer {
            fixtures: ids.to_vec(),
            attribute,
            value,
        });
    }

    pub fn wheel_tiles(&mut self, ui: &mut Ui, colors: bool) {
        let project = self.project.clone();
        let mut groups: Vec<(_, &Mode, Vec<Id>)> = Vec::new();
        for id in &self.selection {
            let Some(f) = project.fixture(*id) else {
                continue;
            };
            let Some(p) = project.profile(f.profile) else {
                continue;
            };
            let Some(m) = p.mode(&f.mode) else { continue };
            if let Some(group) = groups
                .iter_mut()
                .find(|(_, mode, _)| std::ptr::eq(*mode, m))
            {
                group.2.push(*id);
            } else {
                groups.push((p, m, vec![*id]));
            }
        }
        if !colors {
            ui.horizontal_wrapped(|ui| {
                ui.strong(format!("{} selected", self.selection.len()));
                ui.weak(if self.protecting_wheels() && !self.state.blind {
                    "Move in black  ·  0.7 s wheel hold"
                } else {
                    "Immediate wheel changes"
                });
                if self.state.blind {
                    ui.strong("Blind");
                }
            });
        }
        ui.horizontal_top(|ui| {
            if colors {
                panel(ui, 54., "Dim.", |ui| {
                    let (r, response) =
                        ui.allocate_exact_size(vec2(54., 132.), egui::Sense::click_and_drag());
                    let mut level = self.viz.as_ref().map_or(0., |v| {
                        v.fixtures
                            .iter()
                            .filter(|f| self.selection.contains(&f.fixture))
                            .map(|f| f.intensity)
                            .fold(0., f32::max)
                    });
                    if let Some(point) = response.interact_pointer_pos() {
                        level = ((r.bottom() - point.y - 4.) / (r.height() - 8.)).clamp(0., 1.);
                        self.prog.intensity = level;
                        self.send_slot(&self.selection.clone(), A::Intensity, level);
                    }
                    let p = ui.painter();
                    p.rect_filled(r, 7., ui.visuals().extreme_bg_color);
                    let mut fill = r;
                    fill.set_top(r.bottom() - level * r.height());
                    p.rect_filled(fill, 7., Color32::from_rgb(240, 225, 255));
                    p.text(
                        r.center_bottom() - vec2(0., 14.),
                        egui::Align2::CENTER_CENTER,
                        format!("{:.0}%", level * 100.),
                        egui::FontId::proportional(12.),
                        if level > 0.12 {
                            Color32::BLACK
                        } else {
                            Color32::WHITE
                        },
                    );
                });
                panel(ui, 320., "Color", |ui| {
                    egui::Grid::new("favorites")
                        .spacing(vec2(6., 6.))
                        .show(ui, |ui| {
                            for (i, &(name, rgb)) in COLORS.iter().enumerate() {
                                let mut choices = Vec::new();
                                let mut enabled = false;
                                for (p, m, _) in &groups {
                                    let choice = if supports(m, [A::Red, A::Green, A::Blue])
                                        || supports(m, [A::Cyan, A::Magenta, A::Yellow])
                                    {
                                        enabled = true;
                                        name
                                    } else if let Some(slot) = closest(m, rgb) {
                                        enabled = true;
                                        &slot.label
                                    } else {
                                        "Unavailable"
                                    };
                                    choices.push(format!("{}  ·  {}", p.model, choice));
                                }
                                let response = ui
                                    .add_enabled_ui(enabled, |ui| tile(ui, name, Some(rgb), false))
                                    .inner;
                                if response.on_hover_text(choices.join("\n")).clicked() {
                                    let values = rgb.map(|c| c as f32 / 255.);
                                    self.prog.rgb = values;
                                    for (_, m, ids) in &groups {
                                        let additive = [A::Red, A::Green, A::Blue];
                                        let subtractive = [A::Cyan, A::Magenta, A::Yellow];
                                        if supports(m, additive) {
                                            for (attr, v) in additive.into_iter().zip(values) {
                                                self.send_slot(ids, attr, v);
                                            }
                                            for a in [A::White, A::Amber, A::Uv] {
                                                if m.channels.iter().any(|c| c.attribute == a) {
                                                    self.send_slot(ids, a, 0.);
                                                }
                                            }
                                        } else if supports(m, subtractive) {
                                            for (attr, v) in subtractive.into_iter().zip(values) {
                                                self.send_slot(ids, attr, 1. - v);
                                            }
                                        } else if let Some(r) = closest(m, rgb) {
                                            self.send_slot(ids, A::ColorWheel, midpoint(r));
                                        }
                                    }
                                }
                                if i % 4 == 3 {
                                    ui.end_row();
                                }
                            }
                        });
                });
            }
            let mut found = false;
            for (p, m, ids) in groups {
                for ch in &m.channels {
                    let label = match ch.attribute {
                        A::ColorWheel if colors => "Color wheel",
                        A::Gobo if !colors => "Fixed",
                        A::RotatingGobo if !colors => "Rotating",
                        _ => continue,
                    };
                    found = true;
                    let current = if self.state.blind {
                        None
                    } else {
                        let mut common = None;
                        for id in &ids {
                            let f = project.fixture(*id).unwrap();
                            let byte = self
                                .engine
                                .as_ref()
                                .and_then(|e| e.dmx(f.universe))
                                .and_then(|d| {
                                    d.get(
                                        (f.address as usize).saturating_sub(1) + ch.offset as usize,
                                    )
                                    .copied()
                                });
                            if byte.is_none() || (common.is_some() && common != byte) {
                                common = None;
                                break;
                            }
                            common = byte;
                        }
                        common
                    };
                    let kind = if colors {
                        "Color Wheel"
                    } else if label == "Fixed" {
                        "Gobo Wheel 1 · Fixed"
                    } else {
                        "Gobo Wheel 2 · Rotating"
                    };
                    let note = if colors && p.model == "BSW200" {
                        "  ·  Provisional order"
                    } else {
                        ""
                    };
                    let title = format!(
                        "{kind}   ·   {}   {}  × {}{note}",
                        p.model,
                        m.name,
                        ids.len()
                    );
                    ui.push_id((p.id, &m.name, ch.offset), |ui| {
                        panel(ui, 468., &title, |ui| {
                            if ch.ranges.is_empty() {
                                ui.weak("No slots defined in this mode.");
                                return;
                            }
                            ui.horizontal_top(|ui| {
                                if let Some(i) = wheel(ui, &ch.ranges, current, colors) {
                                    self.send_slot(&ids, ch.attribute, midpoint(&ch.ranges[i]));
                                }
                                ui.add_space(4.);
                                ui.vertical(|ui| {
                                    ui.set_width(321.);
                                    egui::Grid::new(ui.scope_id().with("slots"))
                                        .spacing(vec2(6., 6.))
                                        .show(ui, |ui| {
                                            for (i, slot) in ch.ranges.iter().enumerate() {
                                                let active = current.is_some_and(|b| {
                                                    (slot.from.min(slot.to)
                                                        ..=slot.to.max(slot.from))
                                                        .contains(&b)
                                                });
                                                let swatch = if colors {
                                                    slot.color.map(|c| {
                                                        c.map(|v| (v * 255.).round() as u8)
                                                    })
                                                } else {
                                                    None
                                                };
                                                let response =
                                                    tile(ui, &slot.label, swatch, active);
                                                if response
                                                    .on_hover_text(format!(
                                                        "Channel {}  ·  DMX {}–{}",
                                                        ch.offset + 1,
                                                        slot.from,
                                                        slot.to
                                                    ))
                                                    .clicked()
                                                {
                                                    self.send_slot(
                                                        &ids,
                                                        ch.attribute,
                                                        midpoint(slot),
                                                    );
                                                }
                                                if i % 4 == 3 {
                                                    ui.end_row();
                                                }
                                            }
                                        });
                                });
                            });
                        })
                    });
                }
            }
            if !colors && !found {
                ui.label("Select a fixture with a gobo wheel on the stage or in Fixtures.");
            }
        });
        ui.add_space(5.);
    }
}
