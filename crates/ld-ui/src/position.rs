//! Pan/tilt paths are authored in degrees. Each fixture is mapped through
//! its own physical travel before the normalized samples reach the engine.
use crate::app::LightDeskApp;
use eframe::egui::{
    self, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Stroke, Ui, Vec2,
};
use ld_core::{Attribute, Command, Effect, Id, PreviewSource, Project, Waveform};
use std::f32::consts::TAU;

const INK: Color32 = Color32::from_rgb(92, 244, 226);
const PRESETS: [&str; 14] = [
    "Triangle",
    "Wide triangle",
    "Arc",
    "Sweep",
    "Line",
    "Vertical",
    "Wave",
    "Zigzag",
    "Saw",
    "Bow tie",
    "Flower",
    "Half flower",
    "Petals",
    "Random",
];
const KEYS: usize = 24;
const SAMPLES: usize = 144;

fn pattern(index: usize, t: f32) -> Vec2 {
    let a = t * TAU;
    let (s, c) = a.sin_cos();
    let triangle = |x: f32| 1.0 - 4.0 * (x.rem_euclid(1.0) - 0.5).abs();
    let pan = triangle(t);
    match index {
        0 | 1 => {
            let width = if index == 0 { 32.0 } else { 63.0 };
            vec2(
                pan * width,
                if t < 0.5 {
                    20.0 + 44.0 * pan.abs()
                } else {
                    64.0
                },
            )
        }
        2 => vec2(s * 56.0, 48.0),
        3 => vec2(s * 58.0, 22.0 + 42.0 * s.abs()),
        4 => vec2(s * 47.0, 36.0 / (s * 47.0).to_radians().cos()),
        5 => vec2(0.0, 44.0 + 32.0 * c),
        6 => vec2(s * 60.0, 43.0 + 20.0 * (a * 5.0).sin()),
        7 => vec2(pan * 63.0, 45.0 + 26.0 * triangle(t * 6.0)),
        8 => vec2(pan * 50.0, 43.0 + 26.0 * triangle(t * 4.0)),
        9 => vec2(54.0 * s, 43.0 + 24.0 * (2.0 * a).sin()),
        10 => vec2(
            56.0 * s * (3.0 * a).cos(),
            45.0 + 29.0 * c * (3.0 * a).cos(),
        ),
        11 => vec2(s * 66.0, 47.0 + 29.0 * (3.0 * a).cos()),
        12 => vec2(
            56.0 * s + 9.0 * (5.0 * a).sin(),
            44.0 + 25.0 * (5.0 * a).cos(),
        ),
        _ => vec2(
            48.0 * (7.0 * a).cos() + 14.0 * (4.0 * a).sin(),
            42.0 + 27.0 * (5.0 * a).sin(),
        ),
    }
}

#[derive(Clone, PartialEq)]
struct Path {
    points: [Vec2; KEYS],
    offset: Vec2,
    seconds: f32,
    beats: bool,
    delay: f32,
    reverse: bool,
}

impl Default for Path {
    fn default() -> Self {
        Self {
            points: std::array::from_fn(|i| pattern(11, i as f32 / KEYS as f32)),
            offset: Vec2::ZERO,
            seconds: 5.0,
            beats: false,
            delay: 0.0,
            reverse: false,
        }
    }
}

impl Path {
    fn degrees(&self, t: f32) -> Vec2 {
        let step = t.rem_euclid(1.0) * KEYS as f32;
        let i = step as usize;
        let key = |i: usize| self.points[i % KEYS];
        let [a, b, c, d] = [key(i + KEYS - 1), key(i), key(i + 1), key(i + 2)];
        let x = step.fract();
        let point = b + 0.5
            * x
            * ((c - a) + x * ((2.0 * a - 5.0 * b + 4.0 * c - d) + x * (3.0 * (b - c) + d - a)));
        (point + self.offset).clamp(vec2(-180.0, 0.0), vec2(180.0, 90.0))
    }
    fn effects(&self, project: &Project, targets: &[Id]) -> Vec<Effect> {
        let mut effects = vec![];
        for (i, id) in targets.iter().enumerate() {
            let Some(profile) = project
                .fixture(*id)
                .and_then(|f| project.profile(f.profile))
            else {
                continue;
            };
            let order = if self.reverse {
                targets.len() - 1 - i
            } else {
                i
            };
            let phase = order as f32 * self.delay / 100.0;
            for (channel, attribute, range) in [
                (0, Attribute::Pan, profile.physical.pan_range),
                (1, Attribute::Tilt, profile.physical.tilt_range),
            ] {
                let samples = (0..SAMPLES)
                    .map(|j| {
                        let angles = self.degrees(j as f32 / SAMPLES as f32 + phase);
                        (0.5 + angles[channel] / range.max(1.0)).clamp(0.0, 1.0)
                    })
                    .collect();
                effects.push(Effect {
                    id: ld_core::new_id(),
                    name: "Position Effect".into(),
                    fixtures: vec![*id],
                    attribute,
                    samples,
                    waveform: Waveform::Sine,
                    rate: 1.0 / self.seconds,
                    beat_sync: self.beats,
                    center: 0.5,
                    amplitude: 0.0,
                    spread: 0.0,
                });
            }
        }
        effects
    }
}

