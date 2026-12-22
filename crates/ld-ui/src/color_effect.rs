//! A cyclic color envelope. The eight handles are shared by the graph,
//! the programmer and recorded cues, including the wrap back to the start.
use crate::app::LightDeskApp;
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, ComboBox, FontId, Rect, RichText, Sense, Stroke, Ui,
};
use ld_core::{
    color::{hsv_to_rgb, rgb_to_hsv},
    Attribute, Command, Effect, Id, PreviewSource, Project, Waveform,
};

const CYAN: Color32 = Color32::from_rgb(106, 238, 248);
const PINK: Color32 = Color32::from_rgb(255, 136, 175);
const GOLD: Color32 = Color32::from_rgb(255, 211, 132);
const POINTS: usize = 8;
const RESOLUTION: usize = 128;

#[derive(Clone, PartialEq)]
struct Curve {
    keys: [[f32; 3]; POINTS],
    rgb: bool,
    beats: bool,
    duration: f32,
    offset: f32,
    reverse: bool,
}

impl Default for Curve {
    fn default() -> Self {
        Self {
            keys: std::array::from_fn(|i| {
                [
                    0.91 + 0.078 * (i as f32 * std::f32::consts::TAU / 8.0).sin(),
                    0.98,
                    1.0,
                ]
            }),
            rgb: false,
            beats: false,
            duration: 10.0,
            offset: 0.02,
            reverse: false,
        }
    }
}

impl Curve {
    fn sample(&self, phase: f32) -> [f32; 3] {
        let t = phase.rem_euclid(1.0) * POINTS as f32;
        let i = t as usize;
        let x = t.fract();
        std::array::from_fn(|channel| {
            let key = |k: usize| self.keys[k % POINTS][channel];
            let [a, b, c, d] = [key(i + POINTS - 1), key(i), key(i + 1), key(i + 2)];
            // Cubic interpolation with periodic neighbors and bounded overshoot.
            (b + 0.5
                * x
                * ((c - a) + x * ((2.0 * a - 5.0 * b + 4.0 * c - d) + x * (3.0 * (b - c) + d - a))))
                .clamp(0.0, 1.0)
        })
    }

