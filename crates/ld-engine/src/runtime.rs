//! The compute thread: deadline-scheduled ticks, command draining and
//! publication of state, previews and DMX.

use std::net::{Ipv4Addr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, TryRecvError};
use ld_core::{
    Command, EngineState, OutputStatus, PreviewSource, Project, Universe, VizFrame, VIZ_PORT_BLIND,
    VIZ_PORT_LIVE,
};

use crate::core::Core;
use crate::output::{OutputShared, UniverseSlot};
use crate::slot::{Publisher, Slot};

/// Everything readers can see. No reader can block the engine: the engine
/// only ever `try_lock`s these.
pub struct Shared {
    pub state: Arc<Slot<EngineState>>,
    pub viz_live: Arc<Slot<Option<VizFrame>>>,
    pub viz_blind: Arc<Slot<Option<VizFrame>>>,
    pub project: Slot<Project>,
    pub dmx: Mutex<Vec<(u16, Universe)>>,
    pub viz_udp: AtomicBool,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Slot::new(EngineState::default())),
            viz_live: Arc::new(Slot::new(None)),
            viz_blind: Arc::new(Slot::new(None)),
            project: Slot::new(Project::new("Untitled")),
            dmx: Mutex::new(Vec::new()),
            viz_udp: AtomicBool::new(false),
        }
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self::new()
    }
}

/// Message on the command channel: the time it was sent plus the command.
pub type Msg = (Instant, Command);

/// Tracks the max |actual - deadline| over a rolling ~1 s window.
#[derive(Debug)]
pub struct Jitter {
    window_start: Instant,
    cur_max: u32,
    prev_max: u32,
}

impl Jitter {
    pub fn new(now: Instant) -> Self {
        Self {
            window_start: now,
            cur_max: 0,
            prev_max: 0,
        }
    }

    pub fn record(&mut self, deadline: Instant, actual: Instant) {
        let d = if actual >= deadline {
            actual - deadline
        } else {
            deadline - actual
        };
        let us = d.as_micros().min(u32::MAX as u128) as u32;
        if actual.saturating_duration_since(self.window_start) >= Duration::from_secs(1) {
            self.prev_max = self.cur_max;
            self.cur_max = 0;
            self.window_start = actual;
        }
        self.cur_max = self.cur_max.max(us);
    }

    pub fn max_us(&self) -> u32 {
        self.cur_max.max(self.prev_max)
    }
}

struct UdpViz {
    sock: Option<UdpSocket>,
    buf: Vec<u8>,
    warned: bool,
}

impl UdpViz {
    fn send(&mut self, frame: &VizFrame, port: u16) {
        if self.sock.is_none() {
            match UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)) {
                Ok(s) => {
                    if let Err(e) = s.set_nonblocking(true) {
                        log::warn!("viz socket: {e}");
                        return;
                    }
                    self.sock = Some(s);
                }
                Err(e) => {
                    if !self.warned {
                        log::warn!("viz socket bind failed: {e}");
                        self.warned = true;
                    }
                    return;
                }
            }
        }
        self.buf.clear();
        if serde_json::to_writer(&mut self.buf, frame).is_err() {
            return;
        }
        if self.buf.len() > 65_000 {
            if !self.warned {
                log::warn!(
                    "viz frame too large for one datagram ({} bytes), skipped",
                    self.buf.len()
                );
                self.warned = true;
            }
            return;
        }
        if let Some(s) = &self.sock {
            // Nobody listening / buffer full is fine: previews are lossy.
            let _ = s.send_to(&self.buf, (Ipv4Addr::LOCALHOST, port));
        }
    }
}

pub struct Runtime {
    pub core: Core,
    pub rx: Receiver<Msg>,
    pub shared: Arc<Shared>,
    /// (universe, slot) per output thread.
    pub slots: Vec<(u16, Arc<UniverseSlot>)>,
    pub statuses: Vec<Arc<OutputShared>>,
    pub period: Duration,
}

