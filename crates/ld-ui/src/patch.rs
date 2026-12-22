//! Offline fixture library, DMX allocation and stage placement.
use crate::{
    app::LightDeskApp,
    geometry::PlotTransform,
    theme::{dialog_frame, primary, ACCENT},
};
use eframe::egui::{self, vec2, Align2, Color32, FontId, Rect, RichText, Sense, Stroke, Ui};
use ld_core::{Command, FixtureKind, FixtureProfile, Id, Mode, PatchedFixture, Project};
use std::sync::{Arc, LazyLock};

const ERROR: Color32 = Color32::from_rgb(255, 171, 162);
static LIBRARY: LazyLock<Vec<FixtureProfile>> = LazyLock::new(|| {
    let mut profiles: Vec<FixtureProfile> =
        serde_json::from_slice(include_bytes!("../assets/fixtures.json"))
            .expect("bundled fixture profiles");
    profiles.extend(
        serde_json::from_slice::<Vec<FixtureProfile>>(include_bytes!(
            "../assets/spot-profiles.json"
        ))
        .expect("spot profiles"),
    );
    profiles
});

#[derive(Clone, Copy)]
struct Item {
    profile: usize,
    mode: usize,
}

impl Item {
    fn model(self) -> &'static FixtureProfile {
        &LIBRARY[self.profile]
    }
    fn mode(self) -> &'static Mode {
        &self.model().modes[self.mode]
    }
}

fn matches(query: &str) -> Vec<Item> {
    let words: Vec<_> = query.split_whitespace().collect();
    LIBRARY
        .iter()
        .enumerate()
        .filter_map(|(profile, p)| {
            let model = format!("{} {} {:?}", p.manufacturer, p.model, p.kind).to_lowercase();
            let mode = p.modes.iter().position(|m| {
                let name = m.name.to_lowercase();
                words.iter().all(|w| model.contains(w) || name.contains(w))
            })?;
            Some(Item { profile, mode })
        })
        .collect()
}

#[derive(Default)]
pub struct PatchUi {
    search: String,
    results: Option<Vec<Item>>,
    universe: u16,
    pending: Option<Pending>,
    edit: Option<PatchedFixture>,
    license: bool,
}

struct Pending {
    item: Item,
    count: String,
    universe: String,
    address: String,
    manual: bool,
}

// Use half-open intervals internally. Only display inclusive ends to operators.
fn taken(p: &Project, universe: u16, skip: Option<Id>) -> Vec<(u32, u32, &str)> {
    let mut ranges: Vec<_> = p
        .fixtures
        .iter()
        .filter(|f| f.universe == universe && Some(f.id) != skip)
        .map(|f| {
            let channels = p
                .profile(f.profile)
                .and_then(|m| m.mode(&f.mode))
                .map_or(512, |m| m.footprint);
            let start = u32::from(f.address);
            (start, start + u32::from(channels.max(1)), f.name.as_str())
        })
        .collect();
    ranges.sort_unstable();
    ranges
}

fn next_free(p: &Project, universe: u16, channels: u32) -> Option<u16> {
    let mut address = 1;
    for (start, end, _) in taken(p, universe, None) {
        if address + channels <= start {
            break;
        }
        address = address.max(end);
    }
    (channels > 0 && address + channels <= 513).then_some(address as u16)
}

fn validate(
    p: &Project,
    universe: u16,
    address: u16,
    channels: u32,
    skip: Option<Id>,
) -> Result<u16, String> {
    let start = u32::from(address);
    let end = start + channels;
    if start == 0 || channels == 0 || end > 513 {
        return Err(format!("Needs {channels} channels. Stay within 1–512."));
    }
    if let Some((a, b, name)) = taken(p, universe, skip)
        .into_iter()
        .find(|(a, b, _)| start < *b && end > *a)
    {
        return Err(format!("{name} already uses {a}–{}.", b - 1));
    }
    Ok((end - 1) as u16)
}

fn half_depth(kind: FixtureKind) -> f32 {
    if kind == FixtureKind::Bar {
        1.28
    } else {
        0.36
    }
}

fn clear(p: &Project, kind: FixtureKind, left: f32, right: f32, z: f32) -> bool {
    let [width, depth, _] = p.stage.size;
    let h = half_depth(kind);
    left >= -width / 2.0 + 0.36
        && right <= width / 2.0 - 0.36
        && z >= h
        && z <= depth - h
        && p.fixtures.iter().all(|f| {
            let [x, _, fz] = f.position;
            let other = p.profile(f.profile).map_or(0.36, |m| half_depth(m.kind));
            x < left - 0.92 || x > right + 0.92 || (z - fz).abs() >= h + other + 0.4
        })
}

