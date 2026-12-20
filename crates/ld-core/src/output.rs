//! The DMX output contract. Implemented in ld-dmx, driven by ld-engine.

use crate::Universe;

#[derive(Debug, thiserror::Error)]
pub enum OutputError {
    #[error("device not found: {0}")]
    NotFound(String),
    #[error("device disconnected")]
    Disconnected,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

/// A sink for one DMX universe. `send` is called from the dedicated DMX
/// output thread at the engine refresh rate (~44 Hz). It must not block for
/// long; implementations should return `Disconnected` and let the caller
/// retry `reconnect` rather than spin.
pub trait DmxOutput: Send {
    fn name(&self) -> String;
    fn send(&mut self, data: &Universe) -> Result<(), OutputError>;
    fn reconnect(&mut self) -> Result<(), OutputError> {
        Ok(())
    }
}

/// An output that discards data. Useful for tests and "No output" mode.
#[derive(Debug, Default)]
pub struct NullOutput {
    pub frames_sent: u64,
}

impl DmxOutput for NullOutput {
    fn name(&self) -> String {
        "No output".into()
    }
    fn send(&mut self, _data: &Universe) -> Result<(), OutputError> {
        self.frames_sent += 1;
        Ok(())
    }
}
