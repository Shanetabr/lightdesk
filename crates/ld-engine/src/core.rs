//! The deterministic engine core: show state, playback, merge and DMX
//! mapping. It has no threads and no clock of its own: the runtime (or a
//! test) feeds it commands and calls `tick(now)` with engine time in seconds.
//!
//! Merge model, per tick:
//! 1. Start every fixture at its profile defaults.
//! 2. Walk active cues in (priority, activation order). Intensity merges HTP
//!    (`value * cue level * frame level`, max wins). Every other attribute
//!    merges LTP by crossfading from the value below towards the cue value
//!    by the cue's LTP factor, so later / higher-priority cues win and fades
//!    are smooth.
//! 3. Move While Black: when a cue is activated, fixtures that are dark get
//!    an LTP factor of 1 for MWB-eligible attributes (they snap while dark).
//!    During a fade-out the cue's attributes are held on fixtures it is
//!    fading to black, so heads don't swing while dimming. Cuelists preload
//!    the next cue's positions on fixtures that are dark once all fades are
//!    complete.
//! 4. Live programmer on top (intensity HTP, others LTP). The blind stream is
//!    a copy of that plus the blind programmer and is never mapped to DMX.
//! 5. Grand master and blackout scale output intensity (fixtures without an
//!    intensity channel get a virtual dimmer applied to their emitter
//!    colours), then values are mapped to DMX bytes per universe. Freeze
//!    stops updating the published output buffers only.

use std::collections::{BTreeMap, HashMap};

use ld_core::{
    Attribute, Command, Cue, Effect, EngineState, FixtureVizState, Id, PreviewSource, Project,
    Timing, Universe, Values, Waveform, UNIVERSE_SIZE,
};

use crate::attr::{self, NATTR};
use crate::effects;
use crate::patch::{self, sanitize, Patch, DARK_EPS};

#[derive(Debug, Clone, Copy)]
struct Entry {
    fx: u32,
    attr: u8,
    value: f32,
}

#[derive(Debug, Clone)]
struct EffectData {
    attr: u8,
    waveform: Waveform,
    rate: f32,
    beat_sync: bool,
    center: f32,
    amplitude: f32,
    spread: f32,
    fixtures: Vec<u32>,
    seed: u64,
    samples: Vec<f32>,
}

impl EffectData {
    fn compile(e: &Effect, patch: &Patch) -> Option<Self> {
        let fixtures: Vec<u32> = e
            .fixtures
            .iter()
            .filter_map(|f| patch.index.get(f).map(|&i| i as u32))
            .collect();
        if fixtures.is_empty() {
            return None;
        }
        let a = attr::idx(e.attribute) as u8;
        let finite = |v: f32, d: f32| if v.is_finite() { v } else { d };
        Some(Self {
            samples: e.samples.iter().copied().map(sanitize).collect(),
            attr: a,
            waveform: e.waveform,
            rate: finite(e.rate, 0.0),
            beat_sync: e.beat_sync,
            center: finite(e.center, 0.5),
            amplitude: finite(e.amplitude, 0.0),
            spread: finite(e.spread, 0.0),
            fixtures,
            seed: seed_from_id(e.id),
        })
    }
    fn value(&self, phase: f64, index: usize) -> f32 {
        let phase = phase + self.spread as f64 * index as f64 / self.fixtures.len() as f64;
        if self.samples.is_empty() {
            let seed = self.seed ^ (index as u64).wrapping_mul(0xD6E8_FEB8_6659_FD93);
            return effects::effect_value(self.waveform, phase, seed, self.center, self.amplitude);
        }
        let x = phase.rem_euclid(1.0) * self.samples.len() as f64;
        let i = x as usize % self.samples.len();
        let a = self.samples[i];
        a + (self.samples[(i + 1) % self.samples.len()] - a) * x.fract() as f32
    }
}

#[derive(Default)]
struct ProgrammerEffects {
    source: Vec<Effect>,
    compiled: Vec<EffectData>,
    phase: f64,
}

impl ProgrammerEffects {
    fn set(&mut self, effects: Vec<Effect>, patch: &Patch) {
        self.compiled = effects
            .iter()
            .filter_map(|e| EffectData::compile(e, patch))
            .collect();
        self.source = effects;
        if self.source.is_empty() {
            self.phase = 0.0;
        }
    }

    fn apply(&mut self, values: &mut [[f32; NATTR]], dt: f64, bpm: f32) {
        for effect in &self.compiled {
            for (i, fx) in effect.fixtures.iter().enumerate() {
                let channel = &mut values[*fx as usize][effect.attr as usize];
                let value = effect.value(self.phase, i);
                *channel = if effect.attr as usize == attr::INTENSITY {
                    channel.max(value)
                } else {
                    value
                };
            }
        }
        // Each editor's channels share one cycle.
        if let Some(first) = self.compiled.first() {
            let speed = if first.beat_sync { bpm / 60.0 } else { 1.0 };
            self.phase = (self.phase + dt * f64::from(first.rate * speed)).rem_euclid(1.0);
        }
    }
}

#[derive(Debug, Clone)]
struct CueData {
    id: Id,
    priority: u8,
    mwb: bool,
    timing: Timing,
    frame: Option<usize>,
    entries: Vec<Entry>,
    effects: Vec<EffectData>,
    /// Per patched fixture: does this cue contribute intensity to it?
    lit_fx: Vec<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    FadingIn,
    On,
    FadingOut { from: f32 },
}

#[derive(Debug, Clone)]
struct ActiveCue {
    cue: usize,
    id: Id,
    seq: u64,
    priority: u8,
    phase: Phase,
    start: f64,
    start_level: f32,
    level: f32,
    done: bool,
    /// Per fixture: snap MWB-eligible attributes during the fade-in.
    mwb_snap: Vec<bool>,
    flash: bool,
    /// Activated only by a flash button (removed on flash release).
    flash_only: bool,
    fx_phase: Vec<f64>,
    cuelist: Option<usize>,
}

