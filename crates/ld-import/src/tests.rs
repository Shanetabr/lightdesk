use plist::{Dictionary, Uid, Value};

use super::*;
use ld_core::{Attribute, FixtureKind};

/// Tiny builder for synthetic NSKeyedArchiver plists.
struct B {
    objs: Vec<Value>,
}

impl B {
    fn new() -> Self {
        B {
            objs: vec![Value::String("$null".into())],
        }
    }
    fn add(&mut self, v: Value) -> Value {
        self.objs.push(v);
        Value::Uid(Uid::new(self.objs.len() as u64 - 1))
    }
    fn class(&mut self, name: &str) -> Value {
        let mut d = Dictionary::new();
        d.insert("$classname".into(), name.into());
        d.insert("$classes".into(), Value::Array(vec![name.into()]));
        self.add(Value::Dictionary(d))
    }
    fn obj(&mut self, class: &str, fields: Vec<(&str, Value)>) -> Value {
        let c = self.class(class);
        let mut d = Dictionary::new();
        d.insert("$class".into(), c);
        for (k, v) in fields {
            d.insert(k.into(), v);
        }
        self.add(Value::Dictionary(d))
    }
    fn s(&mut self, s: &str) -> Value {
        self.add(Value::String(s.into()))
    }
    fn array(&mut self, items: Vec<Value>) -> Value {
        self.obj("NSArray", vec![("NS.objects", Value::Array(items))])
    }
    fn dict(&mut self, items: Vec<(&str, Value)>) -> Value {
        let keys: Vec<Value> = items.iter().map(|(k, _)| self.s(k)).collect();
        let vals: Vec<Value> = items.into_iter().map(|(_, v)| v).collect();
        self.obj(
            "NSDictionary",
            vec![
                ("NS.keys", Value::Array(keys)),
                ("NS.objects", Value::Array(vals)),
            ],
        )
    }
    fn uuid(&mut self, n: u8) -> Value {
        self.obj("NSUUID", vec![("NS.uuidbytes", Value::Data(vec![n; 16]))])
    }
    fn setting(&mut self, from: i64, to: i64, params: Vec<(&str, Value)>) -> Value {
        let arr = self.obj(
            "_NSKeyedCoderOldStyleArray",
            vec![
                ("NS.count", 2.into()),
                ("$0", from.into()),
                ("$1", to.into()),
            ],
        );
        let p = self.dict(params);
        self.obj("LXSetting", vec![("$0", arr), ("params", p)])
    }
    fn cap(&mut self, class: &str, channel: i64, settings: Vec<Value>) -> Value {
        let s = self.array(settings);
        self.obj(
            class,
            vec![
                ("channel", channel.into()),
                ("settings", s),
                ("condition", Value::Uid(Uid::new(0))),
            ],
        )
    }
    fn finish(self, top: Vec<(&str, Value)>) -> Vec<u8> {
        let mut t = Dictionary::new();
        for (k, v) in top {
            t.insert(k.into(), v);
        }
        let mut root = Dictionary::new();
        root.insert("$archiver".into(), "NSKeyedArchiver".into());
        root.insert("$version".into(), 100000.into());
        root.insert("$objects".into(), Value::Array(self.objs));
        root.insert("$top".into(), Value::Dictionary(t));
        let mut out = Vec::new();
        Value::Dictionary(root).to_writer_binary(&mut out).unwrap();
        out
    }
}

