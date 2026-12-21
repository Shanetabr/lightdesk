//! Optional Behringer X-Touch support on its own thread: surface events are
//! mapped to engine commands and engine state is mirrored back as motor
//! fader / LED / scribble feedback. The thread blocks on the event channel
//! with a timeout (no busy wait) and pokes the UI to repaint after input.

use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{select, unbounded, Receiver, Sender};
use eframe::egui;
use ld_engine::EngineHandle;
use ld_midi::{Feedback, MidiSurface, SurfaceMapper};

/// Port name substring we look for.
pub const SURFACE_NAME: &str = "X-Touch";
/// Feedback refresh period when no surface events arrive.
const FEEDBACK_PERIOD: Duration = Duration::from_millis(33);

pub struct MidiWorker {
    stop: Option<Sender<()>>,
    handle: Option<JoinHandle<()>>,
    status_rx: Receiver<String>,
    pub status: String,
}

/// True if any MIDI input port name contains `needle` (case insensitive).
pub fn port_matches(ports: &[String], needle: &str) -> bool {
    let n = needle.to_lowercase();
    ports.iter().any(|p| p.to_lowercase().contains(&n))
}

impl MidiWorker {
    /// Start the worker if an X-Touch input exists; otherwise return a
    /// worker that only reports why it is idle.
    pub fn start(engine: Arc<EngineHandle>, ctx: egui::Context) -> MidiWorker {
        let (status_tx, status_rx) = unbounded::<String>();
        let idle = |status: String| MidiWorker {
            stop: None,
            handle: None,
            status_rx: unbounded().1,
            status,
        };
        match ld_midi::list_ports() {
            Ok(ports) if port_matches(&ports.inputs, SURFACE_NAME) => {}
            Ok(_) => return idle("No X-Touch".into()),
            Err(e) => return idle(format!("MIDI unavailable: {e}")),
        }
        let (stop_tx, stop_rx) = crossbeam_channel::bounded::<()>(1);
        let handle = std::thread::Builder::new()
            .name("ld-ui-midi".into())
            .spawn(move || run(engine, ctx, stop_rx, status_tx));
        match handle {
            Ok(h) => MidiWorker {
                stop: Some(stop_tx),
                handle: Some(h),
                status_rx,
                status: "X-Touch: connecting".into(),
            },
            Err(e) => idle(format!("MIDI thread failed: {e}")),
        }
    }

    /// Pull status updates from the worker. Returns true if it changed.
    pub fn poll_status(&mut self) -> bool {
        let mut changed = false;
        while let Ok(s) = self.status_rx.try_recv() {
            self.status = s;
            changed = true;
        }
        changed
    }

    pub fn stop(&mut self) {
        self.stop.take(); // disconnecting wakes the thread
        if let Some(h) = self.handle.take() {
            if h.join().is_err() {
                log::error!("MIDI thread panicked");
            }
        }
    }
}

impl Drop for MidiWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(engine: Arc<EngineHandle>, ctx: egui::Context, stop: Receiver<()>, status: Sender<String>) {
    let mut surface = match MidiSurface::connect(SURFACE_NAME) {
        Ok(s) => s,
        Err(e) => {
            let _ = status.send(format!("X-Touch: {e}"));
            ctx.request_repaint();
            return;
        }
    };
    let _ = status.send(format!("X-Touch: {}", surface.input_name));
    ctx.request_repaint();

    let mut mapper = SurfaceMapper::new();
    let mut feedback = Feedback::new();
    let mut project = engine.project();
    let events = surface.events().clone();
    loop {
        let latest = engine.project();
        if !Arc::ptr_eq(&latest, &project) {
            if latest.name != project.name {
                mapper.clear_speeds();
            }
            project = latest;
        }
        select! {
            recv(stop) -> _ => break,
            recv(events) -> ev => match ev {
                Ok(ev) => {
                    feedback.observe(&ev);
                    let state = engine.state();
                    for cmd in mapper.map(ev, &project, &state) {
                        engine.send(cmd);
                    }
                    ctx.request_repaint();
                }
                Err(_) => {
                    let _ = status.send("X-Touch disconnected".into());
                    ctx.request_repaint();
                    break;
                }
            },
            default(FEEDBACK_PERIOD) => {}
        }
        if surface.has_output() {
            let msgs = feedback.build(&engine.state(), &project, &mapper, Instant::now());
            if !msgs.is_empty() {
                if let Err(e) = surface.send_all(&msgs) {
                    log::warn!("X-Touch feedback failed: {e}");
                    feedback.reset();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_match_is_case_insensitive() {
        let ports = vec!["IAC Bus 1".to_string(), "X-TOUCH INT".to_string()];
        assert!(port_matches(&ports, SURFACE_NAME));
        assert!(!port_matches(&ports[..1], SURFACE_NAME));
        assert!(!port_matches(&[], SURFACE_NAME));
    }
}
