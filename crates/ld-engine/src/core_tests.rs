use super::*;
use ld_core::{
    new_id, Channel, Cuelist, FadeCurve, FixtureKind, FixtureProfile, Frame, Mode, PatchedFixture,
    Physical, Range,
};

// ------------------------------------------------------------ test project

fn ch(attribute: Attribute, offset: u16) -> Channel {
    Channel {
        attribute,
        offset,
        fine_offset: None,
        default: 0.0,
        ranges: vec![],
    }
}

fn range(from: u8, to: u8, label: &str, color: Option<[f32; 3]>) -> Range {
    Range {
        from,
        to,
        label: label.into(),
        color,
    }
}

fn profile(model: &str, kind: FixtureKind, channels: Vec<Channel>) -> FixtureProfile {
    let footprint = channels
        .iter()
        .map(|c| c.offset.max(c.fine_offset.unwrap_or(0)) + 1)
        .max()
        .unwrap_or(0);
    FixtureProfile {
        id: new_id(),
        manufacturer: "Test".into(),
        model: model.into(),
        kind,
        modes: vec![Mode {
            name: "std".into(),
            footprint,
            channels,
        }],
        physical: Physical::default(),
    }
}

fn mover_profile() -> FixtureProfile {
    profile(
        "Mover",
        FixtureKind::MovingHead,
        vec![
            ch(Attribute::Intensity, 0),
            Channel {
                fine_offset: Some(2),
                default: 0.5,
                ..ch(Attribute::Pan, 1)
            },
            Channel {
                fine_offset: Some(4),
                default: 0.5,
                ..ch(Attribute::Tilt, 3)
            },
            Channel {
                ranges: vec![
                    range(0, 9, "Open", Some([1.0, 1.0, 1.0])),
                    range(10, 19, "Red", Some([1.0, 0.0, 0.0])),
                    range(20, 29, "Blue", Some([0.0, 0.0, 1.0])),
                ],
                ..ch(Attribute::ColorWheel, 5)
            },
            Channel {
                default: 15.0 / 255.0,
                ranges: vec![
                    range(0, 9, "Closed", None),
                    range(10, 19, "Open", None),
                    range(20, 255, "Strobe slow-fast", None),
                ],
                ..ch(Attribute::Shutter, 6)
            },
            ch(Attribute::Gobo, 7),
        ],
    )
}

struct Show {
    project: Project,
    mh1: Id,
    mh2: Id,
    par1: Id,
    par2: Id,
    rgb1: Id,
    par_u1: Id,
}

const MH1: usize = 1; // 1-based start addresses on universe 0
const MH2: usize = 9;
const PAR1: usize = 17;
const PAR2: usize = 21;
const RGB1: usize = 25;

fn show() -> Show {
    let mover = mover_profile();
    let par = profile(
        "Par",
        FixtureKind::Par,
        vec![
            ch(Attribute::Intensity, 0),
            ch(Attribute::Red, 1),
            ch(Attribute::Green, 2),
            ch(Attribute::Blue, 3),
        ],
    );
    let rgb = profile(
        "RGB",
        FixtureKind::Par,
        vec![
            ch(Attribute::Red, 0),
            ch(Attribute::Green, 1),
            ch(Attribute::Blue, 2),
        ],
    );
    let mut project = Project::new("Test");
    let fx = |name: &str, profile: Id, universe: u16, address: u16| PatchedFixture {
        id: new_id(),
        name: name.into(),
        profile,
        mode: "std".into(),
        universe,
        address,
        position: [0.0; 3],
        rotation: [0.0; 3],
        invert_pan: false,
        invert_tilt: false,
    };
    let mh1 = fx("MH1", mover.id, 0, MH1 as u16);
    let mut mh2 = fx("MH2", mover.id, 0, MH2 as u16);
    mh2.invert_tilt = true;
    let par1 = fx("PAR1", par.id, 0, PAR1 as u16);
    let par2 = fx("PAR2", par.id, 0, PAR2 as u16);
    let rgb1 = fx("RGB1", rgb.id, 0, RGB1 as u16);
    let par_u1 = fx("PAR-U1", par.id, 1, 1);
    // Invalid: unknown profile, bad mode, address overflow, address 0.
    let bad_profile = fx("BAD1", new_id(), 0, 100);
    let mut bad_mode = fx("BAD2", par.id, 0, 110);
    bad_mode.mode = "nope".into();
    let overflow = fx("BAD3", mover.id, 0, 510);
    let zero = fx("BAD4", par.id, 0, 0);
    let s = Show {
        project: Project::new(""),
        mh1: mh1.id,
        mh2: mh2.id,
        par1: par1.id,
        par2: par2.id,
        rgb1: rgb1.id,
        par_u1: par_u1.id,
    };
    project.profiles = vec![mover, par, rgb];
    project.fixtures = vec![
        mh1,
        mh2,
        par1,
        par2,
        rgb1,
        par_u1,
        bad_profile,
        bad_mode,
        overflow,
        zero,
    ];
    Show { project, ..s }
}

fn cue(values: &[(Id, Attribute, f32)], fade_in: f32, fade_out: f32) -> Cue {
    let mut v = Values::new();
    for (f, a, x) in values {
        v.entry(*f).or_default().insert(*a, *x);
    }
    Cue {
        id: new_id(),
        name: "cue".into(),
        number: None,
        presets: vec![],
        values: v,
        effects: vec![],
        timing: Timing {
            fade_in,
            fade_out,
            ..Timing::default()
        },
        priority: 5,
        move_while_black: true,
        color: None,
    }
}

fn frame(cues: &[Id]) -> Frame {
    Frame {
        id: new_id(),
        name: "frame".into(),
        cues: cues.to_vec(),
        level: 1.0,
        speed: 1.0,
    }
}

fn core_with(s: &Show, cues: Vec<Cue>, frames: Vec<Frame>, cuelists: Vec<Cuelist>) -> Core {
    let mut p = s.project.clone();
    p.cues = cues;
    p.frames = frames;
    p.cuelists = cuelists;
    Core::new(p, &[0])
}

fn dmx(c: &Core, addr: usize) -> u8 {
    c.dmx(0).expect("universe 0")[addr - 1]
}

fn act(c: &mut Core, id: Id, t: f64) {
    c.apply(Command::ActivateCue { cue: id }, t);
}

fn rel(c: &mut Core, id: Id, t: f64) {
    c.apply(Command::ReleaseCue { cue: id }, t);
}

