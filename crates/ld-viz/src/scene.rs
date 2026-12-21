//! CPU-side scene building: turns the project (static geometry) and the
//! latest `VizFrame` (fixture heads, beams, pools) into triangle lists.
//! Pure and GPU-free so it can be unit tested.

use std::collections::HashMap;
use std::f32::consts::TAU;

use bytemuck::{Pod, Zeroable};
use glam::{Quat, Vec3};
use ld_core::{Attribute, FixtureKind, FixtureVizState, Id, Physical, Project};

use crate::args::QualitySettings;
use crate::math;

/// Material kinds, stored in `Vertex::aux[2]` and branched on in the shader.
pub const KIND_LIT: f32 = 0.0;
pub const KIND_EMISSIVE: f32 = 1.0;
pub const KIND_BEAM: f32 = 2.0;
pub const KIND_POOL: f32 = 3.0;

/// Below this the fixture is treated as dark (no beam drawn).
pub const DARK: f32 = 0.002;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    /// Linear RGB + alpha (beam strength for additive kinds).
    pub color: [f32; 4],
    /// Beams: (unused, along 0..1, kind, 0); pools: (radius 0..1, angle
    /// 0..1, kind, gobo); lit/emissive: (0, 0, kind, 0).
    pub aux: [f32; 4],
}

impl Vertex {
    fn new(pos: Vec3, normal: Vec3, color: [f32; 4], aux: [f32; 4]) -> Self {
        Self {
            pos: pos.to_array(),
            normal: normal.to_array(),
            color,
            aux,
        }
    }
}

/// Triangle list (no index buffer; the scene is tiny).
#[derive(Debug, Default, Clone)]
pub struct Mesh {
    pub verts: Vec<Vertex>,
}

impl Mesh {
    pub fn clear(&mut self) {
        self.verts.clear();
    }

    pub fn tri(&mut self, a: Vertex, b: Vertex, c: Vertex) {
        self.verts.extend_from_slice(&[a, b, c]);
    }

    /// Flat-shaded quad a-b-c-d (counter-clockwise seen from the front).
    pub fn quad(&mut self, a: Vec3, b: Vec3, c: Vec3, d: Vec3, color: [f32; 4], kind: f32) {
        let n = (b - a).cross(d - a).normalize_or(Vec3::Y);
        let aux = [0.0, 0.0, kind, 0.0];
        let v = |p| Vertex::new(p, n, color, aux);
        self.tri(v(a), v(b), v(c));
        self.tri(v(a), v(c), v(d));
    }

    /// Oriented box: centre, rotation, half extents.
    pub fn cuboid(&mut self, center: Vec3, rot: Quat, half: Vec3, color: [f32; 4]) {
        let p = |x: f32, y: f32, z: f32| center + rot * (Vec3::new(x, y, z) * half);
        let (l, r) = (-1.0, 1.0);
        // +x, -x, +y, -y, +z, -z faces, CCW from outside.
        self.quad(
            p(r, l, r),
            p(r, l, l),
            p(r, r, l),
            p(r, r, r),
            color,
            KIND_LIT,
        );
        self.quad(
            p(l, l, l),
            p(l, l, r),
            p(l, r, r),
            p(l, r, l),
            color,
            KIND_LIT,
        );
        self.quad(
            p(l, r, r),
            p(r, r, r),
            p(r, r, l),
            p(l, r, l),
            color,
            KIND_LIT,
        );
        self.quad(
            p(l, l, l),
            p(r, l, l),
            p(r, l, r),
            p(l, l, r),
            color,
            KIND_LIT,
        );
        self.quad(
            p(l, l, r),
            p(r, l, r),
            p(r, r, r),
            p(l, r, r),
            color,
            KIND_LIT,
        );
        self.quad(
            p(r, l, l),
            p(l, l, l),
            p(l, r, l),
            p(r, r, l),
            color,
            KIND_LIT,
        );
    }

