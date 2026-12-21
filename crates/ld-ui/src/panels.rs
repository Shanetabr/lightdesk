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
const ACCENT: Color32 = Color32::from_rgb(255, 196, 0);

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
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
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
        egui::Panel::bottom("tabs")
            .resizable(true)
            .default_size(290.0)
            .show(ui, |ui| self.bottom_tabs(ui));
        egui::Panel::right("dmx")
            .resizable(true)
            .default_size(300.0)
            .show(ui, |ui| self.dmx_monitor(ui));
        egui::CentralPanel::default().show(ui, |ui| self.stage_plot(ui));
        self.dialogs(ui.ctx());
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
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
            ui.menu_button("Visualizer", |ui| {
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
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(&m.status).small().weak());
                });
            }
        });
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
            ui.label(RichText::new("LightDesk").strong().color(ACCENT));
            ui.separator();
            ui.vertical(|ui| {
                let dirty = if self.dirty { " *" } else { "" };
                ui.label(RichText::new(format!("{}{dirty}", self.project.name)).strong());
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

            ui.label("Master");
            let mut gm = self.state.grand_master;
            if ui
                .add(Slider::new(&mut gm, 0.0..=1.0).show_value(false))
                .changed()
            {
                self.state.grand_master = gm;
                self.send(Command::SetGrandMaster(gm));
            }
            ui.label(format!("{:>3.0}%", gm * 100.0));
            ui.separator();

            ui.label("BPM");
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
            if ui.button("Tap").clicked() {
                self.send(Command::TapTempo);
            }
            ui.separator();
            self.viz_controls(ui);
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

    fn bottom_tabs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Live, RichText::new("Live").strong());
            ui.selectable_value(
                &mut self.tab,
                Tab::Program,
                RichText::new("Program").strong(),
            );
        });
        ui.separator();
        match self.tab {
            Tab::Live => self.live_tab(ui),
            Tab::Program => self.program_tab(ui),
        }
    }

    fn page_frames(&self) -> Vec<Id> {
        match self.project.pages.get(self.page) {
            Some(p) => p.frames.clone(),
            None => self.project.frames.iter().map(|f| f.id).collect(),
        }
    }

    fn live_tab(&mut self, ui: &mut egui::Ui) {
        let project = std::sync::Arc::clone(&self.project);
        if project.pages.len() > 1 {
            ui.horizontal(|ui| {
                ui.label("Page");
                for (i, p) in project.pages.iter().enumerate() {
                    ui.selectable_value(&mut self.page, i, &p.name);
                }
            });
        }
        egui::ScrollArea::both().id_salt("frames").show(ui, |ui| {
            ui.horizontal_top(|ui| {
                for fid in self.page_frames() {
                    let Some(frame) = project.frame(fid) else {
                        continue;
                    };
                    ui.group(|ui| {
                        ui.set_width(150.0);
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&frame.name).strong());
                            ui.horizontal_top(|ui| {
                                let mut lvl = self.frame_level(fid);
                                if ui
                                    .add(
                                        Slider::new(&mut lvl, 0.0..=1.0)
                                            .vertical()
                                            .show_value(false),
                                    )
                                    .on_hover_text(format!("{:.0}%", lvl * 100.0))
                                    .changed()
                                {
                                    self.send(Command::SetFrameLevel {
                                        frame: fid,
                                        level: lvl,
                                    });
                                }
                                ui.vertical(|ui| {
                                    for cid in &frame.cues {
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
                                        let mut b =
                                            Button::new(RichText::new(label).color(if active {
                                                Color32::BLACK
                                            } else {
                                                ui.visuals().text_color()
                                            }))
                                            .min_size(vec2(110.0, 26.0));
                                        if active {
                                            b = b
                                                .fill(base.unwrap_or(ACCENT))
                                                .stroke(Stroke::new(2.0, Color32::WHITE));
                                        } else if let Some(c) = base {
                                            b = b.stroke(Stroke::new(1.5, c));
                                        }
                                        if ui.add(b).clicked() {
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
                    });
                }
                if !project.cuelists.is_empty() {
                    ui.group(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Cuelists").strong());
                            for cl in &project.cuelists {
                                ui.horizontal(|ui| {
                                    ui.label(&cl.name);
                                    if ui.button("Back").clicked() {
                                        self.send(Command::CuelistBack { cuelist: cl.id });
                                    }
                                    if ui
                                        .add(
                                            Button::new(RichText::new("GO").strong())
                                                .fill(Color32::from_rgb(40, 140, 60)),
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
                                ui.label(RichText::new(format!("Current: {cur}")).small().weak());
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
        ui.horizontal(|ui| {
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
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(260.0);
                    ui.label("Intensity");
                    if ui
                        .add(Slider::new(&mut self.prog.intensity, 0.0..=1.0))
                        .changed()
                    {
                        self.set_prog(Attribute::Intensity, self.prog.intensity);
                    }
                    ui.add_space(6.0);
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
                        if ui
                            .add(Button::new(RichText::new("Record cue").strong()).fill(LIVE_RED))
                            .clicked()
                        {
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
        painter.rect_filled(r, 4.0, Color32::from_gray(28));
        painter.line_segment(
            [pos2(r.center().x, r.min.y), pos2(r.center().x, r.max.y)],
            Stroke::new(1.0, Color32::from_gray(60)),
        );
        painter.line_segment(
            [pos2(r.min.x, r.center().y), pos2(r.max.x, r.center().y)],
            Stroke::new(1.0, Color32::from_gray(60)),
        );
        painter.rect_stroke(
            r,
            4.0,
            Stroke::new(1.0, Color32::from_gray(90)),
            StrokeKind::Inside,
        );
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
        if self.viz_confirm {
            let resp = egui::Modal::new(egui::Id::unique("viz_confirm")).show(ctx, |ui| {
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
                    if ui
                        .add(
                            Button::new(RichText::new("Enable Visualizer").strong())
                                .fill(BLIND_BLUE),
                        )
                        .clicked()
                    {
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
                        if ui.button("Apply").clicked() {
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
