//! `.lightkeyfxt` (class `LXFixtureProfile`) -> `ld_core::FixtureProfile`.

use std::collections::BTreeMap;

use ld_core::{Attribute, Channel, FixtureKind, FixtureProfile, Mode, Physical, Range};

use crate::archive::Node;
use crate::ImportReport;

pub(crate) fn kind_from_type(t: i64) -> FixtureKind {
    match t {
        1 => FixtureKind::Par,
        2 | 42 => FixtureKind::MovingHead,
        3 => FixtureKind::Spot,
        7 => FixtureKind::Blinder,
        8 => FixtureKind::Strobe,
        9 => FixtureKind::Wash,
        10 | 11 | 12 | 15 | 41 => FixtureKind::Bar,
        70 => FixtureKind::Fog,
        _ => FixtureKind::Other,
    }
}

enum Cap {
    Coarse(Attribute),
    Fine(Attribute),
    Skip,
}

fn component_attr(name: &str) -> Option<Attribute> {
    Some(match name {
        "Red" => Attribute::Red,
        "Green" => Attribute::Green,
        "Blue" => Attribute::Blue,
        "CoolWhite" | "WarmWhite" | "White" => Attribute::White,
        "Amber" => Attribute::Amber,
        "Ultraviolet" | "UV" => Attribute::Uv,
        "Cyan" => Attribute::Cyan,
        "Magenta" => Attribute::Magenta,
        "Yellow" => Attribute::Yellow,
        _ => return None,
    })
}

fn classify(class: &str, cap: &Node) -> Cap {
    use Attribute as A;
    match class {
        "LXIntensityCapability" => Cap::Coarse(A::Intensity),
        "LXIntensityFineCapability" => Cap::Fine(A::Intensity),
        "LXColorComponentCapability" => {
            let name = cap
                .get("settings")
                .and_then(|s| s.items().into_iter().next())
                .and_then(|s| s.get("params"))
                .and_then(|p| p.get("componentName"))
                .and_then(|n| n.str().map(str::to_string))
                .unwrap_or_default();
            match name.strip_suffix("Fine") {
                Some(base) => component_attr(base).map(Cap::Fine).unwrap_or(Cap::Skip),
                None => component_attr(&name)
                    .map(Cap::Coarse)
                    .unwrap_or(Cap::Coarse(A::Control)),
            }
        }
        "LXPanCapability" | "LXInfinitePanCapability" => Cap::Coarse(A::Pan),
        "LXPanFineCapability" => Cap::Fine(A::Pan),
        "LXTiltCapability" | "LXInfiniteTiltCapability" => Cap::Coarse(A::Tilt),
        "LXTiltFineCapability" => Cap::Fine(A::Tilt),
        "LXPanTiltSpeedCapability" => Cap::Coarse(A::PanTiltSpeed),
        "LXShutterStrobeCapability" => Cap::Coarse(A::Shutter),
        "LXColorWheelCapability" => Cap::Coarse(A::ColorWheel),
        "LXColorFilterCapability" => Cap::Coarse(A::Cto),
        "LXColorFilterFineCapability" => Cap::Fine(A::Cto),
        "LXGoboCapability" => Cap::Coarse(A::Gobo),
        "LXGoboRotationCapability" => Cap::Coarse(A::GoboRotation),
        "LXGoboRotationFineCapability" => Cap::Fine(A::GoboRotation),
        "LXZoomCapability" => Cap::Coarse(A::Zoom),
        "LXZoomFineCapability" => Cap::Fine(A::Zoom),
        "LXFocusCapability" => Cap::Coarse(A::Focus),
        "LXFocusFineCapability" => Cap::Fine(A::Focus),
        "LXIrisCapability" => Cap::Coarse(A::Iris),
        "LXIrisFineCapability" => Cap::Fine(A::Iris),
        "LXFrostCapability" => Cap::Coarse(A::Frost),
        "LXFrostFineCapability" => Cap::Fine(A::Frost),
        "LXPrismCapability" => Cap::Coarse(A::Prism),
        "LXPrismRotationCapability" => Cap::Coarse(A::PrismRotation),
        "LXFogCapability" => Cap::Coarse(A::Fog),
        // Everything else (custom, command, mode, lamp, xfade, gobo angle, ...)
        c if c.ends_with("FineCapability") => Cap::Skip,
        _ => Cap::Coarse(A::Control),
    }
}