impl ActiveCue {
    fn effective_level(&self) -> f32 {
        if self.flash {
            1.0
        } else {
            self.level
        }
    }
}

#[derive(Debug, Clone)]
struct CuelistState {
    id: Id,
    current: Option<usize>,
    follow_at: Option<f64>,
}

fn progress(elapsed: f64, dur: f32) -> f32 {
    if !(dur.is_finite() && dur > 0.0) {
        return 1.0;
    }
    ((elapsed / dur as f64) as f32).clamp(0.0, 1.0)
}

/// `ends_dark[fx]`: the fixture will be dark once every fading-out cue has
/// finished (no steady cue or programmer lights it).
fn ltp_factor(ac: &ActiveCue, cd: &CueData, fx: usize, a: usize, ends_dark: &[bool]) -> f32 {
    if ac.flash {
        return 1.0;
    }
    let f = match ac.phase {
        Phase::On => 1.0,
        Phase::FadingIn => {
            if ac.mwb_snap.get(fx).copied().unwrap_or(false) && attr::is_mwb_eligible(a) {
                1.0
            } else {
                ac.level
            }
        }
        Phase::FadingOut { .. } => {
            // Hold only when the fixture is fading to black: if another cue
            // keeps it lit, holding would make it jump at the end of the fade.
            if cd.mwb
                && cd.lit_fx.get(fx).copied().unwrap_or(false)
                && ends_dark.get(fx).copied().unwrap_or(false)
            {
                1.0
            } else {
                ac.level
            }
        }
    };
    if attr::is_discrete(a) && f > 0.0 {
        1.0
    } else {
        f
    }
}

fn seed_from_id(id: Id) -> u64 {
    let b = id.as_bytes();
    let mut s = [0u8; 8];
    s.copy_from_slice(&b[..8]);
    u64::from_le_bytes(s)
}

fn empty_viz(id: Id) -> FixtureVizState {
    FixtureVizState {
        fixture: id,
        intensity: 0.0,
        rgb: [0.0; 3],
        pan: 0.0,
        tilt: 0.0,
        zoom: 0.0,
        gobo: 0.0,
        strobe_hz: 0.0,
    }
}

pub struct Core {
    wheels: Vec<WheelChange>,
    project: Project,
    project_rev: u64,
    output_universes: Vec<u16>,
    patch: Patch,
    cues: Vec<CueData>,
    cue_index: HashMap<Id, usize>,
    active: Vec<ActiveCue>,
    seq: u64,
    cuelists: Vec<CuelistState>,
    programmer_fx: [ProgrammerEffects; 2],
    position_fx: [ProgrammerEffects; 2],
    prog_live: Values,
    prog_blind: Values,
    prog_live_flat: Vec<Entry>,
    prog_blind_flat: Vec<Entry>,
    grand_master: f32,
    bpm: f32,
    blind: bool,
    freeze: bool,
    wheel_protection: bool,
    blackout: bool,
    taps: Vec<f64>,
    time: f64,
    tick: u64,
    live: Vec<[f32; NATTR]>,
    blind_vals: Vec<[f32; NATTR]>,
    htp: Vec<f32>,
    touched: Vec<bool>,
    last_intensity: Vec<f32>,
    ends_dark: Vec<bool>,
    computed: Vec<Universe>,
    out: Vec<Universe>,
    viz_live: Vec<FixtureVizState>,
    viz_blind: Vec<FixtureVizState>,
}

impl Core {
    /// `output_universes`: universes that have a physical output and so must
    /// always have a buffer even with nothing patched.
    pub fn new(project: Project, output_universes: &[u16]) -> Self {
        let mut c = Core {
            project: Project::new("Untitled"),
            project_rev: 0,
            output_universes: output_universes.to_vec(),
            patch: Patch::default(),
            cues: vec![],
            cue_index: HashMap::new(),
            active: Vec::with_capacity(64),
            seq: 0,
            cuelists: vec![],
            programmer_fx: Default::default(),
            position_fx: Default::default(),
            prog_live: Values::new(),
            prog_blind: Values::new(),
            prog_live_flat: vec![],
            prog_blind_flat: vec![],
            grand_master: 1.0,
            bpm: 120.0,
            blind: false,
            freeze: false,
            wheel_protection: true,
            blackout: false,
            taps: Vec::with_capacity(8),
            time: 0.0,
            tick: 0,
            live: vec![],
            blind_vals: vec![],
            htp: vec![],
            touched: vec![],
            last_intensity: vec![],
            ends_dark: vec![],
            computed: vec![],
            out: vec![],
            viz_live: vec![],
            wheels: vec![],
            viz_blind: vec![],
        };
        c.load(project);
        c
    }

    // ----------------------------------------------------------------- show

    fn load(&mut self, project: Project) {
        self.project = project;
        self.project_rev += 1;
        self.active.clear();
        self.programmer_fx = Default::default();
        self.position_fx = Default::default();
        self.prog_live.clear();
        self.prog_blind.clear();
        self.taps.clear();

        self.cuelists = self
            .project
            .cuelists
            .iter()
            .map(|cl| CuelistState {
                id: cl.id,
                current: None,
                follow_at: None,
            })
            .collect();
        self.rebuild_patch();
    }