fn mover_profile(b: &mut B, uuid: u8) -> Value {
    let none: Vec<(&str, Value)> = vec![];
    let s_int = b.setting(0, -1, none.clone());
    let intensity = b.cap("LXIntensityCapability", 0, vec![s_int]);
    let s_pan = b.setting(0, -1, none.clone());
    let pan = b.cap("LXPanCapability", 1, vec![s_pan]);
    let s_panf = b.setting(0, -1, none.clone());
    let panf = b.cap("LXPanFineCapability", 2, vec![s_panf]);
    let s_tilt = b.setting(0, -1, none.clone());
    let tilt = b.cap("LXTiltCapability", 3, vec![s_tilt]);
    let name = b.s("Red");
    let s_red = b.setting(0, -1, vec![("componentName", name)]);
    let red = b.cap("LXColorComponentCapability", 4, vec![s_red]);
    let min = Value::Integer(10.into());
    let max = Value::Integer(40.into());
    let s_zoom = b.setting(0, -1, vec![("minAngle", min), ("maxAngle", max)]);
    let zoom = b.cap("LXZoomCapability", 5, vec![s_zoom]);
    let mut shutter_settings = Vec::new();
    for (from, to, mode) in [(0, 9, 0), (10, 19, 1), (20, -1, 2)] {
        shutter_settings.push(b.setting(from, to, vec![("mode", Value::Integer(mode.into()))]));
    }
    let shutter = b.cap("LXShutterStrobeCapability", 6, shutter_settings);
    let col = b.obj("LXRGBColor", vec![("Cmps", Value::Data(vec![255, 0, 0]))]);
    let w0 = b.setting(0, 4, vec![("color", col)]);
    let wheel = b.cap("LXColorWheelCapability", 7, vec![w0]);
    let cname = b.s("Weird");
    let s_cust = b.setting(0, -1, vec![("name", cname)]);
    let custom = b.cap("LXCustomCapability", 8, vec![s_cust]);
    let unknown = b.cap("LXTotallyNewCapability", 9, vec![]);
    let caps = b.array(vec![
        intensity, pan, panf, tilt, red, zoom, shutter, wheel, custom, unknown,
    ]);
    let cname = b.s("Standard");
    let pers = b.obj(
        "LXPersonality",
        vec![
            ("capabilities", caps),
            ("footprint", 10.into()),
            ("customName", cname),
        ],
    );
    let pers = b.array(vec![pers]);
    let name = b.s("Test Spot");
    let man = b.s("Acme");
    let u = b.uuid(uuid);
    b.obj(
        "LXFixtureProfile",
        vec![
            ("name", name),
            ("manufacturer", man),
            ("type", 2.into()),
            ("panRange", Value::Real(540.0)),
            ("tiltRange", Value::Real(270.0)),
            ("UUID", u),
            ("personalities", pers),
        ],
    )
}

#[test]
fn imports_synthetic_moving_head() {
    let mut b = B::new();
    let p = mover_profile(&mut b, 7);
    let bytes = b.finish(vec![("fixtureProfile", p)]);
    let (prof, report) = import_fxt_bytes(&bytes).unwrap();
    assert_eq!(prof.model, "Test Spot");
    assert_eq!(prof.manufacturer, "Acme");
    assert_eq!(prof.kind, FixtureKind::MovingHead);
    assert_eq!(prof.id, uuid::Uuid::from_bytes([7; 16]));
    assert_eq!(prof.physical.pan_range, 540.0);
    assert_eq!(prof.physical.tilt_range, 270.0);
    assert_eq!(
        (prof.physical.beam_angle_min, prof.physical.beam_angle_max),
        (10.0, 40.0)
    );
    let m = &prof.modes[0];
    assert_eq!(m.name, "Standard");
    assert_eq!(m.footprint, 10);
    let find = |a: Attribute| m.channels.iter().find(|c| c.attribute == a).unwrap();
    assert_eq!(find(Attribute::Intensity).offset, 0);
    let pan = find(Attribute::Pan);
    assert_eq!((pan.offset, pan.fine_offset), (1, Some(2)));
    assert_eq!(find(Attribute::Tilt).fine_offset, None);
    assert_eq!(find(Attribute::Red).offset, 4);
    let sh = find(Attribute::Shutter);
    assert_eq!(sh.ranges.len(), 3);
    assert_eq!(sh.ranges[2].from, 20);
    assert_eq!(sh.ranges[2].to, 255);
    assert!((sh.default - 10.0 / 255.0).abs() < 1e-6);
    let cw = find(Attribute::ColorWheel);
    assert_eq!(cw.ranges[0].color, Some([1.0, 0.0, 0.0]));
    // custom channel with a name becomes Control; the unknown class too
    assert_eq!(
        m.channels
            .iter()
            .filter(|c| c.attribute == Attribute::Control)
            .count(),
        2
    );
    let _ = report;
}

#[test]
fn unknown_and_orphan_fine_do_not_panic() {
    let mut b = B::new();
    let s = b.setting(0, -1, vec![]);
    let orphan = b.cap("LXTiltFineCapability", 3, vec![s]);
    let caps = b.array(vec![orphan]);
    let pers = b.obj("LXPersonality", vec![("capabilities", caps)]);
    let pers = b.array(vec![pers]);
    let name = b.s("X");
    let p = b.obj(
        "LXFixtureProfile",
        vec![
            ("name", name),
            ("type", 999.into()),
            ("personalities", pers),
        ],
    );
    let bytes = b.finish(vec![("fixtureProfile", p)]);
    let (prof, report) = import_fxt_bytes(&bytes).unwrap();
    assert_eq!(prof.kind, FixtureKind::Other);
    assert_eq!(prof.modes[0].footprint, 4);
    assert!(report
        .warnings
        .iter()
        .any(|w| w.contains("no coarse channel")));
}

#[test]
fn rejects_non_archives() {
    let mut out = Vec::new();
    Value::Dictionary(Dictionary::new())
        .to_writer_binary(&mut out)
        .unwrap();
    assert!(matches!(
        import_fxt_bytes(&out),
        Err(ImportError::NotArchive(_))
    ));
    assert!(import_fxt_bytes(b"garbage").is_err());
}

