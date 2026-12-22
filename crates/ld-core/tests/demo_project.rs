//! Builds a realistic church sanctuary demo project in code, writes it to
//! `examples/sanctuary.json`, and checks that the file round-trips and that
//! the patch is valid (footprints fit in a universe, no address overlaps).

use std::collections::BTreeMap;

use ld_core::*;
use uuid::Uuid;

const OUT_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/sanctuary.json");

const COLOR_SLOTS: [(&str, [f32; 3]); 8] = [
    ("Open", [1.0, 1.0, 1.0]),
    ("Red", [1.0, 0.0, 0.0]),
    ("Green", [0.0, 1.0, 0.0]),
    ("Blue", [0.0, 0.0, 1.0]),
    ("Amber", [1.0, 0.75, 0.0]),
    ("Cyan", [0.0, 1.0, 1.0]),
    ("Magenta", [1.0, 0.0, 1.0]),
    ("Yellow", [1.0, 1.0, 0.0]),
];

const GOBO_NAMES: [&str; 8] = [
    "Open",
    "Dots",
    "Lines",
    "Stars",
    "Breakup",
    "Rings",
    "Triangles",
    "Circles",
];

fn uid(n: u128) -> Id {
    Uuid::from_u128(n)
}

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
        label: label.to_string(),
        color,
    }
}

/// Eight 32-value slots covering the full DMX byte.
fn wheel_range(index: usize, label: &str, color: Option<[f32; 3]>) -> Range {
    let from = (index * 32) as u8;
    range(from, from + 31, label, color)
}

/// Normalized value that lands in the middle of wheel slot `index`.
fn slot_value(index: usize) -> f32 {
    (index * 32 + 16) as f32 / 255.0
}

/// Generic 8-channel RGBW LED PAR.
fn par_profile(id: Id) -> FixtureProfile {
    let mut shutter = ch(Attribute::Shutter, 5);
    shutter.ranges = vec![range(0, 9, "Open", None), range(10, 255, "Strobe", None)];
    let mut program = ch(Attribute::Control, 6);
    program.ranges = vec![
        range(0, 9, "Manual", None),
        range(10, 255, "Auto program", None),
    ];
    FixtureProfile {
        id,
        manufacturer: "Generic".into(),
        model: "RGBW LED PAR".into(),
        kind: FixtureKind::Par,
        modes: vec![Mode {
            name: "8ch".into(),
            footprint: 8,
            channels: vec![
                ch(Attribute::Intensity, 0),
                ch(Attribute::Red, 1),
                ch(Attribute::Green, 2),
                ch(Attribute::Blue, 3),
                ch(Attribute::White, 4),
                shutter,
                program,
                // Fade / speed control byte.
                ch(Attribute::Control, 7),
            ],
        }],
        physical: Physical::default(),
    }
}

/// Generic 10-channel moving head spot with 16-bit pan and tilt.
fn mover_profile(id: Id) -> FixtureProfile {
    let mut pan = ch(Attribute::Pan, 0);
    pan.fine_offset = Some(1);
    pan.default = 0.5;
    let mut tilt = ch(Attribute::Tilt, 2);
    tilt.fine_offset = Some(3);
    tilt.default = 0.5;
    let mut shutter = ch(Attribute::Shutter, 6);
    shutter.default = 0.05;
    shutter.ranges = vec![
        range(0, 9, "Closed", None),
        range(10, 19, "Open", None),
        range(20, 255, "Strobe", None),
    ];
    let mut colour = ch(Attribute::ColorWheel, 7);
    colour.ranges = COLOR_SLOTS
        .iter()
        .enumerate()
        .map(|(i, (label, rgb))| wheel_range(i, label, Some(*rgb)))
        .collect();
    let mut gobo = ch(Attribute::Gobo, 8);
    gobo.ranges = GOBO_NAMES
        .iter()
        .enumerate()
        .map(|(i, label)| wheel_range(i, label, None))
        .collect();
    FixtureProfile {
        id,
        manufacturer: "Generic".into(),
        model: "Moving Head Spot".into(),
        kind: FixtureKind::MovingHead,
        modes: vec![Mode {
            name: "10ch".into(),
            footprint: 10,
            channels: vec![
                pan,
                tilt,
                ch(Attribute::PanTiltSpeed, 4),
                ch(Attribute::Intensity, 5),
                shutter,
                colour,
                gobo,
                ch(Attribute::Zoom, 9),
            ],
        }],
        physical: Physical {
            pan_range: 540.0,
            tilt_range: 270.0,
            beam_angle_min: 12.0,
            beam_angle_max: 30.0,
        },
    }
}

