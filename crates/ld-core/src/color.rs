//! Colour helpers shared by engine, UI and visualizer.
//! All colours are f32 in 0..=1 unless a doc comment says otherwise.

/// Convert HSV (all 0..=1) to RGB (0..=1).
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = (h.rem_euclid(1.0)) * 6.0;
    let i = h.floor() as i32;
    let f = h - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match i {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

/// Convert RGB (0..=1) to HSV (all 0..=1). Hue wraps; achromatic colours
/// return hue 0 and saturation 0.
pub fn rgb_to_hsv(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let s = if max <= 0.0 { 0.0 } else { delta / max };
    let h = if delta <= 0.0 {
        0.0
    } else if max == r {
        ((g - b) / delta).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / delta + 2.0) / 6.0
    } else {
        ((r - g) / delta + 4.0) / 6.0
    };
    [h, s, max]
}

/// Approximate the colour of a black-body radiator at `kelvin` (clamped to
/// 1000..=12000 K). Uses the Tanner Helland curve fit; the result is scaled
/// so its brightest channel is 1.0. A NaN input is treated as 6500 K.
pub fn kelvin_to_rgb(kelvin: f32) -> [f32; 3] {
    let kelvin = if kelvin.is_nan() { 6500.0 } else { kelvin };
    let t = kelvin.clamp(1000.0, 12000.0) / 100.0;
    let r = if t <= 66.0 {
        255.0
    } else {
        329.69873 * (t - 60.0).powf(-0.1332048)
    };
    let g = if t <= 66.0 {
        99.470_8 * t.ln() - 161.119_57
    } else {
        288.12217 * (t - 60.0).powf(-0.0755148)
    };
    let b = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.51773 * (t - 10.0).ln() - 305.0448
    };
    let rgb = [r, g, b].map(|c| c.clamp(0.0, 255.0) / 255.0);
    let max = rgb[0].max(rgb[1]).max(rgb[2]);
    rgb.map(|c| c / max)
}

/// sRGB transfer curve decoded to linear light, per channel (IEC 61966-2-1).
pub fn srgb_to_linear(rgb: [f32; 3]) -> [f32; 3] {
    rgb.map(|c| {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    })
}

/// Inverse of [`srgb_to_linear`]: linear light back to sRGB, per channel.
pub fn linear_to_srgb(rgb: [f32; 3]) -> [f32; 3] {
    rgb.map(|c| {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    })
}

/// Mix a 4-channel RGBW(+Amber+UV) fixture into an sRGB colour.
///
/// White adds equally to all three channels. Amber adds `[1.0, 0.75, 0.0] * a`.
/// The UV channel is accepted for a uniform signature but does not change the
/// visible RGB output (UV is invisible to the sRGB display model). The result
/// is clamped to 0..=1.
pub fn mix_rgbw_to_rgb(r: f32, g: f32, b: f32, w: f32, a: f32, _uv: f32) -> [f32; 3] {
    let amber = [1.0, 0.75, 0.0].map(|c| c * a);
    [r + w + amber[0], g + w + amber[1], b + w + amber[2]].map(|c| c.clamp(0.0, 1.0))
}

/// Convert CMY (0..=1, where 0 = no ink) to RGB (0..=1).
pub fn cmy_to_rgb(c: f32, m: f32, y: f32) -> [f32; 3] {
    [1.0 - c, 1.0 - m, 1.0 - y].map(|v| v.clamp(0.0, 1.0))
}

