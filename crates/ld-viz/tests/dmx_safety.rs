//! Safety requirement: starting, stopping or killing the visualizer must never
//! disturb DMX output. The engine runs with a counting output while viz
//! publishing is toggled rapidly and real `ld-viz` processes are spawned and
//! killed. DMX frames must keep flowing at the tick rate, never skipping more
//! than one frame slot, and the compute thread must keep ticking.

use std::process::{Command as Proc, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ld_core::{Command, DmxOutput, OutputError, Project, Universe};
use ld_engine::{EngineConfig, EngineHandle};

const TICK_HZ: f64 = 44.0;

struct TimedOutput(Arc<Mutex<Vec<Instant>>>);

impl DmxOutput for TimedOutput {
    fn name(&self) -> String {
        "timed".into()
    }
    fn send(&mut self, _data: &Universe) -> Result<(), OutputError> {
        if let Ok(mut g) = self.0.lock() {
            g.push(Instant::now());
        }
        Ok(())
    }
}

fn example_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/sanctuary.json")
}

fn sanctuary() -> Project {
    let bytes = std::fs::read(example_path()).expect("read examples/sanctuary.json");
    serde_json::from_slice(&bytes).expect("parse sanctuary")
}

/// Largest wall-clock interval between consecutive instants.
fn max_gap(times: &[Instant]) -> Duration {
    times
        .windows(2)
        .map(|w| w[1] - w[0])
        .max()
        .unwrap_or_default()
}

#[test]
fn visualizer_start_stop_and_kill_never_disturb_dmx() {
    let sends = Arc::new(Mutex::new(Vec::with_capacity(4096)));
    let engine = Arc::new(EngineHandle::start_with_config(
        vec![(0, Box::new(TimedOutput(Arc::clone(&sends))))],
        EngineConfig {
            tick_hz: TICK_HZ as f32,
        },
    ));
    let project = sanctuary();
    let cue = project.cues.first().map(|c| c.id);
    engine.send(Command::LoadProject(Box::new(project)));
    if let Some(cue) = cue {
        engine.send(Command::ActivateCue { cue });
    }

    // Watch the compute thread: record when each new tick is first observed.
    let stop = Arc::new(AtomicBool::new(false));
    let watcher = {
        let engine = Arc::clone(&engine);
        let stop = Arc::clone(&stop);
        thread::spawn(move || {
            // Real-time like the engine, so the watcher's own wake-ups on a
            // loaded VM don't show up as engine tick gaps.
            let _rt = ld_engine::timing::promote_realtime_thread(Duration::from_millis(1));
            let mut seen = Vec::with_capacity(4096);
            let mut last = u64::MAX;
            let mut max_jitter = 0u32;
            while !stop.load(Ordering::Relaxed) {
                let st = engine.state();
                if st.tick != last {
                    last = st.tick;
                    seen.push(Instant::now());
                }
                max_jitter = max_jitter.max(st.tick_jitter_us);
                thread::sleep(Duration::from_millis(1));
            }
            (seen, max_jitter)
        })
    };
    thread::sleep(Duration::from_millis(300));
    let t_start = Instant::now();
    let frames_start = sends.lock().map(|g| g.len()).unwrap_or(0);

    // 1) Toggle publishing on/off rapidly, 100 times.
    for i in 0..100 {
        engine.set_viz_publishing(i % 2 == 0);
        thread::sleep(Duration::from_millis(3));
    }

    // 2) Spawn real visualizer processes and kill them while frames stream.
    //    If the window cannot be created (headless CI) the child exits on its
    //    own, which is just another way of disappearing.
    let viz = env!("CARGO_BIN_EXE_ld-viz");
    for _ in 0..2 {
        engine.set_viz_publishing(true);
        let child = Proc::new(viz)
            .args(["--project"])
            .arg(example_path())
            .args(["--quality", "low", "--fps", "15"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        thread::sleep(Duration::from_millis(1200));
        if let Ok(mut c) = child {
            let _ = c.kill();
            let _ = c.wait();
        }
        engine.set_viz_publishing(false);
        thread::sleep(Duration::from_millis(100));
    }
    // Leave publishing on with nobody listening.
    engine.set_viz_publishing(true);
    thread::sleep(Duration::from_millis(300));
    engine.set_viz_publishing(false);

    let elapsed = t_start.elapsed().as_secs_f64();
    stop.store(true, Ordering::Relaxed);
    let (ticks_seen, max_jitter) = watcher.join().expect("watcher thread");
    let sends: Vec<Instant> = sends.lock().expect("sends").clone();
    drop(engine);

    let period = Duration::from_secs_f64(1.0 / TICK_HZ);
    let window: Vec<Instant> = sends.iter().copied().filter(|t| *t >= t_start).collect();
    let frames = sends.len() - frames_start;
    let expected = TICK_HZ * elapsed;
    eprintln!(
        "dmx_safety: frames {frames} expected {expected:.1}, max DMX gap {:?}, \
         tick jitter {max_jitter} us",
        max_gap(&window)
    );
    assert!(
        (frames as f64 - expected).abs() <= 0.05 * expected + 3.0,
        "DMX frames {frames}, expected ~{expected:.0} over {elapsed:.2}s"
    );
    // "No gap > 2 ticks": frames are scheduled on fixed deadlines, so a gap
    // reaching three periods would mean two consecutive frame slots were
    // lost. One late wake-up (up to a period, seen on a heavily loaded
    // machine with or without the visualizer) is tolerated.
    let limit = period * 3;
    let gap = max_gap(&window);
    assert!(
        gap < limit,
        "DMX output gap {gap:?} spans more than two tick slots ({limit:?})"
    );
    let ticks: Vec<Instant> = ticks_seen.into_iter().filter(|t| *t >= t_start).collect();
    let tick_gap = max_gap(&ticks);
    assert!(
        tick_gap < limit,
        "engine tick gap {tick_gap:?} spans more than two tick slots"
    );
    assert!(
        (max_jitter as u128) < 2 * period.as_micros(),
        "tick jitter {max_jitter} us"
    );
}