/// Generic 2-channel warm white dimmer with colour temperature (Cto) control.
fn house_profile(id: Id) -> FixtureProfile {
    FixtureProfile {
        id,
        manufacturer: "Generic".into(),
        model: "Warm White Dimmer".into(),
        kind: FixtureKind::Dimmer,
        modes: vec![Mode {
            name: "2ch".into(),
            footprint: 2,
            channels: vec![ch(Attribute::Intensity, 0), ch(Attribute::Cto, 1)],
        }],
        physical: Physical::default(),
    }
}

fn patch(
    id: Id,
    name: &str,
    profile: Id,
    mode: &str,
    address: u16,
    position: [f32; 3],
    rotation: [f32; 3],
) -> PatchedFixture {
    PatchedFixture {
        id,
        name: name.into(),
        profile,
        mode: mode.into(),
        universe: 0,
        address,
        position,
        rotation,
        invert_pan: false,
        invert_tilt: false,
    }
}

/// Per-fixture attribute values for a set of fixtures.
fn values(fixtures: &[Id], attrs: &[(Attribute, f32)]) -> Values {
    let attrs: BTreeMap<Attribute, f32> = attrs.iter().copied().collect();
    fixtures.iter().map(|f| (*f, attrs.clone())).collect()
}

fn preset(n: u128, name: &str, values: Values) -> Preset {
    Preset {
        id: uid(0x600 + n),
        name: name.into(),
        values,
        effects: vec![],
    }
}

fn fade(fade_in: f32, fade_out: f32, curve: FadeCurve) -> Timing {
    Timing {
        move_in_black: 0.0,
        fade_in,
        fade_out,
        curve_in: curve,
        curve_out: curve,
        follow: None,
    }
}

fn cue(
    n: u128,
    number: f32,
    name: &str,
    preset_n: u128,
    timing: Timing,
    color: Option<[f32; 3]>,
) -> Cue {
    Cue {
        id: uid(0x700 + n),
        name: name.into(),
        number: Some(number),
        presets: vec![uid(0x600 + preset_n)],
        values: Values::new(),
        effects: vec![],
        timing,
        priority: 5,
        move_while_black: true,
        color,
    }
}

