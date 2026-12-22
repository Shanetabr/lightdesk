//! Panels: menu + top bar, bottom Live/Program tabs, DMX monitor and dialogs.

use eframe::egui::{
    self, pos2, vec2, Align2, Button, Color32, ComboBox, FontId, RichText, Sense, Slider, Stroke,
    StrokeKind,
};
use ld_core::{Attribute, Command, Id, OutputConfig, PreviewSource};
use ld_persist::OutputMatch;

use crate::app::{LightDeskApp, ReassignDialog, Tab};
use crate::geometry::{monitor_columns, pad_to_pan_tilt, pan_tilt_to_pad};
use crate::logic::{bpm_edit, fmt_bpm, BPM_RANGE};
use crate::outputs::describe;
use crate::visualizer::{Quality, VizStatus, FPS_CHOICES};

pub const BLIND_BLUE: Color32 = Color32::from_rgb(30, 110, 235);
pub const LIVE_RED: Color32 = Color32::from_rgb(210, 40, 40);
const FREEZE_CYAN: Color32 = Color32::from_rgb(0, 150, 170);
use crate::theme::{self, ACCENT, MUTED};

pub const VIZ_TITLE: &str = "Enable 3D Visualizer?";
pub const VIZ_BODY: &str = "The 3D visualizer uses additional CPU, GPU, and memory resources. Enabling it may increase system resource usage. Your live lighting output will continue operating independently.";

fn toggle(ui: &mut egui::Ui, on: bool, label: &str, color: Color32) -> egui::Response {
    let text = RichText::new(label).strong().color(if on {
        Color32::WHITE
    } else {
        ui.visuals().text_color()
    });
    let mut b = Button::new(text).min_size(vec2(64.0, 26.0));
    if on {
        b = b.fill(color).stroke(Stroke::new(1.5, Color32::WHITE));
    }
    ui.add(b)
}