pub struct Editor {
    path: Path,
    targets: Vec<Id>,
    preset: Option<usize>,
    handle: usize,
    show_pad: bool,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            path: Path::default(),
            targets: vec![],
            preset: Some(11),
            handle: 0,
            show_pad: true,
        }
    }
}

fn movers(project: &Project, ids: &[Id]) -> Vec<Id> {
    ids.iter()
        .copied()
        .filter(|id| {
            let Some(f) = project.fixture(*id) else {
                return false;
            };
            project
                .profile(f.profile)
                .and_then(|p| p.mode(&f.mode))
                .is_some_and(|mode| {
                    [Attribute::Pan, Attribute::Tilt]
                        .iter()
                        .all(|attr| mode.channels.iter().any(|ch| ch.attribute == *attr))
                })
        })
        .collect()
}

fn polar(center: Pos2, radius: f32, degrees: Vec2) -> Pos2 {
    let (s, c) = degrees.x.to_radians().sin_cos();
    center + vec2(-s, c) * degrees.y * radius / 90.0
}

fn grid(p: &Painter, center: Pos2, radius: f32, large: bool) {
    let line = Stroke::new(1.0, Color32::from_white_alpha(if large { 61 } else { 29 }));
    for i in 1..=3 {
        p.circle_stroke(center, radius * i as f32 / 3.0, line);
    }
    for i in 0..12 {
        let angle = i as f32 * 30.0;
        let end = polar(center, radius, vec2(angle, 90.0));
        p.line_segment([center, end], line);
        if large && i % 2 == 0 {
            let label = if i > 6 { i * 30 - 360 } else { i * 30 };
            p.text(
                polar(center, radius + 16.0, vec2(angle, 90.0)),
                Align2::CENTER_CENTER,
                format!("{label}°"),
                FontId::proportional(11.5),
                Color32::WHITE,
            );
        }
    }
    if large {
        for i in 0..120 {
            let unit = Vec2::angled(i as f32 * TAU / 120.0);
            p.line_segment(
                [
                    center + unit * (radius - if i % 5 == 0 { 8.0 } else { 3.0 }),
                    center + unit * radius,
                ],
                Stroke::new(1.0, Color32::from_white_alpha(156)),
            );
        }
    }
}

fn angle(ui: &mut Ui, value: &mut f32, limit: f32) -> bool {
    ui.add_sized(
        [83.0, 28.0],
        egui::DragValue::new(value)
            .range(-limit..=limit)
            .suffix("°")
            .speed(0.5)
            .fixed_decimals(1),
    )
    .changed()
}

