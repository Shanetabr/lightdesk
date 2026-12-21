//! Real-time lighting engine. PUBLIC API IS A CONTRACT used by ld-ui and
//! ld-midi: keep these signatures (you may add, not change).
//!
//! Threads:
//! - one compute thread ticking at `EngineConfig::tick_hz` (44 Hz default)
//!   on a deadline schedule: drain commands, run `core::Core::tick`, publish;
//! - one output thread per `DmxOutput`, refreshing at the same rate from a
//!   non-blocking hand-off slot and retrying `reconnect` at most once a second.
//!
//! Both run at real-time priority and wait on high-resolution OS timers
//! (see `timing`). If the compute thread falls behind it skips the missed
//! slots (counted in `EngineState::tick_overruns`) instead of bursting.
//!
//! Readers (`state`, `viz`, `dmx`, `project`) only ever take a short lock to
//! clone an `Arc` or copy 512 bytes; the engine never waits for them.

mod attr;
pub mod core;
mod effects;
mod output;
mod patch;
mod runtime;
mod slot;
pub mod timing;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use ld_core::{Command, DmxOutput, EngineState, PreviewSource, Project, VizFrame};

pub use effects::wave;
use output::{OutputShared, OutputWorker, UniverseSlot};
use runtime::{Msg, Runtime, Shared};

/// Engine timing configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EngineConfig {
    /// Tick and DMX refresh rate in Hz (clamped to 1..=1000).
    pub tick_hz: f32,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self { tick_hz: 44.0 }
    }
}

/// A cloneable, non-blocking command sender (e.g. for the MIDI thread).
#[derive(Clone)]
pub struct CommandSender {
    tx: Sender<Msg>,
}

impl CommandSender {
    pub fn send(&self, cmd: Command) {
        // If the engine is gone there is nobody to apply it to.
        let _ = self.tx.send((Instant::now(), cmd));
    }
}

pub struct EngineHandle {
    tx: Sender<Msg>,
    shared: Arc<Shared>,
    compute: Option<JoinHandle<()>>,
    outputs: Vec<JoinHandle<()>>,
    stop_outputs: Option<Sender<()>>,
    /// 1 ms system timer resolution for the engine's lifetime (Windows).
    /// Dropped after `stop` has joined the threads.
    _timer_res: timing::TimerResolution,
}

impl EngineHandle {
    /// Start the engine threads. `outputs` pairs a 0-based universe index
    /// with its sink. Returns immediately; DMX output starts at once.
    pub fn start(outputs: Vec<(u16, Box<dyn DmxOutput>)>) -> EngineHandle {
        Self::start_with_config(outputs, EngineConfig::default())
    }