fn setting_range(setting: &Node) -> Option<(u8, u8)> {
    let arr = setting.get("$0")?;
    let from = arr.get("$0")?.i64()?;
    let to = arr.get("$1")?.i64()?;
    // Stored as signed chars; reinterpret as unsigned bytes.
    let (a, b) = (from as u8, to as u8);
    Some((a.min(b), a.max(b)))
}

fn rgb_bytes(n: &Node) -> Option<[f32; 3]> {
    let c = n.get("Cmps")?.bytes()?;
    (c.len() >= 3).then(|| {
        [
            c[0] as f32 / 255.0,
            c[1] as f32 / 255.0,
            c[2] as f32 / 255.0,
        ]
    })
}

fn hsb_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h6 = (h.rem_euclid(1.0)) * 6.0;
    let c = v * s;
    let x = c * (1.0 - ((h6 % 2.0) - 1.0).abs());
    let (r, g, b) = match h6 as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r + m, g + m, b + m]
}

/// Approximate sRGB of a black body at `kelvin` (Tanner Helland's fit).
pub(crate) fn kelvin_to_rgb(kelvin: f64) -> [f32; 3] {
    let t = kelvin.clamp(1000.0, 40000.0) / 100.0;
    let r = if t <= 66.0 {
        255.0
    } else {
        329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2)
    };
    let g = if t <= 66.0 {
        99.470_802_586_1 * t.ln() - 161.119_568_166_1
    } else {
        288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2)
    };
    let b = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7
    };
    let n = |v: f64| (v.clamp(0.0, 255.0) / 255.0) as f32;
    [n(r), n(g), n(b)]
}

fn color_of(n: &Node) -> Option<[f32; 3]> {
    color_at(n, 0)
}

/// `depth` bounds recursion through nested split colours (cyclic archives).
fn color_at(n: &Node, depth: u8) -> Option<[f32; 3]> {
    if depth > 2 {
        return None;
    }
    match n.class_name()? {
        "LXRGBColor" => rgb_bytes(n),
        "LXHSBColor" => {
            let c = n.get("Cmps")?.bytes()?;
            (c.len() >= 3).then(|| {
                hsb_to_rgb(
                    c[0] as f32 / 255.0,
                    c[1] as f32 / 255.0,
                    c[2] as f32 / 255.0,
                )
            })
        }
        // Half-and-half slot: show the mix of both halves.
        "LXSplitColor" => {
            let l = n.get("leftColor").and_then(|c| color_at(&c, depth + 1))?;
            let r = n.get("rightColor").and_then(|c| color_at(&c, depth + 1))?;
            Some([
                (l[0] + r[0]) / 2.0,
                (l[1] + r[1]) / 2.0,
                (l[2] + r[2]) / 2.0,
            ])
        }
        "LXCorrectionColor" => n.get("temperature")?.f64().map(kelvin_to_rgb),
        "LXBuiltInColor" | "LXSpecialColor" => match n.get("name")?.str()? {
            "Ultraviolet" | "UV" => Some([0.45, 0.0, 1.0]),
            _ => None,
        },
        _ => None,
    }
}

fn shutter_label(mode: i64) -> String {
    match mode {
        0 => "Closed".into(),
        1 => "Open".into(),
        2 => "Strobe".into(),
        3 => "Pulse".into(),
        n => format!("Shutter effect {n}"),
    }
}

