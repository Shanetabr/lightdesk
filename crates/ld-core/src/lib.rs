//! Shared data model and cross-crate contracts for LightDesk.
//!
//! Everything other crates agree on lives here: fixture profiles, patch,
//! presets, cues, the project file, the DMX output trait, and the engine
//! command/state API used by the UI, MIDI and visualizer.
//!
//! Rules: no I/O, no threads, no heavy deps. Plain serde types only.

pub mod api;
pub mod chorus;
pub mod color;
pub mod fixture;
pub mod output;
pub mod project;
pub mod show;

pub use api::*;
pub use fixture::*;
pub use output::*;
pub use project::*;
pub use show::*;

/// Number of channels in one DMX universe.
pub const UNIVERSE_SIZE: usize = 512;

/// One universe of DMX levels (index 0 = channel 1).
pub type Universe = [u8; UNIVERSE_SIZE];

/// Stable identifier used for fixtures, presets, cues, frames, etc.
pub type Id = uuid::Uuid;

pub fn new_id() -> Id {
    uuid::Uuid::new_v4()
}