fn build_sanctuary() -> Project {
    let par_profile_id = uid(0x100);
    let mover_profile_id = uid(0x101);
    let house_profile_id = uid(0x102);

    let par_ids: Vec<Id> = (0..8).map(|i| uid(0x200 + i)).collect();
    let mover_ids: Vec<Id> = (0..4).map(|i| uid(0x300 + i)).collect();
    let house_ids: Vec<Id> = (0..4).map(|i| uid(0x400 + i)).collect();
    let all: Vec<Id> = par_ids
        .iter()
        .chain(&mover_ids)
        .chain(&house_ids)
        .copied()
        .collect();

    let mut project = Project::new("Sunday Sanctuary Demo");
    project.profiles = vec![
        par_profile(par_profile_id),
        mover_profile(mover_profile_id),
        house_profile(house_profile_id),
    ];

    // Stage: 14 m wide, 10 m deep (z towards audience), 7 m high.
    project.stage = Stage {
        size: [14.0, 10.0, 7.0],
        trusses: vec![
            Truss {
                id: uid(0xB00),
                name: "Front Truss".into(),
                start: [-6.0, 5.5, 7.5],
                end: [6.0, 5.5, 7.5],
            },
            Truss {
                id: uid(0xB01),
                name: "Rear Truss".into(),
                start: [-6.0, 6.5, 2.0],
                end: [6.0, 6.5, 2.0],
            },
        ],
    };

    // Patch: PARs 1-64, movers 65-104, house lights 105-112, all on universe 0.
    for (i, id) in par_ids.iter().enumerate() {
        let x = -6.0 + i as f32 * 12.0 / 7.0;
        project.fixtures.push(patch(
            *id,
            &format!("PAR {}", i + 1),
            par_profile_id,
            "8ch",
            1 + 8 * i as u16,
            [x, 5.5, 7.5],
            [0.0, -30.0, 0.0],
        ));
    }
    for (i, id) in mover_ids.iter().enumerate() {
        let x = -4.5 + i as f32 * 3.0;
        project.fixtures.push(patch(
            *id,
            &format!("MH {}", i + 1),
            mover_profile_id,
            "10ch",
            65 + 10 * i as u16,
            [x, 6.5, 2.0],
            [0.0, 0.0, 0.0],
        ));
    }
    for (i, id) in house_ids.iter().enumerate() {
        let x = -5.0 + i as f32 * (10.0 / 3.0);
        project.fixtures.push(patch(
            *id,
            &format!("House {}", i + 1),
            house_profile_id,
            "2ch",
            105 + 2 * i as u16,
            [x, 6.8, 9.0],
            [0.0, 0.0, 0.0],
        ));
    }

    project.groups = vec![
        Group {
            id: uid(0x500),
            name: "Front Wash".into(),
            fixtures: par_ids.clone(),
        },
        Group {
            id: uid(0x501),
            name: "Movers".into(),
            fixtures: mover_ids.clone(),
        },
        Group {
            id: uid(0x502),
            name: "House".into(),
            fixtures: house_ids.clone(),
        },
    ];

    project.presets = vec![
        preset(
            1,
            "Walk-in Warm",
            values(
                &par_ids,
                &[
                    (Attribute::Intensity, 0.5),
                    (Attribute::Red, 1.0),
                    (Attribute::Green, 0.6),
                    (Attribute::Blue, 0.25),
                    (Attribute::White, 0.5),
                ],
            ),
        ),
        preset(
            2,
            "Worship Blue",
            values(
                &par_ids,
                &[
                    (Attribute::Intensity, 0.7),
                    (Attribute::Red, 0.0),
                    (Attribute::Green, 0.2),
                    (Attribute::Blue, 1.0),
                    (Attribute::White, 0.0),
                ],
            ),
        ),
        preset(
            3,
            "Warm Teaching",
            values(
                &par_ids,
                &[
                    (Attribute::Intensity, 0.8),
                    (Attribute::Red, 1.0),
                    (Attribute::Green, 0.75),
                    (Attribute::Blue, 0.45),
                    (Attribute::White, 0.9),
                ],
            ),
        ),
        preset(
            4,
            "Altar Call",
            values(
                &par_ids,
                &[
                    (Attribute::Intensity, 0.6),
                    (Attribute::Red, 1.0),
                    (Attribute::Green, 0.85),
                    (Attribute::Blue, 0.6),
                    (Attribute::White, 1.0),
                ],
            ),
        ),
        preset(
            5,
            "Baptism Aqua",
            values(
                &par_ids,
                &[
                    (Attribute::Intensity, 0.75),
                    (Attribute::Red, 0.0),
                    (Attribute::Green, 0.8),
                    (Attribute::Blue, 0.8),
                    (Attribute::White, 0.2),
                ],
            ),
        ),
        preset(
            6,
            "Full Wash",
            values(
                &par_ids,
                &[
                    (Attribute::Intensity, 1.0),
                    (Attribute::Red, 1.0),
                    (Attribute::Green, 1.0),
                    (Attribute::Blue, 1.0),
                    (Attribute::White, 1.0),
                ],
            ),
        ),
        preset(
            7,
            "Movers Altar",
            values(
                &mover_ids,
                &[
                    (Attribute::Intensity, 1.0),
                    (Attribute::Pan, 0.5),
                    (Attribute::Tilt, 0.75),
                    (Attribute::Shutter, 0.05),
                    (Attribute::ColorWheel, 0.0),
                    (Attribute::Gobo, 0.0),
                    (Attribute::Zoom, 0.3),
                ],
            ),
        ),
        preset(
            8,
            "Movers Red Dots",
            values(
                &mover_ids,
                &[
                    (Attribute::Intensity, 1.0),
                    (Attribute::Pan, 0.5),
                    (Attribute::Tilt, 0.5),
                    (Attribute::Shutter, 0.05),
                    (Attribute::ColorWheel, slot_value(1)),
                    (Attribute::Gobo, slot_value(1)),
                    (Attribute::Zoom, 0.5),
                ],
            ),
        ),
        preset(
            9,
            "House Half",
            values(
                &house_ids,
                &[(Attribute::Intensity, 0.5), (Attribute::Cto, 0.0)],
            ),
        ),
        preset(
            10,
            "House Full",
            values(
                &house_ids,
                &[(Attribute::Intensity, 1.0), (Attribute::Cto, 0.0)],
            ),
        ),
        preset(11, "Blackout", values(&all, &[(Attribute::Intensity, 0.0)])),
    ];

    project.cues = vec![
        cue(
            1,
            1.0,
            "Walk-in",
            1,
            fade(5.0, 3.0, FadeCurve::EaseInOut),
            None,
        ),
        cue(
            2,
            2.0,
            "House Half",
            9,
            fade(3.0, 3.0, FadeCurve::EaseInOut),
            None,
        ),
        cue(
            3,
            3.0,
            "Worship Blue",
            2,
            fade(3.0, 2.0, FadeCurve::EaseOut),
            Some([0.0, 0.2, 1.0]),
        ),
        cue(
            4,
            4.0,
            "Movers Altar",
            7,
            fade(4.0, 4.0, FadeCurve::Linear),
            None,
        ),
        cue(
            5,
            5.0,
            "Warm Teaching",
            3,
            fade(2.0, 2.0, FadeCurve::Linear),
            Some([1.0, 0.75, 0.45]),
        ),
        cue(
            6,
            6.0,
            "Altar Call",
            4,
            fade(1.0, 2.0, FadeCurve::EaseIn),
            Some([1.0, 0.85, 0.6]),
        ),
        {
            let mut timing = fade(3.0, 3.0, FadeCurve::EaseInOut);
            timing.follow = Some(90.0);
            cue(7, 7.0, "Baptism", 5, timing, Some([0.0, 0.8, 0.8]))
        },
        cue(
            8,
            8.0,
            "Movers Red Dots",
            8,
            fade(2.0, 2.0, FadeCurve::Linear),
            None,
        ),
        cue(
            9,
            9.0,
            "House Full",
            10,
            fade(1.0, 1.0, FadeCurve::Linear),
            None,
        ),
        cue(
            10,
            10.0,
            "Full Wash",
            6,
            fade(0.5, 0.5, FadeCurve::Linear),
            None,
        ),
        cue(
            11,
            11.0,
            "Blackout",
            11,
            fade(2.0, 4.0, FadeCurve::Linear),
            None,
        ),
    ];

    // Three frames, one per fixture group. At most one cue per frame is live.
    project.frames = vec![
        Frame {
            id: uid(0x800),
            name: "Front Wash".into(),
            cues: [1, 3, 5, 6, 7, 10].iter().map(|n| uid(0x700 + n)).collect(),
            level: 1.0,
            speed: 1.0,
        },
        Frame {
            id: uid(0x801),
            name: "Movers".into(),
            cues: [4, 8].iter().map(|n| uid(0x700 + n)).collect(),
            level: 1.0,
            speed: 1.0,
        },
        Frame {
            id: uid(0x802),
            name: "House".into(),
            cues: [2, 9, 11].iter().map(|n| uid(0x700 + n)).collect(),
            level: 1.0,
            speed: 1.0,
        },
    ];

    project.pages = vec![LivePage {
        id: uid(0xA00),
        name: "Main".into(),
        frames: vec![uid(0x800), uid(0x801), uid(0x802)],
    }];

    project.cuelists = vec![Cuelist {
        id: uid(0x900),
        name: "Sunday Service".into(),
        cues: (1..=11).map(|n| uid(0x700 + n)).collect(),
    }];

    project.outputs = vec![OutputConfig::ArtNet {
        universe: 0,
        target: "255.255.255.255".into(),
        net_universe: 0,
    }];

    project.cameras = vec![SavedCamera {
        name: "FOH".into(),
        eye: [0.0, 2.2, 16.0],
        target: [0.0, 2.5, 4.0],
        fov_deg: 45.0,
    }];

    project
}