impl LightDeskApp {
    pub fn navigation(ui: &mut egui::Ui, tab: &mut Tab) {
        ui.selectable_value(tab, Tab::Live, "Live");
        ui.selectable_value(tab, Tab::Program, "Design");
        ui.selectable_value(tab, Tab::Patch, "Patch");
        ui.selectable_value(tab, Tab::ColorEffect, "Color Effect");
        ui.selectable_value(tab, Tab::Position, "Position Effect");
        ui.selectable_value(tab, Tab::Gobo, "Gobo");
    }

    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let target = crate::stage::stage_color(&self.project, self.viz.as_ref());
        let [r, g, b] = [(0, target.r()), (1, target.g()), (2, target.b())].map(|(i, c)| {
            ui.ctx()
                .animate_value_with_time(egui::Id::unique(("stage", i)), c as f32, 0.22)
                .round() as u8
        });
        self.stage_tint = Color32::from_rgb(r, g, b);
        let panel = theme::panel(self.stage_tint);
        // Menus and floating windows use the context style, not the parent panel.
        if ui.ctx().global_style().visuals.panel_fill != panel {
            ui.ctx()
                .global_style_mut(|style| theme::apply(&mut style.visuals, panel));
        }
        theme::apply(ui.visuals_mut(), panel);
        egui::Panel::top("topbar").show(ui, |ui| self.top_bar(ui));
        if let Some(msg) = self.message.clone() {
            egui::Panel::top("message").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(msg).color(ACCENT));
                    if ui.small_button("Dismiss").clicked() {
                        self.message = None;
                    }
                });
            });
        }
        let frame = egui::Frame::new().fill(panel).inner_margin(12);
        if self.tab == Tab::Patch {
            egui::Panel::right("patch_library")
                .frame(frame)
                .resizable(true)
                .default_size(316.0)
                .size_range(276.0..=ui.available_width().max(720.0) * 0.4)
                .show(ui, |ui| self.library_panel(ui));
            egui::Panel::bottom("patch_controls")
                .frame(frame)
                .show(ui, |ui| self.patch_controls(ui));
        } else if self.tab == Tab::Position {
            egui::Panel::bottom("position_effect")
                .frame(frame)
                .resizable(true)
                .default_size((ui.available_height() * 0.34).max(255.0))
                .size_range(236.0..=ui.available_height().max(460.0) * 0.56)
                .show(ui, |ui| self.position_panel(ui));
        } else if self.tab == Tab::ColorEffect {
            egui::Panel::bottom("color_effect")
                .frame(frame)
                .resizable(true)
                .default_size((ui.available_height() * 0.34).max(258.0))
                .size_range(253.0..=ui.available_height().max(460.0) * 0.56)
                .show(ui, |ui| self.color_panel(ui));
        } else {
            egui::Panel::right("fixtures")
                .frame(frame)
                .resizable(true)
                .default_size(238.0)
                .size_range(218.0..=ui.available_width() * 0.4)
                .show(ui, |ui| self.sidebar(ui));
            let design = self.tab == Tab::Program;
            let gobo = self.tab == Tab::Gobo;
            egui::Panel::bottom(if design {
                "design_controls"
            } else if gobo {
                "gobo_controls"
            } else {
                "playback"
            })
            .frame(frame)
            .resizable(true)
            .default_size(if design {
                408.0
            } else if gobo {
                274.0
            } else {
                225.0
            })
            .size_range(178.0..=ui.available_height() * 0.65)
            .show(ui, |ui| self.bottom_tabs(ui));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.stage_plot(ui));
        self.dialogs(ui.ctx());
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("File", |ui| {
            if ui.button("New").clicked() {
                self.new_project();
            }
            if ui.button("Open...").clicked() {
                self.open_dialog();
            }
            if ui.button("Import show...").clicked() {
                self.import_dialog();
            }
            if ui.button("Save").clicked() {
                self.save();
            }
            if ui.button("Save As...").clicked() {
                self.save_as();
            }
            ui.separator();
            if ui.button("Reassign devices...").clicked() {
                self.reassign = Some(ReassignDialog::scan(&self.project.outputs));
            }
            ui.separator();
            if ui.button("Quit").clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
        ui.menu_button("3D", |ui| {
            self.viz_controls(ui);
            ui.separator();
            ui.label("Quality");
            for q in Quality::ALL {
                ui.radio_value(&mut self.viz_quality, q, q.label());
            }
            ui.separator();
            ui.label("Frame rate");
            for f in FPS_CHOICES {
                ui.radio_value(&mut self.viz_fps, f, format!("{f} fps"));
            }
        });
        if let Some(m) = &self.midi {
            ui.menu_button("MIDI", |ui| {
                ui.label(&m.status);
            });
        }
    }

    fn output_summary(&self) -> (String, Color32, String) {
        let st = &self.state.output_status;
        if st.is_empty() {
            return ("No output".into(), Color32::GRAY, String::new());
        }
        let null = st
            .iter()
            .filter(|o| o.name.starts_with("No output"))
            .count();
        let down = st.iter().filter(|o| !o.connected).count();
        let detail = st
            .iter()
            .map(|o| {
                format!(
                    "U{}: {} ({})",
                    o.universe + 1,
                    o.name,
                    if o.connected { "ok" } else { "disconnected" }
                )
            })
            .chain(self.output_errors.iter().cloned())
            .collect::<Vec<_>>()
            .join("\n");
        if down > 0 {
            (format!("{down} output(s) disconnected"), LIVE_RED, detail)
        } else if null == st.len() {
            ("No output".into(), Color32::GRAY, detail)
        } else if null > 0 {
            (
                format!("{} of {} outputs live", st.len() - null, st.len()),
                ACCENT,
                detail,
            )
        } else {
            let names: Vec<&str> = st.iter().map(|o| o.name.as_str()).collect();
            (names.join(", "), Color32::from_rgb(60, 190, 90), detail)
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            let (logo, _) = ui.allocate_exact_size(vec2(25.0, 28.0), Sense::hover());
            for (i, h) in [12.0, 23.0, 17.0].iter().enumerate() {
                let center = logo.center() + vec2(7.0 * (i as f32 - 1.0), 0.0);
                ui.painter().rect_filled(
                    egui::Rect::from_center_size(center, vec2(4.0, *h)),
                    2.0,
                    ACCENT,
                );
            }
            ui.vertical(|ui| {
                ui.set_width(128.);
                ui.label(RichText::new("LightDesk").size(17.0).strong().color(ACCENT));
                let live = self.tab == Tab::Live;
                let mut checked = self.protecting_wheels();
                let label = if live && !checked {
                    RichText::new("Move in black").color(Color32::from_rgb(255, 187, 120))
                } else {
                    RichText::new("Move in black")
                };
                if ui
                    .add_enabled(live, egui::Checkbox::new(&mut checked, label))
                    .on_hover_text(
                        "Keep fixed-color moving heads dark during live color and gobo changes.",
                    )
                    .on_disabled_hover_text(
                        "Editing uses immediate changes. Switch to Live to change this setting.",
                    )
                    .changed()
                {
                    if checked {
                        self.protect_wheels = true;
                    } else {
                        self.confirm_disable_wheels = true;
                    }
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.set_max_width(185.0);
                let dirty = if self.dirty { " *" } else { "" };
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{}{dirty}", self.project.name)).strong(),
                    )
                    .truncate(),
                );
                let (text, color, detail) = self.output_summary();
                let r = ui.label(
                    RichText::new(format!("\u{25CF} {text}"))
                        .small()
                        .color(color),
                );
                if !detail.is_empty() {
                    r.on_hover_text(detail);
                }
            });
            ui.separator();

            self.menu_bar(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let blind = self.state.blind;
                if toggle(ui, blind, "BLIND", BLIND_BLUE)
                    .on_hover_text("Programmer edits go to the blind stream only")
                    .clicked()
                {
                    self.send(Command::SetBlind(!blind));
                    // Follow the mode in the preview; the switch stays independent.
                    self.preview = if blind {
                        PreviewSource::Live
                    } else {
                        PreviewSource::Blind
                    };
                }
                let freeze = self.state.freeze;
                if toggle(ui, freeze, "FREEZE", FREEZE_CYAN)
                    .on_hover_text("Hold physical output at the current frame")
                    .clicked()
                {
                    self.send(Command::SetFreeze(!freeze));
                }
                let bo = self.state.blackout;
                if toggle(ui, bo, "BLACKOUT", LIVE_RED).clicked() {
                    self.send(Command::SetBlackout(!bo));
                }
                ui.separator();

                if ui.button("Tap").clicked() {
                    self.send(Command::TapTempo);
                }
                let mut bpm = self.state.bpm;
                // No clamp_existing_to_range: before the engine's first snapshot
                // bpm is 0.0, and clamping would "change" it to 20 and send that.
                let r = ui.add(
                    egui::DragValue::new(&mut bpm)
                        .range(BPM_RANGE)
                        .clamp_existing_to_range(false)
                        .speed(0.5)
                        .fixed_decimals(1),
                );
                if r.changed() {
                    if let Some(bpm) = bpm_edit(self.state.bpm, bpm) {
                        self.state.bpm = bpm;
                        self.send(Command::SetBpm(bpm));
                    }
                }
                r.on_hover_text(fmt_bpm(self.state.bpm));
                ui.label("BPM");
            });
        });
        ui.add_space(4.0);
    }

    fn viz_controls(&mut self, ui: &mut egui::Ui) {
        if self.visualizer.is_running() {
            ui.label(RichText::new("Visualizer running").color(Color32::from_rgb(60, 190, 90)));
            if ui.button("Close").clicked() {
                self.close_visualizer();
                self.kick = true;
            }
            return;
        }
        if ui.button("3D Visualizer").clicked() {
            self.viz_confirm = true;
        }
        match &self.visualizer.status {
            VizStatus::Exited(s) | VizStatus::Failed(s) => {
                ui.label(RichText::new(s.as_str()).small().weak());
            }
            _ => {}
        }
    }

    // ---- bottom tabs ----

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.show_dmx, false, "Fixtures");
            ui.selectable_value(&mut self.show_dmx, true, "DMX");
        });
        ui.add_space(6.0);
        ui.separator();
        if self.show_dmx {
            self.dmx_monitor(ui);
            return;
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Preview").weak());
            let before = self.preview;
            ui.selectable_value(&mut self.preview, PreviewSource::Live, "Live");
            ui.selectable_value(&mut self.preview, PreviewSource::Blind, "Blind");
            self.kick |= before != self.preview;
        });
        let project = self.project.clone();
        ui.horizontal(|ui| {
            ui.label(format!("{} selected", self.selection.len()));
            if ui.button("All").clicked() {
                self.selection = project.fixtures.iter().map(|f| f.id).collect();
            }
            if ui.button("Clear").clicked() {
                self.selection.clear();
            }
        });
        if self.tab == Tab::Live
            && ui
                .add_enabled(!self.selection.is_empty(), Button::new("Live wheels…"))
                .on_disabled_hover_text("Select a fixture first")
                .clicked()
        {
            self.live_wheels_open = true;
        }
        ui.add_space(5.0);
        ui.separator();
        let shift = ui.input(|i| i.modifiers.shift);
        let mut group_hit = None;
        let mut fixture_hit = None;
        let viz = self.viz_map();
        let ungrouped: Vec<_> = project
            .fixtures
            .iter()
            .filter(|f| !project.groups.iter().any(|g| g.fixtures.contains(&f.id)))
            .map(|f| f.id)
            .collect();
        let groups = project
            .groups
            .iter()
            .map(|g| (Some(g.id), g.name.as_str(), g.fixtures.as_slice()))
            .chain((!ungrouped.is_empty()).then_some((None, "Ungrouped", ungrouped.as_slice())));
        egui::ScrollArea::vertical()
            .id_salt("fixture_tree")
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                for (id, name, ids) in groups {
                    let key = ui.make_persistent_id(("group", id));
                    egui::collapsing_header::CollapsingState::load_with_default_open(
                        ui.ctx(),
                        key,
                        true,
                    )
                    .show_header(ui, |ui| {
                        let selected =
                            !ids.is_empty() && ids.iter().all(|id| self.selection.contains(id));
                        if ui
                            .selectable_label(selected, RichText::new(name).strong())
                            .clicked()
                        {
                            group_hit = Some(ids);
                        }
                        ui.label(RichText::new(ids.len().to_string()).small().weak());
                    })
                    .body(|ui| {
                        for id in ids {
                            let Some(f) = project.fixture(*id) else {
                                continue;
                            };
                            let level = viz.get(id).map_or(0.0, |v| v.intensity);
                            let color = viz
                                .get(id)
                                .filter(|_| level > 0.0)
                                .map(|v| crate::plot::fixture_color(v.rgb, level))
                                .unwrap_or(MUTED);
                            ui.horizontal(|ui| {
                                let (r, _) =
                                    ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                                ui.painter().circle_filled(r.center(), 3.5, color);
                                let item = ui
                                    .selectable_label(self.selection.contains(id), &f.name)
                                    .on_hover_text(format!(
                                        "Universe {} · Address {}",
                                        f.universe + 1,
                                        f.address
                                    ));
                                if item.clicked() {
                                    fixture_hit = Some(*id);
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(format!("{:.0}%", level * 100.0))
                                                .small()
                                                .color(MUTED),
                                        );
                                    },
                                );
                            });
                        }
                    });
                    ui.add_space(4.0);
                }
            });
        if let Some(ids) = group_hit {
            crate::logic::apply_box(&mut self.selection, ids, shift);
        }
        if let Some(id) = fixture_hit {
            crate::logic::apply_click(&mut self.selection, Some(id), shift);
        }
    }

    fn master(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.set_width(62.0);
            ui.strong("Master");
            let height = (ui.available_height() - 25.0).max(55.0);
            let (rect, response) =
                ui.allocate_exact_size(vec2(39.0, height), Sense::click_and_drag());
            let mut level = self.state.grand_master;
            if let Some(p) = response.interact_pointer_pos() {
                let value = ((rect.bottom() - p.y - 3.0) / (height - 6.0)).clamp(0.0, 1.0);
                if value != level {
                    level = value;
                    self.send(Command::SetGrandMaster(level));
                }
            }
            let p = ui.painter();
            p.rect_filled(rect, 7.0, ui.visuals().extreme_bg_color);
            let mut fill = rect;
            fill.min.y = rect.bottom() - level * height;
            p.with_clip_rect(fill.intersect(ui.clip_rect()))
                .rect_filled(rect, 7.0, ACCENT);
            ui.label(format!("{:.0}%", level * 100.0));
        });
    }

    fn bottom_tabs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_top(|ui| {
            ui.allocate_ui(vec2(62.0, ui.available_height()), |ui| self.master(ui));
            ui.separator();
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    Self::navigation(ui, &mut self.tab);
                    if self.tab == Tab::Live && self.project.pages.len() > 1 {
                        ui.separator();
                        for (i, p) in self.project.pages.iter().enumerate() {
                            ui.selectable_value(&mut self.page, i, &p.name);
                        }
                    }
                });
                ui.add_space(3.0);
                match self.tab {
                    Tab::Gobo => {
                        egui::ScrollArea::both()
                            .id_salt("gobos")
                            .show(ui, |ui| self.wheel_tiles(ui, false));
                    }
                    Tab::ColorEffect | Tab::Position | Tab::Patch => {}
                    Tab::Live => self.live_tab(ui),
                    Tab::Program => {
                        egui::ScrollArea::both()
                            .id_salt("design")
                            .show(ui, |ui| self.program_tab(ui));
                    }
                }
            });
        });
    }

    fn page_frames(&self) -> Vec<Id> {
        match self.project.pages.get(self.page) {
            Some(p) => p.frames.clone(),
            None => self.project.frames.iter().map(|f| f.id).collect(),
        }
    }

    fn live_tab(&mut self, ui: &mut egui::Ui) {
        let project = std::sync::Arc::clone(&self.project);
        let frames = self.page_frames();
        let n = frames.len() + usize::from(!project.cuelists.is_empty());
        let width = ((ui.available_width() + 7.0) / n.max(1) as f32 - 23.0).clamp(180.0, 335.0);
        egui::ScrollArea::both().id_salt("frames").show(ui, |ui| {
            ui.horizontal_top(|ui| {
                for fid in frames {
                    let Some(frame) = project.frame(fid) else {
                        continue;
                    };
                    ui.group(|ui| {
                        ui.set_width(width);
                        ui.set_min_height(118.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.strong(&frame.name);
                                let mut lvl = self.frame_level(fid);
                                ui.spacing_mut().slider_width = (width - 106.0).clamp(46.0, 95.0);
                                if ui
                                    .add(Slider::new(&mut lvl, 0.0..=1.0).show_value(false))
                                    .on_hover_text(format!("{:.0}%", lvl * 100.0))
                                    .changed()
                                {
                                    self.send(Command::SetFrameLevel {
                                        frame: fid,
                                        level: lvl,
                                    });
                                }
                            });
                            egui::Grid::new(fid)
                                .num_columns(2)
                                .spacing([5.0, 4.0])
                                .show(ui, |ui| {
                                    for (i, cid) in frame.cues.iter().enumerate() {
                                        if i > 0 && i % 2 == 0 {
                                            ui.end_row();
                                        }
                                        let Some(cue) = project.cue(*cid) else {
                                            continue;
                                        };
                                        let active = self.state.active_cues.contains(cid);
                                        let progress = self
                                            .state
                                            .cue_progress
                                            .iter()
                                            .find(|(c, _)| c == cid)
                                            .map(|(_, p)| *p);
                                        let mut label = cue.name.clone();
                                        if let Some(p) = progress.filter(|p| *p < 1.0) {
                                            label = format!("{label} {:.0}%", p * 100.0);
                                        }
                                        let base = cue
                                            .color
                                            .map(|[r, g, b]| egui::Rgba::from_rgb(r, g, b).into());
                                        let tint = base.unwrap_or(ACCENT);
                                        let w = (width - 5.0) * 0.5;
                                        let b = Button::new(RichText::new(label).size(12.0))
                                            .min_size(vec2(w, 28.0))
                                            .truncate()
                                            .fill(if active {
                                                ui.visuals().selection.bg_fill
                                            } else {
                                                ui.visuals().widgets.inactive.weak_bg_fill
                                            })
                                            .stroke(Stroke::new(
                                                if active { 1.8 } else { 0.8 },
                                                if active {
                                                    Color32::WHITE
                                                } else {
                                                    tint.gamma_multiply(0.65)
                                                },
                                            ));
                                        if ui
                                            .add_sized([w, 28.0], b)
                                            .on_hover_text(format!(
                                                "{} · Fade in {:.1}s",
                                                cue.name, cue.timing.fade_in
                                            ))
                                            .clicked()
                                        {
                                            if active {
                                                self.send(Command::ReleaseCue { cue: *cid });
                                            } else {
                                                self.send(Command::ActivateCue { cue: *cid });
                                            }
                                        }
                                    }
                                });
                        });
                    });
                }
                if !project.cuelists.is_empty() {
                    ui.group(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(width);
                            ui.set_min_height(118.0);
                            for cl in &project.cuelists {
                                ui.horizontal(|ui| {
                                    ui.strong(&cl.name);
                                });
                                ui.horizontal(|ui| {
                                    if ui
                                        .add_sized([width * 0.36, 32.0], Button::new("Back"))
                                        .clicked()
                                    {
                                        self.send(Command::CuelistBack { cuelist: cl.id });
                                    }
                                    if ui
                                        .add(
                                            Button::new(RichText::new("GO").strong())
                                                .min_size(vec2(width * 0.54, 32.0))
                                                .fill(Color32::from_rgb(37, 123, 109)),
                                        )
                                        .clicked()
                                    {
                                        self.send(Command::CuelistGo { cuelist: cl.id });
                                    }
                                });
                                let cur = cl
                                    .cues
                                    .iter()
                                    .rev()
                                    .find(|c| self.state.active_cues.contains(c))
                                    .and_then(|c| project.cue(*c))
                                    .map(|c| c.name.as_str())
                                    .unwrap_or("-");
                                ui.label(RichText::new(format!("Current: {cur}")).color(MUTED));
                            }
                        });
                    });
                }
                if project.frames.is_empty() && project.cuelists.is_empty() {
                    ui.label("No frames yet. Select fixtures, set values in Program and Record.");
                }
            });
        });
    }

    fn set_prog(&mut self, attribute: Attribute, value: f32) {
        if self.selection.is_empty() {
            return;
        }
        self.send(Command::SetProgrammer {
            fixtures: self.selection.clone(),
            attribute,
            value,
        });
    }

    fn program_tab(&mut self, ui: &mut egui::Ui) {
        let n = self.selection.len();
        let names: Vec<String> = self
            .selection
            .iter()
            .filter_map(|id| self.project.fixture(*id).map(|f| f.name.clone()))
            .collect();
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(n > 0, |ui| {
                ui.label("Set intensity");
                if ui
                    .add(Slider::new(&mut self.prog.intensity, 0.0..=1.0))
                    .changed()
                {
                    self.set_prog(Attribute::Intensity, self.prog.intensity);
                }
            });
            ui.label(RichText::new(format!("{n} fixture(s) selected")).strong());
            ui.label(RichText::new(names.join(", ")).weak());
            if self.state.blind {
                ui.label(
                    RichText::new(" BLIND ")
                        .background_color(BLIND_BLUE)
                        .color(Color32::WHITE)
                        .strong(),
                );
            }
        });
        if n == 0 {
            ui.label("Click fixtures on the stage plot (shift-click or drag a box for more).");
        }
        ui.add_enabled_ui(n > 0, |ui| {
            self.wheel_tiles(ui, true);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(260.0);
                    ui.horizontal(|ui| {
                        ui.label("Color");
                        let before = self.prog.rgb;
                        ui.color_edit_button_rgb(&mut self.prog.rgb);
                        let [r, g, b] = &mut self.prog.rgb;
                        ui.vertical(|ui| {
                            ui.add(Slider::new(r, 0.0..=1.0).text("R"));
                            ui.add(Slider::new(g, 0.0..=1.0).text("G"));
                            ui.add(Slider::new(b, 0.0..=1.0).text("B"));
                        });
                        for (i, attr) in [Attribute::Red, Attribute::Green, Attribute::Blue]
                            .into_iter()
                            .enumerate()
                        {
                            if self.prog.rgb[i] != before[i] {
                                self.set_prog(attr, self.prog.rgb[i]);
                            }
                        }
                    });
                    ui.add_space(6.0);
                    ui.label("Zoom");
                    if ui
                        .add(Slider::new(&mut self.prog.zoom, 0.0..=1.0))
                        .changed()
                    {
                        self.set_prog(Attribute::Zoom, self.prog.zoom);
                    }
                });
                ui.separator();
                ui.vertical(|ui| {
                    ui.label(format!(
                        "Pan {:.0}%  Tilt {:.0}%",
                        self.prog.pan * 100.0,
                        self.prog.tilt * 100.0
                    ));
                    self.pan_tilt_pad(ui);
                });
                ui.separator();
                ui.vertical(|ui| {
                    ui.label(RichText::new("Record").strong());
                    ui.horizontal(|ui| {
                        ui.label("Name");
                        ui.text_edit_singleline(&mut self.prog.record_name);
                    });
                    let project = std::sync::Arc::clone(&self.project);
                    let sel_name = self
                        .prog
                        .record_frame
                        .and_then(|f| project.frame(f))
                        .map(|f| f.name.clone())
                        .unwrap_or_else(|| "(no frame)".into());
                    ComboBox::from_id_salt("rec_frame")
                        .selected_text(sel_name)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.prog.record_frame, None, "(no frame)");
                            for f in &project.frames {
                                ui.selectable_value(
                                    &mut self.prog.record_frame,
                                    Some(f.id),
                                    &f.name,
                                );
                            }
                        });
                    ui.horizontal(|ui| {
                        if ui.add(theme::primary("Record cue")).clicked() {
                            let name = if self.prog.record_name.trim().is_empty() {
                                format!("Cue {}", project.cues.len() + 1)
                            } else {
                                self.prog.record_name.trim().to_string()
                            };
                            self.send(Command::RecordCue {
                                cue: ld_core::new_id(),
                                name,
                                frame: self.prog.record_frame,
                            });
                            self.prog.record_name.clear();
                        }
                        if ui.button("Clear").clicked() {
                            self.color_editors[usize::from(self.state.blind)] = Default::default();
                            self.motion[usize::from(self.state.blind)] = Default::default();
                            self.send(Command::ClearProgrammer);
                            let keep = (self.prog.record_name.clone(), self.prog.record_frame);
                            self.prog = Default::default();
                            (self.prog.record_name, self.prog.record_frame) = keep;
                        }
                    });
                });
            });
        });
    }

    fn pan_tilt_pad(&mut self, ui: &mut egui::Ui) {
        let (resp, painter) = ui.allocate_painter(vec2(170.0, 170.0), Sense::click_and_drag());
        let r = resp.rect;
        painter.rect_filled(r, 10.0, ui.visuals().extreme_bg_color);
        painter.line_segment(
            [pos2(r.center().x, r.min.y), pos2(r.center().x, r.max.y)],
            Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
        );
        painter.line_segment(
            [pos2(r.min.x, r.center().y), pos2(r.max.x, r.center().y)],
            Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
        );
        painter.rect_stroke(r, 10.0, ui.visuals().window_stroke, StrokeKind::Inside);
        if let Some(p) = resp.interact_pointer_pos() {
            if resp.dragged() || resp.clicked() {
                let (pan, tilt) = pad_to_pan_tilt(r, p);
                if pan != self.prog.pan {
                    self.prog.pan = pan;
                    self.set_prog(Attribute::Pan, pan);
                }
                if tilt != self.prog.tilt {
                    self.prog.tilt = tilt;
                    self.set_prog(Attribute::Tilt, tilt);
                }
            }
        }
        let dot = pan_tilt_to_pad(r, self.prog.pan, self.prog.tilt);
        painter.circle(dot, 6.0, ACCENT, Stroke::new(1.5, Color32::BLACK));
        painter.text(
            r.left_bottom() + vec2(4.0, -2.0),
            Align2::LEFT_BOTTOM,
            "pan",
            FontId::proportional(10.0),
            Color32::GRAY,
        );
        painter.text(
            r.left_top() + vec2(4.0, 2.0),
            Align2::LEFT_TOP,
            "tilt",
            FontId::proportional(10.0),
            Color32::GRAY,
        );
    }

    // ---- DMX monitor ----

    fn dmx_monitor(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("DMX monitor").strong());
            ComboBox::from_id_salt("dmx_u")
                .selected_text(format!("Universe {}", self.dmx_universe + 1))
                .show_ui(ui, |ui| {
                    for u in self.universes.clone() {
                        ui.selectable_value(
                            &mut self.dmx_universe,
                            u,
                            format!("Universe {}", u + 1),
                        );
                    }
                });
        });
        let data = self.engine.as_ref().and_then(|e| e.dmx(self.dmx_universe));
        let Some(data) = data else {
            ui.label("No data for this universe yet.");
            return;
        };
        let used = self
            .project
            .fixtures
            .iter()
            .filter(|f| f.universe == self.dmx_universe)
            .count();
        ui.label(
            RichText::new(format!("{used} fixture(s) patched"))
                .small()
                .weak(),
        );
        egui::ScrollArea::vertical()
            .id_salt("dmx_scroll")
            .show(ui, |ui| {
                let cols = monitor_columns(ui.available_width() - 4.0, 34.0);
                let cell = vec2((ui.available_width() - 4.0) / cols as f32, 30.0);
                let rows = data.len().div_ceil(cols);
                let (resp, painter) = ui.allocate_painter(
                    vec2(cell.x * cols as f32, cell.y * rows as f32),
                    Sense::hover(),
                );
                let origin = resp.rect.min;
                let font_small = FontId::monospace(8.5);
                let font = FontId::monospace(11.0);
                for (i, v) in data.iter().enumerate() {
                    let (row, col) = (i / cols, i % cols);
                    let min = origin + vec2(col as f32 * cell.x, row as f32 * cell.y);
                    let rect = egui::Rect::from_min_size(min, cell).shrink(1.0);
                    let level = *v as f32 / 255.0;
                    let bg = Color32::from_rgb(
                        20 + (level * 30.0) as u8,
                        24 + (level * 120.0) as u8,
                        30 + (level * 40.0) as u8,
                    );
                    painter.rect_filled(rect, 2.0, bg);
                    painter.text(
                        rect.left_top() + vec2(2.0, 1.0),
                        Align2::LEFT_TOP,
                        i + 1,
                        font_small.clone(),
                        Color32::from_gray(120),
                    );
                    let color = if *v > 0 {
                        Color32::WHITE
                    } else {
                        Color32::from_gray(90)
                    };
                    painter.text(
                        rect.center_bottom() + vec2(0.0, -2.0),
                        Align2::CENTER_BOTTOM,
                        v,
                        font.clone(),
                        color,
                    );
                }
            });
    }

    // ---- dialogs ----

    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.tab != Tab::Live || self.selection.is_empty() {
            self.live_wheels_open = false;
        }
        if self.live_wheels_open {
            let mut open = true;
            egui::Window::new("Live wheels")
                .frame(theme::dialog_frame(ctx))
                .open(&mut open)
                .default_pos(pos2(18., (ctx.content_rect().height() - 565.).max(92.)))
                .default_size(vec2(1050., 546.))
                .max_width((ctx.content_rect().width() - 55.).max(300.))
                .collapsible(false)
                .show(ctx, |ui| {
                    egui::ScrollArea::both()
                        .id_salt("live_wheels")
                        .show(ui, |ui| {
                            self.wheel_tiles(ui, true);
                            self.wheel_tiles(ui, false);
                        });
                });
            self.live_wheels_open = open;
        }
        if self.confirm_disable_wheels {
            let response = egui::Modal::new(egui::Id::unique("disable_wheel_protection"))
                .frame(theme::dialog_frame(ctx))
                .show(ctx, |ui| {
                    ui.set_width(390.);
                    ui.heading("Turn off Move in black?");
                    ui.add_space(6.);
                    ui.label("Moving heads will stay lit while their color and gobo wheels turn. The audience may see intermediate colors and patterns during manual changes and cue playback.");
                    ui.add_space(12.);
                    ui.horizontal(|ui| {
                        if ui.add(theme::primary("Cancel")).clicked() {
                            self.confirm_disable_wheels = false;
                        }
                        if ui.button("Confirm").clicked() {
                            self.protect_wheels = false;
                            self.confirm_disable_wheels = false;
                        }
                    });
                });
            if response.should_close() {
                self.confirm_disable_wheels = false;
            }
        }
        if self.viz_confirm {
            let resp = egui::Modal::new(egui::Id::unique("viz_confirm"))
                .frame(theme::dialog_frame(ctx))
                .show(ctx, |ui| {
                    ui.set_max_width(420.0);
                    ui.heading(VIZ_TITLE);
                    ui.add_space(6.0);
                    ui.label(VIZ_BODY);
                    ui.add_space(10.0);
                    let mut choice = None;
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            choice = Some(false);
                        }
                        if ui.add(theme::primary("Enable Visualizer")).clicked() {
                            choice = Some(true);
                        }
                    });
                    choice
                });
            match resp.inner {
                Some(true) => {
                    self.viz_confirm = false;
                    self.enable_visualizer();
                    self.kick = true;
                }
                Some(false) => self.viz_confirm = false,
                None if resp.should_close() => self.viz_confirm = false,
                None => {}
            }
        }

        if let Some(mut dlg) = self.reassign.take() {
            let mut open = true;
            let mut apply = false;
            let mut rescan = false;
            egui::Window::new("Reassign devices")
                .frame(theme::dialog_frame(ctx))
                .collapsible(false)
                .open(&mut open)
                .show(ctx, |ui| {
                    if self.project.outputs.is_empty() {
                        ui.label("This show has no outputs configured.");
                    }
                    if dlg.devices.is_empty() {
                        ui.label(RichText::new("No USB DMX interfaces found.").weak());
                    }
                    egui::Grid::new("reassign_grid")
                        .striped(true)
                        .show(ui, |ui| {
                            for (i, cfg) in self.project.outputs.iter().enumerate() {
                                // Defensive: a dialog scanned for another output list.
                                if i >= dlg.choice.len() {
                                    break;
                                }
                                ui.label(describe(cfg));
                                let usb = matches!(
                                    cfg,
                                    OutputConfig::EnttecUsbPro { .. }
                                        | OutputConfig::OpenDmx { .. }
                                );
                                let unmatched =
                                    dlg.matches.contains(&OutputMatch::Unmatched { output: i });
                                if !usb {
                                    ui.label(RichText::new("network").weak());
                                } else {
                                    let cur = dlg.choice[i]
                                        .and_then(|d| dlg.devices.get(d))
                                        .map(|d| {
                                            format!(
                                                "{} {}",
                                                d.name,
                                                d.serial.as_deref().unwrap_or("")
                                            )
                                        })
                                        .unwrap_or_else(|| {
                                            if unmatched {
                                                "Not found - choose...".into()
                                            } else {
                                                "(unchanged)".into()
                                            }
                                        });
                                    ComboBox::from_id_salt(("reassign", i))
                                        .selected_text(cur)
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut dlg.choice[i],
                                                None,
                                                "(unchanged)",
                                            );
                                            for (d, dev) in dlg.devices.iter().enumerate() {
                                                let label = format!(
                                                    "{} [{:?}] {}",
                                                    dev.name,
                                                    dev.kind,
                                                    dev.serial.as_deref().unwrap_or("no serial")
                                                );
                                                ui.selectable_value(
                                                    &mut dlg.choice[i],
                                                    Some(d),
                                                    label,
                                                );
                                            }
                                        });
                                }
                                ui.end_row();
                            }
                        });
                    ui.horizontal(|ui| {
                        if ui.button("Rescan").clicked() {
                            rescan = true;
                        }
                        if ui.add(theme::primary("Apply")).clicked() {
                            apply = true;
                        }
                    });
                });
            if apply {
                self.apply_reassign(&dlg);
            } else if rescan {
                self.reassign = Some(ReassignDialog::scan(&self.project.outputs));
            } else if open {
                self.reassign = Some(dlg);
            }
        }
    }
}
