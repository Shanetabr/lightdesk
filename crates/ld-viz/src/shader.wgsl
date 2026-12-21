// LightDesk visualizer: one forward shader for scene geometry and beams,
// plus a blit pass that upscales the scene and draws the source border.

struct Globals {
    view_proj: mat4x4<f32>,
    cam_pos: vec4<f32>,
    // x: soft edges (0/1), y: gobos (0/1), z: global dim, w: unused
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) aux: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) aux: vec4<f32>,
};

@vertex
fn vs_main(v: VsIn) -> VsOut {
    var o: VsOut;
    o.clip = g.view_proj * vec4<f32>(v.pos, 1.0);
    o.world = v.pos;
    o.normal = v.normal;
    o.color = v.color;
    o.aux = v.aux;
    return o;
}

// Opaque geometry: hemisphere ambient + one key light; emissive lenses.
@fragment
fn fs_opaque(i: VsOut) -> @location(0) vec4<f32> {
    if (i.aux.z > 0.5) {
        return vec4<f32>(i.color.rgb, 1.0);
    }
    let n = normalize(i.normal);
    let sky = vec3<f32>(0.30, 0.31, 0.36);
    let ground = vec3<f32>(0.10, 0.09, 0.08);
    let hemi = mix(ground, sky, n.y * 0.5 + 0.5);
    let key = max(dot(n, normalize(vec3<f32>(0.3, 0.8, 0.5))), 0.0) * 0.35;
    return vec4<f32>(i.color.rgb * (hemi + vec3<f32>(key)) * g.params.z, 1.0);
}

// Additive beams and pools. Output is premultiplied (blend One + One).
@fragment
fn fs_additive(i: VsOut) -> @location(0) vec4<f32> {
    var a = i.color.a;
    if (i.aux.z < 2.5) {
        // Beam cone: fades along its length; with soft edges the silhouette
        // fades out (thin glancing view) and the core stays bright.
        let along = clamp(i.aux.y, 0.0, 1.0);
        a = a * (1.0 - along * 0.85);
        if (g.params.x > 0.5) {
            let v = normalize(g.cam_pos.xyz - i.world);
            let facing = abs(dot(normalize(i.normal), v));
            a = a * pow(facing, 1.6) * 1.4;
        }
    } else {
        // Light pool: radial soft falloff, optional gobo pattern.
        let r = clamp(i.aux.x, 0.0, 1.0);
        a = a * (1.0 - smoothstep(0.6, 1.0, r));
        let gobo = i.aux.w;
        if (g.params.y > 0.5 && gobo > 0.02) {
            let spokes = 3.0 + floor(gobo * 6.0);
            let ang = i.aux.y * 6.2831853 * spokes;
            let pattern = smoothstep(-0.15, 0.15, sin(ang));
            let hub = 1.0 - smoothstep(0.08, 0.16, r);
            a = a * max(pattern, hub);
        }
    }
    return vec4<f32>(i.color.rgb * a, a);
}

// ---------------------------------------------------------------- blit

struct BlitParams {
    border_color: vec4<f32>,
    // x, y: surface size in pixels, z: border width in pixels
    size: vec4<f32>,
};

@group(0) @binding(0) var scene_tex: texture_2d<f32>;
@group(0) @binding(1) var scene_smp: sampler;
@group(0) @binding(2) var<uniform> b: BlitParams;

struct BlitOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_blit(@builtin(vertex_index) idx: u32) -> BlitOut {
    // Fullscreen triangle.
    let x = f32((idx << 1u) & 2u);
    let y = f32(idx & 2u);
    var o: BlitOut;
    o.clip = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    o.uv = vec2<f32>(x, y);
    return o;
}

@fragment
fn fs_blit(i: BlitOut) -> @location(0) vec4<f32> {
    let p = i.clip.xy;
    let w = b.size.z;
    if (p.x < w || p.y < w || p.x > b.size.x - w || p.y > b.size.y - w) {
        return vec4<f32>(b.border_color.rgb, 1.0);
    }
    return vec4<f32>(textureSample(scene_tex, scene_smp, i.uv).rgb, 1.0);
}
