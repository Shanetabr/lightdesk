//! Project persistence: atomic `.ldshow` load/save, schema migration,
//! debounced autosave and output device re-matching.

mod autosave;
mod devices;
mod file;

pub use autosave::Autosaver;
pub use devices::{match_outputs, DeviceInfo, DeviceKind, MatchBy, OutputMatch};
pub use file::{load, migrate, save, PersistError, FILE_EXTENSION};
