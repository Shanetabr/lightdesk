//! Effect waveforms. A waveform maps a phase (in cycles) to -1..=1; the
//! effect value is `center + amplitude * wave`, clamped to 0..=1.

use ld_core::Waveform;

/// Evaluate a waveform at `phase` (cycles; only the fractional part matters
/// except for `Random`, which steps once per whole cycle). `seed`
/// decorrelates fixtures for `Random`.
pub fn wave(w: Waveform, phase: f64, seed: u64) -> f32 {
    let p = phase.rem_euclid(1.0) as f32;
    match w {
        Waveform::Sine => (p * std::f32::consts::TAU).sin(),
        Waveform::Square => {
            if p < 0.5 {
                1.0
            } else {
                -1.0
            }
        }
        Waveform::Triangle => 1.0 - 4.0 * (p - 0.5).abs(),
        Waveform::SawUp => 2.0 * p - 1.0,
        Waveform::SawDown => 1.0 - 2.0 * p,
        Waveform::Random => {
            let cycle = phase.floor() as i64 as u64;
            let h = splitmix64(cycle ^ seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            (h >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
        }
    }
}

pub fn effect_value(w: Waveform, phase: f64, seed: u64, center: f32, amplitude: f32) -> f32 {
    let v = center + amplitude * wave(w, phase, seed);
    if v.is_nan() {
        0.0
    } else {
        v.clamp(0.0, 1.0)
    }
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn sine() {
        assert!(close(wave(Waveform::Sine, 0.0, 0), 0.0));
        assert!(close(wave(Waveform::Sine, 0.25, 0), 1.0));
        assert!(close(wave(Waveform::Sine, 0.75, 0), -1.0));
        assert!(close(wave(Waveform::Sine, 3.25, 0), 1.0));
    }

    #[test]
    fn square_triangle_saws() {
        assert_eq!(wave(Waveform::Square, 0.1, 0), 1.0);
        assert_eq!(wave(Waveform::Square, 0.6, 0), -1.0);
        assert!(close(wave(Waveform::Triangle, 0.0, 0), -1.0));
        assert!(close(wave(Waveform::Triangle, 0.25, 0), 0.0));
        assert!(close(wave(Waveform::Triangle, 0.5, 0), 1.0));
        assert!(close(wave(Waveform::SawUp, 0.0, 0), -1.0));
        assert!(close(wave(Waveform::SawUp, 0.5, 0), 0.0));
        assert!(close(wave(Waveform::SawDown, 0.0, 0), 1.0));
        assert!(close(wave(Waveform::SawDown, 0.75, 0), -0.5));
    }

    #[test]
    fn random_is_stepped_bounded_and_seeded() {
        let a = wave(Waveform::Random, 2.1, 1);
        assert_eq!(a, wave(Waveform::Random, 2.9, 1));
        let mut distinct = 0;
        for c in 0..50 {
            let v = wave(Waveform::Random, c as f64, 1);
            assert!((-1.0..=1.0).contains(&v));
            if v != wave(Waveform::Random, c as f64, 2) {
                distinct += 1;
            }
        }
        assert!(distinct > 40);
    }

    #[test]
    fn value_is_clamped() {
        assert_eq!(effect_value(Waveform::Square, 0.0, 0, 0.8, 0.5), 1.0);
        assert_eq!(effect_value(Waveform::Square, 0.6, 0, 0.2, 0.5), 0.0);
        assert!(close(
            effect_value(Waveform::Sine, 0.25, 0, 0.5, 0.25),
            0.75
        ));
    }
}