/// Footprint fits in a universe, every channel sits inside its footprint, and
/// no two fixtures on the same universe share a DMX address.
fn check_patch(p: &Project) {
    let mut spans: Vec<(u16, usize, usize, String)> = Vec::new();
    for f in &p.fixtures {
        let profile = p
            .profile(f.profile)
            .unwrap_or_else(|| panic!("{}: unknown profile", f.name));
        let mode = profile
            .mode(&f.mode)
            .unwrap_or_else(|| panic!("{}: unknown mode {}", f.name, f.mode));
        assert!(
            (1..=512).contains(&f.address),
            "{}: address {} out of range",
            f.name,
            f.address
        );
        let start = f.address as usize - 1;
        let end = start + mode.footprint as usize;
        assert!(
            end <= UNIVERSE_SIZE,
            "{}: footprint ends at channel {end}, past 512",
            f.name
        );
        for c in &mode.channels {
            let highest = c.offset.max(c.fine_offset.unwrap_or(0));
            assert!(
                (highest as usize) < mode.footprint as usize,
                "{}: channel offset {highest} outside footprint",
                f.name
            );
        }
        spans.push((f.universe, start, end, f.name.clone()));
    }
    for (i, a) in spans.iter().enumerate() {
        for b in &spans[i + 1..] {
            if a.0 == b.0 {
                assert!(a.2 <= b.1 || b.2 <= a.1, "{} overlaps {}", a.3, b.3);
            }
        }
    }
}