    /// Like `start`, with explicit timing configuration. If the OS refuses
    /// to create a thread the error is logged and the handle is inert
    /// (commands are ignored, readers return defaults).
    pub fn start_with_config(
        outputs: Vec<(u16, Box<dyn DmxOutput>)>,
        config: EngineConfig,
    ) -> EngineHandle {
        let hz = if config.tick_hz.is_finite() {
            config.tick_hz.clamp(1.0, 1000.0)
        } else {
            44.0
        };
        let period = Duration::from_secs_f64(1.0 / hz as f64);
        let timer_res = timing::TimerResolution::request();
        let (tx, rx) = crossbeam_channel::unbounded::<Msg>();
        let (stop_tx, stop_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = Arc::new(Shared::new());

        let mut universes: Vec<u16> = outputs.iter().map(|(u, _)| *u).collect();
        universes.sort_unstable();
        universes.dedup();
        let uslots: Vec<(u16, Arc<UniverseSlot>)> = universes
            .iter()
            .map(|u| (*u, Arc::new(UniverseSlot::new())))
            .collect();

        let mut statuses = Vec::with_capacity(outputs.len());
        let mut output_threads = Vec::with_capacity(outputs.len());
        for (universe, out) in outputs {
            let Some(slot) = uslots
                .iter()
                .find(|(u, _)| *u == universe)
                .map(|(_, s)| Arc::clone(s))
            else {
                continue;
            };
            let status = Arc::new(OutputShared {
                universe,
                name: out.name(),
                connected: AtomicBool::new(true),
                frames_sent: AtomicU64::new(0),
            });
            statuses.push(Arc::clone(&status));
            let worker = OutputWorker {
                out,
                slot,
                status,
                period,
            };
            let stop = stop_rx.clone();
            match std::thread::Builder::new()
                .name(format!("ld-dmx-out-u{universe}"))
                .spawn(move || worker.run(stop))
            {
                Ok(h) => output_threads.push(h),
                Err(e) => {
                    log::error!("could not start DMX output thread for universe {universe}: {e}")
                }
            }
        }

        let rt = Runtime {
            core: core::Core::new(Project::new("Untitled"), &universes),
            rx,
            shared: Arc::clone(&shared),
            slots: uslots,
            statuses,
            period,
        };
        let compute = match std::thread::Builder::new()
            .name("ld-engine".into())
            .spawn(move || rt.run())
        {
            Ok(h) => Some(h),
            Err(e) => {
                log::error!("could not start engine thread: {e}");
                None
            }
        };
        EngineHandle {
            tx,
            shared,
            compute,
            outputs: output_threads,
            stop_outputs: Some(stop_tx),
            _timer_res: timer_res,
        }
    }

    /// Non-blocking. Commands are applied on the next engine tick.
    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send((Instant::now(), cmd));
    }

    /// A cloneable sender for other threads (MIDI, IPC).
    pub fn command_sender(&self) -> CommandSender {
        CommandSender {
            tx: self.tx.clone(),
        }
    }

    /// Latest published state snapshot (cheap clone).
    pub fn state(&self) -> EngineState {
        (*self.shared.state.get()).clone()
    }

    /// Latest preview frame for a source (None before the first tick).
    pub fn viz(&self, source: PreviewSource) -> Option<VizFrame> {
        let slot = match source {
            PreviewSource::Live => &self.shared.viz_live,
            PreviewSource::Blind => &self.shared.viz_blind,
        };
        (*slot.get()).clone()
    }

    /// Latest raw DMX for a universe (for the DMX monitor).
    pub fn dmx(&self, universe: u16) -> Option<[u8; 512]> {
        let g = match self.shared.dmx.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        g.iter().find(|(u, _)| *u == universe).map(|(_, d)| *d)
    }

    /// The engine's copy of the project (reflects RecordCue, frame levels
    /// at the time of the last structural change). Cheap Arc clone.
    pub fn project(&self) -> Arc<Project> {
        self.shared.project.get()
    }

    /// Enable/disable publishing VizFrames as JSON datagrams to
    /// `ld_core::VIZ_PORT_LIVE` / `VIZ_PORT_BLIND` on localhost. Off by
    /// default: no socket exists and no serialization happens while off.
    pub fn set_viz_publishing(&self, enabled: bool) {
        self.shared.viz_udp.store(enabled, Ordering::Relaxed);
    }

    pub fn viz_publishing(&self) -> bool {
        self.shared.viz_udp.load(Ordering::Relaxed)
    }

    /// Stop threads and join. Outputs send a final frame first.
    pub fn shutdown(self) {}

    fn stop(&mut self) {
        let _ = self.tx.send((Instant::now(), Command::Shutdown));
        if let Some(h) = self.compute.take() {
            if h.join().is_err() {
                log::error!("engine thread panicked");
            }
        }
        // Disconnecting the stop channel stops every output thread within
        // one refresh period (at most 50 ms).
        self.stop_outputs.take();
        for h in self.outputs.drain(..) {
            if h.join().is_err() {
                log::error!("DMX output thread panicked");
            }
        }
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.stop();
    }
}
