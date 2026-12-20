//! DMX output implementations of `ld_core::DmxOutput`.
//! - `artnet`, `sacn`: network outputs (easy tier)
//! - `enttec`: USB-DMX (Enttec USB Pro + Open DMX/FTDI) (medium tier)
pub mod artnet;
pub mod sacn;
pub mod enttec;