    /// Capped cylinder from `a` to `b`. The cap at `b` gets `cap_color`
    /// (emissive if `cap_emissive`), used as the lens face of a fixture.
    #[allow(clippy::too_many_arguments)]
    pub fn cylinder(
        &mut self,
        a: Vec3,
        b: Vec3,
        radius: f32,
        segments: u32,
        color: [f32; 4],
        cap_color: [f32; 4],
        cap_emissive: bool,
    ) {
        let axis = b - a;
        if axis.length_squared() < 1e-10 {
            return;
        }
        let dir = axis.normalize();
        let (u, v) = math::orthonormal_basis(dir);
        let n = segments.max(3);
        let ring = |i: u32| {
            let t = i as f32 / n as f32 * TAU;
            u * t.cos() + v * t.sin()
        };
        let lit = [0.0, 0.0, KIND_LIT, 0.0];
        let cap_aux = [
            0.0,
            0.0,
            if cap_emissive {
                KIND_EMISSIVE
            } else {
                KIND_LIT
            },
            0.0,
        ];
        for i in 0..n {
            let (r0, r1) = (ring(i), ring(i + 1));
            let (a0, a1) = (a + r0 * radius, a + r1 * radius);
            let (b0, b1) = (b + r0 * radius, b + r1 * radius);
            let s = |p, nrm| Vertex::new(p, nrm, color, lit);
            self.tri(s(a0, r0), s(b1, r1), s(b0, r0));
            self.tri(s(a0, r0), s(a1, r1), s(b1, r1));
            // back cap
            self.tri(s(a, -dir), s(a0, -dir), s(a1, -dir));
            // front (lens) cap
            let c = |p| Vertex::new(p, dir, cap_color, cap_aux);
            self.tri(c(b), c(b1), c(b0));
        }
    }
}

/// Static geometry: house floor, stage floor, back wall, trusses.
pub fn build_static(project: &Project) -> Mesh {
    let mut m = Mesh::default();
    let [w, d, h] = sanitize_size(project.stage.size);
    let hw = w * 0.5;

    // House floor, slightly below the stage, much larger and darker.
    let ext = w.max(d) * 3.0 + 20.0;
    let y0 = -0.02;
    m.quad(
        Vec3::new(-ext, y0, ext),
        Vec3::new(ext, y0, ext),
        Vec3::new(ext, y0, 0.0),
        Vec3::new(-ext, y0, 0.0),
        [0.035, 0.035, 0.04, 1.0],
        KIND_LIT,
    );
    // Stage floor: back wall at z = 0, downstage edge at z = depth.
    m.quad(
        Vec3::new(-hw, 0.0, d),
        Vec3::new(hw, 0.0, d),
        Vec3::new(hw, 0.0, 0.0),
        Vec3::new(-hw, 0.0, 0.0),
        [0.16, 0.15, 0.14, 1.0],
        KIND_LIT,
    );
    // Back wall facing the audience.
    m.quad(
        Vec3::new(-hw, 0.0, 0.0),
        Vec3::new(hw, 0.0, 0.0),
        Vec3::new(hw, h, 0.0),
        Vec3::new(-hw, h, 0.0),
        [0.12, 0.12, 0.13, 1.0],
        KIND_LIT,
    );

    // Trusses: 30 cm box truss approximated by a box.
    for t in &project.stage.trusses {
        let a = Vec3::from(t.start);
        let b = Vec3::from(t.end);
        if !a.is_finite() || !b.is_finite() {
            continue;
        }
        let axis = b - a;
        let len = axis.length();
        if len < 1e-3 {
            continue;
        }
        let rot = Quat::from_rotation_arc(Vec3::X, axis / len);
        m.cuboid(
            (a + b) * 0.5,
            rot,
            Vec3::new(len * 0.5, 0.15, 0.15),
            [0.45, 0.45, 0.48, 1.0],
        );
    }
    m
}

fn sanitize_size(size: [f32; 3]) -> [f32; 3] {
    let f = |v: f32, d: f32| {
        if v.is_finite() && v > 0.1 {
            v.min(1000.0)
        } else {
            d
        }
    };
    [f(size[0], 12.0), f(size[1], 8.0), f(size[2], 6.0)]
}

/// Per-fixture data resolved once from the project.
#[derive(Debug, Clone)]
pub struct FixtureInfo {
    pub id: Id,
    pub position: Vec3,
    pub rotation: [f32; 3],
    pub physical: Physical,
    pub kind: FixtureKind,
    pub has_pan: bool,
    pub has_tilt: bool,
    pub invert_pan: bool,
    pub invert_tilt: bool,
}