    fn effects(&self, ids: &[Id]) -> Vec<Effect> {
        let mut fixtures = ids.to_vec();
        if self.reverse {
            fixtures.reverse();
        }
        let samples: Vec<_> = (0..RESOLUTION)
            .map(|i| {
                let [a, b, c] = self.sample(i as f32 / RESOLUTION as f32);
                let [r, g, blue] = if self.rgb {
                    [a, b, c]
                } else {
                    hsv_to_rgb(a, b, c)
                };
                // RGB levels are linear in the engine.
                let [r, g, blue] = ld_core::color::srgb_to_linear([r, g, blue]);
                [r, g, blue, 0.0, 1.0]
            })
            .collect();
        [
            Attribute::Red,
            Attribute::Green,
            Attribute::Blue,
            Attribute::White,
            Attribute::Intensity,
        ]
        .into_iter()
        .enumerate()
        .map(|(channel, attribute)| Effect {
            id: ld_core::new_id(),
            name: "Color Effect".into(),
            fixtures: fixtures.clone(),
            attribute,
            waveform: Waveform::Sine,
            samples: samples.iter().map(|s| s[channel]).collect(),
            rate: 1.0 / self.duration,
            beat_sync: self.beats,
            center: 1.0,
            amplitude: 0.0,
            spread: self.offset * fixtures.len() as f32,
        })
        .collect()
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Preset {
    #[default]
    Rose,
    Ocean,
    Amber,
    Rainbow,
    Aurora,
    Sunset,
    Fire,
    Pulse,
    Chase,
    Alternating,
}

impl Preset {
    const ALL: [Self; 10] = [
        Self::Rose,
        Self::Ocean,
        Self::Amber,
        Self::Rainbow,
        Self::Aurora,
        Self::Sunset,
        Self::Fire,
        Self::Pulse,
        Self::Chase,
        Self::Alternating,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Rose => "Rose",
            Self::Ocean => "Ocean",
            Self::Amber => "Amber",
            Self::Rainbow => "Rainbow",
            Self::Aurora => "Aurora",
            Self::Sunset => "Sunset",
            Self::Fire => "Fire",
            Self::Pulse => "Soft pulse",
            Self::Chase => "Chase",
            Self::Alternating => "Alternating",
        }
    }
    fn brightness(self) -> bool {
        matches!(self, Self::Pulse | Self::Chase | Self::Alternating)
    }
    fn curve(self) -> Curve {
        let mut curve = Curve::default();
        match self {
            Self::Rose | Self::Ocean | Self::Amber => {
                let hue = match self {
                    Self::Rose => 0.91,
                    Self::Ocean => 0.57,
                    _ => 0.085,
                };
                curve.keys = curve
                    .keys
                    .map(|[h, s, b]| [(h - 0.91 + hue).clamp(0.0, 1.0), s, b]);
            }
            Self::Rainbow | Self::Aurora | Self::Sunset => {
                curve.rgb = true;
                curve.duration = if self == Self::Sunset { 18.0 } else { 12.0 };
                curve.offset = 0.08;
                curve.keys = std::array::from_fn(|i| {
                    let t = i as f32 / POINTS as f32;
                    let wave = 0.5 - 0.5 * (t * std::f32::consts::TAU).cos();
                    match self {
                        Self::Rainbow => hsv_to_rgb(t, 1.0, 1.0),
                        Self::Aurora => hsv_to_rgb(0.39 + 0.37 * wave, 0.85, 0.7 + 0.3 * wave),
                        _ => hsv_to_rgb((0.78 + 0.32 * wave) % 1.0, 0.88, 0.65 + 0.35 * wave),
                    }
                });
            }
            Self::Fire => {
                curve.duration = 1.6;
                curve.offset = 0.17;
                curve.keys = [0.38, 0.81, 0.59, 1.0, 0.72, 0.84, 0.41, 0.64]
                    .map(|b| [0.012 + 0.085 * b, 1.0, b]);
            }
            Self::Pulse | Self::Chase | Self::Alternating => {
                let (seconds, offset, levels) = match self {
                    Self::Chase => (3.0, 0.125, [1.0, 0.4, 0.05, 0.05, 0.05, 0.05, 0.05, 0.4]),
                    Self::Alternating => (2.0, 0.5, [1.0, 1.0, 0.9, 0.2, 0.1, 0.1, 0.2, 0.9]),
                    _ => (4.0, 0.0, [1.0, 0.88, 0.6, 0.32, 0.2, 0.32, 0.6, 0.88]),
                };
                curve.duration = seconds;
                curve.offset = offset;
                curve.keys = levels.map(|v| [0.0, 0.0, v]);
            }
        }
        curve
    }
}

impl Editor {
    fn targets_for(&self, project: &Project, ids: &[Id]) -> Vec<Id> {
        if !self.preset.brightness() {
            return rgb_fixtures(project, ids);
        }
        let rgb = rgb_fixtures(project, ids);
        ids.iter()
            .copied()
            .filter(|id| {
                rgb.contains(id)
                    || project
                        .fixture(*id)
                        .and_then(|f| project.profile(f.profile)?.mode(&f.mode))
                        .is_some_and(|m| {
                            m.channels
                                .iter()
                                .any(|ch| ch.attribute == Attribute::Intensity)
                        })
            })
            .collect()
    }