    fn rebuild_patch(&mut self) {
        let mut previous: HashMap<_, _> = self
            .patch
            .fixtures
            .iter()
            .map(|f| f.id)
            .zip(self.wheels.drain(..))
            .collect();
        let old_ids = std::mem::take(&mut self.patch.universe_ids);
        let old_out = std::mem::take(&mut self.out);
        self.patch = Patch::build(&self.project, &self.output_universes);
        let n = self.patch.fixtures.len();
        self.wheels = self
            .patch
            .fixtures
            .iter()
            .map(|f| {
                previous
                    .remove(&f.id)
                    .unwrap_or_else(|| WheelChange::new(&f.defaults))
            })
            .collect();
        self.live = self.patch.fixtures.iter().map(|f| f.defaults).collect();
        self.blind_vals = self.live.clone();
        self.htp = vec![0.0; n];
        self.touched = vec![false; n];
        self.last_intensity = vec![0.0; n];
        self.ends_dark = vec![true; n];
        self.viz_live = self
            .patch
            .fixtures
            .iter()
            .map(|f| empty_viz(f.id))
            .collect();
        self.viz_blind = self.viz_live.clone();
        let nu = self.patch.universe_ids.len();
        self.computed = vec![[0u8; UNIVERSE_SIZE]; nu];
        // Keep outputting the previous frame for universes that still exist
        // until the next tick (and for as long as freeze is on).
        self.out = self
            .patch
            .universe_ids
            .iter()
            .map(|u| {
                old_ids
                    .iter()
                    .position(|o| o == u)
                    .map(|i| old_out[i])
                    .unwrap_or([0u8; UNIVERSE_SIZE])
            })
            .collect();

        self.rebuild_programmer();
        // Re-resolve running paths by fixture id if an edited mode changed
        // which fixtures the patch builder could resolve.
        for fx in self.programmer_fx.iter_mut().chain(&mut self.position_fx) {
            let source = std::mem::take(&mut fx.source);
            fx.set(source, &self.patch);
        }
        self.rebuild_show();
    }

    /// Rebuild resolved cue data after the project's cues/presets changed.
    /// Active cues are kept (matched by id).
    fn rebuild_show(&mut self) {
        let mut frame_of: HashMap<Id, usize> = HashMap::new();
        for (fi, f) in self.project.frames.iter().enumerate() {
            for c in &f.cues {
                frame_of.entry(*c).or_insert(fi);
            }
        }
        self.cues = self
            .project
            .cues
            .iter()
            .map(|c| self.resolve_cue(c, frame_of.get(&c.id).copied()))
            .collect();
        self.cue_index = self
            .cues
            .iter()
            .enumerate()
            .map(|(i, c)| (c.id, i))
            .collect();
        let cues = &self.cues;
        let index = &self.cue_index;
        self.active.retain_mut(|ac| match index.get(&ac.id) {
            Some(&ci) => {
                ac.cue = ci;
                ac.priority = cues[ci].priority;
                ac.fx_phase.resize(cues[ci].effects.len(), 0.0);
                true
            }
            None => false,
        });
        self.active.sort_by_key(|a| (a.priority, a.seq));
    }

    fn resolve_cue(&self, cue: &Cue, frame: Option<usize>) -> CueData {
        let nfx = self.patch.fixtures.len();
        let mut map: BTreeMap<(u32, u8), f32> = BTreeMap::new();
        let mut put = |values: &Values| {
            for (fid, attrs) in values {
                let Some(&fx) = self.patch.index.get(fid) else {
                    continue;
                };
                for (a, v) in attrs {
                    if v.is_finite() {
                        map.insert((fx as u32, attr::idx(*a) as u8), sanitize(*v));
                    }
                }
            }
        };
        let mut effect_src: Vec<&Effect> = vec![];
        for pid in &cue.presets {
            if let Some(p) = self.project.preset(*pid) {
                put(&p.values);
                effect_src.extend(p.effects.iter());
            }
        }
        put(&cue.values);
        effect_src.extend(cue.effects.iter());

        let mut effects = Vec::with_capacity(effect_src.len());
        for e in effect_src {
            if let Some(effect) = EffectData::compile(e, &self.patch) {
                for fx in &effect.fixtures {
                    map.remove(&(*fx, effect.attr));
                }
                effects.push(effect);
            }
        }

        let entries: Vec<Entry> = map
            .into_iter()
            .map(|((fx, a), value)| Entry { fx, attr: a, value })
            .collect();
        let mut lit_fx = vec![false; nfx];
        for e in &entries {
            if e.attr as usize == attr::INTENSITY {
                lit_fx[e.fx as usize] = true;
            }
        }
        for ef in &effects {
            if ef.attr as usize == attr::INTENSITY {
                for fx in &ef.fixtures {
                    lit_fx[*fx as usize] = true;
                }
            }
        }
        CueData {
            id: cue.id,
            priority: cue.priority.clamp(1, 10),
            mwb: cue.move_while_black,
            timing: cue.timing.clone(),
            frame,
            entries,
            effects,
            lit_fx,
        }
    }

    // ------------------------------------------------------------- commands