fn approx(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

// ------------------------------------------------------------------- tests

#[test]
fn invalid_fixtures_are_skipped_without_panic() {
    let s = show();
    let c = core_with(&s, vec![], vec![], vec![]);
    assert_eq!(c.patch.fixtures.len(), 6);
    assert_eq!(c.universe_ids(), &[0, 1]);
    assert!(c.dmx(1).is_some());
}

#[test]
fn defaults_are_output_when_idle() {
    let s = show();
    let mut c = core_with(&s, vec![], vec![], vec![]);
    c.tick(0.0);
    assert_eq!(dmx(&c, MH1), 0); // intensity
    assert_eq!(dmx(&c, MH1 + 1), 0x80); // pan coarse default 0.5
    assert_eq!(dmx(&c, MH1 + 2), 0x00);
    assert_eq!(dmx(&c, MH1 + 6), 15); // shutter open default
}

#[test]
fn fade_in_linear_and_curves() {
    let s = show();
    let mut a = cue(&[(s.par1, Attribute::Intensity, 1.0)], 1.0, 2.0);
    let mut b = cue(&[(s.par2, Attribute::Intensity, 1.0)], 1.0, 2.0);
    b.timing.curve_in = FadeCurve::EaseIn;
    a.timing.curve_out = FadeCurve::Linear;
    let (ia, ib) = (a.id, b.id);
    let mut c = core_with(&s, vec![a, b], vec![], vec![]);
    act(&mut c, ia, 0.0);
    act(&mut c, ib, 0.0);
    c.tick(0.0);
    assert_eq!(dmx(&c, PAR1), 0);
    c.tick(0.5);
    assert_eq!(dmx(&c, PAR1), 128);
    assert_eq!(dmx(&c, PAR2), 64); // 0.25
    c.tick(1.0);
    assert_eq!(dmx(&c, PAR1), 255);
    rel(&mut c, ia, 1.0);
    c.tick(2.0);
    assert_eq!(dmx(&c, PAR1), 128);
    let mut st = EngineState::default();
    c.fill_state(&mut st);
    assert!(!st.active_cues.contains(&ia));
    assert!(st.active_cues.contains(&ib));
    assert!(st
        .cue_progress
        .iter()
        .any(|(id, p)| *id == ia && approx(*p, 0.5)));
    c.tick(3.0);
    assert_eq!(dmx(&c, PAR1), 0);
    c.fill_state(&mut st);
    assert!(!st.cue_progress.iter().any(|(id, _)| *id == ia));
}

#[test]
fn zero_fade_is_instant() {
    let s = show();
    let a = cue(&[(s.par1, Attribute::Intensity, 0.6)], 0.0, 0.0);
    let ia = a.id;
    let mut c = core_with(&s, vec![a], vec![], vec![]);
    act(&mut c, ia, 0.0);
    c.tick(0.0);
    assert_eq!(dmx(&c, PAR1), 153);
    rel(&mut c, ia, 0.0);
    c.tick(0.02);
    assert_eq!(dmx(&c, PAR1), 0);
}

#[test]
fn intensity_is_htp() {
    let s = show();
    let a = cue(&[(s.par1, Attribute::Intensity, 0.8)], 0.0, 0.0);
    let b = cue(&[(s.par1, Attribute::Intensity, 0.4)], 0.0, 0.0);
    let (ia, ib) = (a.id, b.id);
    let mut c = core_with(&s, vec![a, b], vec![], vec![]);
    act(&mut c, ia, 0.0);
    act(&mut c, ib, 0.0);
    c.tick(0.0);
    assert_eq!(dmx(&c, PAR1), 204); // the higher one, although b is later
    rel(&mut c, ia, 0.0);
    c.tick(0.1);
    assert_eq!(dmx(&c, PAR1), 102);
}

#[test]
fn others_are_ltp_by_activation_order() {
    let s = show();
    let a = cue(&[(s.par1, Attribute::Red, 0.2)], 0.0, 0.0);
    let b = cue(&[(s.par1, Attribute::Red, 0.8)], 0.0, 0.0);
    let (ia, ib) = (a.id, b.id);
    let mut c = core_with(&s, vec![a, b], vec![], vec![]);
    act(&mut c, ia, 0.0);
    act(&mut c, ib, 0.0);
    c.tick(0.0);
    assert_eq!(dmx(&c, PAR1 + 1), 204);
    // Re-activating a is a no-op while it is active: b stays on top.
    act(&mut c, ia, 0.0);
    c.tick(0.1);
    assert_eq!(dmx(&c, PAR1 + 1), 204);
    rel(&mut c, ib, 0.1);
    c.tick(0.2);
    assert_eq!(dmx(&c, PAR1 + 1), 51);
}

#[test]
fn ltp_crossfades_during_fade() {
    let s = show();
    let a = cue(
        &[
            (s.par1, Attribute::Intensity, 1.0),
            (s.par1, Attribute::Red, 0.0),
        ],
        0.0,
        0.0,
    );
    let b = cue(&[(s.par1, Attribute::Red, 1.0)], 2.0, 0.0);
    let (ia, ib) = (a.id, b.id);
    let mut c = core_with(&s, vec![a, b], vec![], vec![]);
    act(&mut c, ia, 0.0);
    c.tick(0.0);
    act(&mut c, ib, 0.0);
    c.tick(1.0);
    assert_eq!(dmx(&c, PAR1 + 1), 128);
}

#[test]
fn priority_beats_activation_order() {
    let s = show();
    let mut a = cue(&[(s.par1, Attribute::Red, 0.2)], 0.0, 0.0);
    a.priority = 8;
    let b = cue(&[(s.par1, Attribute::Red, 0.8)], 0.0, 0.0);
    let (ia, ib) = (a.id, b.id);
    let mut c = core_with(&s, vec![a, b], vec![], vec![]);
    act(&mut c, ia, 0.0);
    act(&mut c, ib, 0.0);
    c.tick(0.0);
    assert_eq!(dmx(&c, PAR1 + 1), 51);
}

#[test]
fn frame_exclusivity_releases_with_fade() {
    let s = show();
    let a = cue(&[(s.par1, Attribute::Intensity, 1.0)], 0.0, 2.0);
    let b = cue(&[(s.par2, Attribute::Intensity, 1.0)], 0.0, 2.0);
    let (ia, ib) = (a.id, b.id);
    let f = frame(&[ia, ib]);
    let mut c = core_with(&s, vec![a, b], vec![f], vec![]);
    act(&mut c, ia, 0.0);
    c.tick(0.0);
    assert_eq!(dmx(&c, PAR1), 255);
    act(&mut c, ib, 5.0);
    c.tick(6.0);
    assert_eq!(dmx(&c, PAR1), 128);
    assert_eq!(dmx(&c, PAR2), 255);
    let mut st = EngineState::default();
    c.fill_state(&mut st);
    assert_eq!(st.active_cues, vec![ib]);
    c.tick(7.0);
    assert_eq!(dmx(&c, PAR1), 0);
}

#[test]
fn frame_level_scales_intensity_only() {
    let s = show();
    let a = cue(
        &[
            (s.par1, Attribute::Intensity, 1.0),
            (s.par1, Attribute::Red, 1.0),
        ],
        0.0,
        0.0,
    );
    let ia = a.id;
    let f = frame(&[ia]);
    let fid = f.id;
    let mut c = core_with(&s, vec![a], vec![f], vec![]);
    act(&mut c, ia, 0.0);
    c.apply(
        Command::SetFrameLevel {
            frame: fid,
            level: 0.5,
        },
        0.0,
    );
    c.tick(0.0);
    assert_eq!(dmx(&c, PAR1), 128);
    assert_eq!(dmx(&c, PAR1 + 1), 255);
    let mut st = EngineState::default();
    c.fill_state(&mut st);
    assert_eq!(st.frame_levels, vec![(fid, 0.5)]);
}

#[test]
fn mwb_snaps_position_while_dark() {
    let s = show();
    let m = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.0),
            (s.mh1, Attribute::Pan, 1.0),
        ],
        2.0,
        0.0,
    );
    let im = m.id;
    let mut c = core_with(&s, vec![m], vec![], vec![]);
    c.tick(0.0);
    act(&mut c, im, 0.0);
    c.tick(0.1);
    assert_eq!(
        (dmx(&c, MH1 + 1), dmx(&c, MH1 + 2)),
        (0xff, 0xff),
        "pan already at target"
    );
    assert!(dmx(&c, MH1) < 20, "intensity only starting to fade");
}

