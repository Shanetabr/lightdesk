//! Stage colors and the foreground silhouette for the color editor.
use eframe::egui::{self, pos2, vec2, Color32, Painter, Rect, Stroke};
use ld_core::{
    color::{hsv_to_rgb, rgb_to_hsv},
    FixtureKind, Project, VizFrame,
};

pub const NEUTRAL: Color32 = Color32::from_rgb(57, 73, 93);

pub fn stage_color(project: &Project, frame: Option<&VizFrame>) -> Color32 {
    let Some(frame) = frame else { return NEUTRAL };
    let by_id: std::collections::HashMap<_, _> =
        frame.fixtures.iter().map(|v| (v.fixture, v)).collect();
    let lights = project.fixtures.iter().filter_map(|f| {
        let v = by_id.get(&f.id)?;
        if matches!(
            project.profile(f.profile)?.kind,
            FixtureKind::Wash | FixtureKind::Dimmer
        ) {
            return None;
        }
        Some((v.rgb, v.intensity))
    });
    dominant(lights)
}

// Group adjacent hues on the wheel, including the red seam. Each lit fixture
// gets one vote. Brightness breaks ties and determines the depth of the tint.
fn dominant(lights: impl Iterator<Item = ([f32; 3], f32)>) -> Color32 {
    let mut bins = [(0u32, 0.0f32, 0.0f32); 24];
    for (rgb, intensity) in lights {
        let [h, s, v] = rgb_to_hsv(rgb);
        let light = intensity * v;
        if light < 0.015 || s < 0.18 {
            continue;
        }
        let index = (h * 24.0).round() as usize % 24;
        let bin = &mut bins[index];
        bin.0 += 1;
        bin.1 += light;
        bin.2 += (h - index as f32 / 24.0 + 0.5).rem_euclid(1.0) - 0.5;
    }
    let mut best = (0, 0.0, 0.0);
    for i in 0..24 {
        let mut count = 0;
        let mut energy = 0.0;
        let mut sum = 0.0;
        for j in i..i + 3 {
            let (n, p, offset) = bins[j % 24];
            count += n;
            energy += p;
            sum += offset + j as f32 / 24.0 * n as f32;
        }
        if (count, energy) > (best.0, best.1) {
            best = (count, energy, sum);
        }
    }
    if best.0 == 0 {
        return NEUTRAL;
    }
    let [r, g, b] = hsv_to_rgb(best.2 / best.0 as f32, 0.64, 0.48);
    let tint = Color32::from_rgb((255.0 * r) as u8, (255.0 * g) as u8, (255.0 * b) as u8);
    NEUTRAL.lerp_to_gamma(tint, (best.1 / best.0 as f32).sqrt())
}

