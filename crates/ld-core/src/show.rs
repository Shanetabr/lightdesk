//! Show content: groups, presets, effects, cues, frames, cuelists.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Attribute, Id};

/// Normalized values per fixture per attribute.
pub type Values = BTreeMap<Id, BTreeMap<Attribute, f32>>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: Id,
    pub name: String,
    pub fixtures: Vec<Id>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Waveform {
    Sine,
    Square,
    Triangle,
    SawUp,
    SawDown,
    Random,
}

/// A per-attribute oscillator applied across a set of fixtures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub id: Id,
    pub name: String,
    pub fixtures: Vec<Id>,
    pub attribute: Attribute,
    pub waveform: Waveform,
    /// Optional one-cycle lookup table for hand-edited curves. When present,
    /// these normalized values replace the oscillator and wrap at the seam.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<f32>,
    /// Cycles per second at speed modifier 1.0 (or per beat when `beat_sync`).
    pub rate: f32,
    #[serde(default)]
    pub beat_sync: bool,
    /// Centre value and amplitude, both normalized.
    pub center: f32,
    pub amplitude: f32,
    /// Phase spread across `fixtures` in cycles (0 = all in unison, 1 = full fan).
    pub spread: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub id: Id,
    pub name: String,
    pub values: Values,
    #[serde(default)]
    pub effects: Vec<Effect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FadeCurve {
    #[default]
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    Snap,
}

impl FadeCurve {
    /// Map linear progress t in 0..=1 to curved progress.
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            FadeCurve::Linear => t,
            FadeCurve::EaseIn => t * t,
            FadeCurve::EaseOut => 1.0 - (1.0 - t) * (1.0 - t),
            FadeCurve::EaseInOut => t * t * (3.0 - 2.0 * t),
            FadeCurve::Snap => {
                if t > 0.0 {
                    1.0
                } else {
                    0.0
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timing {
    /// Seconds to hold the starting position at zero cue intensity before fading in.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub move_in_black: f32,
    pub fade_in: f32,
    pub fade_out: f32,
    #[serde(default)]
    pub curve_in: FadeCurve,
    #[serde(default)]
    pub curve_out: FadeCurve,
    /// Hold time before auto-follow in a cuelist (None = manual Go).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow: Option<f32>,
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            move_in_black: 0.0,
            fade_in: 0.5,
            fade_out: 0.5,
            curve_in: FadeCurve::Linear,
            curve_out: FadeCurve::Linear,
            follow: None,
        }
    }
}

/// A cue: a look built from preset references plus ad-hoc values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cue {
    pub id: Id,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<f32>,
    #[serde(default)]
    pub presets: Vec<Id>,
    #[serde(default)]
    pub values: Values,
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub timing: Timing,
    /// 1..=10, 5 = normal. Higher priority wins LTP conflicts.
    #[serde(default = "default_priority")]
    pub priority: u8,
    /// Move While Black: pre-position non-intensity attributes of fixtures
    /// that are dark before this cue fades them up.
    #[serde(default = "default_true")]
    pub move_while_black: bool,
    /// UI colour (sRGB 0..=1), None = automatic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[f32; 3]>,
}

fn default_priority() -> u8 {
    5
}
fn default_true() -> bool {
    true
}

/// A frame groups cue buttons; at most one cue per frame is active
/// (like the reference app's Live-view frames). Maps to one X-Touch strip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub id: Id,
    pub name: String,
    pub cues: Vec<Id>,
    /// Frame submaster level 0..=1.
    #[serde(default = "one")]
    pub level: f32,
    /// Speed multiplier applied to effects of cues in this frame.
    #[serde(default = "one")]
    pub speed: f32,
}

fn one() -> f32 {
    1.0
}

/// A sequential list of cues with Go/Back (for song arrangements).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cuelist {
    pub id: Id,
    pub name: String,
    pub cues: Vec<Id>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LivePage {
    pub id: Id,
    pub name: String,
    pub frames: Vec<Id>,
}