#[test]
fn mwb_does_not_snap_while_lit() {
    let s = show();
    let l = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.0),
            (s.mh1, Attribute::Pan, 0.0),
        ],
        0.0,
        0.0,
    );
    let m = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.0),
            (s.mh1, Attribute::Pan, 1.0),
        ],
        2.0,
        0.0,
    );
    let (il, im) = (l.id, m.id);
    let mut c = core_with(&s, vec![l, m], vec![], vec![]);
    act(&mut c, il, 0.0);
    c.tick(0.0);
    c.tick(1.0);
    assert_eq!(dmx(&c, MH1 + 1), 0);
    act(&mut c, im, 1.0);
    c.tick(2.0);
    assert_eq!(dmx(&c, MH1 + 1), 0x80, "lit fixture crossfades position");
}

#[test]
fn mwb_disabled_on_cue_fades_position() {
    let s = show();
    let mut m = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.0),
            (s.mh1, Attribute::Pan, 1.0),
        ],
        2.0,
        0.0,
    );
    m.move_while_black = false;
    let im = m.id;
    let mut c = core_with(&s, vec![m], vec![], vec![]);
    c.tick(0.0);
    act(&mut c, im, 0.0);
    c.tick(1.0);
    // default 0.5 -> 1.0, halfway = 0.75
    assert_eq!(dmx(&c, MH1 + 1), 0xbf);
}

#[test]
fn mwb_holds_position_while_fading_to_black() {
    let s = show();
    let m = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.0),
            (s.mh1, Attribute::Pan, 1.0),
        ],
        0.0,
        2.0,
    );
    let im = m.id;
    let mut c = core_with(&s, vec![m], vec![], vec![]);
    act(&mut c, im, 0.0);
    c.tick(0.0);
    rel(&mut c, im, 1.0);
    c.tick(2.0);
    assert_eq!(dmx(&c, MH1), 128);
    assert_eq!(dmx(&c, MH1 + 1), 0xff, "position held while dimming");
    c.tick(3.0);
    assert_eq!(dmx(&c, MH1), 0);
    assert_eq!(dmx(&c, MH1 + 1), 0x80, "returns to default once dark");
}

#[test]
fn cuelist_preloads_next_cue_position_when_dark() {
    let s = show();
    let c1 = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.0),
            (s.mh1, Attribute::Pan, 0.2),
        ],
        1.0,
        1.0,
    );
    let c2 = cue(&[(s.mh2, Attribute::Intensity, 1.0)], 1.0, 1.0);
    let c3 = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.0),
            (s.mh1, Attribute::Pan, 0.9),
        ],
        1.0,
        1.0,
    );
    let cl = Cuelist {
        id: new_id(),
        name: "song".into(),
        cues: vec![c1.id, c2.id, c3.id],
    };
    let clid = cl.id;
    let mut c = core_with(&s, vec![c1, c2, c3], vec![], vec![cl]);
    let pan = |c: &Core| c.live_value(s.mh1, Attribute::Pan).unwrap();
    c.apply(Command::CuelistGo { cuelist: clid }, 0.0);
    c.tick(0.0);
    c.tick(1.5);
    assert!(approx(pan(&c), 0.2));
    c.apply(Command::CuelistGo { cuelist: clid }, 2.0);
    c.tick(2.5);
    assert!(approx(pan(&c), 0.2), "held during fade-out");
    c.tick(3.5);
    assert_eq!(c.live_value(s.mh1, Attribute::Intensity), Some(0.0));
    assert!(
        approx(pan(&c), 0.9),
        "preloaded for cue 3 while dark, got {}",
        pan(&c)
    );
    c.apply(Command::CuelistGo { cuelist: clid }, 4.0);
    c.tick(4.5);
    assert!(approx(pan(&c), 0.9));
    assert!(approx(
        c.live_value(s.mh1, Attribute::Intensity).unwrap(),
        0.5
    ));
}

#[test]
fn cuelist_go_back_and_follow() {
    let s = show();
    let mut a = cue(&[(s.par1, Attribute::Intensity, 1.0)], 0.0, 0.0);
    a.timing.follow = Some(1.0);
    let b = cue(&[(s.par2, Attribute::Intensity, 1.0)], 0.0, 0.0);
    let d = cue(&[(s.rgb1, Attribute::Red, 1.0)], 0.0, 0.0);
    let (ia, ib, id) = (a.id, b.id, d.id);
    let cl = Cuelist {
        id: new_id(),
        name: "list".into(),
        cues: vec![ia, ib, id],
    };
    let clid = cl.id;
    let mut c = core_with(&s, vec![a, b, d], vec![], vec![cl]);
    let active = |c: &Core| {
        let mut st = EngineState::default();
        c.fill_state(&mut st);
        st.active_cues
    };
    c.apply(Command::CuelistGo { cuelist: clid }, 0.0);
    c.tick(0.0);
    assert_eq!(active(&c), vec![ia]);
    c.tick(0.5);
    assert_eq!(active(&c), vec![ia]);
    c.tick(1.05);
    assert_eq!(active(&c), vec![ib], "auto-follow fired");
    assert_eq!(dmx(&c, PAR1), 0);
    assert_eq!(dmx(&c, PAR2), 255);
    c.apply(Command::CuelistGo { cuelist: clid }, 2.0);
    c.tick(2.0);
    assert_eq!(active(&c), vec![id]);
    c.apply(Command::CuelistGo { cuelist: clid }, 3.0); // at end: no-op
    c.tick(3.0);
    assert_eq!(active(&c), vec![id]);
    c.apply(Command::CuelistBack { cuelist: clid }, 4.0);
    c.tick(4.0);
    assert_eq!(active(&c), vec![ib]);
    c.apply(Command::CuelistBack { cuelist: clid }, 5.0);
    c.tick(5.0);
    assert_eq!(active(&c), vec![ia]);
    c.apply(Command::CuelistBack { cuelist: clid }, 5.1);
    c.tick(5.1);
    assert!(active(&c).is_empty());
    // follow was cancelled by Back: nothing comes back on its own
    c.tick(8.0);
    assert!(active(&c).is_empty());
}

