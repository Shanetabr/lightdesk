//! Threaded engine tests: timing, output refresh, reconnect, publication.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ld_core::{
    new_id, Attribute, Channel, Command, Cue, DmxOutput, FixtureKind, FixtureProfile, Mode,
    OutputError, PatchedFixture, Physical, PreviewSource, Project, Timing, Universe, Values,
};
use ld_engine::{EngineConfig, EngineHandle};

#[derive(Clone, Default)]
struct Probe {
    frames: Arc<AtomicU64>,
    last: Arc<Mutex<Option<Universe>>>,
}

struct CountingOutput(Probe);

impl DmxOutput for CountingOutput {
    fn name(&self) -> String {
        "counting".into()
    }
    fn send(&mut self, data: &Universe) -> Result<(), OutputError> {
        self.0.frames.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut g) = self.0.last.lock() {
            *g = Some(*data);
        }
        Ok(())
    }
}

struct DeadOutput {
    reconnects: Arc<AtomicU32>,
}

impl DmxOutput for DeadOutput {
    fn name(&self) -> String {
        "dead".into()
    }
    fn send(&mut self, _data: &Universe) -> Result<(), OutputError> {
        Err(OutputError::Disconnected)
    }
    fn reconnect(&mut self) -> Result<(), OutputError> {
        self.reconnects.fetch_add(1, Ordering::Relaxed);
        Err(OutputError::NotFound("unplugged".into()))
    }
}

/// An output that blocks for a long time on every send.
struct SlowOutput;

impl DmxOutput for SlowOutput {
    fn name(&self) -> String {
        "slow".into()
    }
    fn send(&mut self, _data: &Universe) -> Result<(), OutputError> {
        std::thread::sleep(Duration::from_millis(300));
        Ok(())
    }
}

fn project() -> (Project, Id, Id) {
    let profile = FixtureProfile {
        id: new_id(),
        manufacturer: "Test".into(),
        model: "Dimmer".into(),
        kind: FixtureKind::Dimmer,
        modes: vec![Mode {
            name: "1ch".into(),
            footprint: 1,
            channels: vec![Channel {
                attribute: Attribute::Intensity,
                offset: 0,
                fine_offset: None,
                default: 0.0,
                ranges: vec![],
            }],
        }],
        physical: Physical::default(),
    };
    let fixture = PatchedFixture {
        id: new_id(),
        name: "D1".into(),
        profile: profile.id,
        mode: "1ch".into(),
        universe: 0,
        address: 1,
        position: [0.0; 3],
        rotation: [0.0; 3],
        invert_pan: false,
        invert_tilt: false,
    };
    let mut values = Values::new();
    values
        .entry(fixture.id)
        .or_default()
        .insert(Attribute::Intensity, 1.0);
    let cue = Cue {
        id: new_id(),
        name: "full".into(),
        number: None,
        presets: vec![],
        values,
        effects: vec![],
        timing: Timing {
            fade_in: 0.0,
            fade_out: 0.0,
            ..Timing::default()
        },
        priority: 5,
        move_while_black: true,
        color: None,
    };
    let (fid, cid) = (fixture.id, cue.id);
    let mut p = Project::new("rt");
    p.profiles.push(profile);
    p.fixtures.push(fixture);
    p.cues.push(cue);
    (p, fid, cid)
}

type Id = ld_core::Id;

fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    f()
}

#[test]
fn refresh_rate_and_jitter_over_two_seconds() {
    let probe = Probe::default();
    let engine = EngineHandle::start(vec![(0, Box::new(CountingOutput(probe.clone())))]);
    let t0 = Instant::now();
    std::thread::sleep(Duration::from_secs(2));
    let frames = probe.frames.load(Ordering::Relaxed);
    let elapsed = t0.elapsed().as_secs_f64();
    let st = engine.state();
    engine.shutdown();
    let expected = 44.0 * elapsed;
    assert!(
        (frames as f64 - expected).abs() <= 5.0,
        "frames {frames}, expected ~{expected:.0}"
    );
    assert!(
        (st.tick as f64 - expected).abs() <= 5.0,
        "ticks {}, expected ~{expected:.0}",
        st.tick
    );
    assert!(
        st.tick_jitter_us < 20_000,
        "jitter {} us",
        st.tick_jitter_us
    );
    assert_eq!(st.output_status.len(), 1);
    assert!(st.output_status[0].connected);
    assert!(st.output_status[0].frames_sent > 70);
}

#[test]
fn configurable_tick_rate() {
    let probe = Probe::default();
    let engine = EngineHandle::start_with_config(
        vec![(0, Box::new(CountingOutput(probe.clone())))],
        EngineConfig { tick_hz: 20.0 },
    );
    std::thread::sleep(Duration::from_millis(1000));
    let frames = probe.frames.load(Ordering::Relaxed);
    engine.shutdown();
    assert!((15..=25).contains(&frames), "frames {frames}");
}

