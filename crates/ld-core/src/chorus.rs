//! One repeatable, independently paced pan and dimmer look for moving spots.
use crate::{
    new_id, Attribute as A, Cue, Effect, FadeCurve, Id, Project, Timing, Values, Waveform,
};
use std::f32::consts::TAU;

const SAMPLES: usize = 144;
pub const NAME: &str = "Chorus Drift";

/// Use a different, deterministic phase and rate for every light. The fixed
/// seed makes the same selection repeatable across rehearsals and playback.
pub fn cue(project: &Project, selection: &[Id]) -> Option<Cue> {
    let mut values = Values::new();
    let mut effects = vec![];
    let mut seed = 197_u32;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / 16777216.0
    };
    for &id in selection {
        if values.contains_key(&id) {
            continue;
        }
        let Some(f) = project.fixture(id) else {
            continue;
        };
        let Some(profile) = project.profile(f.profile) else {
            continue;
        };
        let Some(mode) = profile.mode(&f.mode) else {
            continue;
        };
        let has = |a| mode.channels.iter().any(|c| c.attribute == a);
        let rgb = [A::Red, A::Green, A::Blue].into_iter().all(has);
        if !has(A::Pan) || !has(A::Tilt) || !(has(A::Intensity) || rgb) {
            continue;
        }
        let phys = &profile.physical;
        if phys.pan_range <= 0.0 || phys.tilt_range <= 0.0 {
            continue;
        }
        let i = values.len() as f32;
        let attrs = values.entry(id).or_default();
        if rgb {
            for (a, v) in [(A::Red, 0.72), (A::Green, 0.84), (A::Blue, 1.0)] {
                attrs.insert(a, v);
            }
        } else if has(A::White) {
            attrs.insert(A::White, 1.0);
        }
        if has(A::Zoom) {
            attrs.insert(A::Zoom, 0.12);
        }
        if let Some(channel) = mode.channels.iter().find(|c| c.attribute == A::Shutter) {
            if let Some(open) = channel
                .ranges
                .iter()
                .find(|r| r.label.eq_ignore_ascii_case("open"))
            {
                attrs.insert(A::Shutter, (open.from as f32 + open.to as f32) / 510.0);
            }
        }
        // A fixed downstage distance with a changing lateral displacement.
        // atan2 and hypotenuse compensate the arc that pan alone would trace.
        let width = (23.0 + random() * 9.0)
            .min(phys.pan_range * 0.46)
            .to_radians();
        let depth = (38.0 + random() * 4.0)
            .min(phys.tilt_range * 0.38)
            .to_radians()
            .tan();
        let phase = (i * 0.618034 + random() * 0.15).fract();
        let period = 7.0 + random() * 3.0;
        let breath = 5.4 + random() * 2.6;
        let dim_phase = (i * 0.381966 + random() * 0.24).fract();
        let mut pan = Vec::new();
        let mut tilt = Vec::new();
        let mut level = Vec::new();
        for n in 0..SAMPLES {
            let t = n as f32 / SAMPLES as f32;
            let a = TAU * (t + phase);
            let x = depth * width.tan() * (a - 0.10 * (2.0 * a).sin()).sin();
            let p = x.atan2(depth).to_degrees();
            let tlt = depth.hypot(x).atan().to_degrees();
            pan.push((0.5 + p / phys.pan_range).clamp(0.0, 1.0));
            tilt.push((0.5 + tlt / phys.tilt_range).clamp(0.0, 1.0));
            let b = TAU * (t + dim_phase);
            level.push(0.49 + 0.39 * (b + 0.09 * (2.0 * b).sin()).cos());
        }
        for (attribute, samples, seconds) in [
            (A::Pan, pan, period),
            (A::Tilt, tilt, period),
            (A::Intensity, level, breath),
        ] {
            effects.push(Effect {
                id: new_id(),
                name: NAME.into(),
                fixtures: vec![id],
                attribute,
                waveform: Waveform::Sine,
                samples,
                rate: 1.0 / seconds,
                beat_sync: false,
                center: 0.5,
                amplitude: 0.5,
                spread: 0.0,
            });
        }
    }
    if effects.is_empty() {
        return None;
    }
    Some(Cue {
        id: new_id(),
        name: NAME.into(),
        number: None,
        presets: vec![],
        values,
        effects,
        timing: Timing {
            move_in_black: 1.5,
            fade_in: 1.6,
            fade_out: 2.0,
            curve_in: FadeCurve::EaseInOut,
            curve_out: FadeCurve::EaseInOut,
            follow: None,
        },
        priority: 5,
        move_while_black: true,
        color: Some([0.68, 0.8, 1.0]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eight_independent_bounded_straight_sweeps() {
        let project: Project =
            serde_json::from_str(include_str!("../../../examples/effects.json")).unwrap();
        let cue = cue(&project, &project.groups[0].fixtures).unwrap();
        assert_eq!(cue.effects.len(), 24);
        let mut periods = vec![];
        for group in cue.effects.as_chunks::<3>().0 {
            let (pan, tilt, level) = (&group[0], &group[1], &group[2]);
            assert_eq!(pan.rate, tilt.rate);
            assert!(!periods.contains(&pan.rate));
            periods.push(pan.rate);
            let depth = |i: usize| {
                let p = (pan.samples[i] - 0.5) * 540.0;
                let t = (tilt.samples[i] - 0.5) * 270.0;
                assert!(p.abs() < 32.1);
                t.to_radians().tan() * p.to_radians().cos()
            };
            for i in 0..SAMPLES {
                assert!((depth(i) - depth(0)).abs() < 0.0001);
                assert!((0.099..0.881).contains(&level.samples[i]));
                assert!((pan.samples[i] - pan.samples[(i + 1) % SAMPLES]).abs() * 540.0 < 2.0);
            }
        }
    }
}