fn pad(ui: &mut Ui, editor: &mut Editor, diameter: f32, current: Option<Vec2>) {
    let (response, p) = ui.allocate_painter(Vec2::splat(diameter), Sense::drag());
    let center = response.rect.center();
    let radius = diameter * 0.5 - 32.0;
    let path = &mut editor.path;
    p.circle_filled(center, radius, Color32::from_black_alpha(40));
    grid(&p, center, radius, true);
    for tilt in [30.0, 60.0, 90.0] {
        p.text(
            polar(center, radius, vec2(0.0, tilt)) - vec2(6.0, 3.0),
            Align2::RIGHT_BOTTOM,
            format!("{tilt}°"),
            FontId::proportional(10.5),
            Color32::from_white_alpha(170),
        );
    }
    let to_screen = |angle: Vec2| polar(center, radius, angle);
    if let Some(pos) = response.interact_pointer_pos() {
        if response.drag_started() {
            let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
            editor.handle = (0..KEYS)
                .min_by(|&a, &b| {
                    let dist = |k: usize| {
                        to_screen(path.degrees(k as f32 / KEYS as f32)).distance_sq(origin)
                    };
                    dist(a).total_cmp(&dist(b))
                })
                .unwrap_or(0);
        }
        if response.dragged() || response.drag_stopped() {
            let d = pos - center;
            let pan = (-d.x).atan2(d.y).to_degrees();
            let tilt = (90.0 * d.length() / radius).min(90.0);
            path.points[editor.handle] = vec2(pan, tilt) - path.offset;
            editor.preset = None;
        }
    }
    let line: Vec<_> = (0..=SAMPLES)
        .map(|j| to_screen(path.degrees(j as f32 / SAMPLES as f32)))
        .collect();
    for j in (6..SAMPLES).step_by(24) {
        p.arrow(
            line[j],
            (line[j + 1] - line[j]).normalized() * 10.0,
            Stroke::new(1.5, INK),
        );
    }
    p.add(egui::Shape::line(line, Stroke::new(2.0, INK)));
    for i in 0..KEYS {
        let v = to_screen(path.degrees(i as f32 / KEYS as f32));
        let active = i == editor.handle;
        p.circle(
            v,
            if active { 5.5 } else { 3.0 },
            if active { Color32::WHITE } else { INK },
            Stroke::new(1.0, Color32::from_black_alpha(140)),
        );
    }
    if let Some(angles) = current {
        let pos = to_screen(angles);
        p.line_segment(
            [center, pos],
            Stroke::new(1.25, Color32::from_white_alpha(160)),
        );
        p.circle(
            pos,
            7.0,
            Color32::WHITE,
            Stroke::new(2.0, Color32::from_rgb(11, 126, 135)),
        );
    }
}