#[test]
fn blind_programmer_never_reaches_dmx() {
    let s = show();
    let mut c = core_with(&s, vec![], vec![], vec![]);
    c.tick(0.0);
    let before = *c.dmx(0).unwrap();
    c.apply(Command::SetBlind(true), 0.0);
    c.apply(
        Command::SetProgrammer {
            fixtures: vec![s.par1, s.mh1],
            attribute: Attribute::Intensity,
            value: 1.0,
        },
        0.0,
    );
    c.apply(
        Command::SetProgrammer {
            fixtures: vec![s.mh1],
            attribute: Attribute::Pan,
            value: 0.0,
        },
        0.0,
    );
    for i in 1..5 {
        c.tick(i as f64 * 0.1);
        assert_eq!(*c.dmx(0).unwrap(), before);
    }
    let p1 = c.patch.index[&s.par1];
    assert_eq!(c.viz(PreviewSource::Blind)[p1].intensity, 1.0);
    assert_eq!(c.viz(PreviewSource::Live)[p1].intensity, 0.0);
    assert_eq!(c.blind_value(s.mh1, Attribute::Pan), Some(0.0));
    assert_eq!(c.live_value(s.mh1, Attribute::Pan), Some(0.5));
    // Leaving blind does not push blind edits live.
    c.apply(Command::SetBlind(false), 1.0);
    c.tick(1.0);
    assert_eq!(*c.dmx(0).unwrap(), before);
    // Live programmer goes straight to output.
    c.apply(
        Command::SetProgrammer {
            fixtures: vec![s.par2],
            attribute: Attribute::Intensity,
            value: 1.0,
        },
        1.0,
    );
    c.tick(1.1);
    assert_eq!(dmx(&c, PAR2), 255);
    assert_eq!(dmx(&c, PAR1), 0);
}

#[test]
fn live_programmer_is_htp_for_intensity_ltp_otherwise() {
    let s = show();
    let a = cue(
        &[
            (s.par1, Attribute::Intensity, 0.8),
            (s.par1, Attribute::Red, 0.8),
        ],
        0.0,
        0.0,
    );
    let ia = a.id;
    let mut c = core_with(&s, vec![a], vec![], vec![]);
    act(&mut c, ia, 0.0);
    c.apply(
        Command::SetProgrammer {
            fixtures: vec![s.par1],
            attribute: Attribute::Intensity,
            value: 0.2,
        },
        0.0,
    );
    c.apply(
        Command::SetProgrammer {
            fixtures: vec![s.par1],
            attribute: Attribute::Red,
            value: 0.2,
        },
        0.0,
    );
    c.tick(0.0);
    assert_eq!(dmx(&c, PAR1), 204);
    assert_eq!(dmx(&c, PAR1 + 1), 51);
    c.apply(Command::ClearProgrammer, 0.1);
    c.tick(0.1);
    assert_eq!(dmx(&c, PAR1 + 1), 204);
}

#[test]
fn freeze_holds_output_but_engine_keeps_computing() {
    let s = show();
    let a = cue(&[(s.par1, Attribute::Intensity, 1.0)], 0.0, 0.0);
    let ia = a.id;
    let mut c = core_with(&s, vec![a], vec![], vec![]);
    act(&mut c, ia, 0.0);
    c.tick(0.0);
    assert_eq!(dmx(&c, PAR1), 255);
    c.apply(Command::SetFreeze(true), 0.1);
    rel(&mut c, ia, 0.1);
    c.tick(0.1);
    c.tick(0.2);
    assert_eq!(dmx(&c, PAR1), 255, "frozen");
    let p1 = c.patch.index[&s.par1];
    assert_eq!(c.viz(PreviewSource::Live)[p1].intensity, 1.0);
    assert_eq!(
        c.live_value(s.par1, Attribute::Intensity),
        Some(0.0),
        "still computing"
    );
    c.apply(Command::SetFreeze(false), 0.3);
    c.tick(0.3);
    assert_eq!(dmx(&c, PAR1), 0);
}

#[test]
fn blackout_zeroes_intensity_only() {
    let s = show();
    let a = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.0),
            (s.mh1, Attribute::Pan, 1.0),
            (s.rgb1, Attribute::Red, 1.0),
        ],
        0.0,
        0.0,
    );
    let ia = a.id;
    let mut c = core_with(&s, vec![a], vec![], vec![]);
    act(&mut c, ia, 0.0);
    c.tick(0.0);
    assert_eq!(dmx(&c, MH1), 255);
    assert_eq!(dmx(&c, RGB1), 255);
    c.apply(Command::SetBlackout(true), 0.1);
    c.tick(0.1);
    assert_eq!(dmx(&c, MH1), 0);
    assert_eq!(dmx(&c, MH1 + 1), 255);
    assert_eq!(
        dmx(&c, RGB1),
        0,
        "virtual dimmer blacks out RGB-only fixtures"
    );
    c.apply(Command::SetBlackout(false), 0.2);
    c.tick(0.2);
    assert_eq!(dmx(&c, MH1), 255);
}

#[test]
fn grand_master_scales_intensity() {
    let s = show();
    let a = cue(
        &[
            (s.par1, Attribute::Intensity, 1.0),
            (s.par1, Attribute::Red, 1.0),
            (s.rgb1, Attribute::Red, 1.0),
        ],
        0.0,
        0.0,
    );
    let ia = a.id;
    let mut c = core_with(&s, vec![a], vec![], vec![]);
    act(&mut c, ia, 0.0);
    c.apply(Command::SetGrandMaster(0.5), 0.0);
    c.tick(0.0);
    assert_eq!(dmx(&c, PAR1), 128);
    assert_eq!(
        dmx(&c, PAR1 + 1),
        255,
        "colour unaffected on fixtures with a dimmer"
    );
    assert_eq!(dmx(&c, RGB1), 128, "virtual dimmer on RGB-only fixture");
    c.apply(Command::SetGrandMaster(f32::NAN), 0.1);
    c.tick(0.1);
    assert_eq!(dmx(&c, PAR1), 128, "NaN ignored");
}

#[test]
fn sixteen_bit_and_inversion() {
    let s = show();
    let a = cue(
        &[
            (s.mh1, Attribute::Pan, 0.25),
            (s.mh2, Attribute::Tilt, 0.25),
        ],
        0.0,
        0.0,
    );
    let ia = a.id;
    let mut c = core_with(&s, vec![a], vec![], vec![]);
    act(&mut c, ia, 0.0);
    c.tick(0.0);
    let x = (0.25f32 * 65535.0).round() as u16;
    assert_eq!(dmx(&c, MH1 + 1), (x >> 8) as u8);
    assert_eq!(dmx(&c, MH1 + 2), (x & 0xff) as u8);
    let y = (0.75f32 * 65535.0).round() as u16; // inverted tilt
    assert_eq!(dmx(&c, MH2 + 3), (y >> 8) as u8);
    assert_eq!(dmx(&c, MH2 + 4), (y & 0xff) as u8);
    // The preview reports the logical value.
    let i = c.patch.index[&s.mh2];
    assert!(approx(c.viz(PreviewSource::Live)[i].tilt, 0.25));
}