// Prefer a centred line, then try either side of occupied space. Test the
// entire span, including gaps between fixtures, against existing footprints.
fn free_line(p: &Project, kind: FixtureKind, count: u16) -> Option<Vec<(f32, f32)>> {
    let [width, depth, _] = p.stage.size;
    if count == 0 || width < 0.8 || depth < 2.0 * half_depth(kind) {
        return None;
    }
    let gaps = f32::from(count - 1);
    for spacing in [1.35_f32, 1.1, 0.92] {
        let step = spacing.min((width - 0.8) / gaps.max(1.0));
        if gaps > 0.0 && step < 0.9199 {
            return None;
        }
        let half = step * gaps / 2.0;
        let mut rows = vec![
            half_depth(kind) + 0.4,
            half_depth(kind),
            depth - half_depth(kind),
        ];
        let mut centers = vec![0.0, half + 0.4 - width / 2.0, width / 2.0 - half - 0.4];
        for f in &p.fixtures {
            let extra = p.profile(f.profile).map_or(0.36, |m| half_depth(m.kind));
            rows.push(f.position[2] + extra + half_depth(kind) + 0.42);
            centers.extend([f.position[0] - half - 0.94, f.position[0] + half + 0.94]);
        }
        rows.sort_by(f32::total_cmp);
        rows.dedup();
        centers.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
        centers.dedup();
        for z in rows {
            for &center in &centers {
                let left = center - half;
                if clear(p, kind, left, center + half, z) {
                    return Some(
                        (0..count)
                            .map(|i| (left + f32::from(i) * step, z))
                            .collect(),
                    );
                }
            }
        }
        if gaps == 0.0 {
            break;
        }
    }
    None
}

struct Plan {
    item: Item,
    universe: u16,
    start: u16,
    end: u16,
    positions: Vec<(f32, f32)>,
}

impl Pending {
    fn new(p: &Project, item: Item, universe: u16) -> Self {
        let mut pending = Self {
            item,
            count: "1".into(),
            universe: (universe + 1).to_string(),
            address: String::new(),
            manual: false,
        };
        pending.suggest(p);
        pending
    }
    fn quantity(&self) -> Option<u16> {
        self.count
            .trim()
            .parse()
            .ok()
            .filter(|n| (1..=512).contains(n))
    }
    fn universe(&self) -> Option<u16> {
        self.universe.trim().parse::<u16>().ok()?.checked_sub(1)
    }
    fn suggest(&mut self, p: &Project) {
        self.manual = false;
        if let (Some(n), Some(u)) = (self.quantity(), self.universe()) {
            self.address = next_free(p, u, u32::from(n) * u32::from(self.item.mode().footprint))
                .map(|v| v.to_string())
                .unwrap_or_default();
        }
    }
    fn plan(&self, p: &Project) -> Result<Plan, String> {
        let count = self.quantity().ok_or("Enter a quantity from 1 to 512.")?;
        let universe = self.universe().ok_or("Enter a universe from 1 to 65535.")?;
        let start = self.address.trim().parse::<u16>().map_err(|_| {
            if self.manual {
                "Enter a starting address from 1 to 512."
            } else {
                "No free block. Change quantity or universe."
            }
        })?;
        let end = validate(
            p,
            universe,
            start,
            u32::from(self.item.mode().footprint) * u32::from(count),
            None,
        )?;
        let positions = free_line(p, self.item.model().kind, count)
            .ok_or("No open row fits. Try fewer fixtures.")?;
        Ok(Plan {
            item: self.item,
            universe,
            start,
            end,
            positions,
        })
    }
}