#[test]
fn wrong_class_is_error() {
    let mut b = B::new();
    let o = b.obj("NSObject", vec![]);
    let bytes = b.finish(vec![("fixtureProfile", o)]);
    assert!(import_fxt_bytes(&bytes).is_err());
}

#[test]
fn imports_project_patch() {
    let mut b = B::new();
    let prof = mover_profile(&mut b, 3);
    let profs = b.array(vec![prof]);
    let name = b.s("MH1");
    let fu = b.uuid(3);
    let fx_id = b.uuid(9);
    let fx = b.obj(
        "LXDMXFixture",
        vec![
            ("shortName", name),
            ("address", 19.into()),
            ("personalityIndex", 0.into()),
            ("fixtureProfileUUID", fu),
            ("UUID", fx_id),
        ],
    );
    let bad_name = b.s("Ghost");
    let bad_u = b.uuid(99);
    let bad = b.obj(
        "LXDMXFixture",
        vec![
            ("shortName", bad_name),
            ("fixtureProfileUUID", bad_u),
            ("address", 0.into()),
        ],
    );
    let fxs = b.array(vec![fx, bad]);
    let uni = b.obj(
        "LXDMXUniverse",
        vec![("index", 2.into()), ("fixtures", fxs)],
    );
    let unis = b.array(vec![uni]);
    let bytes = b.finish(vec![("fixtureProfiles", profs), ("universes", unis)]);
    let (project, report) = import_project_bytes(&bytes, "Demo").unwrap();
    assert_eq!(project.name, "Demo");
    assert_eq!(project.profiles.len(), 1);
    assert_eq!(project.fixtures.len(), 1);
    let f = &project.fixtures[0];
    assert_eq!(
        (f.name.as_str(), f.universe, f.address, f.mode.as_str()),
        ("MH1", 1, 20, "Standard")
    );
    assert!(report.warnings.iter().any(|w| w.contains("Ghost")));
}

#[test]
fn index_set_decoding() {
    let mut b = B::new();
    let one = b.obj(
        "NSIndexSet",
        vec![
            ("NSRangeCount", 1.into()),
            ("NSLocation", 5.into()),
            ("NSLength", 3.into()),
        ],
    );
    // Real library bytes: absolute (location, length) varint pairs.
    let data = b.obj(
        "NSMutableData",
        vec![(
            "NS.data",
            Value::Data(vec![0x00, 0x05, 0x0a, 0x05, 0x14, 0x05]),
        )],
    );
    let three = b.obj(
        "NSMutableIndexSet",
        vec![("NSRangeCount", 3.into()), ("NSRangeData", data)],
    );
    // Multi-byte varint location 200 = c8 01, length 2.
    let data = b.obj(
        "NSMutableData",
        vec![("NS.data", Value::Data(vec![0x01, 0x01, 0xc8, 0x01, 0x02]))],
    );
    let big = b.obj(
        "NSMutableIndexSet",
        vec![("NSRangeCount", 2.into()), ("NSRangeData", data)],
    );
    // Hostile: huge location/length, unterminated varint. Must not panic or blow up.
    let mut evil = vec![0xff; 9];
    evil.push(0x7f);
    evil.extend([0xff; 9]);
    evil.push(0x7f);
    evil.extend([0xff; 9]);
    evil.extend([0x7f, 0x80]);
    let data = b.obj("NSMutableData", vec![("NS.data", Value::Data(evil))]);
    let evil = b.obj(
        "NSMutableIndexSet",
        vec![("NSRangeCount", 5.into()), ("NSRangeData", data)],
    );
    let bytes = b.finish(vec![
        ("one", one),
        ("three", three),
        ("big", big),
        ("evil", evil),
    ]);
    let ar = Archive::from_bytes(&bytes).unwrap();
    assert_eq!(ar.top("one").unwrap().index_set(), vec![5, 6, 7]);
    let expect: Vec<u64> = (0..5).chain(10..15).chain(20..25).collect();
    assert_eq!(ar.top("three").unwrap().index_set(), expect);
    assert_eq!(ar.top("big").unwrap().index_set(), vec![1, 200, 201]);
    assert!(ar.top("evil").unwrap().index_set().len() <= 1 << 16);
}