fn build_ranges(attr: Attribute, class: &str, cap: &Node) -> Vec<Range> {
    let stepped = matches!(
        class,
        "LXShutterStrobeCapability"
            | "LXColorWheelCapability"
            | "LXGoboCapability"
            | "LXPrismCapability"
            | "LXCustomCapability"
            | "LXCommandCapability"
            | "LXModeCapability"
            | "LXLampCapability"
    );
    if !stepped {
        return vec![];
    }
    let Some(settings) = cap.get("settings") else {
        return vec![];
    };
    let mut out = Vec::new();
    for (i, s) in settings.items().iter().enumerate() {
        let Some((from, to)) = setting_range(s) else {
            continue;
        };
        let params = s.get("params");
        let p = |k: &str| params.as_ref().and_then(|p| p.get(k));
        let mut color = None;
        let label = match attr {
            Attribute::Shutter => shutter_label(p("mode").and_then(|n| n.i64()).unwrap_or(-1)),
            Attribute::ColorWheel => {
                let c = p("color");
                color = c.as_ref().and_then(color_of);
                p("name")
                    .and_then(|n| n.str().map(str::to_string))
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        c.and_then(|c| c.get("name"))
                            .and_then(|n| n.str().map(str::to_string))
                    })
                    .unwrap_or_else(|| format!("Slot {}", i + 1))
            }
            Attribute::Gobo => p("goboIdentifier")
                .and_then(|n| n.str().map(str::to_string))
                .unwrap_or_else(|| format!("Gobo {}", i + 1)),
            Attribute::Prism => format!("Prism {}", p("type").and_then(|n| n.i64()).unwrap_or(0)),
            _ => {
                if let Some(on) = p("on").and_then(|n| n.bool()) {
                    if on {
                        "Lamp on".to_string()
                    } else {
                        "Lamp off".to_string()
                    }
                } else {
                    p("name")
                        .and_then(|n| n.str().map(str::to_string))
                        .unwrap_or_else(|| format!("Range {}", i + 1))
                }
            }
        };
        // Skip pure "default only" custom settings with no meaning.
        out.push(Range {
            from,
            to,
            label,
            color,
        });
    }
    // Drop a single unnamed range that carries no information.
    if out.len() == 1 && out[0].label.starts_with("Range ") {
        out.clear();
    }
    out
}

struct ChannelBuild {
    attr: Attribute,
    conditional: bool,
    ranges: Vec<Range>,
    fine: Option<u16>,
}

fn int_param(cap: &Node, key: &str) -> Option<f64> {
    cap.get("settings")?
        .items()
        .into_iter()
        .next()?
        .get("params")?
        .get(key)?
        .f64()
}

fn build_mode(
    idx: usize,
    p: &Node,
    physical: &mut PhysicalAcc,
    report: &mut ImportReport,
    pname: &str,
) -> Option<Mode> {
    let caps = p.get("capabilities")?.items();
    let mut chans: BTreeMap<u16, ChannelBuild> = BTreeMap::new();
    let mut fines: Vec<(Attribute, u16)> = Vec::new();
    let mut max_off: i64 = -1;

    for cap in &caps {
        let Some(class) = cap.class_name() else {
            report.warn(format!("{pname}: capability without class skipped"));
            continue;
        };
        let Some(ch) = cap
            .get("channel")
            .and_then(|c| c.i64())
            .filter(|c| (0..=u16::MAX as i64).contains(c))
        else {
            report.warn(format!("{pname}: {class} has no valid channel"));
            continue;
        };
        let ch = ch as u16;
        max_off = max_off.max(ch as i64);
        let conditional = cap.get_nn("condition").is_some();
        match classify(class, cap) {
            Cap::Skip => report.warn(format!(
                "{pname}: skipped unsupported {class} on channel {ch}"
            )),
            Cap::Fine(a) => fines.push((a, ch)),
            Cap::Coarse(attr) => {
                if class == "LXZoomCapability" {
                    if let (Some(a), Some(b)) =
                        (int_param(cap, "minAngle"), int_param(cap, "maxAngle"))
                    {
                        physical.zoom.get_or_insert((a as f32, b as f32));
                    }
                }
                let better = match chans.get(&ch) {
                    None => true,
                    Some(old) => {
                        (old.conditional && !conditional)
                            || (old.attr == Attribute::Control
                                && attr != Attribute::Control
                                && !conditional)
                    }
                };
                if better {
                    chans.insert(
                        ch,
                        ChannelBuild {
                            attr,
                            conditional,
                            ranges: build_ranges(attr, class, cap),
                            fine: None,
                        },
                    );
                }
            }
        }
    }

    // Pair fine channels with coarse ones of the same attribute, in offset order.
    for (attr, fch) in fines {
        max_off = max_off.max(fch as i64);
        let target = chans
            .iter_mut()
            .find(|(_, b)| b.attr == attr && b.fine.is_none())
            .map(|(_, b)| b);
        match target {
            Some(b) => b.fine = Some(fch),
            None => report.warn(format!(
                "{pname}: fine channel {fch} for {attr:?} has no coarse channel"
            )),
        }
    }

    let channels: Vec<Channel> = chans
        .into_iter()
        .map(|(off, b)| {
            let mut default = match b.attr {
                Attribute::Pan | Attribute::Tilt => 0.5,
                _ => 0.0,
            };
            if b.attr == Attribute::Shutter {
                if let Some(r) = b.ranges.iter().find(|r| r.label == "Open") {
                    default = r.from as f32 / 255.0;
                }
            }
            Channel {
                attribute: b.attr,
                offset: off,
                fine_offset: b.fine,
                default,
                ranges: b.ranges,
            }
        })
        .collect();

    let declared = p
        .get("footprint")
        .and_then(|f| f.i64())
        .unwrap_or(0)
        .clamp(0, 512) as u16;
    let footprint = declared.max((max_off + 1).clamp(0, 512) as u16);
    let name = p
        .get_nn("customName")
        .and_then(|n| n.str().map(str::to_string))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("Mode {}", idx + 1));
    Some(Mode {
        name,
        footprint,
        channels,
    })
}