fn install(p: &mut Project, plan: Plan) -> Vec<Id> {
    let profile = plan.item.model();
    let mode = plan.item.mode();
    let profile_id = if let Some(existing) = p.profiles.iter().find(|a| *a == profile) {
        existing.id
    } else {
        let mut copy = profile.clone();
        if p.profile(copy.id).is_some() {
            copy.id = ld_core::new_id();
        }
        let id = copy.id;
        p.profiles.push(copy);
        id
    };
    let prefix = match profile.kind {
        FixtureKind::MovingHead => "MH",
        FixtureKind::Par => "P",
        FixtureKind::Bar => "L",
        FixtureKind::Wash => "W",
        FixtureKind::Spot => "S",
        FixtureKind::Beam => "B",
        _ => "F",
    };
    let mut number = 1;
    let mut ids = vec![];
    for (i, (x, z)) in plan.positions.into_iter().enumerate() {
        let name = loop {
            let name = format!("{prefix}{number}");
            number += 1;
            if !p
                .fixtures
                .iter()
                .any(|f| f.name.eq_ignore_ascii_case(&name))
            {
                break name;
            }
        };
        let id = ld_core::new_id();
        p.fixtures.push(PatchedFixture {
            id,
            name,
            profile: profile_id,
            mode: mode.name.clone(),
            universe: plan.universe,
            address: plan.start + i as u16 * mode.footprint,
            position: [x, p.stage.size[2].clamp(0.0, 4.0), z],
            rotation: [0.0; 3],
            invert_pan: false,
            invert_tilt: false,
        });
        ids.push(id);
    }
    ids
}

fn mode_picker(ui: &mut Ui, profile: &FixtureProfile, mode: &mut usize, width: f32) {
    let text = |m: &Mode| format!("{} · {} ch", m.name, m.footprint);
    egui::ComboBox::from_id_salt("personality")
        .width(width)
        .truncate()
        .selected_text(text(&profile.modes[*mode]))
        .show_ui(ui, |ui| {
            for (i, m) in profile.modes.iter().enumerate() {
                ui.selectable_value(mode, i, text(m));
            }
        });
}

fn confirm(ctx: &egui::Context, p: &Project, pending: &mut Pending) -> (bool, Option<Plan>) {
    let mut result = None;
    let mut cancel = false;
    let modal = egui::Modal::new(egui::Id::unique("add_fixtures"))
        .frame(dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(408.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.spacing_mut().interact_size.y = 28.0;
            ui.label(RichText::new("Add fixtures").size(22.0).strong());
            let model = pending.item.model();
            let surface = ui.visuals().panel_fill.lerp_to_gamma(Color32::WHITE, 0.065);
            egui::Frame::new()
                .fill(surface)
                .corner_radius(8)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.label(RichText::new(&model.manufacturer).small().color(ACCENT));
                    ui.label(RichText::new(&model.model).size(17.0).strong());
                });
            ui.add_space(3.0);
            let before = (pending.item.mode, pending.quantity(), pending.universe());
            egui::Grid::new("patch_options")
                .num_columns(2)
                .min_col_width(142.0)
                .spacing(vec2(14.0, 10.0))
                .show(ui, |ui| {
                    ui.label("Mode");
                    mode_picker(ui, model, &mut pending.item.mode, 232.0);
                    ui.end_row();
                    ui.label("Quantity");
                    ui.add(egui::TextEdit::singleline(&mut pending.count).desired_width(116.0));
                    ui.end_row();
                    ui.label("Universe");
                    ui.add(egui::TextEdit::singleline(&mut pending.universe).desired_width(116.0));
                    ui.end_row();
                    if !pending.manual
                        && before != (pending.item.mode, pending.quantity(), pending.universe())
                    {
                        pending.suggest(p);
                    }
                    ui.label("Starting address");
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut pending.address)
                                    .desired_width(116.0),
                            )
                            .changed()
                        {
                            pending.manual = true;
                        }
                        if ui.button("Next free").clicked() {
                            pending.suggest(p);
                        }
                    });
                    ui.end_row();
                });
            ui.add_space(3.0);
            let plan = pending.plan(p);
            egui::Frame::new()
                .fill(surface)
                .corner_radius(8)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 5.0;
                    ui.label(RichText::new("DMX allocation").small().weak());
                    match &plan {
                        Ok(v) => {
                            ui.label(
                                RichText::new(format!(
                                    "Universe {}  ·  {:03}–{:03}",
                                    v.universe + 1,
                                    v.start,
                                    v.end
                                ))
                                .size(17.0)
                                .strong()
                                .color(ACCENT),
                            );
                            let count = v.positions.len();
                            let name = if count == 1 { "fixture" } else { "fixtures" };
                            ui.label(
                                RichText::new(format!(
                                    "{count} {name}  ·  {} channels each",
                                    v.item.mode().footprint
                                ))
                                .weak(),
                            );
                        }
                        Err(msg) => {
                            ui.colored_label(ERROR, msg);
                        }
                    }
                    ui.small("Fixtures are placed left to right in a clear row.");
                });
            ui.add_space(4.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = match pending.quantity() {
                    Some(1) => "Add 1 fixture".into(),
                    Some(n) => format!("Add {n} fixtures"),
                    None => "Add fixtures".into(),
                };
                let button = primary(&label).min_size(vec2(150.0, 34.0));
                if ui.add_enabled(plan.is_ok(), button).clicked() {
                    result = plan.ok();
                }
                cancel = ui
                    .add(egui::Button::new("Cancel").min_size(vec2(84.0, 34.0)))
                    .clicked();
            });
        });
    (cancel || modal.should_close(), result)
}