/// Index of the slot closest to `target` by Euclidean RGB distance. Ties go
/// to the lower index. Returns 0 when `slots` is empty.
pub fn nearest_slot(target: [f32; 3], slots: &[[f32; 3]]) -> usize {
    let dist = |s: &[f32; 3]| (0..3).map(|i| (s[i] - target[i]).powi(2)).sum::<f32>();
    slots
        .iter()
        .enumerate()
        .min_by(|a, b| dist(a.1).total_cmp(&dist(b.1)))
        .map(|(i, _)| i)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f32 = 1e-3;

    fn approx3(a: [f32; 3], b: [f32; 3], eps: f32) -> bool {
        a.iter().zip(b.iter()).all(|(x, y)| (x - y).abs() <= eps)
    }

    #[test]
    fn hsv_primaries() {
        assert!(approx3(hsv_to_rgb(0.0, 1.0, 1.0), [1.0, 0.0, 0.0], EPS));
        assert!(approx3(
            hsv_to_rgb(1.0 / 3.0, 1.0, 1.0),
            [0.0, 1.0, 0.0],
            EPS
        ));
        assert!(approx3(
            hsv_to_rgb(2.0 / 3.0, 1.0, 1.0),
            [0.0, 0.0, 1.0],
            EPS
        ));
    }

    #[test]
    fn rgb_to_hsv_primaries_and_grey() {
        assert!(approx3(rgb_to_hsv([1.0, 0.0, 0.0]), [0.0, 1.0, 1.0], EPS));
        assert!(approx3(
            rgb_to_hsv([0.0, 1.0, 0.0]),
            [1.0 / 3.0, 1.0, 1.0],
            EPS
        ));
        assert!(approx3(
            rgb_to_hsv([0.0, 0.0, 1.0]),
            [2.0 / 3.0, 1.0, 1.0],
            EPS
        ));
        // Achromatic: hue 0, saturation 0, value = level.
        assert!(approx3(rgb_to_hsv([0.4, 0.4, 0.4]), [0.0, 0.0, 0.4], EPS));
        assert!(approx3(rgb_to_hsv([0.0, 0.0, 0.0]), [0.0, 0.0, 0.0], EPS));
    }

    #[test]
    fn rgb_hsv_roundtrip() {
        let samples = [
            [0.9, 0.3, 0.1],
            [0.1, 0.8, 0.5],
            [0.2, 0.2, 0.9],
            [1.0, 0.75, 0.2],
            [0.5, 0.0, 0.5],
            [0.3, 0.3, 0.3],
        ];
        for c in samples {
            let hsv = rgb_to_hsv(c);
            let back = hsv_to_rgb(hsv[0], hsv[1], hsv[2]);
            assert!(
                approx3(back, c, EPS),
                "roundtrip {c:?} -> {hsv:?} -> {back:?}"
            );
        }
    }

    #[test]
    fn kelvin_warm_is_red_heavy_and_cool_is_blue_heavy() {
        let warm = kelvin_to_rgb(2700.0);
        assert!(
            warm[0] > warm[1] && warm[1] > warm[2],
            "2700K should be orange-ish: {warm:?}"
        );
        let cool = kelvin_to_rgb(10000.0);
        assert!(
            cool[2] > cool[0] * 0.95,
            "10000K should be blue-white: {cool:?}"
        );
    }

    #[test]
    fn kelvin_output_is_normalized_and_clamped() {
        for k in [1000.0, 2000.0, 3200.0, 5600.0, 6600.0, 9000.0, 12000.0] {
            let c = kelvin_to_rgb(k);
            let max = c.iter().cloned().fold(0.0_f32, f32::max);
            assert!(
                (max - 1.0).abs() < EPS,
                "max channel should be 1 at {k}K: {c:?}"
            );
            assert!(c.iter().all(|v| (0.0..=1.0).contains(v)));
        }
        // Out-of-range input clamps to the table edges.
        assert_eq!(kelvin_to_rgb(100.0), kelvin_to_rgb(1000.0));
        assert_eq!(kelvin_to_rgb(50_000.0), kelvin_to_rgb(12000.0));
    }

    #[test]
    fn kelvin_daylight_is_near_white_and_monotonic_blue() {
        let d = kelvin_to_rgb(6500.0);
        assert!(
            d.iter().all(|c| *c > 0.9),
            "6500K should be near white: {d:?}"
        );
        // Blue/red ratio grows as temperature rises.
        let mut prev = -1.0;
        for k in (1000..=12000).step_by(500) {
            let c = kelvin_to_rgb(k as f32);
            let ratio = c[2] / c[0];
            assert!(ratio >= prev - 1e-4, "blue/red ratio fell at {k}K: {c:?}");
            prev = ratio;
        }
    }

    #[test]
    fn kelvin_nan_is_finite() {
        assert!(kelvin_to_rgb(f32::NAN).iter().all(|c| c.is_finite()));
    }

    #[test]
    fn nearest_slot_ignores_nan_target_without_panicking() {
        let slots = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        assert!(nearest_slot([f32::NAN, 0.0, 0.0], &slots) < slots.len());
    }

    #[test]
    fn kelvin_1000k_is_near_red_with_no_blue() {
        let c = kelvin_to_rgb(1000.0);
        assert!((c[0] - 1.0).abs() < EPS);
        assert!(c[2] < EPS);
        assert!(c[1] > 0.1 && c[1] < 0.4, "green at 1000K: {c:?}");
    }

    #[test]
    fn srgb_linear_roundtrip() {
        let samples = [
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            [0.5, 0.25, 0.75],
            [0.02, 0.04, 0.9],
        ];
        for c in samples {
            let lin = srgb_to_linear(c);
            let back = linear_to_srgb(lin);
            assert!(approx3(back, c, 1e-5), "{c:?} -> {lin:?} -> {back:?}");
        }
    }

    #[test]
    fn srgb_linear_known_values() {
        // Mid grey 0.5 sRGB is about 0.2140 linear.
        let lin = srgb_to_linear([0.5, 0.5, 0.5]);
        assert!((lin[0] - 0.214).abs() < 2e-3, "{lin:?}");
        assert!(approx3(
            srgb_to_linear([1.0, 1.0, 1.0]),
            [1.0, 1.0, 1.0],
            1e-6
        ));
        // Linear segment near black.
        assert!((srgb_to_linear([0.02, 0.02, 0.02])[0] - 0.02 / 12.92).abs() < 1e-6);
    }

    #[test]
    fn mix_rgbw_plain_colours_pass_through() {
        assert_eq!(
            mix_rgbw_to_rgb(0.2, 0.4, 0.6, 0.0, 0.0, 0.0),
            [0.2, 0.4, 0.6]
        );
    }

    #[test]
    fn mix_rgbw_white_adds_equally() {
        let c = mix_rgbw_to_rgb(0.0, 0.0, 0.0, 0.3, 0.0, 0.0);
        assert!(approx3(c, [0.3, 0.3, 0.3], EPS));
        let c = mix_rgbw_to_rgb(0.2, 0.1, 0.0, 0.3, 0.0, 0.0);
        assert!(approx3(c, [0.5, 0.4, 0.3], EPS));
    }

    #[test]
    fn mix_rgbw_amber_adds_warm_tint_and_uv_is_ignored() {
        let c = mix_rgbw_to_rgb(0.0, 0.0, 0.0, 0.0, 1.0, 0.0);
        assert!(approx3(c, [1.0, 0.75, 0.0], EPS));
        let c = mix_rgbw_to_rgb(0.0, 0.0, 0.0, 0.0, 0.5, 0.0);
        assert!(approx3(c, [0.5, 0.375, 0.0], EPS));
        assert_eq!(
            mix_rgbw_to_rgb(0.1, 0.2, 0.3, 0.0, 0.0, 1.0),
            mix_rgbw_to_rgb(0.1, 0.2, 0.3, 0.0, 0.0, 0.0)
        );
    }

    #[test]
    fn mix_rgbw_clamps_to_unit_range() {
        let c = mix_rgbw_to_rgb(0.9, 0.9, 0.9, 0.9, 1.0, 0.0);
        assert_eq!(c, [1.0, 1.0, 1.0]);
        let c = mix_rgbw_to_rgb(-0.5, 0.0, 0.0, 0.0, 0.0, 0.0);
        assert_eq!(c[0], 0.0);
    }

    #[test]
    fn cmy_to_rgb_inverts_ink() {
        assert!(approx3(cmy_to_rgb(0.0, 0.0, 0.0), [1.0, 1.0, 1.0], EPS));
        assert!(approx3(cmy_to_rgb(1.0, 1.0, 1.0), [0.0, 0.0, 0.0], EPS));
        assert!(approx3(cmy_to_rgb(1.0, 0.0, 0.0), [0.0, 1.0, 1.0], EPS));
        assert!(approx3(cmy_to_rgb(0.0, 1.0, 0.0), [1.0, 0.0, 1.0], EPS));
        assert!(approx3(cmy_to_rgb(0.0, 0.0, 1.0), [1.0, 1.0, 0.0], EPS));
        assert!(approx3(cmy_to_rgb(2.0, -1.0, 0.5), [0.0, 1.0, 0.5], EPS));
    }

    #[test]
    fn nearest_slot_picks_closest_colour() {
        let slots = [
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
        ];
        assert_eq!(nearest_slot([0.9, 0.1, 0.0], &slots), 0);
        assert_eq!(nearest_slot([0.1, 0.8, 0.2], &slots), 1);
        assert_eq!(nearest_slot([0.2, 0.2, 0.9], &slots), 2);
        assert_eq!(nearest_slot([0.9, 0.9, 0.95], &slots), 3);
    }

    #[test]
    fn nearest_slot_ties_and_empty() {
        let slots = [[0.5, 0.5, 0.5], [0.5, 0.5, 0.5]];
        assert_eq!(nearest_slot([0.5, 0.5, 0.5], &slots), 0);
        assert_eq!(nearest_slot([0.0, 0.0, 0.0], &[]), 0);
    }
}
