//! Patch resolution (fixture -> universe/address/channels) and the mapping
//! from normalized attribute values to DMX bytes and preview state.

use std::collections::HashMap;

use ld_core::{FixtureVizState, Id, Project, Range, Universe, UNIVERSE_SIZE};

use crate::attr::{self, NATTR};

/// Values below this are treated as "dark" (less than one DMX step).
pub const DARK_EPS: f32 = 0.5 / 255.0;

#[derive(Debug, Clone)]
pub struct ChanMap {
    pub attr: usize,
    pub offset: usize,
    pub fine: Option<usize>,
    pub ranges: Vec<Range>,
}

#[derive(Debug, Clone)]
pub struct FixtureMap {
    pub id: Id,
    /// Index into `Patch::universe_ids`.
    pub universe: usize,
    /// 0-based start address.
    pub base: usize,
    pub channels: Vec<ChanMap>,
    pub has: [bool; NATTR],
    pub defaults: [f32; NATTR],
    pub invert_pan: bool,
    pub invert_tilt: bool,
    pub fixed_wheel_mover: bool,
}

impl FixtureMap {
    pub fn has_intensity(&self) -> bool {
        self.has[attr::INTENSITY]
    }

    fn channel(&self, a: usize) -> Option<&ChanMap> {
        self.channels.iter().find(|c| c.attr == a)
    }
}

#[derive(Debug, Default, Clone)]
pub struct Patch {
    pub fixtures: Vec<FixtureMap>,
    pub index: HashMap<Id, usize>,
    /// Sorted, unique universe numbers the engine computes buffers for.
    pub universe_ids: Vec<u16>,
}

impl Patch {
    /// Resolve the project's patch. Invalid fixtures (unknown profile or
    /// mode, address out of range, duplicate id) are skipped with a warning.
    /// `extra_universes` are always present (universes with an output).
    pub fn build(project: &Project, extra_universes: &[u16]) -> Patch {
        let mut universe_ids: Vec<u16> = extra_universes.to_vec();
        let mut staged = Vec::new();
        let mut seen = HashMap::new();
        for pf in &project.fixtures {
            if seen.contains_key(&pf.id) {
                log::warn!("fixture {} ({}) duplicated, skipped", pf.name, pf.id);
                continue;
            }
            let Some(profile) = project.profile(pf.profile) else {
                log::warn!("fixture {}: unknown profile, skipped", pf.name);
                continue;
            };
            let Some(mode) = profile.mode(&pf.mode) else {
                log::warn!("fixture {}: unknown mode {:?}, skipped", pf.name, pf.mode);
                continue;
            };
            if pf.address == 0 || pf.address as usize > UNIVERSE_SIZE {
                log::warn!(
                    "fixture {}: address {} out of range, skipped",
                    pf.name,
                    pf.address
                );
                continue;
            }
            let base = pf.address as usize - 1;
            let fits = |off: u16| base + (off as usize) < UNIVERSE_SIZE;
            if !mode
                .channels
                .iter()
                .all(|c| fits(c.offset) && c.fine_offset.into_iter().all(fits))
            {
                log::warn!("fixture {}: channels exceed the universe, skipped", pf.name);
                continue;
            }
            let mut has = [false; NATTR];
            let mut defaults = [0.0; NATTR];
            let mut channels = Vec::with_capacity(mode.channels.len());
            for c in &mode.channels {
                let a = attr::idx(c.attribute);
                if !has[a] {
                    has[a] = true;
                    defaults[a] = sanitize(c.default);
                }
                channels.push(ChanMap {
                    attr: a,
                    offset: c.offset as usize,
                    fine: c.fine_offset.map(|f| f as usize),
                    ranges: c.ranges.clone(),
                });
            }
            seen.insert(pf.id, ());
            let moving = profile.kind == ld_core::FixtureKind::MovingHead
                || (has[attr::PAN] && has[attr::TILT]);
            let mixing = (has[attr::RED] && has[attr::GREEN] && has[attr::BLUE])
                || (has[attr::CYAN] && has[attr::MAGENTA] && has[attr::YELLOW]);
            if !universe_ids.contains(&pf.universe) {
                universe_ids.push(pf.universe);
            }
            staged.push((
                pf.universe,
                FixtureMap {
                    id: pf.id,
                    universe: 0,
                    base,
                    channels,
                    has,
                    defaults,
                    invert_pan: pf.invert_pan,
                    invert_tilt: pf.invert_tilt,
                    fixed_wheel_mover: moving && !mixing,
                },
            ));
        }
        universe_ids.sort_unstable();
        universe_ids.dedup();
        let mut fixtures = Vec::with_capacity(staged.len());
        let mut index = HashMap::with_capacity(staged.len());
        for (u, mut fm) in staged {
            fm.universe = universe_ids.binary_search(&u).unwrap_or(0);
            index.insert(fm.id, fixtures.len());
            fixtures.push(fm);
        }
        Patch {
            fixtures,
            index,
            universe_ids,
        }
    }
}