#[test]
fn wheel_value_selects_range_centre_and_colour() {
    let s = show();
    let a = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.0),
            (s.mh1, Attribute::ColorWheel, 17.0 / 255.0),
        ],
        0.0,
        0.0,
    );
    let ia = a.id;
    let mut c = core_with(&s, vec![a], vec![], vec![]);
    act(&mut c, ia, 0.0);
    c.tick(0.0);
    assert_eq!(dmx(&c, MH1), 0);
    assert_eq!(dmx(&c, MH1 + 5), 4);
    c.tick(0.11);
    assert_eq!(dmx(&c, MH1), 0);
    assert_eq!(dmx(&c, MH1 + 5), 14);
    let i = c.patch.index[&s.mh1];
    let v = &c.viz(PreviewSource::Live)[i];
    assert_eq!(v.rgb, [1.0, 0.0, 0.0]);
    assert_eq!(v.strobe_hz, 0.0);
}

#[test]
fn mixing_heads_do_not_black_out_for_color_changes() {
    for attrs in [
        [Attribute::Red, Attribute::Green, Attribute::Blue],
        [Attribute::Cyan, Attribute::Magenta, Attribute::Yellow],
    ] {
        let mut s = show();
        let mode = &mut s.project.profiles[0].modes[0];
        mode.footprint = 11;
        for (i, a) in attrs.into_iter().enumerate() {
            mode.channels.push(ch(a, 8 + i as u16));
        }
        let a = cue(
            &[
                (s.mh1, Attribute::Intensity, 1.),
                (s.mh1, Attribute::ColorWheel, 17. / 255.),
            ],
            0.,
            0.,
        );
        let id = a.id;
        let mut c = core_with(&s, vec![a], vec![], vec![]);
        act(&mut c, id, 0.);
        c.tick(0.);
        assert_eq!((dmx(&c, MH1), dmx(&c, MH1 + 5)), (255, 14));
    }
}

#[test]
fn preset_wheels_black_out_together_and_edit_changes_do_not_replay() {
    let mut s = show();
    let mut values = Values::new();
    let slots = values.entry(s.mh1).or_default();
    slots.insert(Attribute::ColorWheel, 17. / 255.);
    slots.insert(Attribute::Gobo, 1.);
    let id = new_id();
    s.project.presets.push(ld_core::Preset {
        id,
        name: "red pattern".into(),
        values,
        effects: vec![],
    });
    let mut a = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.),
            (s.mh2, Attribute::Intensity, 1.),
        ],
        0.,
        0.,
    );
    a.presets.push(id);
    let cue_id = a.id;
    let mut c = core_with(&s, vec![a], vec![], vec![]);
    act(&mut c, cue_id, 0.);
    c.tick(0.);
    assert_eq!((dmx(&c, MH1), dmx(&c, MH2)), (0, 255));
    c.tick(0.12);
    assert_eq!((dmx(&c, MH1 + 5), dmx(&c, MH1 + 7)), (14, 255));
    c.tick(1.);
    assert_eq!(dmx(&c, MH1), 255);
    let manual = |attribute, value| Command::SetProgrammer {
        fixtures: vec![s.mh1],
        attribute,
        value,
    };
    c.apply(manual(Attribute::ColorWheel, 12. / 255.), 1.1);
    c.tick(1.1);
    assert_eq!(dmx(&c, MH1), 255, "same slot must not blink");
    c.apply(Command::SetWheelProtection(false), 1.2);
    c.apply(manual(Attribute::ColorWheel, 0.), 1.2);
    c.apply(manual(Attribute::Gobo, 0.), 1.2);
    c.tick(1.2);
    assert_eq!(
        (dmx(&c, MH1), dmx(&c, MH1 + 5), dmx(&c, MH1 + 7)),
        (255, 4, 0)
    );
    c.apply(Command::SetWheelProtection(true), 1.3);
    c.tick(1.3);
    assert_eq!(dmx(&c, MH1), 255);
    c.apply(Command::ClearProgrammer, 1.4);
    c.tick(1.4);
    assert_eq!(dmx(&c, MH1), 0, "return to preset is protected");
}

#[test]
fn discrete_attributes_snap_instead_of_fading() {
    let s = show();
    let a = cue(
        &[
            (s.par1, Attribute::Intensity, 1.0),
            (s.mh1, Attribute::Intensity, 1.0),
        ],
        0.0,
        0.0,
    );
    let b = cue(&[(s.mh1, Attribute::Gobo, 1.0)], 10.0, 0.0);
    let (ia, ib) = (a.id, b.id);
    let mut c = core_with(&s, vec![a, b], vec![], vec![]);
    act(&mut c, ia, 0.0);
    c.tick(0.0);
    act(&mut c, ib, 0.0);
    c.tick(1.0);
    assert_eq!(dmx(&c, MH1), 0);
    assert_eq!(dmx(&c, MH1 + 7), 0);
    assert_eq!(dmx(&c, PAR1), 255);
    c.tick(1.12);
    assert_eq!(dmx(&c, MH1 + 7), 255);
    assert_eq!(dmx(&c, MH1), 0);
    c.tick(1.8);
    assert_eq!(dmx(&c, MH1), 0);
    c.tick(2.0);
    assert_eq!(dmx(&c, MH1), 255);
}

#[test]
fn strobe_preview_from_shutter_range() {
    let s = show();
    let a = cue(&[(s.mh1, Attribute::Shutter, 1.0)], 0.0, 0.0);
    let ia = a.id;
    let mut c = core_with(&s, vec![a], vec![], vec![]);
    act(&mut c, ia, 0.0);
    c.tick(0.0);
    let i = c.patch.index[&s.mh1];
    assert!(approx(c.viz(PreviewSource::Live)[i].strobe_hz, 25.0));
}

fn sine_effect(fixtures: Vec<Id>, rate: f32, spread: f32, beat_sync: bool) -> Effect {
    Effect {
        id: new_id(),
        name: "wave".into(),
        fixtures,
        attribute: Attribute::Intensity,
        waveform: Waveform::Sine,
        samples: vec![],
        rate,
        beat_sync,
        center: 0.5,
        amplitude: 0.5,
        spread,
    }
}

#[test]
fn preview_activity_tracks_editor_source_and_freeze() {
    let s = show();
    let mut c = core_with(&s, vec![], vec![], vec![]);
    let mut state = EngineState::default();
    let mut pan = sine_effect(vec![s.mh1], 0.2, 0.0, false);
    pan.attribute = Attribute::Pan;
    c.apply(
        Command::SetPositionEffects {
            source: PreviewSource::Live,
            effects: vec![pan],
        },
        0.0,
    );
    c.tick(0.0);
    c.fill_state(&mut state);
    assert!(state.live_effects_running && state.blind_effects_running);
    c.apply(Command::SetFreeze(true), 0.1);
    c.tick(0.1);
    c.fill_state(&mut state);
    assert!(!state.live_effects_running && state.blind_effects_running);
    c.apply(Command::SetFreeze(false), 0.2);
    c.apply(Command::ClearProgrammer, 0.2);
    c.tick(0.2);
    c.fill_state(&mut state);
    assert!(!state.live_effects_running && !state.blind_effects_running);
    c.apply(
        Command::SetProgrammerEffects {
            source: PreviewSource::Blind,
            effects: vec![sine_effect(vec![s.par1], 0.5, 0.0, false)],
        },
        0.3,
    );
    c.tick(0.3);
    c.fill_state(&mut state);
    assert!(!state.live_effects_running && state.blind_effects_running);
}