fn presets(ui: &mut Ui, editor: &mut Editor) {
    let columns = 7;
    let size = vec2(
        ui.available_width() / columns as f32,
        ui.available_height() / 2.0,
    );
    let (area, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    for (i, name) in PRESETS.iter().enumerate() {
        let r = Rect::from_min_size(
            area.min + vec2((i % columns) as f32 * size.x, (i / columns) as f32 * size.y),
            size,
        )
        .shrink(2.0);
        let response = ui.interact(r, ui.make_persistent_id(("pattern", i)), Sense::click());
        if response.clicked() {
            editor.path.points = std::array::from_fn(|j| pattern(i, j as f32 / KEYS as f32));
            editor.preset = Some(i);
        }
        let p = ui.painter();
        let selected = editor.preset == Some(i);
        if selected || response.hovered() {
            p.rect_filled(
                r,
                9.0,
                Color32::from_white_alpha(if selected { 54 } else { 24 }),
            );
        }
        let center = r.center() - vec2(0.0, 9.0);
        let radius = (r.height() - 24.0).min(r.width() - 6.0) * 0.5;
        grid(p, center, radius, false);
        let points = (0..=80)
            .map(|k| polar(center, radius, pattern(i, k as f32 / 80.0)))
            .collect();
        p.add(egui::Shape::line(points, Stroke::new(1.5, INK)));
        p.text(
            r.center_bottom() - vec2(0.0, 2.0),
            Align2::CENTER_BOTTOM,
            name,
            FontId::proportional(if size.x < 103.0 { 11.0 } else { 13.0 }),
            Color32::WHITE,
        );
    }
}

impl LightDeskApp {
    pub fn position_panel(&mut self, ui: &mut Ui) {
        let index = usize::from(self.state.blind);
        let source = if self.state.blind {
            PreviewSource::Blind
        } else {
            PreviewSource::Live
        };
        let editor = &mut self.motion[index];
        let before = editor.path.clone();
        let running = !editor.targets.is_empty();
        let mut toggle = false;
        let mut record = false;
        let mut chorus = false;
        ui.horizontal(|ui| {
            Self::navigation(ui, &mut self.tab);
            ui.separator();
            let count = if running {
                editor.targets.len()
            } else {
                movers(&self.project, &self.selection).len()
            };
            ui.add_enabled_ui(!running, |ui| {
                egui::ComboBox::from_id_salt("movers")
                    .width(139.0)
                    .selected_text(format!("{count} movers"))
                    .show_ui(ui, |ui| {
                        if ui.button("All moving lights").clicked() {
                            self.selection = movers(
                                &self.project,
                                &self
                                    .project
                                    .fixtures
                                    .iter()
                                    .map(|f| f.id)
                                    .collect::<Vec<_>>(),
                            );
                        }
                        for group in &self.project.groups {
                            let ids = movers(&self.project, &group.fixtures);
                            if !ids.is_empty() && ui.button(&group.name).clicked() {
                                self.selection = ids;
                            }
                        }
                    });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::ComboBox::from_id_salt("motion_order")
                    .width(140.0)
                    .selected_text(if editor.path.reverse {
                        "Reverse order"
                    } else {
                        "Fixture order"
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut editor.path.reverse, false, "Fixture order");
                        ui.selectable_value(&mut editor.path.reverse, true, "Reverse order");
                    });
                ui.toggle_value(&mut editor.show_pad, "Edit path");
            });
        });
        ui.add_space(5.0);
        let size = ui.available_size();
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(138.0);
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut editor.path.beats, false, "Time");
                    ui.selectable_value(&mut editor.path.beats, true, "Beats");
                });
                let unit = if editor.path.beats { " beats" } else { " s" };
                ui.add_sized(
                    [136.0, 35.0],
                    egui::DragValue::new(&mut editor.path.seconds)
                        .speed(0.1)
                        .range(0.5..=600.0)
                        .suffix(unit)
                        .fixed_decimals(1),
                );
                ui.label("Cycle duration");
                ui.add_space(6.0);
                let label = if running {
                    "Stop movement"
                } else if self.state.blind {
                    "Run blind"
                } else {
                    "Run live"
                };
                toggle = ui
                    .add_enabled(
                        running || !movers(&self.project, &self.selection).is_empty(),
                        crate::theme::playback(label, running, 136.0),
                    )
                    .clicked();
                chorus=ui.add_enabled(!running && !movers(&self.project,&self.selection).is_empty(),
                    egui::Button::new("+ Chorus Drift").min_size(vec2(136.0,29.0)))
                    .on_hover_text("Create one Live cue with staggered horizontal sweeps, slow fades and a 1.5 s dark start.")
                    .on_disabled_hover_text("Select moving heads and stop any running movement first.")
                    .clicked();
            });
            ui.allocate_ui(
                vec2(size.x - 338.0 - 2.0 * ui.spacing().item_spacing.x, size.y),
                |ui| presets(ui, editor),
            );
            ui.vertical(|ui| {
                ui.set_width(200.0);
                egui::Grid::new("motion_offsets").show(ui, |ui| {
                    ui.label("Time offset");
                    ui.add(
                        egui::DragValue::new(&mut editor.path.delay)
                            .range(0.0..=100.0)
                            .suffix("%")
                            .speed(0.25),
                    );
                    ui.end_row();
                    ui.label("Pan offset");
                    angle(ui, &mut editor.path.offset.x, 180.0);
                    ui.end_row();
                    ui.label("Tilt offset");
                    angle(ui, &mut editor.path.offset.y, 90.0);
                    ui.end_row();
                });
                ui.separator();
                ui.add(
                    egui::TextEdit::singleline(&mut self.prog.record_name)
                        .hint_text("Cue name")
                        .desired_width(186.0),
                );
                record = ui
                    .add_enabled(
                        running,
                        egui::Button::new("Record cue").min_size(vec2(197.0, 27.0)),
                    )
                    .on_hover_text("Include all active programmer values, movement and color")
                    .clicked();
            });
        });
        if editor.show_pad {
            let current = editor.targets.first().and_then(|id| {
                let viz = self
                    .viz
                    .as_ref()
                    .filter(|v| v.source == source)?
                    .fixtures
                    .iter()
                    .find(|v| v.fixture == *id)?;
                let fixture = self.project.fixture(*id)?;
                let phys = &self.project.profile(fixture.profile)?.physical;
                Some(vec2(
                    (viz.pan - 0.5) * phys.pan_range,
                    (viz.tilt - 0.5) * phys.tilt_range,
                ))
            });
            let height = ui.max_rect().top() - 100.0;
            let diameter = height.clamp(188.0, 322.0);

            egui::Window::new("Movement")
                .title_bar(false)
                .resizable(false)
                .default_pos(egui::pos2(22.0, 104.0))
                .constrain_to(Rect::from_min_max(
                    egui::pos2(0.0, 57.0),
                    egui::pos2(ui.max_rect().right(), ui.max_rect().top() - 14.0),
                ))
                .frame(crate::theme::dialog_frame(ui.ctx()).inner_margin(10))
                .show(ui.ctx(), |ui| {
                    ui.horizontal(|ui| {
                        pad(ui, editor, diameter, current);
                        ui.vertical(|ui| {
                            ui.set_width(100.0);
                            ui.add_space(8.0);
                            ui.strong(editor.preset.map_or("Custom", |i| PRESETS[i]));
                            ui.separator();
                            let point = &mut editor.path.points[editor.handle];
                            ui.label("Pan");
                            let mut value = (*point + editor.path.offset)
                                .clamp(vec2(-180.0, 0.0), vec2(180.0, 90.0));
                            let pan = angle(ui, &mut value.x, 180.0);
                            ui.label("Tilt");
                            let tilt = ui
                                .add_sized(
                                    [83.0, 28.0],
                                    egui::DragValue::new(&mut value.y)
                                        .range(0.0..=90.0)
                                        .suffix("°")
                                        .speed(0.5)
                                        .fixed_decimals(1),
                                )
                                .changed();
                            if let Some(angles) = current {
                                ui.add_space(5.0);
                                ui.separator();
                                ui.colored_label(INK, "Current aim");
                                ui.label(format!("{:+.1}° pan", angles.x));
                                ui.label(format!("{:+.1}° tilt", angles.y));
                            }
                            if pan || tilt {
                                *point = value - editor.path.offset;
                                editor.preset = None;
                            }
                        });
                    });
                });
        }
        if chorus {
            let targets = movers(&self.project, &self.selection);
            if let Some(mut cue) = ld_core::chorus::cue(&self.project, &targets) {
                let page = self.project.pages.get(self.page);
                let frame = page
                    .and_then(|p| p.frames.first().copied())
                    .or_else(|| {
                        if page.is_none() {
                            self.project.frames.first().map(|f| f.id)
                        } else {
                            None
                        }
                    })
                    .unwrap_or_else(ld_core::new_id);
                let mut n = 2;
                while self.project.cues.iter().any(|c| c.name == cue.name) {
                    cue.name = format!("{} {n}", ld_core::chorus::NAME);
                    n += 1;
                }
                self.message = Some(format!(
                    "Created {} for {} movers. Clear programmer overrides before playback.",
                    cue.name,
                    cue.values.len()
                ));
                self.send(Command::AddCue {
                    cue: Box::new(cue),
                    frame,
                    page: page.map(|p| p.id),
                });
                self.tab = crate::app::Tab::Live;
            } else {
                self.message = Some("Choose moving heads with a dimmer or RGB channels.".into());
            }
            return;
        }
        if toggle {
            if running {
                editor.targets.clear();
            } else {
                editor.targets = movers(&self.project, &self.selection);
                self.preview = source;
            }
        }
        if toggle || (running && editor.path != before) {
            let effects = editor.path.effects(&self.project, &editor.targets);
            self.send(Command::SetPositionEffects { source, effects });
        }
        if record {
            let name = if self.prog.record_name.trim().is_empty() {
                format!("Position {}", self.project.cues.len() + 1)
            } else {
                self.prog.record_name.trim().to_string()
            };
            let frame = self
                .prog
                .record_frame
                .or_else(|| self.project.frames.first().map(|f| f.id));
            self.send(Command::RecordCue {
                cue: ld_core::new_id(),
                name,
                frame,
            });
            self.prog.record_name.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn presets_loop_and_stay_in_range() {
        for i in 0..PRESETS.len() {
            let path = Path {
                points: std::array::from_fn(|k| pattern(i, k as f32 / KEYS as f32)),
                ..Default::default()
            };
            assert_eq!(path.degrees(0.0), path.degrees(1.0));
            for j in 0..SAMPLES {
                let v = path.degrees(j as f32 / SAMPLES as f32);
                assert!((-180.0..=180.0).contains(&v.x) && (0.0..=90.0).contains(&v.y));
            }
        }
    }
    #[test]
    fn only_movers_are_targeted_and_use_individual_travel() {
        let project: Project =
            serde_json::from_str(include_str!("../../../examples/effects.json")).unwrap();
        let ids = movers(
            &project,
            &project.fixtures.iter().map(|f| f.id).collect::<Vec<_>>(),
        );
        assert_eq!(ids.len(), 8);
        let path = Path {
            delay: 25.0,
            ..Default::default()
        };
        let effects = path.effects(&project, &ids);
        assert_eq!(effects.len(), 16);
        for (i, id) in ids.iter().enumerate() {
            let phys = &project
                .profile(project.fixture(*id).unwrap().profile)
                .unwrap()
                .physical;
            let angles = path.degrees(i as f32 * 0.25);
            let pan = (effects[i * 2].samples[0] - 0.5) * phys.pan_range;
            let tilt = (effects[i * 2 + 1].samples[0] - 0.5) * phys.tilt_range;
            assert!((pan - angles.x).abs() < 0.001 && (tilt - angles.y).abs() < 0.001);
        }
    }
}