impl FixtureInfo {
    pub fn is_moving(&self) -> bool {
        self.has_pan || self.has_tilt || self.kind == FixtureKind::MovingHead
    }
}

pub fn fixture_infos(project: &Project) -> Vec<FixtureInfo> {
    project
        .fixtures
        .iter()
        .filter(|f| f.position.iter().all(|v| v.is_finite()))
        .map(|f| {
            let profile = project.profile(f.profile);
            let mode = profile.and_then(|p| p.mode(&f.mode).or_else(|| p.modes.first()));
            let has =
                |a: Attribute| mode.is_some_and(|m| m.channels.iter().any(|c| c.attribute == a));
            FixtureInfo {
                id: f.id,
                position: Vec3::from(f.position),
                rotation: f.rotation.map(|v| if v.is_finite() { v } else { 0.0 }),
                physical: profile
                    .map(|p| sanitize_physical(&p.physical))
                    .unwrap_or_default(),
                kind: profile.map(|p| p.kind).unwrap_or(FixtureKind::Other),
                has_pan: has(Attribute::Pan),
                has_tilt: has(Attribute::Tilt),
                invert_pan: f.invert_pan,
                invert_tilt: f.invert_tilt,
            }
        })
        .collect()
}

/// Replace non-finite or negative profile values with defaults so a bad
/// profile can never produce NaN geometry.
fn sanitize_physical(p: &Physical) -> Physical {
    let d = Physical::default();
    let ok = |v: f32, fallback: f32| {
        if v.is_finite() && v >= 0.0 {
            v
        } else {
            fallback
        }
    };
    Physical {
        pan_range: ok(p.pan_range, d.pan_range),
        tilt_range: ok(p.tilt_range, d.tilt_range),
        beam_angle_min: ok(p.beam_angle_min, d.beam_angle_min),
        beam_angle_max: ok(p.beam_angle_max, d.beam_angle_max),
    }
}

/// Inputs for one dynamic rebuild.
pub struct DynamicParams<'a> {
    pub stage_size: [f32; 3],
    pub quality: &'a QualitySettings,
    /// Engine time to evaluate strobes at.
    pub time: f64,
    pub render_fps: u32,
    /// No recent data: draw bodies dimmed, no beams.
    pub waiting: bool,
}

