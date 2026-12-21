//! DMX output threads: one per interface so a slow or unplugged device can
//! never stall another universe or the compute thread.
//!
//! The compute thread hands finished universes over through a per-universe
//! `UniverseSlot` (a 512-byte copy under a mutex). Both sides only ever
//! `try_lock` it; if the lock is momentarily taken the output thread resends
//! its previous frame, and the compute thread publishes on the next tick.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, TryRecvError};
use ld_core::{DmxOutput, Universe, UNIVERSE_SIZE};

/// Hand-off buffer for one universe.
pub struct UniverseSlot {
    data: Mutex<Universe>,
}

impl UniverseSlot {
    pub fn new() -> Self {
        Self {
            data: Mutex::new([0u8; UNIVERSE_SIZE]),
        }
    }

    /// Non-blocking write. Returns false if the reader holds the lock.
    pub fn try_write(&self, src: &Universe) -> bool {
        match self.data.try_lock() {
            Ok(mut g) => {
                g.copy_from_slice(src);
                true
            }
            Err(TryLockError::Poisoned(p)) => {
                p.into_inner().copy_from_slice(src);
                true
            }
            Err(TryLockError::WouldBlock) => false,
        }
    }

    /// Non-blocking read into `dst`. Returns false (dst untouched) on contention.
    pub fn try_read(&self, dst: &mut Universe) -> bool {
        match self.data.try_lock() {
            Ok(g) => {
                dst.copy_from_slice(&g[..]);
                true
            }
            Err(TryLockError::Poisoned(p)) => {
                dst.copy_from_slice(&p.into_inner()[..]);
                true
            }
            Err(TryLockError::WouldBlock) => false,
        }
    }
}

impl Default for UniverseSlot {
    fn default() -> Self {
        Self::new()
    }
}

/// Status shared between an output thread and the engine.
pub struct OutputShared {
    pub universe: u16,
    pub name: String,
    pub connected: AtomicBool,
    pub frames_sent: AtomicU64,
}

/// Minimum time between reconnect attempts on a disconnected device.
pub const RECONNECT_INTERVAL: Duration = Duration::from_secs(1);

/// Longest an output thread sleeps before checking for shutdown.
const STOP_POLL: Duration = Duration::from_millis(50);

pub struct OutputWorker {
    pub out: Box<dyn DmxOutput>,
    pub slot: Arc<UniverseSlot>,
    pub status: Arc<OutputShared>,
    pub period: Duration,
}