#[derive(Default)]
struct PhysicalAcc {
    zoom: Option<(f32, f32)>,
}

/// Convert a decoded `LXFixtureProfile` node.
pub(crate) fn profile_from_node(n: &Node, report: &mut ImportReport) -> Option<FixtureProfile> {
    if n.class_name() != Some("LXFixtureProfile") {
        report.warn(format!(
            "expected LXFixtureProfile, found {:?}",
            n.class_name()
        ));
        return None;
    }
    let model = n
        .get("name")
        .and_then(|x| x.str().map(str::to_string))
        .unwrap_or_default();
    let manufacturer = n
        .get("manufacturer")
        .and_then(|x| x.str().map(str::to_string))
        .unwrap_or_default();
    if model.is_empty() {
        report.warn("profile has no name");
    }
    let id = n.get("UUID").and_then(|u| u.uuid()).unwrap_or_else(|| {
        report.warn("profile has no UUID; generated one");
        ld_core::new_id()
    });
    let kind = kind_from_type(n.get("type").and_then(|t| t.i64()).unwrap_or(0));

    let mut acc = PhysicalAcc::default();
    let mut modes: Vec<Mode> = Vec::new();
    let plist_nodes = n
        .get("personalities")
        .map(|p| p.items())
        .unwrap_or_default();
    for (i, p) in plist_nodes.iter().enumerate() {
        match build_mode(i, p, &mut acc, report, &model) {
            Some(mut m) => {
                // Mode names must be unique: patched fixtures refer to them by name.
                let base = m.name.clone();
                let mut k = 2;
                while modes.iter().any(|o| o.name == m.name) {
                    m.name = format!("{base} ({k})");
                    k += 1;
                }
                modes.push(m)
            }
            None => report.warn(format!("{model}: personality {i} unreadable")),
        }
    }
    if modes.is_empty() {
        report.warn(format!("{model}: no usable modes"));
    }

    let mut physical = Physical {
        pan_range: n.get("panRange").and_then(|x| x.f64()).unwrap_or(0.0) as f32,
        tilt_range: n.get("tiltRange").and_then(|x| x.f64()).unwrap_or(0.0) as f32,
        ..Physical::default()
    };
    if let Some((a, b)) = acc.zoom {
        physical.beam_angle_min = a;
        physical.beam_angle_max = b;
    } else if let Some(s) = n
        .get("beamSpread")
        .and_then(|x| x.f64())
        .filter(|s| *s > 0.0)
    {
        physical.beam_angle_min = s as f32;
        physical.beam_angle_max = s as f32;
    }

    Some(FixtureProfile {
        id,
        manufacturer,
        model,
        kind,
        modes,
        physical,
    })
}