#[test]
fn sampled_effect_records_from_blind_and_replays_in_live() {
    let s = show();
    let mut c = core_with(&s, vec![], vec![], vec![]);
    let mut effect = sine_effect(vec![s.par1], 1.0, 0.0, false);
    effect.samples = vec![0.25, 0.75];
    c.apply(Command::SetBlind(true), 0.0);
    c.apply(
        Command::SetProgrammerEffects {
            source: PreviewSource::Blind,
            effects: vec![effect],
        },
        0.0,
    );
    c.tick(0.0);
    assert_eq!(c.blind_value(s.par1, Attribute::Intensity), Some(0.25));
    assert_eq!(dmx(&c, PAR1), 0);
    let cue = new_id();
    c.apply(
        Command::RecordCue {
            cue,
            name: "Cycle".into(),
            frame: None,
        },
        0.0,
    );
    c.apply(Command::ClearProgrammer, 0.0);
    c.apply(Command::SetBlind(false), 0.0);
    c.apply(Command::ActivateCue { cue }, 0.0);
    c.tick(2.5);
    assert_eq!(dmx(&c, PAR1), 191);
    c.tick(2.75);
    assert_eq!(dmx(&c, PAR1), 128);
}

#[test]
fn effect_waveform_with_spread_and_speed() {
    let s = show();
    let mut e = cue(&[], 0.0, 0.0);
    e.effects = vec![sine_effect(vec![s.par1, s.par2], 1.0, 0.5, false)];
    let ie = e.id;
    let f = frame(&[ie]);
    let fid = f.id;
    let mut c = core_with(&s, vec![e], vec![f], vec![]);
    act(&mut c, ie, 0.0);
    c.tick(0.0);
    let near = |a: u8, b: u8| (a as i16 - b as i16).abs() <= 1;
    assert!(near(dmx(&c, PAR1), 128)); // sin(0)
    assert_eq!(dmx(&c, PAR2), 255); // offset 0.25 cycle
    c.tick(0.25);
    assert_eq!(dmx(&c, PAR1), 255);
    assert!(near(dmx(&c, PAR2), 128));
    c.apply(
        Command::SetFrameSpeed {
            frame: fid,
            speed: 2.0,
        },
        0.25,
    );
    c.tick(0.75); // +0.5 s at 2x = +1 cycle -> phase 1.25
    assert_eq!(dmx(&c, PAR1), 255);
}

#[test]
fn beat_synced_effect_follows_bpm() {
    let s = show();
    let mut e = cue(&[], 0.0, 0.0);
    e.effects = vec![sine_effect(vec![s.par1], 1.0, 0.0, true)];
    let ie = e.id;
    let mut c = core_with(&s, vec![e], vec![], vec![]);
    c.apply(Command::SetBpm(120.0), 0.0);
    act(&mut c, ie, 0.0);
    c.tick(0.0);
    c.tick(0.125); // 2 Hz -> quarter cycle
    assert_eq!(dmx(&c, PAR1), 255);
}

#[test]
fn effect_overrides_static_value_of_same_attribute() {
    let s = show();
    let mut e = cue(&[(s.par1, Attribute::Intensity, 0.0)], 0.0, 0.0);
    let mut fx = sine_effect(vec![s.par1], 1.0, 0.0, false);
    fx.waveform = Waveform::Square;
    e.effects = vec![fx];
    let ie = e.id;
    let mut c = core_with(&s, vec![e], vec![], vec![]);
    act(&mut c, ie, 0.0);
    c.tick(0.0);
    assert_eq!(dmx(&c, PAR1), 255);
}

#[test]
fn presets_are_resolved_into_cues() {
    let s = show();
    let mut values = Values::new();
    values
        .entry(s.par1)
        .or_default()
        .insert(Attribute::Blue, 1.0);
    values
        .entry(s.par1)
        .or_default()
        .insert(Attribute::Red, 1.0);
    let preset = ld_core::Preset {
        id: new_id(),
        name: "blue".into(),
        values,
        effects: vec![],
    };
    let mut a = cue(&[(s.par1, Attribute::Red, 0.0)], 0.0, 0.0);
    a.presets = vec![preset.id];
    let ia = a.id;
    let mut p = s.project.clone();
    p.presets = vec![preset];
    p.cues = vec![a];
    let mut c = Core::new(p, &[0]);
    act(&mut c, ia, 0.0);
    c.tick(0.0);
    assert_eq!(dmx(&c, PAR1 + 3), 255);
    assert_eq!(dmx(&c, PAR1 + 1), 0, "cue values override preset values");
}

#[test]
fn record_cue_creates_and_updates() {
    let s = show();
    let f = frame(&[]);
    let fid = f.id;
    let mut c = core_with(&s, vec![], vec![f], vec![]);
    let rev = c.project_rev();
    c.apply(
        Command::SetProgrammer {
            fixtures: vec![s.mh1],
            attribute: Attribute::Pan,
            value: 0.3,
        },
        0.0,
    );
    let id = new_id();
    c.apply(
        Command::RecordCue {
            cue: id,
            name: "Verse".into(),
            frame: Some(fid),
        },
        0.0,
    );
    assert!(c.project_rev() > rev);
    let rec = c.project().cue(id).expect("recorded");
    assert_eq!(rec.name, "Verse");
    assert_eq!(rec.values[&s.mh1][&Attribute::Pan], 0.3);
    assert!(c.project().frame(fid).unwrap().cues.contains(&id));
    c.apply(Command::ClearProgrammer, 0.0);
    act(&mut c, id, 0.0);
    c.tick(1.0);
    assert!(approx(c.live_value(s.mh1, Attribute::Pan).unwrap(), 0.3));
    // Update existing (merge) while active.
    c.apply(
        Command::SetProgrammer {
            fixtures: vec![s.mh1],
            attribute: Attribute::Tilt,
            value: 0.1,
        },
        1.0,
    );
    c.apply(
        Command::RecordCue {
            cue: id,
            name: String::new(),
            frame: None,
        },
        1.0,
    );
    c.apply(Command::ClearProgrammer, 1.0);
    c.tick(2.0);
    let rec = c.project().cue(id).unwrap();
    assert_eq!(rec.name, "Verse");
    assert_eq!(rec.values[&s.mh1].len(), 2);
    assert!(approx(c.live_value(s.mh1, Attribute::Tilt).unwrap(), 0.1));
}

#[test]
fn record_in_blind_uses_blind_programmer() {
    let s = show();
    let mut c = core_with(&s, vec![], vec![], vec![]);
    c.apply(
        Command::SetProgrammer {
            fixtures: vec![s.par1],
            attribute: Attribute::Red,
            value: 1.0,
        },
        0.0,
    );
    c.apply(Command::SetBlind(true), 0.0);
    c.apply(
        Command::SetProgrammer {
            fixtures: vec![s.par2],
            attribute: Attribute::Green,
            value: 1.0,
        },
        0.0,
    );
    let id = new_id();
    c.apply(
        Command::RecordCue {
            cue: id,
            name: "b".into(),
            frame: None,
        },
        0.0,
    );
    let rec = c.project().cue(id).unwrap();
    assert!(rec.values.contains_key(&s.par2));
    assert!(!rec.values.contains_key(&s.par1));
}