impl Runtime {
    pub fn run(self) {
        let Runtime {
            mut core,
            rx,
            shared,
            slots,
            statuses,
            period,
        } = self;
        let _rt = crate::timing::promote_realtime_thread(period);
        let t0 = Instant::now();
        let secs = |i: Instant| i.saturating_duration_since(t0).as_secs_f64();
        let mut pub_state = Publisher::new(Arc::clone(&shared.state));
        let mut pub_live = Publisher::new(Arc::clone(&shared.viz_live));
        let mut pub_blind = Publisher::new(Arc::clone(&shared.viz_blind));
        let mut udp = UdpViz {
            sock: None,
            buf: Vec::with_capacity(16 * 1024),
            warned: false,
        };
        let mut udp_frame = VizFrame {
            source: PreviewSource::Live,
            tick: 0,
            time: 0.0,
            fixtures: Vec::new(),
        };
        let mut jitter = Jitter::new(t0);
        let mut published_rev = 0u64;
        let mut slot_src: Vec<Option<usize>> = vec![];
        let mut slot_rev = u64::MAX;
        let mut next = t0;
        let mut overruns = 0u64;

        loop {
            let woke = Instant::now();
            jitter.record(next, woke);
            let now_s = secs(woke);

            let mut shutdown = false;
            loop {
                match rx.try_recv() {
                    Ok((_, Command::Shutdown)) => shutdown = true,
                    Ok((at, cmd)) => core.apply(cmd, secs(at).min(now_s)),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        shutdown = true;
                        break;
                    }
                }
            }

            core.tick(now_s);

            // DMX hand-off to output threads.
            if slot_rev != core.project_rev() {
                slot_src = slots
                    .iter()
                    .map(|(u, _)| core.universe_ids().iter().position(|x| x == u))
                    .collect();
                slot_rev = core.project_rev();
            }
            let outs = core.outputs();
            for ((_, slot), src) in slots.iter().zip(&slot_src) {
                if let Some(buf) = src.and_then(|i| outs.get(i)) {
                    slot.try_write(buf);
                }
            }
            publish_monitor(&shared, core.universe_ids(), outs);

            pub_state.publish(|st| {
                core.fill_state(st);
                st.tick_jitter_us = jitter.max_us();
                st.tick_overruns = overruns;
                st.output_status
                    .resize_with(statuses.len(), || OutputStatus {
                        universe: 0,
                        name: String::new(),
                        connected: false,
                        frames_sent: 0,
                    });
                for (o, s) in st.output_status.iter_mut().zip(&statuses) {
                    o.universe = s.universe;
                    if o.name != s.name {
                        o.name.clone_from(&s.name);
                    }
                    o.connected = s.connected.load(Ordering::Relaxed);
                    o.frames_sent = s.frames_sent.load(Ordering::Relaxed);
                }
            });
            let tick = core.tick_count();
            for (p, src) in [
                (&mut pub_live, PreviewSource::Live),
                (&mut pub_blind, PreviewSource::Blind),
            ] {
                let fixtures = core.viz(src);
                p.publish(|v| match v {
                    Some(f) => {
                        f.source = src;
                        f.tick = tick;
                        f.time = now_s;
                        copy_reusing(&mut f.fixtures, fixtures);
                    }
                    None => {
                        *v = Some(VizFrame {
                            source: src,
                            tick,
                            time: now_s,
                            fixtures: fixtures.to_vec(),
                        })
                    }
                });
            }
            if published_rev != core.project_rev()
                && shared
                    .project
                    .try_swap(Arc::new(core.project().clone()))
                    .is_ok()
            {
                published_rev = core.project_rev();
            }
            if shared.viz_udp.load(Ordering::Relaxed) {
                // Serialize from the engine's own buffers: reading back the
                // reader slots would take a lock a reader might hold.
                for (src, port) in [
                    (PreviewSource::Live, VIZ_PORT_LIVE),
                    (PreviewSource::Blind, VIZ_PORT_BLIND),
                ] {
                    udp_frame.source = src;
                    udp_frame.tick = tick;
                    udp_frame.time = now_s;
                    copy_reusing(&mut udp_frame.fixtures, core.viz(src));
                    udp.send(&udp_frame, port);
                }
            } else if udp.sock.is_some() {
                udp.sock = None;
            }

            if shutdown {
                break;
            }

            let (n, skipped) = next_deadline(next, period, Instant::now());
            next = n;
            overruns += skipped;
            crate::timing::sleep_until(next);
        }
    }
}