    fn effects(&self, project: &Project) -> Vec<Effect> {
        let mut effects = self.curve.effects(&self.targets);
        if self.preset.brightness() {
            // Use the master dimmer for brightness and keep RGB emitters white.
            // This also works with the engine's virtual dimmer on RGB-only PARs.
            let rgb = rgb_fixtures(project, &self.targets);
            for effect in &mut effects {
                if effect.attribute == Attribute::Intensity {
                    effect.samples = (0..RESOLUTION)
                        .map(|i| self.curve.sample(i as f32 / RESOLUTION as f32)[2])
                        .collect();
                } else {
                    effect.fixtures.retain(|id| rgb.contains(id));
                    effect
                        .samples
                        .fill(if effect.attribute == Attribute::White {
                            0.0
                        } else {
                            1.0
                        });
                }
            }
            effects.retain(|e| !e.fixtures.is_empty());
        }
        for effect in &mut effects {
            effect.name = self.preset.name().to_owned();
        }
        effects
    }
}

#[derive(Default)]
pub struct Editor {
    preset: Preset,
    curve: Curve,
    channel: usize,
    targets: Vec<Id>,
    grab: Option<usize>,
}

fn rgb_fixtures(project: &Project, selection: &[Id]) -> Vec<Id> {
    selection
        .iter()
        .copied()
        .filter(|id| {
            let Some(f) = project.fixture(*id) else {
                return false;
            };
            project
                .profile(f.profile)
                .and_then(|p| p.mode(&f.mode))
                .is_some_and(|mode| {
                    [Attribute::Red, Attribute::Green, Attribute::Blue]
                        .iter()
                        .all(|a| mode.channels.iter().any(|c| c.attribute == *a))
                })
        })
        .collect()
}

fn graph(ui: &mut Ui, editor: &mut Editor) {
    let curve = &mut editor.curve;
    let names = if curve.rgb {
        ["Red", "Green", "Blue"]
    } else {
        ["Hue", "Saturation", "Brightness"]
    };
    let colors = if curve.rgb {
        [PINK, Color32::LIGHT_GREEN, CYAN]
    } else {
        [CYAN, PINK, GOLD]
    };
    ui.horizontal(|ui| {
        if editor.preset.brightness() {
            ui.colored_label(GOLD, "●  Brightness");
            return;
        }
        for (i, name) in names.into_iter().enumerate() {
            ui.selectable_value(
                &mut editor.channel,
                i,
                RichText::new(format!("●  {name}")).color(colors[i]),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let was_rgb = curve.rgb;
            ComboBox::from_id_salt("space")
                .width(70.0)
                .selected_text(if curve.rgb { "RGB" } else { "HSB" })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut curve.rgb, false, "HSB");
                    ui.selectable_value(&mut curve.rgb, true, "RGB");
                });
            if curve.rgb != was_rgb {
                for key in &mut curve.keys {
                    let [h, s, b] = *key;
                    *key = if curve.rgb {
                        hsv_to_rgb(h, s, b)
                    } else {
                        rgb_to_hsv(*key)
                    };
                }
            }
        });
    });
    let (response, p) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
    let area = response.rect;
    let r = Rect::from_min_max(area.min + vec2(17.0, 13.0), area.max - vec2(57.0, 25.0));
    if r.width() < 20.0 || r.height() < 20.0 {
        return;
    }
    let channel = editor.channel;
    let hue = !curve.rgb && channel == 0;
    let color = colors[channel];
    // Process the down and up events even if both arrived between two frames.
    // Keep the original handle while the pointer moves outside its column.
    ui.input(|input| {
        for event in &input.events {
            let (point, release) = match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    ..
                } => {
                    if *pressed && r.expand(9.0).contains(*pos) && response.contains_pointer() {
                        let index =
                            ((pos.x - r.left()) / r.width() * POINTS as f32).round() as usize;
                        editor.grab = Some(index % POINTS);
                    }
                    (*pos, !pressed)
                }
                egui::Event::PointerMoved(pos) => (*pos, false),
                _ => continue,
            };
            if let Some(i) = editor.grab {
                curve.keys[i][channel] = ((r.bottom() - point.y) / r.height()).clamp(0.0, 1.0);
            }
            if release {
                editor.grab = None;
            }
        }
        if !input.pointer.primary_down() {
            editor.grab = None;
        }
    });
    let point = |x: f32, y: f32| pos2(r.left() + r.width() * x, r.bottom() - r.height() * y);
    let line = Stroke::new(1.0, Color32::from_white_alpha(42));
    let font = FontId::proportional(12.0);
    for i in 0..=4 {
        let t = i as f32 / 4.0;
        p.line_segment([point(t, 0.0), point(t, 1.0)], line);
        p.line_segment([point(0.0, t), point(1.0, t)], line);
        p.text(
            point(t, 0.0) + vec2(0.0, 6.0),
            Align2::CENTER_TOP,
            format!("{}%", i * 25),
            font.clone(),
            Color32::WHITE,
        );
        let label = if hue {
            format!("{}°", i * 90)
        } else {
            format!("{}%", i * 25)
        };
        p.text(
            point(1.0, t) + vec2(13.0, 0.0),
            Align2::LEFT_CENTER,
            label,
            font.clone(),
            Color32::WHITE,
        );
    }
    let mut points = Vec::new();
    let mut fill = egui::Mesh::default();
    for i in 0..=RESOLUTION {
        let t = i as f32 / RESOLUTION as f32;
        let v = point(t, curve.sample(t)[channel]);
        points.push(v);
        fill.colored_vertex(v, color.gamma_multiply(0.22));
        fill.colored_vertex(point(t, 0.0), color.gamma_multiply(0.02));
        if i > 0 {
            let j = 2 * i as u32;
            fill.add_triangle(j - 2, j - 1, j);
            fill.add_triangle(j - 1, j, j + 1);
        }
        let stripe = if hue {
            let [r, g, b] = hsv_to_rgb(t, 0.9, 1.0);
            Color32::from_rgb((255.0 * r) as u8, (255.0 * g) as u8, (255.0 * b) as u8)
        } else {
            Color32::BLACK.lerp_to_gamma(color, t)
        };
        p.rect_filled(
            Rect::from_center_size(
                point(1.0, t) + vec2(6.0, 0.0),
                vec2(4.0, r.height() / RESOLUTION as f32 + 1.0),
            ),
            0.0,
            stripe,
        );
    }
    p.add(fill);
    p.add(egui::Shape::line(points, Stroke::new(2.5, color)));
    for i in 0..=POINTS {
        let v = point(i as f32 / POINTS as f32, curve.keys[i % POINTS][channel]);
        p.circle(v, 5.0, color, Stroke::new(1.35, Color32::WHITE));
    }
    response.on_hover_cursor(egui::CursorIcon::ResizeVertical);
}

