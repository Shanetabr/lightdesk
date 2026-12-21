//! The project file: everything needed to move a show between machines.

use serde::{Deserialize, Serialize};

use crate::{Cue, Cuelist, FixtureProfile, Frame, Group, Id, LivePage, PatchedFixture, Preset};

/// Current on-disk schema version. Bump on breaking change and add a migration
/// in ld-persist.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub schema_version: u32,
    pub name: String,
    /// Profiles are embedded so a project opens on any machine.
    pub profiles: Vec<FixtureProfile>,
    pub fixtures: Vec<PatchedFixture>,
    pub groups: Vec<Group>,
    pub presets: Vec<Preset>,
    pub cues: Vec<Cue>,
    pub frames: Vec<Frame>,
    pub cuelists: Vec<Cuelist>,
    pub pages: Vec<LivePage>,
    pub stage: Stage,
    pub outputs: Vec<OutputConfig>,
    #[serde(default)]
    pub cameras: Vec<SavedCamera>,
}

impl Project {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            name: name.into(),
            profiles: vec![],
            fixtures: vec![],
            groups: vec![],
            presets: vec![],
            cues: vec![],
            frames: vec![],
            cuelists: vec![],
            pages: vec![],
            stage: Stage::default(),
            outputs: vec![],
            cameras: vec![],
        }
    }

    pub fn profile(&self, id: Id) -> Option<&FixtureProfile> {
        self.profiles.iter().find(|p| p.id == id)
    }
    pub fn fixture(&self, id: Id) -> Option<&PatchedFixture> {
        self.fixtures.iter().find(|f| f.id == id)
    }
    pub fn cue(&self, id: Id) -> Option<&Cue> {
        self.cues.iter().find(|c| c.id == id)
    }
    pub fn preset(&self, id: Id) -> Option<&Preset> {
        self.presets.iter().find(|p| p.id == id)
    }
    pub fn frame(&self, id: Id) -> Option<&Frame> {
        self.frames.iter().find(|f| f.id == id)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stage {
    /// Width, depth, height in metres. The floor spans x = -width/2..width/2
    /// and z = 0 (back wall)..depth (downstage edge); see
    /// `PatchedFixture::position`.
    pub size: [f32; 3],
    pub trusses: Vec<Truss>,
}

impl Default for Stage {
    fn default() -> Self {
        Self {
            size: [12.0, 8.0, 6.0],
            trusses: vec![],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Truss {
    pub id: Id,
    pub name: String,
    /// Straight truss from `start` to `end` (metres).
    pub start: [f32; 3],
    pub end: [f32; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedCamera {
    pub name: String,
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub fov_deg: f32,
}

/// Where a universe goes. Devices are identified portably (serial / VID:PID),
/// never by OS port path, so projects move between macOS and Windows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutputConfig {
    ArtNet {
        universe: u16,
        target: String,
        net_universe: u16,
    },
    Sacn {
        universe: u16,
        sacn_universe: u16,
        #[serde(default)]
        unicast: Option<String>,
    },
    EnttecUsbPro {
        universe: u16,
        serial_number: Option<String>,
    },
    OpenDmx {
        universe: u16,
        serial_number: Option<String>,
    },
}

impl OutputConfig {
    pub fn universe(&self) -> u16 {
        match self {
            OutputConfig::ArtNet { universe, .. }
            | OutputConfig::Sacn { universe, .. }
            | OutputConfig::EnttecUsbPro { universe, .. }
            | OutputConfig::OpenDmx { universe, .. } => *universe,
        }
    }
}