/// The deadline after `prev`. If whole slots have already passed (we fell
/// behind), skip them rather than bursting catch-up ticks; the returned
/// deadline is then the most recent slot (<= now), so one late tick runs at
/// once and output never stops. Returns (deadline, skipped slots).
pub(crate) fn next_deadline(prev: Instant, period: Duration, now: Instant) -> (Instant, u64) {
    let next = prev + period;
    if now < next + period {
        return (next, 0);
    }
    let behind = now - next;
    let skipped = (behind.as_nanos() / period.as_nanos().max(1)) as u64;
    let skip = period.saturating_mul(u32::try_from(skipped).unwrap_or(u32::MAX));
    // Absurd gaps (suspend): resync to now.
    match next.checked_add(skip) {
        Some(n) if n <= now => (n, skipped),
        _ => (now, skipped),
    }
}

/// Copy `src` into `dst`, reusing its allocation.
fn copy_reusing<T: Clone>(dst: &mut Vec<T>, src: &[T]) {
    if dst.len() == src.len() {
        dst.clone_from_slice(src);
    } else {
        dst.clear();
        dst.extend_from_slice(src);
    }
}

fn publish_monitor(shared: &Shared, ids: &[u16], outs: &[Universe]) {
    let mut g = match shared.dmx.try_lock() {
        Ok(g) => g,
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    if g.len() != ids.len() || g.iter().zip(ids).any(|((a, _), b)| a != b) {
        g.clear();
        g.extend(ids.iter().copied().zip(outs.iter().copied()));
        return;
    }
    for ((_, dst), src) in g.iter_mut().zip(outs) {
        dst.copy_from_slice(src);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_deadline_skips_missed_slots() {
        let p = Duration::from_millis(10);
        let t0 = Instant::now();
        // On time: plain next slot.
        assert_eq!(
            next_deadline(t0, p, t0 + Duration::from_millis(3)),
            (t0 + p, 0)
        );
        // Late but within the next slot: run it at once, nothing skipped.
        assert_eq!(
            next_deadline(t0, p, t0 + Duration::from_millis(15)),
            (t0 + p, 0)
        );
        // 3.5 slots late: slots 1 and 2 are skipped, slot 3 runs at once.
        let (n, s) = next_deadline(t0, p, t0 + Duration::from_millis(35));
        assert_eq!((n, s), (t0 + 3 * p, 2));
        // The deadline after that is in the future: no burst.
        assert!(
            next_deadline(n, p, t0 + Duration::from_millis(35)).0 > t0 + Duration::from_millis(35)
        );
    }

    #[test]
    fn jitter_window() {
        let t0 = Instant::now();
        let mut j = Jitter::new(t0);
        j.record(t0, t0 + Duration::from_micros(300));
        j.record(
            t0 + Duration::from_millis(10),
            t0 + Duration::from_millis(10) - Duration::from_micros(50),
        );
        assert_eq!(j.max_us(), 300);
        // New window: the previous max is still reported for one more window.
        j.record(
            t0 + Duration::from_millis(1100),
            t0 + Duration::from_millis(1100) + Duration::from_micros(20),
        );
        assert_eq!(j.max_us(), 300);
        j.record(
            t0 + Duration::from_millis(2200),
            t0 + Duration::from_millis(2200) + Duration::from_micros(10),
        );
        assert_eq!(j.max_us(), 20);
    }

    #[test]
    fn monitor_rebuilds_on_universe_change() {
        let shared = Shared::new();
        let mut a = [0u8; 512];
        a[0] = 1;
        publish_monitor(&shared, &[0], &[a]);
        a[0] = 2;
        publish_monitor(&shared, &[0], &[a]);
        assert_eq!(shared.dmx.lock().unwrap()[0].1[0], 2);
        publish_monitor(&shared, &[0, 3], &[a, a]);
        assert_eq!(shared.dmx.lock().unwrap().len(), 2);
    }
}