/// Rebuild fixture bodies, beams and pools into `opaque` / `additive`.
pub fn build_dynamic(
    fixtures: &[FixtureInfo],
    states: &HashMap<Id, FixtureVizState>,
    p: &DynamicParams<'_>,
    opaque: &mut Mesh,
    additive: &mut Mesh,
) {
    opaque.clear();
    additive.clear();
    let size = sanitize_size(p.stage_size);
    let body_color = if p.waiting {
        [0.07, 0.07, 0.08, 1.0]
    } else {
        [0.22, 0.22, 0.24, 1.0]
    };
    let body_segments = 12;

    for f in fixtures {
        let st = if p.waiting { None } else { states.get(&f.id) };
        let pan = f.has_pan.then(|| st.map_or(0.5, |s| s.pan));
        let tilt = f.has_tilt.then(|| st.map_or(0.5, |s| s.tilt));
        let dir = math::beam_direction(
            f.rotation,
            pan,
            tilt,
            &f.physical,
            f.invert_pan,
            f.invert_tilt,
        );
        let mount = math::mount_rotation(f.rotation);

        let (color, level) = match st {
            Some(s) => {
                let gate = math::strobe_gate(p.time, s.strobe_hz, p.render_fps);
                let c = math::beam_color(s.rgb, s.intensity * gate);
                (c, c.max_element())
            }
            None => (Vec3::ZERO, 0.0),
        };

        // Body.
        let (lens, lens_radius) = if f.is_moving() {
            // Yoke base on the mount plane plus a head pointing along the beam.
            let up = mount * Vec3::Y; // towards the truss for a hung fixture
            m_yoke(opaque, f.position, mount, body_color);
            let pivot = f.position - up * 0.22;
            let back = pivot - dir * 0.14;
            let front = pivot + dir * 0.2;
            let cap = lens_color(color, body_color);
            opaque.cylinder(
                back,
                front,
                0.11,
                body_segments,
                body_color,
                cap,
                level > DARK,
            );
            (front, 0.085)
        } else {
            let (len, radius) = match f.kind {
                FixtureKind::Bar => (0.08, 0.06),
                FixtureKind::Strobe | FixtureKind::Blinder => (0.12, 0.14),
                _ => (0.25, 0.11),
            };
            let cap = lens_color(color, body_color);
            let back = f.position;
            let front = f.position + dir * len;
            opaque.cylinder(
                back,
                front,
                radius,
                body_segments,
                body_color,
                cap,
                level > DARK,
            );
            (front, radius * 0.8)
        };

        if level <= DARK || f.kind == FixtureKind::Fog {
            continue;
        }

        // Beam cone.
        let half = math::cone_half_angle(st.map_or(0.0, |s| s.zoom), &f.physical);
        let hit = math::trace_beam(lens, dir, size, p.quality.render_distance);
        let strength = if p.quality.soft_edges { 0.26 } else { 0.16 };
        beam_cone(
            additive,
            lens,
            dir,
            lens_radius,
            half,
            hit.length,
            color,
            strength,
            p.quality,
        );

        // Pool where the beam lands.
        if p.quality.floor_pools {
            if let Some(plane) = hit.surface {
                let gobo = if p.quality.gobos {
                    st.map_or(0.0, |s| s.gobo)
                } else {
                    0.0
                };
                // Pool brightness falls off with throw distance and spread.
                let spread = (hit.length * half.tan()).max(0.05);
                let pool_level = (0.9 / (1.0 + spread * spread * 0.6)).clamp(0.15, 0.9);
                light_pool_mesh(
                    additive,
                    lens,
                    dir,
                    half,
                    &plane,
                    p.quality.cone_segments,
                    p.quality.render_distance * 1.5,
                    color,
                    pool_level,
                    gobo,
                );
            }
        }
    }
}

fn lens_color(color: Vec3, body: [f32; 4]) -> [f32; 4] {
    if color.max_element() > DARK {
        // Bright lens so dim fixtures are still readable.
        let c = (color / color.max_element()) * (0.3 + 0.7 * color.max_element());
        [c.x, c.y, c.z, 1.0]
    } else {
        [body[0] * 0.5, body[1] * 0.5, body[2] * 0.5, 1.0]
    }
}

fn m_yoke(m: &mut Mesh, pos: Vec3, mount: Quat, color: [f32; 4]) {
    // Base plate just below the mounting point, then two yoke arms.
    m.cuboid(
        pos + mount * Vec3::new(0.0, -0.04, 0.0),
        mount,
        Vec3::new(0.17, 0.04, 0.13),
        color,
    );
    for side in [-1.0, 1.0] {
        let c = pos + mount * Vec3::new(0.15 * side, -0.17, 0.0);
        m.cuboid(c, mount, Vec3::new(0.02, 0.12, 0.05), color);
    }
}

#[allow(clippy::too_many_arguments)]
fn beam_cone(
    m: &mut Mesh,
    apex: Vec3,
    dir: Vec3,
    r0: f32,
    half: f32,
    length: f32,
    color: Vec3,
    strength: f32,
    q: &QualitySettings,
) {
    let (u, v) = math::orthonormal_basis(dir);
    let end = apex + dir * length;
    let r1 = r0 + length * half.tan();
    let n = q.cone_segments.max(3);
    let c = [color.x, color.y, color.z, strength];
    // Normal of the cone side: radial, tilted back by the cone angle.
    let slope = (r1 - r0) / length.max(1e-3);
    for i in 0..n {
        let t0 = i as f32 / n as f32 * TAU;
        let t1 = (i + 1) as f32 / n as f32 * TAU;
        let (e0, e1) = (u * t0.cos() + v * t0.sin(), u * t1.cos() + v * t1.sin());
        let (n0, n1) = (
            (e0 - dir * slope).normalize(),
            (e1 - dir * slope).normalize(),
        );
        let a0 = Vertex::new(apex + e0 * r0, n0, c, [0.0, 0.0, KIND_BEAM, 0.0]);
        let a1 = Vertex::new(apex + e1 * r0, n1, c, [0.0, 0.0, KIND_BEAM, 0.0]);
        let b0 = Vertex::new(end + e0 * r1, n0, c, [0.0, 1.0, KIND_BEAM, 0.0]);
        let b1 = Vertex::new(end + e1 * r1, n1, c, [0.0, 1.0, KIND_BEAM, 0.0]);
        m.tri(a0, b0, b1);
        m.tri(a0, b1, a1);
    }
}