    /// Apply one command at engine time `at` (seconds).
    pub fn apply(&mut self, cmd: Command, at: f64) {
        match cmd {
            Command::LoadProject(p) => self.load(*p),
            Command::PatchFixtures { profiles, fixtures } => {
                // Programmer paths reference indices. Existing fixtures must stay in order.
                if fixtures.len() >= self.project.fixtures.len()
                    && self
                        .project
                        .fixtures
                        .iter()
                        .zip(&fixtures)
                        .all(|(a, b)| a.id == b.id)
                {
                    self.project.profiles = profiles;
                    self.project.fixtures = fixtures;
                    self.project_rev += 1;
                    self.rebuild_patch();
                }
            }
            Command::ActivateCue { cue } => {
                if let Some(&ci) = self.cue_index.get(&cue) {
                    self.activate(ci, at, None);
                }
            }
            Command::ReleaseCue { cue } => self.release(cue, at),
            Command::FlashCue { cue, on } => {
                if let Some(&ci) = self.cue_index.get(&cue) {
                    self.flash(ci, on);
                }
            }
            Command::SetFrameLevel { frame, level } => {
                if level.is_finite() {
                    if let Some(f) = self.project.frames.iter_mut().find(|f| f.id == frame) {
                        f.level = level.clamp(0.0, 1.0);
                    }
                }
            }
            Command::SetFrameSpeed { frame, speed } => {
                if speed.is_finite() {
                    if let Some(f) = self.project.frames.iter_mut().find(|f| f.id == frame) {
                        f.speed = speed.clamp(0.0, 64.0);
                    }
                }
            }
            Command::CuelistGo { cuelist } => {
                if let Some(cl) = self.cuelists.iter().position(|c| c.id == cuelist) {
                    self.cuelist_go(cl, at);
                }
            }
            Command::CuelistBack { cuelist } => {
                if let Some(cl) = self.cuelists.iter().position(|c| c.id == cuelist) {
                    self.cuelist_back(cl, at);
                }
            }
            Command::SetGrandMaster(v) => {
                if v.is_finite() {
                    self.grand_master = v.clamp(0.0, 1.0);
                }
            }
            Command::SetBpm(v) => {
                if v.is_finite() && v > 0.0 {
                    self.bpm = v.clamp(1.0, 999.0);
                }
            }
            Command::TapTempo => self.tap(at),
            Command::SetFreeze(b) => self.freeze = b,
            Command::SetWheelProtection(on) => self.wheel_protection = on,
            Command::SetBlackout(b) => self.blackout = b,
            Command::SetBlind(b) => self.blind = b,
            Command::SetProgrammer {
                fixtures,
                attribute,
                value,
            } => {
                if value.is_finite() {
                    let v = value.clamp(0.0, 1.0);
                    let target = if self.blind {
                        &mut self.prog_blind
                    } else {
                        &mut self.prog_live
                    };
                    for f in fixtures {
                        target.entry(f).or_default().insert(attribute, v);
                    }
                    self.rebuild_programmer();
                }
            }
            Command::SetProgrammerEffects { source, effects } => {
                self.programmer_fx[usize::from(source == PreviewSource::Blind)]
                    .set(effects, &self.patch);
            }
            Command::SetPositionEffects { source, effects } => {
                self.position_fx[usize::from(source == PreviewSource::Blind)]
                    .set(effects, &self.patch);
            }
            Command::ClearProgrammer => {
                self.programmer_fx[usize::from(self.blind)] = Default::default();
                self.position_fx[usize::from(self.blind)] = Default::default();
                if self.blind {
                    self.prog_blind.clear();
                } else {
                    self.prog_live.clear();
                }
                self.rebuild_programmer();
            }
            Command::AddCue { cue, frame, page } => {
                if self.project.cue(cue.id).is_some() {
                    return;
                }
                if self.project.frame(frame).is_none() {
                    self.project.frames.push(ld_core::Frame {
                        id: frame,
                        name: "Effects".into(),
                        level: 1.0,
                        speed: 1.0,
                        cues: vec![],
                    });
                    if let Some(p) = self.project.pages.iter_mut().find(|p| Some(p.id) == page) {
                        p.frames.push(frame);
                    }
                }
                if let Some(f) = self.project.frames.iter_mut().find(|f| f.id == frame) {
                    f.cues.push(cue.id);
                }
                self.project.cues.push(*cue);
                self.project_rev += 1;
                self.rebuild_show();
            }
            Command::RecordCue { cue, name, frame } => self.record(cue, name, frame),
            Command::Shutdown => {}
        }
    }

    fn flatten(patch: &Patch, values: &Values) -> Vec<Entry> {
        let mut out = vec![];
        for (fid, attrs) in values {
            if let Some(&fx) = patch.index.get(fid) {
                for (a, v) in attrs {
                    out.push(Entry {
                        fx: fx as u32,
                        attr: attr::idx(*a) as u8,
                        value: *v,
                    });
                }
            }
        }
        out
    }

    fn rebuild_programmer(&mut self) {
        self.prog_live_flat = Self::flatten(&self.patch, &self.prog_live);
        self.prog_blind_flat = Self::flatten(&self.patch, &self.prog_blind);
    }

    fn record(&mut self, cue_id: Id, name: String, frame: Option<Id>) {
        let src = if self.blind {
            &self.prog_blind
        } else {
            &self.prog_live
        };
        let src = src.clone();
        let index = usize::from(self.blind);
        let mut effects = self.programmer_fx[index].source.clone();
        effects.extend_from_slice(&self.position_fx[index].source);
        match self.project.cues.iter_mut().find(|c| c.id == cue_id) {
            Some(c) => {
                if !effects.is_empty() {
                    c.effects
                        .retain(|old| !effects.iter().any(|new| new.id == old.id));
                    c.effects.extend(effects);
                }
                for (fid, attrs) in src {
                    c.values.entry(fid).or_default().extend(attrs);
                }
                if !name.is_empty() {
                    c.name = name;
                }
            }
            None => {
                self.project.cues.push(Cue {
                    id: cue_id,
                    name,
                    number: None,
                    presets: vec![],
                    values: src,
                    effects,
                    timing: Timing::default(),
                    priority: 5,
                    move_while_black: true,
                    color: None,
                });
            }
        }
        if let Some(fid) = frame {
            if let Some(f) = self.project.frames.iter_mut().find(|f| f.id == fid) {
                if !f.cues.contains(&cue_id) {
                    f.cues.push(cue_id);
                }
            }
        }
        self.project_rev += 1;
        self.rebuild_show();
    }

    fn tap(&mut self, at: f64) {
        if let Some(&last) = self.taps.last() {
            if at - last > 2.0 || at < last {
                self.taps.clear();
            }
        }
        if self.taps.len() >= 5 {
            self.taps.remove(0);
        }
        self.taps.push(at);
        if self.taps.len() >= 2 {
            let span = self.taps[self.taps.len() - 1] - self.taps[0];
            let avg = span / (self.taps.len() - 1) as f64;
            if avg > 0.0 {
                self.bpm = ((60.0 / avg) as f32).clamp(20.0, 300.0);
            }
        }
    }

