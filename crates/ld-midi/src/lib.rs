//! Behringer X-Touch (Mackie Control) surface support and generic MIDI learn.
//!
//! - [`protocol`]: pure decode/encode of MCU messages
//! - [`mapping`]: surface events -> engine commands
//! - [`feedback`]: engine state -> diffed, rate-limited surface output
//! - [`learn`]: generic MIDI learn bindings
//! - [`io`]: thin midir wrapper

pub mod feedback;
pub mod io;
pub mod learn;
pub mod mapping;
pub mod protocol;

pub use feedback::Feedback;
pub use io::{list_ports, MidiError, MidiSurface, PortList};
pub use learn::{Binding, CommandTemplate, MidiLearn, Trigger};
pub use mapping::SurfaceMapper;
pub use protocol::{ButtonKind, Led, RingMode, ScribbleColor, SurfaceEvent, Transport};