#[test]
fn flash_bumps_and_releases() {
    let s = show();
    let a = cue(&[(s.par1, Attribute::Intensity, 1.0)], 5.0, 5.0);
    let ia = a.id;
    let mut c = core_with(&s, vec![a], vec![], vec![]);
    c.apply(Command::FlashCue { cue: ia, on: true }, 0.0);
    c.tick(0.0);
    assert_eq!(dmx(&c, PAR1), 255, "flash ignores fade time");
    c.apply(Command::FlashCue { cue: ia, on: false }, 0.1);
    c.tick(0.1);
    assert_eq!(dmx(&c, PAR1), 0);
}

#[test]
fn tap_tempo() {
    let s = show();
    let mut c = core_with(&s, vec![], vec![], vec![]);
    for t in [0.0, 0.5, 1.0, 1.5] {
        c.apply(Command::TapTempo, t);
    }
    assert!(approx(c.bpm(), 120.0));
    // A long pause starts a new measurement.
    for t in [10.0, 10.4, 10.8] {
        c.apply(Command::TapTempo, t);
    }
    assert!(approx(c.bpm(), 150.0));
    c.apply(Command::SetBpm(-3.0), 11.0);
    assert!(approx(c.bpm(), 150.0));
}

#[test]
fn second_universe_is_mapped() {
    let s = show();
    let a = cue(&[(s.par_u1, Attribute::Intensity, 1.0)], 0.0, 0.0);
    let ia = a.id;
    let mut c = core_with(&s, vec![a], vec![], vec![]);
    act(&mut c, ia, 0.0);
    c.tick(0.0);
    assert_eq!(c.dmx(1).unwrap()[0], 255);
    assert_eq!(dmx(&c, 1), 0);
}

#[test]
fn load_project_resets_playback() {
    let s = show();
    let a = cue(&[(s.par1, Attribute::Intensity, 1.0)], 0.0, 0.0);
    let ia = a.id;
    let mut c = core_with(&s, vec![a], vec![], vec![]);
    act(&mut c, ia, 0.0);
    c.tick(0.0);
    c.apply(Command::LoadProject(Box::new(Project::new("empty"))), 0.1);
    c.tick(0.1);
    assert_eq!(c.universe_ids(), &[0]);
    assert_eq!(dmx(&c, PAR1), 0);
    let mut st = EngineState::default();
    c.fill_state(&mut st);
    assert!(st.active_cues.is_empty());
}

#[test]
fn unknown_ids_and_bad_values_are_ignored() {
    let s = show();
    let mut c = core_with(&s, vec![], vec![], vec![]);
    c.apply(Command::ActivateCue { cue: new_id() }, 0.0);
    c.apply(Command::CuelistGo { cuelist: new_id() }, 0.0);
    c.apply(
        Command::SetFrameLevel {
            frame: new_id(),
            level: 0.3,
        },
        0.0,
    );
    c.apply(
        Command::SetProgrammer {
            fixtures: vec![new_id()],
            attribute: Attribute::Pan,
            value: 0.3,
        },
        0.0,
    );
    c.apply(
        Command::SetProgrammer {
            fixtures: vec![s.par1],
            attribute: Attribute::Intensity,
            value: f32::NAN,
        },
        0.0,
    );
    c.apply(
        Command::SetProgrammer {
            fixtures: vec![s.par1],
            attribute: Attribute::Pan,
            value: 1.0,
        },
        0.0,
    );
    c.tick(0.0);
    assert_eq!(dmx(&c, PAR1), 0);
}

#[test]
fn fade_out_does_not_hold_position_when_fixture_stays_lit() {
    // A lights MH1 at 50% pointing at pan 0.8; B on top lights it at 100%
    // pointing at 0.2. Releasing B leaves MH1 lit by A, so its position must
    // crossfade back to 0.8 during B's fade, not hold and then jump.
    let s = show();
    let a = cue(
        &[
            (s.mh1, Attribute::Intensity, 0.5),
            (s.mh1, Attribute::Pan, 0.8),
        ],
        0.0,
        0.0,
    );
    let b = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.0),
            (s.mh1, Attribute::Pan, 0.2),
        ],
        0.0,
        2.0,
    );
    let (ia, ib) = (a.id, b.id);
    let mut c = core_with(&s, vec![a, b], vec![], vec![]);
    let pan = |c: &Core| c.live_value(s.mh1, Attribute::Pan).unwrap();
    act(&mut c, ia, 0.0);
    act(&mut c, ib, 0.0);
    c.tick(0.0);
    assert!(approx(pan(&c), 0.2));
    rel(&mut c, ib, 1.0);
    c.tick(2.0);
    assert!(
        approx(pan(&c), 0.5),
        "halfway crossfade while lit, got {}",
        pan(&c)
    );
    let mut last = pan(&c);
    for i in 1..=12 {
        c.tick(2.0 + i as f64 * 0.1);
        let p = pan(&c);
        assert!(
            (p - last).abs() < 0.06,
            "no jump at end of fade: {last} -> {p}"
        );
        last = p;
    }
    assert!(approx(pan(&c), 0.8));
    assert!(approx(
        c.live_value(s.mh1, Attribute::Intensity).unwrap(),
        0.5
    ));
}

#[test]
fn live_programmer_intensity_prevents_fade_out_hold() {
    let s = show();
    let b = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.0),
            (s.mh1, Attribute::Pan, 0.0),
        ],
        0.0,
        2.0,
    );
    let ib = b.id;
    let mut c = core_with(&s, vec![b], vec![], vec![]);
    act(&mut c, ib, 0.0);
    c.apply(
        Command::SetProgrammer {
            fixtures: vec![s.mh1],
            attribute: Attribute::Intensity,
            value: 0.3,
        },
        0.0,
    );
    c.tick(0.0);
    rel(&mut c, ib, 1.0);
    c.tick(2.0);
    // Default pan 0.5, cue 0.0, halfway through the fade -> 0.25.
    assert!(approx(c.live_value(s.mh1, Attribute::Pan).unwrap(), 0.25));
}

#[test]
fn reactivating_a_fading_cue_does_not_jump() {
    let s = show();
    let m = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.0),
            (s.mh1, Attribute::Pan, 1.0),
        ],
        2.0,
        2.0,
    );
    let im = m.id;
    let mut c = core_with(&s, vec![m], vec![], vec![]);
    act(&mut c, im, 0.0);
    c.tick(0.0);
    c.tick(2.5);
    rel(&mut c, im, 3.0);
    c.tick(4.0);
    assert!(
        approx(c.live_value(s.mh1, Attribute::Pan).unwrap(), 1.0),
        "held while dimming"
    );
    act(&mut c, im, 4.0);
    c.tick(4.1);
    assert!(
        approx(c.live_value(s.mh1, Attribute::Pan).unwrap(), 1.0),
        "still held on re-activation"
    );
    let i = c.live_value(s.mh1, Attribute::Intensity).unwrap();
    assert!(
        i > 0.5 && i < 0.6,
        "fades up from the current level, got {i}"
    );
}