    fn insert_sorted(&mut self, ac: ActiveCue) {
        let key = (ac.priority, ac.seq);
        let pos = self.active.partition_point(|a| (a.priority, a.seq) <= key);
        self.active.insert(pos, ac);
    }

    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    fn activate(&mut self, ci: usize, at: f64, cuelist: Option<usize>) {
        if let Some(f) = self.cues[ci].frame {
            for ac in self.active.iter_mut() {
                if ac.cue != ci
                    && !ac.flash_only
                    && self.cues[ac.cue].frame == Some(f)
                    && !matches!(ac.phase, Phase::FadingOut { .. })
                {
                    ac.phase = Phase::FadingOut { from: ac.level };
                    ac.start = at;
                }
            }
        }
        if let Some(pos) = self.active.iter().position(|a| a.cue == ci) {
            if matches!(self.active[pos].phase, Phase::FadingOut { .. }) {
                // Re-activate from the current level; it becomes the latest
                // activation. Fixtures it was holding stay held (no jump).
                let mut ac = self.active.remove(pos);
                let cd = &self.cues[ci];
                ac.phase = Phase::FadingIn;
                ac.start = at;
                ac.start_level = ac.level;
                ac.mwb_snap.clear();
                // Keep snapping exactly the fixtures it was holding dark.
                ac.mwb_snap.extend(
                    cd.lit_fx
                        .iter()
                        .zip(&self.ends_dark)
                        .map(|(l, d)| *l && *d && cd.mwb),
                );
                ac.flash_only = false;
                ac.cuelist = cuelist.or(ac.cuelist);
                ac.seq = self.next_seq();
                self.insert_sorted(ac);
            } else {
                let ac = &mut self.active[pos];
                ac.flash_only = false;
                if cuelist.is_some() {
                    ac.cuelist = cuelist;
                }
            }
            return;
        }
        let cd = &self.cues[ci];
        let mwb_snap = self
            .last_intensity
            .iter()
            .map(|i| cd.mwb && *i < DARK_EPS)
            .collect::<Vec<bool>>();
        let lead = if cd.mwb {
            cd.timing.move_in_black.max(0.0)
        } else {
            0.0
        };
        let ac = ActiveCue {
            cue: ci,
            id: cd.id,
            seq: 0,
            priority: cd.priority,
            phase: Phase::FadingIn,
            start: at + f64::from(lead),
            start_level: 0.0,
            level: 0.0,
            done: false,
            mwb_snap,
            flash: false,
            flash_only: false,
            fx_phase: vec![0.0; cd.effects.len()],
            cuelist,
        };
        let seq = self.next_seq();
        self.insert_sorted(ActiveCue { seq, ..ac });
    }

    fn release(&mut self, cue: Id, at: f64) {
        for ac in self.active.iter_mut() {
            if ac.id == cue && !ac.flash_only && !matches!(ac.phase, Phase::FadingOut { .. }) {
                ac.phase = Phase::FadingOut { from: ac.level };
                ac.start = at;
            }
        }
    }

    fn flash(&mut self, ci: usize, on: bool) {
        if let Some(pos) = self.active.iter().position(|a| a.cue == ci) {
            if on {
                self.active[pos].flash = true;
            } else if self.active[pos].flash_only {
                self.active.remove(pos);
            } else {
                self.active[pos].flash = false;
            }
            return;
        }
        if !on {
            return;
        }
        let cd = &self.cues[ci];
        let ac = ActiveCue {
            cue: ci,
            id: cd.id,
            seq: 0,
            priority: cd.priority,
            phase: Phase::On,
            start: self.time,
            start_level: 1.0,
            level: 1.0,
            done: false,
            mwb_snap: vec![],
            flash: true,
            flash_only: true,
            fx_phase: vec![0.0; cd.effects.len()],
            cuelist: None,
        };
        let seq = self.next_seq();
        self.insert_sorted(ActiveCue { seq, ..ac });
    }

    fn cuelist_cue(&self, cl: usize, pos: usize) -> Option<Id> {
        self.project
            .cuelists
            .get(cl)
            .and_then(|c| c.cues.get(pos))
            .copied()
    }

    fn cuelist_go(&mut self, cl: usize, at: f64) {
        let next = self.cuelists[cl].current.map_or(0, |i| i + 1);
        if self.cuelist_cue(cl, next).is_some() {
            self.cuelist_goto(cl, next, at);
        }
    }

    fn cuelist_back(&mut self, cl: usize, at: f64) {
        match self.cuelists[cl].current {
            Some(0) => {
                if let Some(id) = self.cuelist_cue(cl, 0) {
                    self.release(id, at);
                }
                self.cuelists[cl].current = None;
                self.cuelists[cl].follow_at = None;
            }
            Some(i) => self.cuelist_goto(cl, i - 1, at),
            None => {}
        }
    }

    fn cuelist_goto(&mut self, cl: usize, pos: usize, at: f64) {
        let new_id = self.cuelist_cue(cl, pos);
        if let Some(cur) = self.cuelists[cl]
            .current
            .and_then(|i| self.cuelist_cue(cl, i))
        {
            if Some(cur) != new_id {
                self.release(cur, at);
            }
        }
        let st = &mut self.cuelists[cl];
        st.current = Some(pos);
        st.follow_at = None;
        if let Some(&ci) = new_id.as_ref().and_then(|id| self.cue_index.get(id)) {
            let t = &self.cues[ci].timing;
            if let Some(hold) = t.follow.filter(|h| h.is_finite()) {
                let fade = if t.fade_in.is_finite() {
                    t.fade_in.max(0.0)
                } else {
                    0.0
                };
                let lead = if self.cues[ci].mwb {
                    t.move_in_black.max(0.0)
                } else {
                    0.0
                };
                self.cuelists[cl].follow_at = Some(at + (lead + fade + hold.max(0.0)) as f64);
            }
            self.activate(ci, at, Some(cl));
        }
    }

    // ----------------------------------------------------------------- tick

    /// Advance to engine time `now` (seconds) and recompute all outputs.
    pub fn tick(&mut self, now: f64) {
        let dt = (now - self.time).max(0.0);
        self.time = now;
        self.tick += 1;
        self.process_follows(now);
        self.advance(now, dt);
        self.merge(dt);
        self.output(dt);
    }

    fn process_follows(&mut self, now: f64) {
        for cl in 0..self.cuelists.len() {
            // A chain of zero-length follows may fire several cues; bound it.
            for _ in 0..16 {
                match self.cuelists[cl].follow_at {
                    Some(t) if t <= now => {
                        self.cuelists[cl].follow_at = None;
                        self.cuelist_go(cl, t);
                    }
                    _ => break,
                }
            }
        }
    }