impl LightDeskApp {
    pub fn color_panel(&mut self, ui: &mut Ui) {
        let index = usize::from(self.state.blind);
        let source = if self.state.blind {
            PreviewSource::Blind
        } else {
            PreviewSource::Live
        };
        let editor = &mut self.color_editors[index];
        let before = editor.curve.clone();
        let original = editor.preset;
        let mut toggle = false;
        let mut record = false;
        ui.horizontal(|ui| {
            Self::navigation(ui, &mut self.tab);
            ui.separator();
            let selected = if editor.targets.is_empty() {
                editor.targets_for(&self.project, &self.selection)
            } else {
                editor.targets.clone()
            };
            let label = self
                .project
                .groups
                .iter()
                .find(|g| g.fixtures == selected)
                .map(|g| g.name.clone())
                .unwrap_or_else(|| format!("{} fixtures", selected.len()));
            ui.add_enabled_ui(editor.targets.is_empty(), |ui| {
                ComboBox::from_id_salt("targets")
                    .selected_text(label)
                    .width(152.0)
                    .show_ui(ui, |ui| {
                        for group in &self.project.groups {
                            if ui
                                .selectable_label(group.fixtures == self.selection, &group.name)
                                .clicked()
                            {
                                self.selection = group.fixtures.clone();
                            }
                        }
                        if ui
                            .button(if editor.preset.brightness() {
                                "All dimmable fixtures"
                            } else {
                                "All RGB fixtures"
                            })
                            .clicked()
                        {
                            self.selection = editor.targets_for(
                                &self.project,
                                &self
                                    .project
                                    .fixtures
                                    .iter()
                                    .map(|f| f.id)
                                    .collect::<Vec<_>>(),
                            );
                        }
                    });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ComboBox::from_id_salt("order")
                    .width(160.0)
                    .selected_text(if editor.curve.reverse {
                        "Reverse order"
                    } else {
                        "Fixture order"
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut editor.curve.reverse, false, "Fixture order");
                        ui.selectable_value(&mut editor.curve.reverse, true, "Reverse order");
                    });
                if !editor.targets.is_empty() {
                    ui.label(format!("{} running · {:?}", editor.targets.len(), source));
                }
            });
        });
        ui.add_space(6.0);
        let available = ui.available_size();
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(147.0);
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut editor.curve.beats, false, "Time");
                    ui.selectable_value(&mut editor.curve.beats, true, "Beats");
                });
                let suffix = if editor.curve.beats { " beats" } else { " s" };
                ui.add_sized(
                    [142.0, 39.0],
                    egui::DragValue::new(&mut editor.curve.duration)
                        .speed(0.1)
                        .range(0.2..=600.0)
                        .fixed_decimals(1)
                        .suffix(suffix),
                );
                ui.label("Cycle duration");
                ui.add_space(8.0);
                let playing = !editor.targets.is_empty();
                let can_run = playing
                    || !editor
                        .targets_for(&self.project, &self.selection)
                        .is_empty();
                let text = if playing {
                    "Stop effect"
                } else if self.state.blind {
                    "Run blind"
                } else {
                    "Run live"
                };
                let b = crate::theme::playback(text, playing, 142.0);
                toggle = ui
                    .add_enabled(can_run, b)
                    .on_disabled_hover_text(
                        "Select compatible fixtures on stage or in the group menu",
                    )
                    .clicked();
                if !can_run {
                    ui.label(if editor.preset.brightness() {
                        "Select dimmable lights"
                    } else {
                        "Select RGB fixtures"
                    });
                }
            });
            let width = available.x - 147.0 - 200.0 - ui.spacing().item_spacing.x * 2.0;
            egui::Frame::new()
                .fill(Color32::from_white_alpha(17))
                .inner_margin(12)
                .corner_radius(12)
                .show(ui, |ui| {
                    ui.set_width(width - 24.0);
                    ui.set_height(available.y - 24.0);
                    ui.vertical(|ui| graph(ui, editor));
                });
            ui.vertical(|ui| {
                ui.set_width(200.0);
                ComboBox::from_id_salt("template")
                    .width(196.0)
                    .height(370.0)
                    .selected_text(editor.preset.name())
                    .show_ui(ui, |ui| {
                        for preset in Preset::ALL {
                            if preset == Preset::Pulse {
                                ui.separator();
                            }
                            let compatible = editor.targets.is_empty()
                                || preset.brightness()
                                || rgb_fixtures(&self.project, &editor.targets).len()
                                    == editor.targets.len();
                            if ui
                                .add_enabled(
                                    compatible,
                                    egui::Button::selectable(
                                        editor.preset == preset,
                                        preset.name(),
                                    ),
                                )
                                .on_disabled_hover_text("Stop playback and select RGB fixtures")
                                .clicked()
                            {
                                editor.preset = preset;
                                editor.curve = preset.curve();
                                editor.channel = if preset.brightness() || preset == Preset::Fire {
                                    2
                                } else {
                                    0
                                };
                                ui.close();
                            }
                        }
                    });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Time offset");
                    let mut percent = editor.curve.offset * 100.0;
                    if ui
                        .add(
                            egui::DragValue::new(&mut percent)
                                .speed(0.5)
                                .suffix("%")
                                .range(0.0..=100.0),
                        )
                        .changed()
                    {
                        editor.curve.offset = percent / 100.0;
                    }
                });
                ui.separator();
                ui.add(
                    egui::TextEdit::singleline(&mut self.prog.record_name)
                        .hint_text("Cue name")
                        .desired_width(187.0),
                );
                let frame = self
                    .prog
                    .record_frame
                    .and_then(|id| self.project.frame(id))
                    .or(self.project.frames.first());
                self.prog.record_frame = frame.map(|f| f.id);
                ComboBox::from_id_salt("effect_frame")
                    .width(196.0)
                    .selected_text(frame.map_or("No frame", |f| &f.name))
                    .show_ui(ui, |ui| {
                        for f in &self.project.frames {
                            ui.selectable_value(&mut self.prog.record_frame, Some(f.id), &f.name);
                        }
                    });
                record = ui
                    .add_enabled(
                        !editor.targets.is_empty(),
                        egui::Button::new("Record cue").min_size(vec2(196.0, 28.0)),
                    )
                    .on_hover_text("Store the running effect and current programmer values")
                    .clicked();
            });
        });
        let preset_name = editor.preset.name();
        if toggle {
            if editor.targets.is_empty() {
                editor.targets = editor.targets_for(&self.project, &self.selection);
                self.preview = source;
            } else {
                editor.targets.clear();
            }
        }
        if toggle
            || (!editor.targets.is_empty() && (editor.curve != before || editor.preset != original))
        {
            let effects = if editor.targets.is_empty() {
                vec![]
            } else {
                editor.effects(&self.project)
            };
            self.send(Command::SetProgrammerEffects { source, effects });
        }
        if record {
            let name = self.prog.record_name.trim();
            let name = if name.is_empty() {
                format!("{} {}", preset_name, self.project.cues.len() + 1)
            } else {
                name.to_owned()
            };
            self.send(Command::RecordCue {
                cue: ld_core::new_id(),
                name,
                frame: self.prog.record_frame,
            });
            self.prog.record_name.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_generate_distinct_looping_output_and_recordable_samples() {
        let project: Project =
            serde_json::from_str(include_str!("../../../examples/effects.json")).unwrap();
        let ids: Vec<_> = project.fixtures.iter().take(2).map(|f| f.id).collect();
        let mut signatures = Vec::new();
        for preset in Preset::ALL {
            let editor = Editor {
                curve: preset.curve(),
                preset,
                targets: ids.clone(),
                ..Default::default()
            };
            let fx = editor.effects(&project);
            assert_eq!(editor.curve.sample(0.0), editor.curve.sample(1.0));
            assert!(fx.iter().all(|e| e.samples.len() == RESOLUTION
                && e.samples.iter().all(|s| (0.0..=1.0).contains(s))));
            let signature: Vec<_> = fx.iter().map(|e| e.samples.clone()).collect();
            assert!(!signatures.contains(&signature));
            signatures.push(signature);
            if preset.brightness() {
                let level = fx
                    .iter()
                    .find(|e| e.attribute == Attribute::Intensity)
                    .unwrap();
                assert!(level.samples[0] > level.samples[64]);
                assert_eq!(level.spread, editor.curve.offset * 2.0);
            }
        }
    }

    #[test]
    fn chase_accepts_a_dimmer_without_writing_color_channels() {
        let mut project: Project =
            serde_json::from_str(include_str!("../../../examples/effects.json")).unwrap();
        let f = &project.fixtures[0];
        let ids = [f.id];
        let profile = project
            .profiles
            .iter_mut()
            .find(|p| p.id == f.profile)
            .unwrap();
        for m in &mut profile.modes {
            m.channels.retain(|c| c.attribute == Attribute::Intensity);
        }
        let mut editor = Editor::default();
        assert!(editor.targets_for(&project, &ids).is_empty());
        editor.preset = Preset::Chase;
        editor.curve = editor.preset.curve();
        editor.targets = editor.targets_for(&project, &ids);
        assert_eq!(editor.targets, ids);
        let effects = editor.effects(&project);
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0].attribute, Attribute::Intensity);
    }
    #[test]
    fn recorded_samples_follow_handles_and_fixture_order() {
        let ids = [ld_core::new_id(), ld_core::new_id()];
        let curve = Curve {
            reverse: true,
            ..Default::default()
        };
        assert_eq!(curve.sample(0.0), curve.sample(1.0));
        let effects = curve.effects(&ids);
        assert_eq!(effects[0].fixtures, [ids[1], ids[0]]);
        assert_eq!(effects[0].spread, 0.04);
        assert_ne!(effects[2].samples[32], effects[2].samples[96]);
    }
}