#[test]
fn colour_wheel_colour_classes() {
    let mut b = B::new();
    let rgb_l = b.obj(
        "LXRGBColor",
        vec![("Cmps", Value::Data(vec![255, 255, 255]))],
    );
    let rgb_r = b.obj("LXRGBColor", vec![("Cmps", Value::Data(vec![255, 0, 0]))]);
    let split = b.obj(
        "LXSplitColor",
        vec![("leftColor", rgb_l), ("rightColor", rgb_r)],
    );
    let hsb = b.obj("LXHSBColor", vec![("Cmps", Value::Data(vec![0, 255, 255]))]);
    let ct = b.obj(
        "LXCorrectionColor",
        vec![("type", 0.into()), ("temperature", Value::Real(6600.0))],
    );
    let uvn = b.s("Ultraviolet");
    let uv = b.obj("LXBuiltInColor", vec![("name", uvn)]);
    let num = b.obj("LXNumericColor", vec![("number", 1.into())]);
    // A split colour that refers to itself must not recurse forever.
    let cyc_idx = b.objs.len() as u64 + 1; // class is pushed first, then the object
    let cyc = b.obj(
        "LXSplitColor",
        vec![
            ("leftColor", Value::Uid(Uid::new(cyc_idx))),
            ("rightColor", Value::Uid(Uid::new(cyc_idx))),
        ],
    );
    let slot_name = b.s("Deep Blue");
    let mut settings = Vec::new();
    for (i, c) in [split, hsb, ct, uv, num, cyc].into_iter().enumerate() {
        let i = i as i64 * 10;
        settings.push(b.setting(i, i + 9, vec![("color", c)]));
    }
    // Reversed bounds are normalised; an explicit name wins over "Slot N".
    settings.push(b.setting(-1, 100, vec![("name", slot_name)]));
    let wheel = b.cap("LXColorWheelCapability", 0, settings);
    let caps = b.array(vec![wheel]);
    let pers = b.obj("LXPersonality", vec![("capabilities", caps)]);
    let pers = b.array(vec![pers]);
    let name = b.s("Wheel");
    let p = b.obj(
        "LXFixtureProfile",
        vec![("name", name), ("type", 3.into()), ("personalities", pers)],
    );
    let bytes = b.finish(vec![("fixtureProfile", p)]);
    let (prof, _) = import_fxt_bytes(&bytes).unwrap();
    let r = &prof.modes[0].channels[0].ranges;
    assert_eq!(r.len(), 7);
    assert_eq!(r[0].color, Some([1.0, 0.5, 0.5]));
    assert_eq!(r[1].color, Some([1.0, 0.0, 0.0]));
    let ct = r[2].color.unwrap();
    assert!(ct.iter().all(|c| *c > 0.95), "6600K is ~white: {ct:?}");
    assert!(r[3].color.is_some());
    assert_eq!(r[4].color, None);
    assert_eq!(r[5].color, None);
    assert_eq!(
        (r[6].from, r[6].to, r[6].label.as_str()),
        (100, 255, "Deep Blue")
    );
    assert_eq!(r[0].label, "Slot 1");
}

#[test]
fn kelvin_is_warm_to_cool() {
    let warm = crate::fxt::kelvin_to_rgb(2700.0);
    let cool = crate::fxt::kelvin_to_rgb(10000.0);
    assert!(warm[0] > warm[2]);
    assert!(cool[2] > cool[0]);
}

#[test]
fn truncated_and_corrupted_archives_never_panic() {
    let mut b = B::new();
    let p = mover_profile(&mut b, 1);
    let bytes = b.finish(vec![("fixtureProfile", p)]);
    for n in 0..bytes.len() {
        let _ = import_fxt_bytes(&bytes[..n]);
        let _ = import_project_bytes(&bytes[..n], "x");
    }
    // Flip bytes one at a time (deterministic "fuzz").
    for i in (0..bytes.len()).step_by(3) {
        let mut c = bytes.clone();
        c[i] ^= 0x5a;
        let _ = import_fxt_bytes(&c);
    }
}

#[test]
fn dangling_uids_and_wrong_types_are_tolerated() {
    let mut b = B::new();
    // Personalities points past $objects; name is an integer; panRange is a string.
    let name = Value::Integer(5.into());
    let pr = b.s("wide");
    let p = b.obj(
        "LXFixtureProfile",
        vec![
            ("name", name),
            ("panRange", pr),
            ("personalities", Value::Uid(Uid::new(9999))),
        ],
    );
    let bytes = b.finish(vec![("fixtureProfile", p)]);
    let (prof, report) = import_fxt_bytes(&bytes).unwrap();
    assert!(prof.modes.is_empty());
    assert!(report
        .warnings
        .iter()
        .any(|w| w.contains("no usable modes")));
    assert!(report.warnings.iter().any(|w| w.contains("UUID")));
}

#[test]
fn project_without_universes_is_structure_error() {
    let mut b = B::new();
    let profs = b.array(vec![]);
    let bytes = b.finish(vec![("fixtureProfiles", profs)]);
    assert!(matches!(
        import_project_bytes(&bytes, "p"),
        Err(ImportError::Structure(_))
    ));
}