    fn advance(&mut self, now: f64, dt: f64) {
        let bpm = self.bpm as f64;
        let frames = &self.project.frames;
        for ac in self.active.iter_mut() {
            let cd = &self.cues[ac.cue];
            let elapsed = now - ac.start;
            // A delayed cue sends its initial aim immediately via mwb_snap.
            // Keep the dimmer and every oscillator stationary until the hold ends.
            let mut effect_dt = dt;
            if ac.phase == Phase::FadingIn && cd.mwb && cd.timing.move_in_black > 0.0 {
                if self.freeze && ac.level == 0.0 {
                    ac.start += dt;
                    if let Some(follow) = ac
                        .cuelist
                        .and_then(|i| self.cuelists.get_mut(i))
                        .and_then(|st| st.follow_at.as_mut())
                    {
                        *follow += dt;
                    }
                    continue;
                }
                // A previous cue may still be fading. Wait for darkness before
                // sending the new aim, then allow the full travel time.
                if ac.start_level == 0.0 && ac.level == 0.0 {
                    let mut waiting = false;
                    for ((snap, &used), &level) in ac
                        .mwb_snap
                        .iter_mut()
                        .zip(&cd.lit_fx)
                        .zip(&self.last_intensity)
                    {
                        if used && !*snap {
                            *snap = level < DARK_EPS;
                            waiting = true;
                        }
                    }
                    if waiting {
                        let until = now + f64::from(cd.timing.move_in_black);
                        if let Some(follow) = ac
                            .cuelist
                            .and_then(|i| self.cuelists.get_mut(i))
                            .and_then(|st| st.follow_at.as_mut())
                        {
                            *follow += until - ac.start;
                        }
                        ac.start = until;
                        continue;
                    }
                }
                if elapsed < 0.0 {
                    continue;
                }
                effect_dt = dt.min(elapsed);
            }
            match ac.phase {
                Phase::FadingIn => {
                    let t = progress(elapsed, cd.timing.fade_in);
                    ac.level =
                        ac.start_level + (1.0 - ac.start_level) * cd.timing.curve_in.apply(t);
                    if t >= 1.0 {
                        ac.phase = Phase::On;
                        ac.level = 1.0;
                    }
                }
                Phase::On => ac.level = 1.0,
                Phase::FadingOut { from } => {
                    let t = progress(elapsed, cd.timing.fade_out);
                    ac.level = from * (1.0 - cd.timing.curve_out.apply(t));
                    ac.done = t >= 1.0;
                }
            }
            let speed = cd
                .frame
                .and_then(|f| frames.get(f))
                .map_or(1.0, |f| f.speed) as f64;
            let speed = if speed.is_finite() {
                speed.max(0.0)
            } else {
                1.0
            };
            for (ph, ef) in ac.fx_phase.iter_mut().zip(cd.effects.iter()) {
                let base = if ef.beat_sync { bpm / 60.0 } else { 1.0 };
                *ph += ef.rate as f64 * speed * base * effect_dt;
            }
        }
        self.active.retain(|ac| !ac.done || ac.flash);
    }

    fn merge(&mut self, dt: f64) {
        let Core {
            patch,
            live,
            htp,
            touched,
            active,
            cues,
            project,
            ends_dark,
            prog_live_flat,
            ..
        } = self;
        // Pass 1: which fixtures stay lit once fading-out cues are gone.
        htp.fill(0.0);
        touched.fill(false);
        for ac in active
            .iter()
            .filter(|a| a.flash || !matches!(a.phase, Phase::FadingOut { .. }))
        {
            let cd = &cues[ac.cue];
            // A pending dark start does not keep the previous look lit.
            // Otherwise its future peak would pull the outgoing pan back
            // toward home while the previous beam was still visible.
            let waiting = cd.mwb
                && cd.timing.move_in_black > 0.0
                && ac.phase == Phase::FadingIn
                && ac.level == 0.0
                && !ac.flash;
            let frame_level = if waiting {
                0.0
            } else {
                cd.frame
                    .and_then(|f| project.frames.get(f))
                    .map_or(1.0, |f| sanitize(f.level))
            };
            for e in cd
                .entries
                .iter()
                .filter(|e| e.attr as usize == attr::INTENSITY)
            {
                let fx = e.fx as usize;
                htp[fx] = htp[fx].max(e.value * frame_level);
                touched[fx] = true;
            }
            for ef in cd
                .effects
                .iter()
                .filter(|e| e.attr as usize == attr::INTENSITY)
            {
                let peak = sanitize(ef.center + ef.amplitude.abs());
                for fx in &ef.fixtures {
                    let fx = *fx as usize;
                    htp[fx] = htp[fx].max(peak * frame_level);
                    touched[fx] = true;
                }
            }
        }
        for (i, fm) in patch.fixtures.iter().enumerate() {
            ends_dark[i] = if touched[i] {
                htp[i]
            } else if fm.has_intensity() {
                fm.defaults[attr::INTENSITY]
            } else {
                1.0
            } < DARK_EPS;
        }
        for e in prog_live_flat
            .iter()
            .filter(|e| e.attr as usize == attr::INTENSITY)
        {
            if e.value >= DARK_EPS {
                ends_dark[e.fx as usize] = false;
            }
        }
        let ends_dark = &*ends_dark;

        // Pass 2: the merge proper.
        for (i, fm) in patch.fixtures.iter().enumerate() {
            live[i] = fm.defaults;
            htp[i] = 0.0;
            touched[i] = false;
        }
        for ac in active.iter() {
            let cd = &cues[ac.cue];
            let frame_level = cd
                .frame
                .and_then(|f| project.frames.get(f))
                .map_or(1.0, |f| sanitize(f.level));
            let int_scale = ac.effective_level() * frame_level;
            let mut put = |fx: usize, a: usize, v: f32| {
                if a == attr::INTENSITY {
                    let x = v * int_scale;
                    if x > htp[fx] {
                        htp[fx] = x;
                    }
                    touched[fx] = true;
                } else {
                    let f = ltp_factor(ac, cd, fx, a, ends_dark);
                    let cur = &mut live[fx][a];
                    *cur += (v - *cur) * f;
                }
            };
            for e in &cd.entries {
                put(e.fx as usize, e.attr as usize, e.value);
            }
            for (ef, ph) in cd.effects.iter().zip(ac.fx_phase.iter()) {
                for (k, fx) in ef.fixtures.iter().enumerate() {
                    put(*fx as usize, ef.attr as usize, ef.value(*ph, k));
                }
            }
        }
        for (i, fm) in patch.fixtures.iter().enumerate() {
            live[i][attr::INTENSITY] = if touched[i] {
                htp[i]
            } else if fm.has_intensity() {
                fm.defaults[attr::INTENSITY]
            } else {
                // Virtual dimmer for fixtures without an intensity channel.
                1.0
            };
        }
        self.preload_cuelists();

        // Live programmer on top.
        for e in &self.prog_live_flat {
            let v = &mut self.live[e.fx as usize][e.attr as usize];
            *v = if e.attr as usize == attr::INTENSITY {
                v.max(e.value)
            } else {
                e.value
            };
        }
        self.programmer_fx[0].apply(&mut self.live, dt, self.bpm);
        self.position_fx[0].apply(&mut self.live, dt, self.bpm);
        for (li, l) in self.last_intensity.iter_mut().zip(self.live.iter()) {
            *li = l[attr::INTENSITY];
        }
        // Blind = live + blind programmer.
        self.blind_vals.copy_from_slice(&self.live);
        for e in &self.prog_blind_flat {
            let v = &mut self.blind_vals[e.fx as usize][e.attr as usize];
            *v = if e.attr as usize == attr::INTENSITY {
                v.max(e.value)
            } else {
                e.value
            };
        }
        self.programmer_fx[1].apply(&mut self.blind_vals, dt, self.bpm);
        self.position_fx[1].apply(&mut self.blind_vals, dt, self.bpm);
    }

