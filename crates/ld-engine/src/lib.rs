//! Real-time lighting engine. PUBLIC API IS A CONTRACT used by ld-ui and
//! ld-midi: keep these signatures (you may add, not change).
use ld_core::{Command, DmxOutput, EngineState, PreviewSource, VizFrame};

pub struct EngineHandle {
    _private: (),
}

impl EngineHandle {
    /// Start the engine threads. `outputs` pairs a 0-based universe index
    /// with its sink. Returns immediately; DMX output starts at once.
    pub fn start(outputs: Vec<(u16, Box<dyn DmxOutput>)>) -> EngineHandle {
        let _ = outputs;
        todo!()
    }
    /// Non-blocking. Commands are applied on the next engine tick.
    pub fn send(&self, cmd: Command) {
        let _ = cmd;
        todo!()
    }
    /// Latest published state snapshot (cheap clone).
    pub fn state(&self) -> EngineState {
        todo!()
    }
    /// Latest preview frame for a source (None before the first tick).
    pub fn viz(&self, source: PreviewSource) -> Option<VizFrame> {
        let _ = source;
        todo!()
    }
    /// Latest raw DMX for a universe (for the DMX monitor).
    pub fn dmx(&self, universe: u16) -> Option<[u8; 512]> {
        let _ = universe;
        todo!()
    }
    /// Stop threads and join. Outputs send a final frame first.
    pub fn shutdown(self) {}
}