impl OutputWorker {
    /// Runs until `stop` is disconnected or receives a message, then sends
    /// one final frame.
    pub fn run(mut self, stop: Receiver<()>) {
        let _rt = crate::timing::promote_realtime_thread(self.period);
        let mut buf = [0u8; UNIVERSE_SIZE];
        let mut last_attempt: Option<Instant> = None;
        let mut next = Instant::now();
        'run: loop {
            self.slot.try_read(&mut buf);
            self.send_or_reconnect(&buf, &mut last_attempt);
            next = crate::runtime::next_deadline(next, self.period, Instant::now()).0;
            // Wait on the precise timer, checking for stop at least every
            // STOP_POLL so shutdown stays prompt even at low refresh rates.
            loop {
                if !matches!(stop.try_recv(), Err(TryRecvError::Empty)) {
                    break 'run;
                }
                let now = Instant::now();
                if now >= next {
                    break;
                }
                crate::timing::sleep_until(next.min(now + STOP_POLL));
            }
        }
        self.slot.try_read(&mut buf);
        if self.status.connected.load(Ordering::Relaxed) {
            self.send_or_reconnect(&buf, &mut last_attempt);
        }
    }

    fn send_or_reconnect(&mut self, buf: &Universe, last_attempt: &mut Option<Instant>) {
        if !self.status.connected.load(Ordering::Relaxed) {
            let due = !matches!(last_attempt, Some(t) if t.elapsed() < RECONNECT_INTERVAL);
            if !due {
                return;
            }
            *last_attempt = Some(Instant::now());
            match self.out.reconnect() {
                Ok(()) => {
                    log::info!(
                        "output {} (universe {}) reconnected",
                        self.status.name,
                        self.status.universe
                    );
                    self.status.connected.store(true, Ordering::Relaxed);
                }
                Err(e) => {
                    log::debug!("output {} reconnect failed: {e}", self.status.name);
                    return;
                }
            }
        }
        match self.out.send(buf) {
            Ok(()) => {
                self.status.frames_sent.fetch_add(1, Ordering::Relaxed);
            }
            Err(e) => {
                log::warn!(
                    "output {} (universe {}) failed: {e}",
                    self.status.name,
                    self.status.universe
                );
                self.status.connected.store(false, Ordering::Relaxed);
                *last_attempt = Some(Instant::now());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ld_core::OutputError;
    use std::sync::atomic::AtomicU32;

    struct Flaky {
        fail_sends: Arc<AtomicBool>,
        reconnects: Arc<AtomicU32>,
        reconnect_ok: Arc<AtomicBool>,
    }

    impl DmxOutput for Flaky {
        fn name(&self) -> String {
            "flaky".into()
        }
        fn send(&mut self, _d: &Universe) -> Result<(), OutputError> {
            if self.fail_sends.load(Ordering::Relaxed) {
                Err(OutputError::Disconnected)
            } else {
                Ok(())
            }
        }
        fn reconnect(&mut self) -> Result<(), OutputError> {
            self.reconnects.fetch_add(1, Ordering::Relaxed);
            if self.reconnect_ok.load(Ordering::Relaxed) {
                Ok(())
            } else {
                Err(OutputError::Disconnected)
            }
        }
    }

    #[test]
    fn slot_roundtrip() {
        let s = UniverseSlot::new();
        let mut u = [0u8; UNIVERSE_SIZE];
        u[3] = 9;
        assert!(s.try_write(&u));
        let mut d = [0u8; UNIVERSE_SIZE];
        assert!(s.try_read(&mut d));
        assert_eq!(d[3], 9);
        let g = s.data.lock().unwrap();
        assert!(!s.try_write(&u));
        assert!(!s.try_read(&mut d));
        drop(g);
    }

    #[test]
    fn reconnect_is_rate_limited() {
        let fail = Arc::new(AtomicBool::new(true));
        let reconnects = Arc::new(AtomicU32::new(0));
        let ok = Arc::new(AtomicBool::new(false));
        let status = Arc::new(OutputShared {
            universe: 0,
            name: "flaky".into(),
            connected: AtomicBool::new(true),
            frames_sent: AtomicU64::new(0),
        });
        let mut w = OutputWorker {
            out: Box::new(Flaky {
                fail_sends: fail.clone(),
                reconnects: reconnects.clone(),
                reconnect_ok: ok.clone(),
            }),
            slot: Arc::new(UniverseSlot::new()),
            status: status.clone(),
            period: Duration::from_millis(1),
        };
        let buf = [0u8; UNIVERSE_SIZE];
        let mut last = None;
        w.send_or_reconnect(&buf, &mut last);
        assert!(!status.connected.load(Ordering::Relaxed));
        for _ in 0..100 {
            w.send_or_reconnect(&buf, &mut last);
        }
        assert_eq!(
            reconnects.load(Ordering::Relaxed),
            0,
            "no retry within the first second"
        );
        // Pretend the last attempt was more than a second ago.
        last = Some(Instant::now() - Duration::from_millis(1100));
        ok.store(true, Ordering::Relaxed);
        fail.store(false, Ordering::Relaxed);
        w.send_or_reconnect(&buf, &mut last);
        assert_eq!(reconnects.load(Ordering::Relaxed), 1);
        assert!(status.connected.load(Ordering::Relaxed));
        assert_eq!(status.frames_sent.load(Ordering::Relaxed), 1);
    }
}