    /// For each cuelist whose fades have all completed, pre-position dark
    /// fixtures to the next cue's MWB-eligible values.
    fn preload_cuelists(&mut self) {
        if self.cuelists.is_empty() {
            return;
        }
        // Preload runs before programmer overrides so manual aim wins. Include
        // the live programmer's dimmer contribution when deciding what is dark.
        let lit = &mut self.touched;
        for (flag, values) in lit.iter_mut().zip(&self.live) {
            *flag = values[attr::INTENSITY] >= DARK_EPS;
        }
        for e in &self.prog_live_flat {
            if e.attr as usize == attr::INTENSITY && e.value >= DARK_EPS {
                lit[e.fx as usize] = true;
            }
        }
        for slot in [&self.programmer_fx[0], &self.position_fx[0]] {
            for effect in &slot.compiled {
                if effect.attr as usize == attr::INTENSITY {
                    for (i, &fx) in effect.fixtures.iter().enumerate() {
                        lit[fx as usize] |= effect.value(slot.phase, i) >= DARK_EPS;
                    }
                }
            }
        }
        for (cl, st) in self.cuelists.iter().enumerate() {
            let Some(cur) = st.current else { continue };
            let Some(next_id) = self
                .project
                .cuelists
                .get(cl)
                .and_then(|c| c.cues.get(cur + 1))
            else {
                continue;
            };
            let Some(&ni) = self.cue_index.get(next_id) else {
                continue;
            };
            let next = &self.cues[ni];
            if !next.mwb || self.active.iter().any(|a| a.cue == ni) {
                continue;
            }
            let settled = self
                .active
                .iter()
                .all(|a| a.cuelist != Some(cl) || a.phase == Phase::On);
            if !settled {
                continue;
            }
            for e in &next.entries {
                let (fx, a) = (e.fx as usize, e.attr as usize);
                if attr::is_mwb_eligible(a) && !lit[fx] {
                    self.live[fx][a] = e.value;
                }
            }
            // Position effects replace their static cue entries at compile time.
            // Hold the first sample (including fixture spread) until GO.
            for effect in &next.effects {
                let a = effect.attr as usize;
                if !matches!(a, attr::PAN | attr::TILT) {
                    continue;
                }
                for (i, &fx) in effect.fixtures.iter().enumerate() {
                    let fx = fx as usize;
                    if !lit[fx] {
                        self.live[fx][a] = effect.value(0.0, i);
                    }
                }
            }
        }
    }

    fn output(&mut self, dt: f64) {
        let gm_live = if self.blackout {
            0.0
        } else {
            self.grand_master
        };
        let gm_blind = self.grand_master;
        for u in self.computed.iter_mut() {
            u.fill(0);
        }
        for (i, fm) in self.patch.fixtures.iter().enumerate() {
            let v = &mut self.live[i];
            v[attr::INTENSITY] *= gm_live;
            if !self.freeze && fm.fixed_wheel_mover && WHEELS.iter().any(|&a| fm.has[a]) {
                if self.wheel_protection {
                    self.wheels[i].apply(fm, v, dt);
                } else {
                    // Editing sends the target immediately. Returning to Live
                    // must not replay an already completed change.
                    self.wheels[i] = WheelChange::new(v);
                }
            }
            let b = &mut self.blind_vals[i];
            b[attr::INTENSITY] *= gm_blind;
            patch::fill_viz(&mut self.viz_blind[i], fm, b);

            let mut dmx_vals = *v;
            if !fm.has_intensity() {
                let k = dmx_vals[attr::INTENSITY];
                for (a, x) in dmx_vals.iter_mut().enumerate() {
                    if attr::is_additive_color(a) {
                        *x *= k;
                    }
                }
            }
            if let Some(buf) = self.computed.get_mut(fm.universe) {
                patch::write_fixture(buf, fm, &dmx_vals);
            }
            if !self.freeze {
                patch::fill_viz(&mut self.viz_live[i], fm, v);
            }
        }
        if !self.freeze {
            self.out.copy_from_slice(&self.computed);
        }
    }

    // ------------------------------------------------------------- readers

    pub fn time(&self) -> f64 {
        self.time
    }