impl LightDeskApp {
    fn commit_patch(&mut self) {
        if self.visualizer.is_running() {
            self.close_visualizer();
        }
        let p = &self.project;
        self.universes = p
            .fixtures
            .iter()
            .map(|f| f.universe)
            .chain(p.outputs.iter().map(|o| o.universe()))
            .collect();
        self.universes.sort_unstable();
        self.universes.dedup();
        self.dmx_universe = self.patch.universe;
        self.dirty = true;
        if let Some(a) = &self.autosave {
            a.submit((**p).clone());
        }
        self.send(Command::PatchFixtures {
            profiles: p.profiles.clone(),
            fixtures: p.fixtures.clone(),
        });
    }
    fn add_plan(&mut self, plan: Plan) {
        self.patch.universe = plan.universe;
        self.selection = install(Arc::make_mut(&mut self.project), plan);
        self.commit_patch();
    }

    pub fn library_panel(&mut self, ui: &mut Ui) {
        let state = &mut self.patch;
        ui.label(RichText::new("Fixture library").size(19.0).strong());
        ui.label(RichText::new("Click to add a row or drag onto the stage.").weak());
        ui.add_space(8.0);
        let changed = ui
            .add_sized(
                vec2(ui.available_width(), 30.0),
                egui::TextEdit::singleline(&mut state.search)
                    .hint_text("Search brand, model or mode"),
            )
            .changed();
        if changed || state.results.is_none() {
            state.results = Some(matches(&state.search.to_lowercase()));
        }
        let results = state.results.as_mut().unwrap();
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{} models", results.len()))
                    .small()
                    .weak(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut number = state.universe + 1;
                if ui
                    .add(
                        egui::DragValue::new(&mut number)
                            .range(1..=u16::MAX)
                            .prefix("Universe "),
                    )
                    .changed()
                {
                    state.universe = number - 1;
                }
            });
        });
        ui.add_space(5.0);
        if results.is_empty() {
            ui.label(RichText::new("No matches. Try a shorter name.").weak());
        }
        let mut scroll = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height((ui.available_height() - 32.0).max(70.0));
        if changed {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        // Windows can deliver the press, motion and release in a single frame.
        // Keep the press location even if the pointer is already over the stage.
        let press = ui
            .input(|i| {
                i.events.iter().find_map(|event| match event {
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        ..
                    } => Some(*pos),
                    _ => None,
                })
            })
            .filter(|pos| ui.ctx().layer_id_at(*pos) == Some(ui.layer_id()));
        scroll.show_rows(ui, 76.0, results.len(), |ui, range| {
            for index in range {
                let item = &mut results[index];
                let profile = item.model();
                let (r, response) = ui
                    .allocate_exact_size(vec2(ui.available_width(), 76.0), Sense::click_and_drag());
                let mut handle = r;
                if profile.modes.len() > 1 {
                    handle.max.y = r.min.y + 43.0;
                }
                if press.is_some_and(|p| handle.intersect(ui.clip_rect()).contains(p)) {
                    egui::DragAndDrop::set_payload(ui.ctx(), *item);
                }
                let painter = ui.painter();
                let panel = ui.visuals().panel_fill;
                let bg = if response.hovered() || response.dragged() {
                    panel.lerp_to_gamma(Color32::WHITE, 0.13)
                } else {
                    panel.lerp_to_gamma(Color32::WHITE, 0.055)
                };
                painter.rect_filled(r, 8.0, bg);
                if response.hovered() || response.dragged() {
                    painter.rect_stroke(
                        r,
                        8.0,
                        Stroke::new(1.0, ACCENT.gamma_multiply(0.45)),
                        egui::StrokeKind::Inside,
                    );
                }
                let top = r.min + vec2(12.0, 8.0);
                let clipped =
                    painter.with_clip_rect(r.shrink2(vec2(6.0, 0.0)).intersect(ui.clip_rect()));
                clipped.text(
                    top,
                    Align2::LEFT_TOP,
                    &profile.manufacturer,
                    FontId::proportional(12.0),
                    ACCENT,
                );
                clipped.text(
                    top + vec2(0.0, 16.0),
                    Align2::LEFT_TOP,
                    &profile.model,
                    FontId::proportional(16.0),
                    ui.visuals().text_color(),
                );
                let mode = item.mode();
                if profile.modes.len() == 1 {
                    clipped.text(
                        top + vec2(0.0, 37.0),
                        Align2::LEFT_TOP,
                        format!("{} · {} ch", mode.name, mode.footprint),
                        FontId::proportional(12.0),
                        ui.visuals().weak_text_color(),
                    );
                } else {
                    let rect =
                        Rect::from_min_size(top + vec2(0.0, 38.0), vec2(r.width() - 24.0, 24.0));
                    let mut child =
                        ui.new_child(egui::UiBuilder::new().id_salt(item.profile).max_rect(rect));
                    child.spacing_mut().button_padding.y = 2.0;
                    mode_picker(&mut child, profile, &mut item.mode, rect.width());
                }
                if response.clicked()
                    && response
                        .interact_pointer_pos()
                        .is_some_and(|p| handle.contains(p))
                {
                    state.pending = Some(Pending::new(&self.project, *item, state.universe));
                }
                response
                    .on_hover_cursor(egui::CursorIcon::Grab)
                    .on_hover_text(format!(
                        "{} {} · {}",
                        profile.manufacturer, profile.model, mode.name
                    ));
            }
        });
        if ui
            .add(egui::Button::new("Open Fixture Library  ·  License").small())
            .clicked()
        {
            state.license = true;
        }
        if state.license {
            egui::Window::new("Open Fixture Library")
                .open(&mut state.license)
                .show(ui.ctx(), |ui| {
                    ui.set_width(490.0);
                    ui.label(include_str!("../assets/OFL-LICENSE.txt"));
                });
        }
        if let Some(pending) = &mut state.pending {
            let (cancel, plan) = confirm(ui.ctx(), &self.project, pending);
            if cancel || plan.is_some() {
                state.pending = None;
            }
            if let Some(plan) = plan {
                self.add_plan(plan);
            }
        }
    }

    pub fn patch_drop(
        &mut self,
        response: &egui::Response,
        painter: &egui::Painter,
        t: PlotTransform,
        stage: Rect,
    ) {
        let Some(item) = egui::DragAndDrop::payload::<Item>(&response.ctx) else {
            return;
        };
        let Some(pointer) = response.ctx.input(|i| i.pointer.interact_pos()) else {
            return;
        };
        if !response.rect.contains(pointer) {
            return;
        }
        let (x, z) = t.to_world(pointer);
        let u = self.patch.universe;
        let ch = item.mode().footprint;
        let address = next_free(&self.project, u, u32::from(ch));
        let valid = address.is_some() && clear(&self.project, item.model().kind, x, x, z);
        let color = if valid { ACCENT } else { ERROR };
        painter.rect_stroke(
            stage,
            6.0,
            Stroke::new(1.0, Color32::from_white_alpha(90)),
            egui::StrokeKind::Inside,
        );
        painter.circle_stroke(
            pointer,
            (t.scale * 0.36).clamp(8.0, 18.2),
            Stroke::new(2.5, color),
        );
        let text = match address {
            None => "No free channels in this universe".into(),
            Some(_) if !valid => "Choose clear space on stage".into(),
            Some(a) => format!("Universe {}  ·  DMX {:03}–{:03}", u + 1, a, a + ch - 1),
        };
        let label = painter.layout_no_wrap(text, FontId::proportional(14.0), color);
        let r = response.rect.shrink(10.0);
        let pos = (pointer + vec2(18.0, -36.0)).clamp(r.min, r.min.max(r.max - label.size()));
        painter.rect_filled(
            Rect::from_min_size(pos, label.size()).expand(6.0),
            6.0,
            Color32::from_black_alpha(215),
        );
        painter.galley(pos, label, color);
        if response.ctx.input(|i| i.pointer.primary_released()) && valid {
            if let Some(start) = address {
                self.add_plan(Plan {
                    item: *item,
                    universe: u,
                    start,
                    end: start + ch - 1,
                    positions: vec![(x, z)],
                });
            }
        }
    }

    pub fn patch_controls(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| Self::navigation(ui, &mut self.tab));
        ui.separator();
        ui.set_min_height(109.0);
        let selected = self
            .selection
            .first()
            .and_then(|id| self.project.fixture(*id));
        if self.patch.edit.as_ref().map(|v| v.id) != selected.map(|v| v.id) {
            self.patch.edit = selected.cloned();
        }
        let Some(draft) = &mut self.patch.edit else {
            ui.strong("Fixture settings");
            ui.label(
                RichText::new(
                    "Select a light on stage to edit its name, mode, DMX address or height.",
                )
                .weak(),
            );
            return;
        };
        let Some(model) = self.project.profile(draft.profile) else {
            return;
        };
        if model.modes.is_empty() {
            ui.label("No modes in this profile.");
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&model.manufacturer).small().color(ACCENT));
            ui.label(RichText::new(&model.model).size(16.0).strong());
            if self.selection.len() > 1 {
                ui.label(
                    RichText::new(format!(
                        "{} selected · Editing {} only",
                        self.selection.len(),
                        draft.name
                    ))
                    .weak(),
                );
            }
        });
        let mut mode = model
            .modes
            .iter()
            .position(|m| m.name == draft.mode)
            .unwrap_or(0);
        ui.horizontal_wrapped(|ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut draft.name).desired_width(92.0));
            ui.label("Mode");
            mode_picker(ui, model, &mut mode, 186.0);
            draft.mode.clone_from(&model.modes[mode].name);
            ui.label("Height");
            ui.add(
                egui::DragValue::new(&mut draft.position[1])
                    .range(0.0..=self.project.stage.size[2].max(0.0))
                    .suffix(" m")
                    .speed(0.05),
            );
        });
        let mut apply = false;
        ui.horizontal_wrapped(|ui| {
            let mut universe = draft.universe.saturating_add(1);
            ui.label("Universe");
            if ui
                .add(egui::DragValue::new(&mut universe).range(1..=u16::MAX))
                .changed()
            {
                draft.universe = universe - 1;
            }
            ui.label("Address");
            ui.add(egui::DragValue::new(&mut draft.address).range(1..=512));
            let valid = validate(
                &self.project,
                draft.universe,
                draft.address,
                u32::from(model.modes[mode].footprint),
                Some(draft.id),
            );
            let changed = Some(&*draft) != selected;
            apply = ui
                .add_enabled(
                    changed && valid.is_ok() && !draft.name.trim().is_empty(),
                    primary("Apply changes"),
                )
                .clicked();
            match valid {
                Ok(end) => {
                    ui.colored_label(ACCENT, format!("DMX {:03}–{:03}", draft.address, end));
                }
                Err(msg) => {
                    ui.colored_label(ERROR, msg);
                }
            }
        });
        if apply {
            self.patch.universe = draft.universe;
            if let Some(f) = Arc::make_mut(&mut self.project)
                .fixtures
                .iter_mut()
                .find(|f| f.id == draft.id)
            {
                f.clone_from(draft);
                self.commit_patch();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_modes_have_unique_ids_names_and_valid_channel_offsets() {
        let mut ids = std::collections::HashSet::new();
        assert!(LIBRARY.len() >= 500);
        for model in LIBRARY.iter() {
            assert!(ids.insert(model.id));
            let mut names = std::collections::HashSet::new();
            assert!(!model.modes.is_empty());
            for m in &model.modes {
                assert!(names.insert(&m.name));
                assert!((1..=512).contains(&m.footprint));
                for c in &m.channels {
                    assert!(
                        c.offset < m.footprint && c.fine_offset.is_none_or(|f| f < m.footprint)
                    );
                }
            }
        }
        assert!(!matches("chauvet intimidator spot").is_empty());
    }

    #[test]
    fn spot_wheels_move_in_black_and_use_the_correct_channels() {
        use ld_core::Attribute as A;
        for (search, mode, dim, color, gobo, red, pattern) in [
            ("bsw200", 0, 6, 8, 9, 11, 11),
            ("intimidator spot 150", 0, 8, 6, 9, 26, 8),
            ("intimidator spot 150", 1, 5, 3, 6, 26, 8),
        ] {
            let mut p = Project::new("wheel test");
            let mut item = matches(search)[0];
            item.mode = mode;
            let plan = Pending::new(&p, item, 0).plan(&p).unwrap();
            let ids = install(&mut p, plan);
            let mut engine = ld_engine::core::Core::new(p, &[]);
            let set = |attribute, value| Command::SetProgrammer {
                fixtures: ids.clone(),
                attribute,
                value,
            };
            engine.apply(set(A::Intensity, 1.), 0.);
            engine.tick(0.);
            assert_eq!(engine.dmx(0).unwrap()[dim - 1], 255);
            engine.apply(set(A::ColorWheel, red as f32 / 255.), 0.01);
            engine.tick(0.01);
            assert_eq!(engine.dmx(0).unwrap()[dim - 1], 0);
            engine.tick(0.12);
            let dmx = engine.dmx(0).unwrap();
            assert_eq!(dmx[dim - 1], 0);
            assert_eq!(dmx[color - 1], red);
            engine.apply(set(A::Gobo, pattern as f32 / 255.), 0.13);
            engine.tick(0.13);
            assert_eq!(engine.dmx(0).unwrap()[dim - 1], 0);
            engine.tick(0.25);
            assert_eq!(engine.dmx(0).unwrap()[gobo - 1], pattern);
            if search == "bsw200" {
                engine.apply(set(A::RotatingGobo, 19. / 255.), 0.3);
                engine.tick(0.3);
                engine.tick(0.42);
                let dmx = engine.dmx(0).unwrap();
                assert_eq!(&dmx[8..11], &[11, 19, 0]);
                engine.tick(1.05);
                assert_eq!(engine.dmx(0).unwrap()[dim - 1], 0);
            }
            engine.tick(1.5);
            assert_eq!(engine.dmx(0).unwrap()[dim - 1], 255);
        }
    }

    #[test]
    fn custom_block_has_correct_order_and_respects_other_universes() {
        let mut p = Project::new("test");
        let item = matches("acoustic par 180")[0];
        let mut pending = Pending::new(&p, item, 0);
        pending.count = "6".into();
        pending.address = "301".into();
        let plan = pending.plan(&p).unwrap();
        assert_eq!(plan.end, 342);
        let ids = install(&mut p, plan);
        assert_eq!(ids.len(), 6);
        for (i, f) in p.fixtures.iter().enumerate() {
            assert_eq!(f.address, 301 + i as u16 * 7);
            assert_eq!(f.position[2], p.fixtures[0].position[2]);
            if i > 0 {
                assert!(f.position[0] > p.fixtures[i - 1].position[0] + 0.9);
            }
        }
        assert!(pending.plan(&p).is_err());
        assert_eq!(next_free(&p, 0, 300), Some(1));
        assert_eq!(next_free(&p, 0, 301), None);
        assert!(validate(&p, 0, 301, 7, Some(ids[0])).is_ok());
        assert!(validate(&p, 0, 301, 8, Some(ids[0])).is_err());
        pending.universe = "2".into();
        let next = pending.plan(&p).unwrap();
        for (x, z) in &next.positions {
            assert!(clear(&p, item.model().kind, *x, *x, *z));
        }
        install(&mut p, next);
        assert_eq!(p.profiles.len(), 1);
        assert_eq!(p.fixtures[11].universe, 1);
        let saved = serde_json::to_vec(&p).unwrap();
        assert_eq!(p, serde_json::from_slice::<Project>(&saved).unwrap());
    }

    #[test]
    fn invalid_ranges_and_full_stage_never_add_partial_rows() {
        let mut p = Project::new("test");
        let item = matches("acoustic par 180")[0];
        let mut pending = Pending::new(&p, item, 0);
        for address in ["0", "507", "-1", "a", ""] {
            pending.address = address.into();
            assert!(pending.plan(&p).is_err());
        }
        pending.address = "506".into();
        assert_eq!(pending.plan(&p).unwrap().end, 512);
        pending.count = "0".into();
        assert!(pending.plan(&p).is_err());
        p.stage.size = [1.0, 1.0, 1.0];
        pending.count = "1".into();
        let first = pending.plan(&p).unwrap();
        install(&mut p, first);
        pending.suggest(&p);
        assert!(pending.plan(&p).is_err());
        assert!(free_line(&p, FixtureKind::Bar, 1).is_none());
        assert_eq!(p.fixtures.len(), 1);
    }
}