#[test]
fn commands_reach_dmx_and_outputs() {
    let probe = Probe::default();
    let engine = EngineHandle::start(vec![(0, Box::new(CountingOutput(probe.clone())))]);
    let (p, fid, cid) = project();
    engine.send(Command::LoadProject(Box::new(p)));
    engine.send(Command::ActivateCue { cue: cid });
    assert!(wait_until(Duration::from_secs(2), || engine
        .dmx(0)
        .map(|d| d[0])
        == Some(255)));
    assert!(wait_until(Duration::from_secs(2), || probe
        .last
        .lock()
        .unwrap()
        .map(|d| d[0])
        == Some(255)));
    let st = engine.state();
    assert_eq!(st.active_cues, vec![cid]);
    let viz = engine.viz(PreviewSource::Live).expect("viz published");
    assert_eq!(viz.fixtures.len(), 1);
    assert_eq!(viz.fixtures[0].fixture, fid);
    assert_eq!(viz.fixtures[0].intensity, 1.0);
    assert!(engine.viz(PreviewSource::Blind).is_some());
    assert_eq!(engine.project().name, "rt");

    // Blind edits never reach the wire.
    engine.send(Command::ReleaseCue { cue: cid });
    engine.send(Command::SetBlind(true));
    engine.send(Command::SetProgrammer {
        fixtures: vec![fid],
        attribute: Attribute::Intensity,
        value: 1.0,
    });
    assert!(wait_until(Duration::from_secs(2), || {
        engine
            .viz(PreviewSource::Blind)
            .map(|v| v.fixtures[0].intensity)
            == Some(1.0)
            && engine.dmx(0).map(|d| d[0]) == Some(0)
    }));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(engine.dmx(0).unwrap()[0], 0);
    assert_eq!(probe.last.lock().unwrap().unwrap()[0], 0);

    // RecordCue is visible through project().
    let rec = new_id();
    engine.send(Command::RecordCue {
        cue: rec,
        name: "rec".into(),
        frame: None,
    });
    assert!(wait_until(Duration::from_secs(2), || engine
        .project()
        .cue(rec)
        .is_some()));
    engine.shutdown();
}

#[test]
fn dead_output_retries_once_per_second_without_stalling_others() {
    let probe = Probe::default();
    let reconnects = Arc::new(AtomicU32::new(0));
    let engine = EngineHandle::start(vec![
        (
            0,
            Box::new(DeadOutput {
                reconnects: reconnects.clone(),
            }),
        ),
        (1, Box::new(SlowOutput)),
        (0, Box::new(CountingOutput(probe.clone()))),
    ]);
    std::thread::sleep(Duration::from_millis(2100));
    let st = engine.state();
    engine.shutdown();
    let r = reconnects.load(Ordering::Relaxed);
    assert!((1..=3).contains(&r), "reconnects {r}");
    let frames = probe.frames.load(Ordering::Relaxed);
    assert!(frames >= 85, "healthy output kept refreshing: {frames}");
    assert!(st.tick >= 85, "compute not stalled: {}", st.tick);
    let dead = st.output_status.iter().find(|o| o.name == "dead").unwrap();
    assert!(!dead.connected);
}

#[test]
fn shutdown_sends_final_frame_and_joins() {
    let probe = Probe::default();
    let engine = EngineHandle::start(vec![(0, Box::new(CountingOutput(probe.clone())))]);
    std::thread::sleep(Duration::from_millis(100));
    let t = Instant::now();
    engine.shutdown();
    assert!(t.elapsed() < Duration::from_millis(500));
    let n = probe.frames.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        probe.frames.load(Ordering::Relaxed),
        n,
        "no output after shutdown"
    );
}

#[test]
fn viz_udp_publishing_is_opt_in() {
    use std::net::UdpSocket;
    let sock = match UdpSocket::bind(("127.0.0.1", ld_core::VIZ_PORT_LIVE)) {
        Ok(s) => s,
        Err(_) => return, // port busy on this machine; nothing to verify
    };
    sock.set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let engine = EngineHandle::start(vec![]);
    let mut buf = vec![0u8; 65_536];
    assert!(!engine.viz_publishing());
    assert!(sock.recv(&mut buf).is_err(), "nothing sent while disabled");
    engine.set_viz_publishing(true);
    sock.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let n = sock.recv(&mut buf).expect("datagram");
    let frame: ld_core::VizFrame = serde_json::from_slice(&buf[..n]).expect("json");
    assert_eq!(frame.source, PreviewSource::Live);
    engine.shutdown();
}

#[test]
fn readers_never_block_engine() {
    let probe = Probe::default();
    let engine = Arc::new(EngineHandle::start(vec![(
        0,
        Box::new(CountingOutput(probe.clone())),
    )]));
    let stop = Arc::new(AtomicBool::new(false));
    let mut readers = vec![];
    for _ in 0..4 {
        let (e, s) = (engine.clone(), stop.clone());
        readers.push(std::thread::spawn(move || {
            let mut n = 0u64;
            while !s.load(Ordering::Relaxed) {
                let _ = e.state();
                let _ = e.viz(PreviewSource::Live);
                let _ = e.dmx(0);
                n += 1;
                if n & 63 == 0 {
                    std::thread::yield_now();
                }
            }
        }));
    }
    std::thread::sleep(Duration::from_secs(1));
    stop.store(true, Ordering::Relaxed);
    for r in readers {
        r.join().unwrap();
    }
    let st = engine.state();
    assert!(st.tick >= 38, "ticks {}", st.tick);
    assert!(probe.frames.load(Ordering::Relaxed) >= 38);
}