    pub fn tick_count(&self) -> u64 {
        self.tick
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    /// Increments whenever the project copy changes (load, record).
    pub fn project_rev(&self) -> u64 {
        self.project_rev
    }

    pub fn universe_ids(&self) -> &[u16] {
        &self.patch.universe_ids
    }

    /// Output buffers (what goes to DMX; held while frozen), aligned with
    /// `universe_ids`.
    pub fn outputs(&self) -> &[Universe] {
        &self.out
    }

    pub fn dmx(&self, universe: u16) -> Option<&Universe> {
        let i = self
            .patch
            .universe_ids
            .iter()
            .position(|u| *u == universe)?;
        self.out.get(i)
    }

    pub fn viz(&self, source: PreviewSource) -> &[FixtureVizState] {
        match source {
            PreviewSource::Live => &self.viz_live,
            PreviewSource::Blind => &self.viz_blind,
        }
    }

    /// Resolved live value (after grand master) for one fixture attribute.
    pub fn live_value(&self, fixture: Id, a: Attribute) -> Option<f32> {
        self.patch
            .index
            .get(&fixture)
            .map(|&i| self.live[i][attr::idx(a)])
    }

    pub fn blind_value(&self, fixture: Id, a: Attribute) -> Option<f32> {
        self.patch
            .index
            .get(&fixture)
            .map(|&i| self.blind_vals[i][attr::idx(a)])
    }

    pub fn bpm(&self) -> f32 {
        self.bpm
    }

    /// Fill a state snapshot (reusing its allocations). Output status and
    /// jitter are filled by the runtime.
    pub fn fill_state(&self, st: &mut EngineState) {
        st.tick = self.tick;
        st.active_cues.clear();
        st.active_cues.extend(
            self.active
                .iter()
                .filter(|a| !matches!(a.phase, Phase::FadingOut { .. }) || a.flash)
                .map(|a| a.id),
        );
        st.cue_progress.clear();
        st.cue_progress
            .extend(self.active.iter().map(|a| (a.id, a.effective_level())));
        st.frame_levels.clear();
        st.frame_levels
            .extend(self.project.frames.iter().map(|f| (f.id, f.level)));
        st.grand_master = self.grand_master;
        st.bpm = self.bpm;
        st.blind = self.blind;
        st.freeze = self.freeze;
        let editor_running = |slot: usize| {
            [&self.programmer_fx[slot], &self.position_fx[slot]]
                .iter()
                .any(|fx| fx.compiled.first().is_some_and(|e| e.rate != 0.0))
        };
        let live_motion = editor_running(0)
            || self.active.iter().any(|ac| {
                let cue = &self.cues[ac.cue];
                cue.effects.iter().any(|e| e.rate != 0.0)
                    && cue
                        .frame
                        .and_then(|i| self.project.frames.get(i))
                        .is_none_or(|f| !f.speed.is_finite() || f.speed > 0.0)
            });
        // Blind inherits the live mix before the live output freeze.
        st.live_effects_running =
            !self.freeze && (live_motion || self.wheels.iter().any(|w| w.remaining > 0.0));
        st.blind_effects_running = live_motion || editor_running(1);
        st.blackout = self.blackout;
    }
}

const WHEELS: [usize; 3] = [
    attr::GOBO,
    attr::idx(Attribute::RotatingGobo),
    attr::COLOR_WHEEL,
];

// Operate after HTP merging so even an overlapping intensity cue goes dark.
// Hold the old slot for several DMX frames, then allow mechanical travel
// before fading back to the current mix. A new target restarts the hold.
struct WheelChange {
    sent: [f32; 3],
    darkening: bool,
    remaining: f64,
}

impl WheelChange {
    fn new(defaults: &[f32; NATTR]) -> Self {
        Self {
            sent: WHEELS.map(|a| defaults[a]),
            darkening: false,
            remaining: 0.0,
        }
    }

    fn apply(&mut self, fm: &patch::FixtureMap, v: &mut [f32; NATTR], dt: f64) {
        let mut target = self.sent;
        for (i, a) in WHEELS.into_iter().enumerate() {
            if !fm.has[a] {
                continue;
            }
            let ch = fm.channels.iter().find(|c| c.attr == a).unwrap();
            // Compare actual slots, not tiny floating point changes inside one slot.
            if let Some(r) = patch::find_range(&ch.ranges, (v[a] * 255.0).round() as u8) {
                let old = (self.sent[i] * 255.0).round() as u8;
                if !(r.from.min(r.to)..=r.from.max(r.to)).contains(&old) {
                    target[i] = v[a];
                }
            } else if (self.sent[i] * 255.).round() != (v[a] * 255.).round() {
                target[i] = v[a];
            }
        }
        self.remaining = (self.remaining - dt).max(0.0);
        if target != self.sent && !self.darkening {
            self.darkening = true;
            self.remaining = 0.10;
        }
        if self.darkening && self.remaining == 0.0 {
            self.sent = target;
            self.darkening = false;
            self.remaining = 0.85;
        }
        if self.darkening {
            v[attr::INTENSITY] = 0.0;
        } else if self.remaining > 0.0 {
            v[attr::INTENSITY] *= (1.0 - self.remaining / 0.15).max(0.0) as f32;
        }
        if !fm.has_intensity() && self.remaining > 0.0 {
            // Some spots only have a shutter. Never guess its closed value.
            if let Some(r) = fm
                .channels
                .iter()
                .find(|c| c.attr == attr::SHUTTER)
                .and_then(|ch| {
                    ch.ranges.iter().find(|r| {
                        r.label.eq_ignore_ascii_case("closed")
                            || r.label.eq_ignore_ascii_case("blackout")
                    })
                })
            {
                v[attr::SHUTTER] = (r.from as f32 + r.to as f32) / 510.0;
                v[attr::INTENSITY] = 0.0;
            }
        }
        for (a, value) in WHEELS.into_iter().zip(self.sent) {
            v[a] = value;
        }
    }
}

#[cfg(test)]
#[path = "core_tests.rs"]
mod tests;