/// Clamp to 0..=1, mapping NaN to 0.
pub fn sanitize(v: f32) -> f32 {
    if v.is_nan() {
        0.0
    } else {
        v.clamp(0.0, 1.0)
    }
}

fn to_byte(v: f32) -> u8 {
    (sanitize(v) * 255.0).round() as u8
}

/// The range containing `byte`, tolerating reversed bounds.
pub fn find_range(ranges: &[Range], byte: u8) -> Option<&Range> {
    ranges.iter().find(|r| {
        let (lo, hi) = if r.from <= r.to {
            (r.from, r.to)
        } else {
            (r.to, r.from)
        };
        byte >= lo && byte <= hi
    })
}

/// Write one channel into a universe buffer.
pub fn write_channel(buf: &mut Universe, base: usize, ch: &ChanMap, value: f32) {
    let v = sanitize(value);
    if let Some(fine) = ch.fine {
        let x = (v * 65535.0).round() as u16;
        buf[base + ch.offset] = (x >> 8) as u8;
        buf[base + fine] = (x & 0xff) as u8;
        return;
    }
    let mut b = to_byte(v);
    if attr::is_stepped(ch.attr) {
        if let Some(r) = find_range(&ch.ranges, b) {
            b = ((r.from as u16 + r.to as u16) / 2) as u8;
        }
    }
    buf[base + ch.offset] = b;
}