pub fn backdrop(p: &Painter, r: Rect, tint: Color32) {
    let mut mesh = egui::Mesh::default();
    let top = tint.lerp_to_gamma(Color32::WHITE, 0.055);
    let bottom = tint.lerp_to_gamma(Color32::from_rgb(17, 23, 34), 0.35);
    mesh.colored_vertex(r.left_top(), top);
    mesh.colored_vertex(r.right_top(), top);
    mesh.colored_vertex(r.right_bottom(), bottom);
    mesh.colored_vertex(r.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(mesh);
}

// Local coordinates in a 480 x 300 front elevation. All parts use a single
// opaque silhouette so that fixture colors remain legible around the artist.
pub fn performer(p: &Painter, stage: Rect) {
    let scale = (stage.width() / 860.0).min(stage.height() / 575.0);
    let floor = stage.center_bottom() - vec2(0.0, stage.height() * 0.075);
    let at = |x: f32, y: f32| floor + vec2(x, y) * scale;
    let ink = Color32::BLACK;
    let block = |x, y, w: f32, h: f32| {
        p.rect_filled(Rect::from_min_size(at(x, y), vec2(w, h) * scale), 1.0, ink);
    };
    let oval = |x, y, w: f32, h: f32| {
        p.add(egui::Shape::ellipse_filled(
            at(x, y),
            vec2(w, h) * scale,
            ink,
        ));
    };
    let limb = |a, b, width: f32| {
        p.line_segment([a, b], Stroke::new(width * scale, ink));
    };
    // Head, hair, headphones and collar.
    oval(-9.0, -240.0, 28.0, 36.0);
    oval(-13.0, -255.0, 30.0, 24.0);
    for i in 0..17 {
        let angle = i as f32 * 0.2;
        oval(
            -13.0 + angle.cos() * 26.0,
            -253.0 - angle.sin() * 21.0,
            6.0,
            5.0 + (i % 3) as f32,
        );
    }
    limb(at(-6.0, -220.0), at(-1.0, -184.0), 34.0);
    p.circle_stroke(
        at(-9.0, -248.0),
        34.0 * scale,
        Stroke::new(4.0 * scale, ink),
    );
    oval(-42.0, -240.0, 8.0, 15.0);
    oval(24.0, -240.0, 8.0, 15.0);
    let polygon = |points: &[(f32, f32)]| {
        p.add(egui::Shape::convex_polygon(
            points.iter().map(|&(x, y)| at(x, y)).collect(),
            ink,
            Stroke::NONE,
        ));
    };
    polygon(&[
        (-64.0, -183.0),
        (-15.0, -207.0),
        (15.0, -205.0),
        (61.0, -181.0),
        (55.0, -27.0),
        (-57.0, -27.0),
    ]);
    polygon(&[
        (-55.0, -189.0),
        (-75.0, -176.0),
        (-102.0, -125.0),
        (-65.0, -110.0),
        (-41.0, -162.0),
    ]);
    polygon(&[
        (48.0, -190.0),
        (71.0, -172.0),
        (93.0, -131.0),
        (56.0, -114.0),
        (36.0, -157.0),
    ]);
    oval(-96.0, -142.0, 15.0, 16.0);
    polygon(&[
        (-110.0, -148.0),
        (-99.0, -168.0),
        (-53.0, -235.0),
        (-39.0, -225.0),
        (-76.0, -148.0),
        (-91.0, -130.0),
    ]);
    oval(-57.0, -173.0, 21.0, 16.0);
    oval(55.0, -171.0, 21.0, 17.0);
    oval(-49.0, -234.0, 11.0, 18.0);
    for i in 0..4 {
        let x = -55.0 + i as f32 * 4.0;
        limb(at(x, -235.0), at(x + 4.0, -252.0 + i as f32), 3.2);
    }
    polygon(&[
        (58.0, -135.0),
        (86.0, -139.0),
        (103.0, -97.0),
        (86.0, -83.0),
    ]);
    oval(94.0, -92.0, 12.0, 13.0);
    polygon(&[
        (87.0, -82.0),
        (102.0, -102.0),
        (117.0, -91.0),
        (156.0, -48.0),
        (146.0, -38.0),
        (102.0, -68.0),
    ]);
    oval(155.0, -42.0, 18.0, 8.0);
    for i in 0..4 {
        let x = 147.0 + i as f32 * 7.0;
        limb(at(x, -42.0), at(x + 11.0, -31.0), 3.5);
    }
    // Low decks, platters, tonearms, mixer and fader caps.
    block(-212.0, -28.0, 424.0, 24.0);
    for x in [-140.0, 140.0] {
        oval(x, -29.0, 52.0, 5.0);
        block(x - 3.0, -38.0, 6.0, 8.0);
        block(x - 63.0, -40.0, 10.0, 12.0);
        limb(at(x - 58.0, -39.0), at(x - 33.0, -46.0), 3.0);
    }
    for i in -7..=7 {
        block(i as f32 * 8.0, -37.0 - (i % 3) as f32 * 2.0, 4.0, 14.0);
    }
    block(-390.0, -5.0, 780.0, 9.0);
    let shadow = Rect::from_two_pos(at(-390.0, 3.0), at(390.0, 35.0));
    let mut mesh = egui::Mesh::default();
    for x in [shadow.left(), shadow.right()] {
        mesh.colored_vertex(pos2(x, shadow.top()), ink);
        mesh.colored_vertex(pos2(x, shadow.bottom()), Color32::TRANSPARENT);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    p.add(mesh);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn majority_is_by_fixture_and_ignores_white_and_dark() {
        let red = ([1.0, 0.0, 0.0], 0.4);
        let blue = ([0.0, 0.0, 1.0], 1.0);
        let white = ([1.0; 3], 1.0);
        let off = ([1.0, 0.0, 0.0], 0.0);
        assert_eq!(dominant([white, off].into_iter()), NEUTRAL);
        assert_eq!(
            dominant([red, white, blue, red].into_iter()),
            dominant([red].into_iter())
        );
    }
}
