//! The engine API: commands in, state snapshots out.
//!
//! The UI, MIDI surface and any remote control only ever talk to the engine
//! through `Command`s and read `EngineState` snapshots. The visualizer only
//! reads `VizFrame`s and has no way to send commands (read-only by design,
//! spec 1.9: "the visualizer must never directly control DMX output").

use serde::{Deserialize, Serialize};

use crate::{Attribute, Id, Project};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Command {
    /// Replace the loaded show (engine keeps outputting the last frame while swapping).
    LoadProject(Box<Project>),
    /// Append or edit fixtures without interrupting the running show.
    PatchFixtures {
        profiles: Vec<crate::FixtureProfile>,
        fixtures: Vec<crate::PatchedFixture>,
    },
    /// Activate a cue in its frame (deactivates the frame's other cue).
    ActivateCue {
        cue: Id,
    },
    ReleaseCue {
        cue: Id,
    },
    /// Momentary flash of a cue at full while held.
    FlashCue {
        cue: Id,
        on: bool,
    },
    SetFrameLevel {
        frame: Id,
        level: f32,
    },
    SetFrameSpeed {
        frame: Id,
        speed: f32,
    },
    CuelistGo {
        cuelist: Id,
    },
    CuelistBack {
        cuelist: Id,
    },
    SetGrandMaster(f32),
    SetBpm(f32),
    TapTempo,
    /// Freeze physical output at the current frame.
    SetFreeze(bool),
    /// Gate mechanical wheel changes after merging cues and manual values.
    SetWheelProtection(bool),
    /// Blackout (output 0 intensity, still refresh DMX).
    SetBlackout(bool),
    /// Enter/leave Blind: programmer edits go to the blind stream only.
    SetBlind(bool),
    /// Programmer: direct attribute values on selected fixtures.
    SetProgrammer {
        fixtures: Vec<Id>,
        attribute: Attribute,
        value: f32,
    },
    SetProgrammerEffects {
        source: PreviewSource,
        effects: Vec<crate::Effect>,
    },
    /// Replace the movement cycle independently of the color cycle.
    SetPositionEffects {
        source: PreviewSource,
        effects: Vec<crate::Effect>,
    },
    ClearProgrammer,
    /// Store a prepared cue independently of live programmer overrides.
    AddCue {
        cue: Box<crate::Cue>,
        frame: Id,
        page: Option<Id>,
    },
    /// Store the programmer into a new or existing cue.
    RecordCue {
        cue: Id,
        name: String,
        frame: Option<Id>,
    },
    Shutdown,
}

/// Which stream a preview shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewSource {
    #[default]
    Live,
    Blind,
}

/// Cheap snapshot published by the engine after each tick that changed
/// something. Consumers must tolerate missing intermediate snapshots.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EngineState {
    pub tick: u64,
    pub active_cues: Vec<Id>,
    /// Per active cue: fade progress 0..=1.
    pub cue_progress: Vec<(Id, f32)>,
    pub frame_levels: Vec<(Id, f32)>,
    pub grand_master: f32,
    pub bpm: f32,
    pub blind: bool,
    pub freeze: bool,
    /// Running effects in each preview, even when consecutive samples match.
    #[serde(default)]
    pub live_effects_running: bool,
    #[serde(default)]
    pub blind_effects_running: bool,
    pub blackout: bool,
    pub output_status: Vec<OutputStatus>,
    /// Max observed tick jitter over the last second, in microseconds.
    pub tick_jitter_us: u32,
    /// Tick slots the engine skipped because it fell behind (total since
    /// start). Output keeps running from the previous frame meanwhile.
    #[serde(default)]
    pub tick_overruns: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputStatus {
    pub universe: u16,
    pub name: String,
    pub connected: bool,
    pub frames_sent: u64,
}

/// Per-fixture resolved state for previews (2D plot and 3D visualizer).
/// Values are normalized; the visualizer converts using the profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FixtureVizState {
    pub fixture: Id,
    pub intensity: f32,
    /// Linear RGB 0..=1 after colour mixing / wheel lookup.
    pub rgb: [f32; 3],
    pub pan: f32,
    pub tilt: f32,
    pub zoom: f32,
    pub gobo: f32,
    /// Strobe rate in Hz, 0 = open.
    pub strobe_hz: f32,
}

/// One frame of preview data, published on both Live and Blind streams.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VizFrame {
    pub source: PreviewSource,
    pub tick: u64,
    /// Engine time in seconds (visualizer uses this for strobe phase).
    pub time: f64,
    pub fixtures: Vec<FixtureVizState>,
}

/// Default localhost UDP port the engine publishes `VizFrame`s on (JSON per
/// datagram, prototype transport). The visualizer process only listens.
pub const VIZ_PORT_LIVE: u16 = 47_801;
pub const VIZ_PORT_BLIND: u16 = 47_802;