/// Write a fixture's resolved (output) values into its universe buffer.
pub fn write_fixture(buf: &mut Universe, fm: &FixtureMap, vals: &[f32; NATTR]) {
    for ch in &fm.channels {
        let mut v = vals[ch.attr];
        if (ch.attr == attr::PAN && fm.invert_pan) || (ch.attr == attr::TILT && fm.invert_tilt) {
            v = 1.0 - v;
        }
        write_channel(buf, fm.base, ch, v);
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    let c = sanitize(c);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Resolved emitted colour (linear RGB 0..=1) of a fixture, best effort.
pub fn viz_rgb(fm: &FixtureMap, v: &[f32; NATTR]) -> [f32; 3] {
    let has = &fm.has;
    let mut rgb = [0.0f32; 3];
    let mut any = false;
    if has[attr::RED] || has[attr::GREEN] || has[attr::BLUE] {
        rgb = [v[attr::RED], v[attr::GREEN], v[attr::BLUE]];
        any = true;
    }
    if has[attr::WHITE] {
        let w = v[attr::WHITE];
        rgb.iter_mut().for_each(|c| *c += w);
        any = true;
    }
    if has[attr::AMBER] {
        let a = v[attr::AMBER];
        rgb[0] += a;
        rgb[1] += 0.75 * a;
        any = true;
    }
    if has[attr::UV] {
        let u = v[attr::UV];
        rgb[0] += 0.25 * u;
        rgb[2] += 0.5 * u;
        any = true;
    }
    if !any {
        rgb = [1.0, 1.0, 1.0];
    }
    if has[attr::CYAN] || has[attr::MAGENTA] || has[attr::YELLOW] {
        rgb[0] *= 1.0 - v[attr::CYAN];
        rgb[1] *= 1.0 - v[attr::MAGENTA];
        rgb[2] *= 1.0 - v[attr::YELLOW];
    }
    if let Some(ch) = fm.channel(attr::COLOR_WHEEL) {
        if let Some(col) =
            find_range(&ch.ranges, to_byte(v[attr::COLOR_WHEEL])).and_then(|r| r.color)
        {
            for i in 0..3 {
                rgb[i] *= srgb_to_linear(col[i]);
            }
        }
    }
    rgb.map(|c| c.clamp(0.0, 1.0))
}

/// Strobe rate from the shutter channel's ranges, best effort: a range whose
/// label mentions "strobe" maps linearly to 1..=25 Hz (reversed when the
/// label reads "fast ... slow").
pub fn viz_strobe_hz(fm: &FixtureMap, v: &[f32; NATTR]) -> f32 {
    let Some(ch) = fm.channel(attr::SHUTTER) else {
        return 0.0;
    };
    let b = to_byte(v[attr::SHUTTER]);
    let Some(r) = find_range(&ch.ranges, b) else {
        return 0.0;
    };
    // Case-insensitive search without allocating (this runs every tick).
    let label = r.label.as_bytes();
    if find_ci(label, b"strobe").is_none() {
        return 0.0;
    }
    let (lo, hi) = if r.from <= r.to {
        (r.from, r.to)
    } else {
        (r.to, r.from)
    };
    let mut t = if hi > lo {
        (b - lo) as f32 / (hi - lo) as f32
    } else {
        0.5
    };
    if let (Some(f), Some(s)) = (find_ci(label, b"fast"), find_ci(label, b"slow")) {
        if f < s {
            t = 1.0 - t;
        }
    }
    1.0 + 24.0 * t
}

/// Byte offset of the first ASCII-case-insensitive match of `needle`.
fn find_ci(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

pub fn fill_viz(out: &mut FixtureVizState, fm: &FixtureMap, v: &[f32; NATTR]) {
    out.fixture = fm.id;
    out.intensity = v[attr::INTENSITY];
    out.rgb = viz_rgb(fm, v);
    out.pan = v[attr::PAN];
    out.tilt = v[attr::TILT];
    out.zoom = v[attr::ZOOM];
    out.gobo = v[attr::GOBO];
    out.strobe_hz = viz_strobe_hz(fm, v);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(from: u8, to: u8, label: &str, color: Option<[f32; 3]>) -> Range {
        Range {
            from,
            to,
            label: label.into(),
            color,
        }
    }

    fn chan(a: usize, fine: Option<usize>, ranges: Vec<Range>) -> ChanMap {
        ChanMap {
            attr: a,
            offset: 0,
            fine,
            ranges,
        }
    }

    #[test]
    fn coarse_mapping() {
        let mut u = [0u8; 512];
        write_channel(&mut u, 10, &chan(attr::INTENSITY, None, vec![]), 1.0);
        assert_eq!(u[10], 255);
        write_channel(&mut u, 10, &chan(attr::INTENSITY, None, vec![]), 0.5);
        assert_eq!(u[10], 128);
        write_channel(&mut u, 10, &chan(attr::INTENSITY, None, vec![]), f32::NAN);
        assert_eq!(u[10], 0);
        write_channel(&mut u, 10, &chan(attr::INTENSITY, None, vec![]), 7.0);
        assert_eq!(u[10], 255);
    }

    #[test]
    fn sixteen_bit_mapping() {
        let mut u = [0u8; 512];
        let c = ChanMap {
            attr: attr::PAN,
            offset: 0,
            fine: Some(1),
            ranges: vec![],
        };
        write_channel(&mut u, 0, &c, 0.5);
        assert_eq!((u[0], u[1]), (0x80, 0x00));
        write_channel(&mut u, 0, &c, 1.0);
        assert_eq!((u[0], u[1]), (0xff, 0xff));
        write_channel(&mut u, 0, &c, 0.25);
        let x = (0.25f32 * 65535.0).round() as u16;
        assert_eq!((u[0], u[1]), ((x >> 8) as u8, (x & 0xff) as u8));
    }

    #[test]
    fn wheel_range_selects_centre() {
        let mut u = [0u8; 512];
        let c = chan(
            attr::COLOR_WHEEL,
            None,
            vec![
                r(0, 9, "Open", None),
                r(10, 19, "Red", None),
                r(40, 49, "Blue", None),
            ],
        );
        write_channel(&mut u, 0, &c, 16.0 / 255.0);
        assert_eq!(u[0], 14);
        write_channel(&mut u, 0, &c, 0.0);
        assert_eq!(u[0], 4);
        // In a gap between ranges: linear.
        write_channel(&mut u, 0, &c, 30.0 / 255.0);
        assert_eq!(u[0], 30);
        // Non-stepped attributes ignore ranges.
        let s = chan(attr::SHUTTER, None, vec![r(0, 255, "Strobe", None)]);
        write_channel(&mut u, 0, &s, 16.0 / 255.0);
        assert_eq!(u[0], 16);
    }

    fn fm_with(channels: Vec<ChanMap>) -> FixtureMap {
        let mut has = [false; NATTR];
        for c in &channels {
            has[c.attr] = true;
        }
        FixtureMap {
            id: ld_core::new_id(),
            universe: 0,
            base: 0,
            channels,
            has,
            defaults: [0.0; NATTR],
            invert_pan: false,
            invert_tilt: false,
            fixed_wheel_mover: false,
        }
    }

    #[test]
    fn viz_colour_sources() {
        let mut v = [0.0f32; NATTR];
        let rgbw = fm_with(vec![
            chan(attr::RED, None, vec![]),
            chan(attr::GREEN, None, vec![]),
            chan(attr::BLUE, None, vec![]),
        ]);
        v[attr::RED] = 1.0;
        v[attr::BLUE] = 0.5;
        assert_eq!(viz_rgb(&rgbw, &v), [1.0, 0.0, 0.5]);

        let cmy = fm_with(vec![
            chan(attr::CYAN, None, vec![]),
            chan(attr::MAGENTA, None, vec![]),
            chan(attr::YELLOW, None, vec![]),
        ]);
        let mut v = [0.0f32; NATTR];
        v[attr::CYAN] = 1.0;
        assert_eq!(viz_rgb(&cmy, &v), [0.0, 1.0, 1.0]);

        let wheel = fm_with(vec![chan(
            attr::COLOR_WHEEL,
            None,
            vec![
                r(0, 9, "Open", None),
                r(10, 19, "Red", Some([1.0, 0.0, 0.0])),
            ],
        )]);
        let mut v = [0.0f32; NATTR];
        assert_eq!(viz_rgb(&wheel, &v), [1.0, 1.0, 1.0]);
        v[attr::COLOR_WHEEL] = 15.0 / 255.0;
        assert_eq!(viz_rgb(&wheel, &v), [1.0, 0.0, 0.0]);
    }

    #[test]
    fn viz_strobe_from_ranges() {
        let fm = fm_with(vec![chan(
            attr::SHUTTER,
            None,
            vec![
                r(0, 9, "Closed", None),
                r(10, 19, "Open", None),
                r(20, 120, "Strobe slow-fast", None),
                r(121, 221, "Strobe fast-slow", None),
            ],
        )]);
        let mut v = [0.0f32; NATTR];
        v[attr::SHUTTER] = 15.0 / 255.0;
        assert_eq!(viz_strobe_hz(&fm, &v), 0.0);
        v[attr::SHUTTER] = 20.0 / 255.0;
        assert!((viz_strobe_hz(&fm, &v) - 1.0).abs() < 1e-4);
        v[attr::SHUTTER] = 120.0 / 255.0;
        assert!((viz_strobe_hz(&fm, &v) - 25.0).abs() < 1e-4);
        v[attr::SHUTTER] = 121.0 / 255.0;
        assert!((viz_strobe_hz(&fm, &v) - 25.0).abs() < 1e-4);
        // Labels match regardless of case.
        let upper = fm_with(vec![chan(
            attr::SHUTTER,
            None,
            vec![r(0, 255, "STROBE Fast->Slow", None)],
        )]);
        v[attr::SHUTTER] = 0.0;
        assert!((viz_strobe_hz(&upper, &v) - 25.0).abs() < 1e-4);
    }
}