#[test]
fn patch_keeps_cue_and_recordable_motion_with_other_programmer_effects() {
    let s = show();
    let a = cue(&[(s.mh1, Attribute::Intensity, 1.0)], 0.0, 0.0);
    let id = a.id;
    let mut c = core_with(&s, vec![a], vec![], vec![]);
    act(&mut c, id, 0.0);
    let mut pan = sine_effect(vec![s.mh1], 1.0, 0.0, false);
    pan.attribute = Attribute::Pan;
    pan.samples = vec![0.25, 0.75];
    let mut color = sine_effect(vec![s.par1], 1.0, 0.0, false);
    color.attribute = Attribute::Red;
    color.samples = vec![0.6];
    c.apply(
        Command::SetProgrammerEffects {
            source: PreviewSource::Live,
            effects: vec![color],
        },
        0.0,
    );
    c.apply(
        Command::SetPositionEffects {
            source: PreviewSource::Live,
            effects: vec![pan],
        },
        0.0,
    );
    c.tick(0.0);
    assert_eq!(dmx(&c, MH1 + 1), 64);
    let mut fixtures = s.project.fixtures.clone();
    let mut extra = fixtures[0].clone();
    extra.universe = 3;
    extra.id = new_id();
    fixtures.push(extra);
    c.apply(
        Command::PatchFixtures {
            profiles: s.project.profiles.clone(),
            fixtures,
        },
        0.1,
    );
    c.tick(0.5);
    c.tick(0.51);
    assert!(c.universe_ids().contains(&3));
    assert_eq!(dmx(&c, MH1), 255);
    assert_eq!(dmx(&c, MH1 + 1), 191);
    assert_eq!(c.live_value(s.par1, Attribute::Red), Some(0.6));
    let recorded = new_id();
    c.apply(
        Command::RecordCue {
            cue: recorded,
            name: "combined".into(),
            frame: None,
        },
        0.51,
    );
    assert_eq!(c.project.cue(recorded).unwrap().effects.len(), 2);
    c.apply(Command::ClearProgrammer, 0.52);
    c.tick(0.53);
    assert_eq!(c.live_value(s.mh1, Attribute::Pan), Some(0.5));
}

#[test]
fn move_while_black_prepares_path_with_spread_and_respects_programmer() {
    let s = show();
    let dark = cue(
        &[
            (s.mh1, Attribute::Intensity, 0.0),
            (s.mh2, Attribute::Intensity, 0.0),
        ],
        0.0,
        0.0,
    );
    let mut next = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.0),
            (s.mh2, Attribute::Intensity, 1.0),
        ],
        0.0,
        0.0,
    );
    let mut pan = sine_effect(vec![s.mh1, s.mh2], 1.0, 1.0, false);
    pan.attribute = Attribute::Pan;
    pan.samples = vec![0.25, 0.75];
    let mut tilt = pan.clone();
    tilt.id = new_id();
    tilt.attribute = Attribute::Tilt;
    tilt.samples = vec![0.8, 0.3];
    next.effects = vec![pan, tilt];
    let list = Cuelist {
        id: new_id(),
        name: "Motion".into(),
        cues: vec![dark.id, next.id],
    };
    let go = Command::CuelistGo { cuelist: list.id };
    for enabled in [false, true] {
        next.move_while_black = enabled;
        let mut c = core_with(
            &s,
            vec![dark.clone(), next.clone()],
            vec![],
            vec![list.clone()],
        );
        c.apply(go.clone(), 0.0);
        c.apply(
            Command::SetProgrammer {
                fixtures: vec![s.mh1],
                attribute: Attribute::Intensity,
                value: 1.0,
            },
            0.0,
        );
        c.tick(0.0);
        assert_eq!(dmx(&c, MH1 + 1), 128);
        assert_eq!(dmx(&c, MH2), 0);
        assert_eq!(dmx(&c, MH2 + 1), if enabled { 191 } else { 128 });
        c.apply(Command::ClearProgrammer, 0.1);
        c.tick(0.2);
        c.tick(0.7);
        assert_eq!(dmx(&c, MH1), 0);
        assert_eq!(dmx(&c, MH1 + 1), if enabled { 64 } else { 128 });
        assert_eq!(dmx(&c, MH1 + 3), if enabled { 204 } else { 128 });
        c.apply(go.clone(), 0.7);
        c.tick(0.7);
        assert_eq!(dmx(&c, MH1), 255);
        assert_eq!(dmx(&c, MH1 + 1), 64);
    }
}

#[test]
fn chorus_stays_dark_and_stationary_before_ramping_up() {
    let s = show();
    let cue = ld_core::chorus::cue(&s.project, &[s.mh1, s.mh2]).unwrap();
    let id = cue.id;
    let frame = new_id();
    let mut c = core_with(&s, vec![], vec![], vec![]);
    c.apply(
        Command::AddCue {
            cue: Box::new(cue),
            frame,
            page: None,
        },
        0.0,
    );
    assert_eq!(c.project.frames[0].cues, vec![id]);
    c.tick(0.0);
    act(&mut c, id, 1.0);
    c.tick(1.01);
    let start = [dmx(&c, MH1 + 1), dmx(&c, MH1 + 3)];
    assert_ne!(start[1], 128);
    for time in [1.1, 1.8, 2.49, 2.5] {
        c.tick(time);
        assert_eq!(dmx(&c, MH1), 0);
        assert_eq!(dmx(&c, MH2), 0);
        assert_eq!(start, [dmx(&c, MH1 + 1), dmx(&c, MH1 + 3)]);
    }
    c.tick(3.3);
    assert!((1..=113).contains(&dmx(&c, MH1)));
    c.tick(5.0);
    assert!(dmx(&c, MH2) > 0);
    assert_ne!(start, [dmx(&c, MH1 + 1), dmx(&c, MH1 + 3)]);
    rel(&mut c, id, 5.1);
    c.tick(7.2);
    assert_eq!(dmx(&c, MH1), 0);
}

#[test]
fn chorus_waits_for_previous_look_to_fade_before_starting_its_dark_hold() {
    let s = show();
    let prior = cue(
        &[
            (s.mh1, Attribute::Intensity, 1.0),
            (s.mh1, Attribute::Pan, 0.23),
        ],
        0.0,
        2.0,
    );
    let drift = ld_core::chorus::cue(&s.project, &[s.mh1]).unwrap();
    let (one, two) = (prior.id, drift.id);
    let frame = Frame {
        id: new_id(),
        name: "looks".into(),
        cues: vec![one, two],
        level: 1.0,
        speed: 1.0,
    };
    let mut c = core_with(&s, vec![prior, drift], vec![frame], vec![]);
    act(&mut c, one, 0.0);
    c.tick(0.1);
    act(&mut c, two, 0.2);
    c.tick(2.0);
    assert!(approx(c.live_value(s.mh1, Attribute::Pan).unwrap(), 0.23));
    c.tick(2.21);
    c.tick(2.24);
    assert_eq!(dmx(&c, MH1), 0);
    let target = dmx(&c, MH1 + 3);
    assert!(target > 128);
    c.tick(3.7);
    assert_eq!(dmx(&c, MH1), 0);
    assert_eq!(dmx(&c, MH1 + 3), target);
    c.tick(4.5);
    assert!(dmx(&c, MH1) > 0);
}