#[allow(clippy::too_many_arguments)]
fn light_pool_mesh(
    m: &mut Mesh,
    origin: Vec3,
    dir: Vec3,
    half: f32,
    plane: &math::Plane,
    segments: u32,
    max_len: f32,
    color: Vec3,
    level: f32,
    gobo: f32,
) {
    // Slightly enlarged so the soft edge falls off around the true edge.
    let Some(rim) = math::light_pool(origin, dir, half * 1.12, plane, segments, max_len) else {
        return;
    };
    let lift = plane.normal * 0.01;
    let center = math::Plane {
        bounds: None,
        ..*plane
    }
    .intersect(origin, dir)
    .map(|t| origin + dir * t)
    .unwrap_or_else(|| rim.iter().copied().sum::<Vec3>() / rim.len() as f32);
    let c = [color.x, color.y, color.z, level];
    let n = rim.len();
    for i in 0..n {
        let j = (i + 1) % n;
        let (a0, a1) = (i as f32 / n as f32, (i + 1) as f32 / n as f32);
        let mid = (a0 + a1) * 0.5;
        m.tri(
            Vertex::new(center + lift, plane.normal, c, [0.0, mid, KIND_POOL, gobo]),
            Vertex::new(rim[i] + lift, plane.normal, c, [1.0, a0, KIND_POOL, gobo]),
            Vertex::new(rim[j] + lift, plane.normal, c, [1.0, a1, KIND_POOL, gobo]),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::Quality;
    use ld_core::{Channel, FixtureProfile, Mode, PatchedFixture, Truss};

    fn ch(attribute: Attribute, offset: u16) -> Channel {
        Channel {
            attribute,
            offset,
            fine_offset: None,
            default: 0.0,
            ranges: vec![],
        }
    }

    pub(crate) fn test_project() -> Project {
        let mut p = Project::new("test");
        let mh = FixtureProfile {
            id: ld_core::new_id(),
            manufacturer: "Generic".into(),
            model: "Spot".into(),
            kind: FixtureKind::MovingHead,
            modes: vec![Mode {
                name: "std".into(),
                footprint: 6,
                channels: vec![
                    ch(Attribute::Pan, 0),
                    ch(Attribute::Tilt, 1),
                    ch(Attribute::Intensity, 2),
                    ch(Attribute::Red, 3),
                    ch(Attribute::Green, 4),
                    ch(Attribute::Blue, 5),
                ],
            }],
            physical: Physical {
                pan_range: 540.0,
                tilt_range: 270.0,
                beam_angle_min: 8.0,
                beam_angle_max: 30.0,
            },
        };
        let par = FixtureProfile {
            id: ld_core::new_id(),
            manufacturer: "Generic".into(),
            model: "Par".into(),
            kind: FixtureKind::Par,
            modes: vec![Mode {
                name: "dim".into(),
                footprint: 1,
                channels: vec![ch(Attribute::Intensity, 0)],
            }],
            physical: Physical::default(),
        };
        let fx = |name: &str, profile: Id, mode: &str, x: f32| PatchedFixture {
            id: ld_core::new_id(),
            name: name.into(),
            profile,
            mode: mode.into(),
            universe: 0,
            address: 1,
            position: [x, 5.0, 0.0],
            rotation: [0.0; 3],
            invert_pan: false,
            invert_tilt: false,
        };
        p.fixtures.push(fx("MH1", mh.id, "std", -2.0));
        p.fixtures.push(fx("P1", par.id, "dim", 2.0));
        p.profiles = vec![mh, par];
        p.stage.trusses.push(Truss {
            id: ld_core::new_id(),
            name: "front".into(),
            start: [-5.0, 5.2, 0.0],
            end: [5.0, 5.2, 0.0],
        });
        p
    }

    fn state(id: Id, intensity: f32) -> FixtureVizState {
        FixtureVizState {
            fixture: id,
            intensity,
            rgb: [1.0, 0.5, 0.2],
            pan: 0.5,
            tilt: 0.5,
            zoom: 0.5,
            gobo: 0.0,
            strobe_hz: 0.0,
        }
    }

    fn params(q: &QualitySettings, waiting: bool) -> DynamicParams<'_> {
        DynamicParams {
            stage_size: [12.0, 8.0, 6.0],
            quality: q,
            time: 0.0,
            render_fps: 30,
            waiting,
        }
    }

    #[test]
    fn static_scene_has_floor_wall_truss() {
        let p = test_project();
        let m = build_static(&p);
        // 3 quads + 1 box (6 quads) = 9 quads = 18 triangles.
        assert_eq!(m.verts.len(), 9 * 6);
        assert!(m.verts.iter().all(|v| v.pos.iter().all(|c| c.is_finite())));
    }

    #[test]
    fn infos_detect_pan_tilt() {
        let p = test_project();
        let infos = fixture_infos(&p);
        assert_eq!(infos.len(), 2);
        assert!(infos[0].has_pan && infos[0].has_tilt && infos[0].is_moving());
        assert!(!infos[1].has_pan && !infos[1].is_moving());
        assert_eq!(infos[0].physical.beam_angle_max, 30.0);
    }

    #[test]
    fn beams_only_for_lit_fixtures() {
        let p = test_project();
        let infos = fixture_infos(&p);
        let q = Quality::Medium.settings();
        let mut states = HashMap::new();
        states.insert(infos[0].id, state(infos[0].id, 1.0));
        states.insert(infos[1].id, state(infos[1].id, 0.0));
        let (mut o, mut a) = (Mesh::default(), Mesh::default());
        build_dynamic(&infos, &states, &params(&q, false), &mut o, &mut a);
        let beams = a.verts.iter().filter(|v| v.aux[2] == KIND_BEAM).count();
        let pools = a.verts.iter().filter(|v| v.aux[2] == KIND_POOL).count();
        assert_eq!(beams as u32, q.cone_segments * 6, "one cone");
        assert_eq!(pools as u32, q.cone_segments * 3, "one floor pool");
        assert!(!o.verts.is_empty());
        // Pool lies on the floor under the head.
        assert!(a
            .verts
            .iter()
            .filter(|v| v.aux[2] == KIND_POOL)
            .all(|v| v.pos[1] < 0.05));
    }

    #[test]
    fn low_quality_has_no_pools_and_waiting_has_no_beams() {
        let p = test_project();
        let infos = fixture_infos(&p);
        let q = Quality::Low.settings();
        let states: HashMap<_, _> = infos.iter().map(|f| (f.id, state(f.id, 1.0))).collect();
        let (mut o, mut a) = (Mesh::default(), Mesh::default());
        build_dynamic(&infos, &states, &params(&q, false), &mut o, &mut a);
        assert!(a.verts.iter().all(|v| v.aux[2] == KIND_BEAM));
        assert_eq!(a.verts.len() as u32, 2 * q.cone_segments * 6);

        build_dynamic(&infos, &states, &params(&q, true), &mut o, &mut a);
        assert!(a.verts.is_empty());
        assert!(!o.verts.is_empty(), "bodies still drawn while waiting");
        assert!(
            o.verts.iter().all(|v| v.aux[2] == KIND_LIT),
            "no lit lenses while waiting"
        );
    }

    #[test]
    fn garbage_values_never_produce_nan_geometry() {
        let mut p = test_project();
        p.profiles[0].physical = Physical {
            pan_range: f32::NAN,
            tilt_range: f32::INFINITY,
            beam_angle_min: -5.0,
            beam_angle_max: f32::NAN,
        };
        let infos = fixture_infos(&p);
        assert_eq!(infos[0].physical, Physical::default());
        let q = Quality::High.settings();
        let bad = FixtureVizState {
            fixture: infos[0].id,
            intensity: 1.0,
            rgb: [f32::NAN, 1.0, 0.0],
            pan: f32::NAN,
            tilt: f32::INFINITY,
            zoom: f32::NAN,
            gobo: f32::NAN,
            strobe_hz: f32::NAN,
        };
        let states: HashMap<_, _> = [(infos[0].id, bad)].into_iter().collect();
        let (mut o, mut a) = (Mesh::default(), Mesh::default());
        build_dynamic(&infos, &states, &params(&q, false), &mut o, &mut a);
        assert!(!a.verts.is_empty());
        for v in o.verts.iter().chain(a.verts.iter()) {
            assert!(
                v.pos
                    .iter()
                    .chain(v.normal.iter())
                    .chain(v.color.iter())
                    .all(|c| c.is_finite()),
                "{v:?}"
            );
        }
    }

    #[test]
    fn tilted_mover_pool_lands_downstage() {
        let p = test_project();
        let infos = fixture_infos(&p);
        let q = Quality::Medium.settings();
        let mut s = state(infos[0].id, 1.0);
        s.tilt = 0.5 + 30.0 / 270.0; // +30 deg towards the audience
        let states: HashMap<_, _> = [(infos[0].id, s)].into_iter().collect();
        let (mut o, mut a) = (Mesh::default(), Mesh::default());
        build_dynamic(&infos, &states, &params(&q, false), &mut o, &mut a);
        let pool: Vec<_> = a.verts.iter().filter(|v| v.aux[2] == KIND_POOL).collect();
        assert!(!pool.is_empty());
        let cz = pool.iter().map(|v| v.pos[2]).sum::<f32>() / pool.len() as f32;
        // Head pivot ~4.8 m high: centre lands near z = 4.8 * tan(30) ~ 2.7.
        assert!(cz > 2.0 && cz < 3.6, "{cz}");
    }

    #[test]
    fn strobe_off_phase_hides_beam() {
        let p = test_project();
        let infos = fixture_infos(&p);
        let q = Quality::Low.settings();
        let mut s = state(infos[1].id, 1.0);
        s.strobe_hz = 2.0;
        let states: HashMap<_, _> = [(infos[1].id, s)].into_iter().collect();
        let (mut o, mut a) = (Mesh::default(), Mesh::default());
        let mut prm = params(&q, false);
        prm.time = 0.05; // on phase
        build_dynamic(&infos, &states, &prm, &mut o, &mut a);
        assert!(!a.verts.is_empty());
        prm.time = 0.4; // off phase (0.8 of the period)
        build_dynamic(&infos, &states, &prm, &mut o, &mut a);
        assert!(a.verts.is_empty());
    }

    #[test]
    fn beam_colour_is_rgb_times_intensity() {
        let p = test_project();
        let infos = fixture_infos(&p);
        let q = Quality::Low.settings();
        let states: HashMap<_, _> = [(infos[1].id, state(infos[1].id, 0.5))]
            .into_iter()
            .collect();
        let (mut o, mut a) = (Mesh::default(), Mesh::default());
        build_dynamic(&infos, &states, &params(&q, false), &mut o, &mut a);
        let c = a.verts[0].color;
        assert!(
            (c[0] - 0.5).abs() < 1e-6 && (c[1] - 0.25).abs() < 1e-6 && (c[2] - 0.1).abs() < 1e-6
        );
    }

    #[test]
    fn stage_spans_back_wall_to_downstage_like_the_demo() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/sanctuary.json");
        let p: Project = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let [_, d, _] = p.stage.size;
        // Every demo fixture and truss sits over the stage floor (z in 0..=depth).
        for f in &p.fixtures {
            assert!(
                (0.0..=d).contains(&f.position[2]),
                "{} at {:?}",
                f.name,
                f.position
            );
        }
        // The stage floor itself spans z = 0..depth.
        let m = build_static(&p);
        let stage_z: Vec<f32> = m
            .verts
            .iter()
            .filter(|v| v.pos[1] == 0.0)
            .map(|v| v.pos[2])
            .collect();
        let min = stage_z.iter().copied().fold(f32::INFINITY, f32::min);
        let max = stage_z.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert_eq!((min, max), (0.0, d));
    }
}