/// Every id reference resolves, and preset attributes exist on the fixtures they target.
fn check_references(p: &Project) {
    for g in &p.groups {
        for f in &g.fixtures {
            assert!(
                p.fixture(*f).is_some(),
                "group {} references missing fixture",
                g.name
            );
        }
    }
    for preset in &p.presets {
        for (fid, attrs) in &preset.values {
            let f = p
                .fixture(*fid)
                .unwrap_or_else(|| panic!("preset {} targets missing fixture", preset.name));
            let mode = p
                .profile(f.profile)
                .and_then(|pr| pr.mode(&f.mode))
                .expect("fixture mode");
            for attr in attrs.keys() {
                assert!(
                    mode.channels.iter().any(|c| c.attribute == *attr),
                    "preset {}: {:?} not in mode of {}",
                    preset.name,
                    attr,
                    f.name
                );
            }
        }
    }
    for c in &p.cues {
        for pid in &c.presets {
            assert!(
                p.preset(*pid).is_some(),
                "cue {} references missing preset",
                c.name
            );
        }
        let frames_with_cue = p.frames.iter().filter(|fr| fr.cues.contains(&c.id)).count();
        assert_eq!(
            frames_with_cue, 1,
            "cue {} must sit in exactly one frame",
            c.name
        );
    }
    for fr in &p.frames {
        for cid in &fr.cues {
            assert!(
                p.cue(*cid).is_some(),
                "frame {} references missing cue",
                fr.name
            );
        }
    }
    for cl in &p.cuelists {
        for cid in &cl.cues {
            assert!(
                p.cue(*cid).is_some(),
                "cuelist {} references missing cue",
                cl.name
            );
        }
    }
    for page in &p.pages {
        for fid in &page.frames {
            assert!(
                p.frames.iter().any(|fr| fr.id == *fid),
                "page {} references missing frame",
                page.name
            );
        }
    }
}

#[test]
fn sanctuary_demo_roundtrips_and_patches_cleanly() {
    let project = build_sanctuary();

    assert_eq!(project.schema_version, SCHEMA_VERSION);
    assert_eq!(
        project.fixtures.len(),
        8 + 4 + 4,
        "8 PARs, 4 movers, 4 house lights"
    );
    assert_eq!(project.groups.len(), 3);
    assert_eq!(project.presets.len(), 11);
    assert_eq!(project.cues.len(), 11);
    assert_eq!(project.frames.len(), 3);
    assert_eq!(project.cuelists.len(), 1);
    assert_eq!(project.cameras.len(), 1);
    assert_eq!(project.stage.trusses.len(), 2);
    assert_eq!(
        project.outputs,
        vec![OutputConfig::ArtNet {
            universe: 0,
            target: "255.255.255.255".into(),
            net_universe: 0
        }]
    );

    check_patch(&project);
    check_references(&project);

    let json = serde_json::to_string_pretty(&project).expect("serialize project");
    std::fs::write(OUT_PATH, &json).expect("write examples/sanctuary.json");

    let text = std::fs::read_to_string(OUT_PATH).expect("read back examples/sanctuary.json");
    let back: Project = serde_json::from_str(&text).expect("parse examples/sanctuary.json");
    assert_eq!(back, project, "file must round-trip to the same project");
}
