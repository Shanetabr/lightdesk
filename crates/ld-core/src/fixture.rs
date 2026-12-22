//! Fixture profiles: a capability-based model (modelled after the capability
//! taxonomy observed in the reference app, see docs/lightkey-reference.md).

use serde::{Deserialize, Serialize};

use crate::Id;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FixtureKind {
    Par,
    MovingHead,
    Wash,
    Spot,
    Beam,
    Bar,
    Strobe,
    Blinder,
    Fog,
    Dimmer,
    Other,
}

/// A logical, normalized property the engine and UI reason about.
/// Values are always 0.0..=1.0 at this level; capabilities map them to DMX.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Attribute {
    Intensity,
    Red,
    Green,
    Blue,
    White,
    Amber,
    Uv,
    Cyan,
    Magenta,
    Yellow,
    ColorWheel,
    Cto,
    Pan,
    Tilt,
    PanTiltSpeed,
    Zoom,
    Focus,
    Iris,
    Frost,
    Gobo,
    GoboRotation,
    Prism,
    PrismRotation,
    Shutter,
    Fog,
    Control,
    /// Pattern selector for a second, rotating wheel, separate from its motor.
    RotatingGobo,
}

impl Attribute {
    /// Intensity-like attributes merge HTP (highest takes precedence);
    /// everything else merges LTP (latest takes precedence).
    pub fn is_htp(self) -> bool {
        matches!(self, Attribute::Intensity)
    }

    /// Attributes that may be pre-positioned by Move While Black.
    pub fn is_mwb_eligible(self) -> bool {
        !matches!(
            self,
            Attribute::Intensity | Attribute::Shutter | Attribute::Fog
        )
    }
}

/// A named sub-range of a channel (e.g. a colour-wheel slot or strobe range).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Range {
    pub from: u8,
    pub to: u8,
    pub label: String,
    /// Optional display colour for colour-wheel slots, sRGB 0..=1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[f32; 3]>,
}

/// One DMX channel within a mode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub attribute: Attribute,
    /// 0-based offset of the coarse byte from the fixture's start address.
    pub offset: u16,
    /// Offset of the fine byte for 16-bit attributes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fine_offset: Option<u16>,
    /// Default normalized value (e.g. shutter open, pan centre).
    #[serde(default)]
    pub default: f32,
    /// Named ranges for stepped attributes (wheels, shutter, gobo).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ranges: Vec<Range>,
}

/// A DMX personality / mode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mode {
    pub name: String,
    pub footprint: u16,
    pub channels: Vec<Channel>,
}

/// Physical characteristics used by the visualizer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Physical {
    /// Total pan range in degrees (e.g. 540).
    pub pan_range: f32,
    /// Total tilt range in degrees (e.g. 270).
    pub tilt_range: f32,
    /// Beam angle in degrees at zoom = 0 and zoom = 1.
    pub beam_angle_min: f32,
    pub beam_angle_max: f32,
}

impl Default for Physical {
    fn default() -> Self {
        Self {
            pan_range: 540.0,
            tilt_range: 270.0,
            beam_angle_min: 25.0,
            beam_angle_max: 25.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FixtureProfile {
    pub id: Id,
    pub manufacturer: String,
    pub model: String,
    pub kind: FixtureKind,
    pub modes: Vec<Mode>,
    #[serde(default)]
    pub physical: Physical,
}

impl FixtureProfile {
    pub fn mode(&self, name: &str) -> Option<&Mode> {
        self.modes.iter().find(|m| m.name == name)
    }
}

/// A fixture placed in the show: profile + mode + DMX address + stage position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatchedFixture {
    pub id: Id,
    /// Short operator label, e.g. "MH1".
    pub name: String,
    pub profile: Id,
    pub mode: String,
    /// 0-based universe index.
    pub universe: u16,
    /// 1-based start address (1..=512).
    pub address: u16,
    /// Stage position in metres (x right, y up, z towards audience). The
    /// stage floor is y = 0, centred on x = 0, with the back wall at z = 0
    /// and the downstage edge at z = `Stage::size[1]` (depth).
    pub position: [f32; 3],
    /// Mounting rotation in degrees (yaw, pitch, roll). Zero is a fixture
    /// hanging with its beam straight down; positive pitch swings the beam
    /// towards the audience (+z), positive yaw turns counter-clockwise seen
    /// from above. Applied yaw, then pitch, then roll.
    pub rotation: [f32; 3],
    /// Pan/tilt inversion flags.
    #[serde(default)]
    pub invert_pan: bool,
    #[serde(default)]
    pub invert_tilt: bool,
}
