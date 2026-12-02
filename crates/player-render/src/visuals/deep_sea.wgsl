// Deep sea (2026-12-03): the open water far below the surface, lit by what
// lives there.
//
// Drawn in the plane of the screen (`p`, x across in units of the height, y
// up), back to front, all additive light on near-black water:
//
// - The water: a faint gradient toward the surface and god rays from far above
//   that sway slowly and shimmer with the treble.
// - Marine snow in three layers, drifting down and across on a current whose
//   clock the loudness drives; on an onset the plankton among it flashes.
// - Twelve jellyfish, one band each, bass at the left (and bigger), each
//   glowing as bright as its band. Their bells contract on a believed beat;
//   without one each keeps a slow rhythm of its own.
// - The seafloor, with anemones that twinkle with the treble.
//
// The raymarched visuals' arrangement (`march.rs`): this pass into a texture
// this visual sizes, `fs_upscale` onto the surface. No derivatives (Tint) and
// sine-free hashes (see moonlit_ocean.wgsl).

struct Scene {
    // [aspect, srgb_target, seconds, has_spectrum]
    view: vec4<f32>,
    // [current clock, pixel size, beat confidence, 0]
    motion: vec4<f32>,
    // [hue, onset envelope, beat swell, treble]
    light: vec4<f32>,
    // [loudness, 0, 0, 0]
    extra: vec4<f32>,
    // The spectrum on this visual's axis, 0..1, four to a vector.
    levels: array<vec4<f32>, 8>,
};

@group(0) @binding(0) var<uniform> scene: Scene;

const POINTS: i32 = 32;
const TAU: f32 = 6.28318531;
const JELLIES: i32 = 12;
// How far a tentacle hangs, in bell sizes.
const TENTACLE: f32 = 2.6;

fn level_at(axis: f32) -> f32 {
    let position = clamp(axis, 0.0, 1.0) * f32(POINTS - 1);
    let low = i32(floor(position));
    let high = min(low + 1, POINTS - 1);
    let a = scene.levels[low / 4][low % 4];
    let b = scene.levels[high / 4][high % 4];
    return mix(a, b, position - f32(low));
}

fn hash1(x: f32) -> f32 {
    var p = fract(x * 0.1031);
    p = p * (p + 33.33);
    p = p * (p + p);
    return fract(p);
}

fn hash2(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn grad2(p: vec2<f32>) -> vec2<f32> {
    let a = hash2(p) * TAU;
    return vec2<f32>(cos(a), sin(a));
}

/// Gradient noise in 2D, roughly -0.7..0.7.
fn gnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = dot(grad2(i), f);
    let b = dot(grad2(i + vec2<f32>(1.0, 0.0)), f - vec2<f32>(1.0, 0.0));
    let c = dot(grad2(i + vec2<f32>(0.0, 1.0)), f - vec2<f32>(0.0, 1.0));
    let d = dot(grad2(i + vec2<f32>(1.0, 1.0)), f - vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn floor_height(x: f32) -> f32 {
    return 0.09 + 0.05 * gnoise(vec2<f32>(x * 2.2, 1.7)) + 0.015 * gnoise(vec2<f32>(x * 9.0, 4.1));
}

fn water(p: vec2<f32>) -> vec3<f32> {
    let aspect = scene.view.x;
    let seconds = scene.view.z;
    let treble = scene.light.w;
    let up = clamp(p.y, 0.0, 1.0);
    var colour = mix(vec3<f32>(0.0, 0.008, 0.022), vec3<f32>(0.006, 0.05, 0.08), up * up);

    // God rays from a surface far above: a fan of light whose strands sway
    // slowly, fading with depth.
    let source = vec2<f32>(aspect * 0.42 + 0.12 * sin(seconds * 0.04), 2.2);
    let toward = p - source;
    let angle = atan2(toward.x, -toward.y);
    let strands = gnoise(vec2<f32>(angle * 14.0, seconds * 0.07))
        + 0.5 * gnoise(vec2<f32>(angle * 31.0 + 3.0, seconds * 0.11));
    let rays = smoothstep(0.05, 0.6, strands) * smoothstep(0.1, 1.0, up);
    let shimmer = 0.6 + 0.6 * treble * (0.5 + 0.5 * sin(seconds * 2.3 + angle * 40.0));
    colour = colour + vec3<f32>(0.03, 0.1, 0.12) * rays * shimmer;
    return colour;
}

/// One layer of marine snow: a particle per cell at most, drifting down and
/// across. Layer 0 is far (small, dim, slow), layer 2 near (big, soft).
fn snow(p: vec2<f32>, layer: f32) -> vec3<f32> {
    let seconds = scene.view.z;
    let current = scene.motion.x;
    let pixel = scene.motion.y;
    let hue = scene.light.x;
    let onset = scene.light.y;
    let scale = 26.0 - 7.0 * layer;
    let drift = vec2<f32>(-current * (0.6 + 0.4 * layer), seconds * (0.01 + 0.008 * layer));
    let q = (p + drift) * scale;
    let cell = floor(q);
    let seed = hash2(cell + vec2<f32>(layer * 37.0, 11.0));
    if (seed > 0.45 - 0.12 * layer) {
        return vec3<f32>(0.0);
    }
    let centre = cell + vec2<f32>(0.2, 0.2) + 0.6 * vec2<f32>(hash2(cell + 5.0), hash2(cell + 9.0));
    let d = length(q - centre) / scale;
    let radius = pixel * (0.6 + 0.9 * layer);
    let soft = pixel * (1.0 + 1.5 * layer);
    let dot_light = 1.0 - smoothstep(radius, radius + soft, d);
    let grey = vec3<f32>(0.55, 0.65, 0.7) * (0.1 + 0.07 * layer);
    // Plankton among the snow lights up on an onset.
    let glows = step(0.55, hash2(cell + 23.0));
    let flash = hue_to_rgb(hue + 0.08) * glows * onset * (0.9 + 0.6 * layer);
    return (grey + flash) * dot_light;
}

/// The jellyfish: one band each, left to right.
fn jellies(p: vec2<f32>) -> vec3<f32> {
    let aspect = scene.view.x;
    let seconds = scene.view.z;
    let pixel = scene.motion.y;
    let confidence = scene.motion.z;
    let hue = scene.light.x;
    let swell = scene.light.z;
    var colour = vec3<f32>(0.0);
    for (var i = 0; i < JELLIES; i = i + 1) {
        let fi = f32(i);
        let axis = (fi + 0.5) / f32(JELLIES);
        let phase = hash1(fi * 3.7 + 1.0) * TAU;
        let size = mix(0.085, 0.045, axis) * (0.9 + 0.2 * hash1(fi * 2.3));
        // A bell's contraction: on the beat when one is believed, otherwise
        // on the jelly's own slow rhythm.
        let own = 0.5 + 0.5 * sin(seconds * TAU * (0.22 + 0.1 * hash1(fi * 1.3)) + phase);
        let pulse = clamp(swell + (1.0 - confidence) * own, 0.0, 1.0);
        let centre = vec2<f32>(
            axis * aspect + 0.03 * sin(seconds * 0.13 + phase),
            0.4 + 0.26 * hash1(fi * 5.1) + 0.03 * sin(seconds * 0.19 + phase * 1.3) + 0.012 * pulse,
        );
        let local = (p - centre) / size;
        if (abs(local.x) > 3.0 || local.y > 2.6 || local.y < -TENTACLE - 1.2) {
            continue;
        }
        let level = level_at(axis);
        let shine = 0.1 + 1.4 * level;
        let tint = hue_to_rgb(hue + 0.16 * (axis - 0.5) + 0.04 * hash1(fi * 7.7));

        // The bell: an upper half-ellipse with a short skirt, narrower and
        // taller when it contracts. Translucent, so brightest at its rim.
        let w = 1.0 - 0.18 * pulse;
        let h = 0.78 + 0.14 * pulse;
        let e = vec2<f32>(local.x / w, max(local.y, 0.0) / h);
        let dist = length(e);
        let edge_px = pixel / size;
        // The margin curves up under the bell and is scalloped into lappets.
        let across = clamp(local.x / w, -1.0, 1.0);
        let margin = -0.16 + 0.2 * (1.0 - across * across) + 0.035 * abs(sin(across * 9.0 + phase));
        let below = smoothstep(margin - edge_px, margin + edge_px, local.y);
        let inside = (1.0 - smoothstep(1.0 - edge_px, 1.0 + edge_px, dist)) * below;
        // Translucent: brightest at the dome's edge and along the margin.
        let rim = max(smoothstep(0.55, 1.0, dist), 1.0 - smoothstep(0.0, 0.18, local.y - margin));
        let core = exp(-dot(local - vec2<f32>(0.0, 0.32), local - vec2<f32>(0.0, 0.32)) * 7.0);
        let true_distance = length(vec2<f32>(local.x / w, local.y / h));
        let halo = exp(-max(true_distance - 0.9, 0.0) * 3.5) * 0.1;
        colour = colour + tint * shine * (inside * (0.14 + 0.75 * rim) + halo)
            + mix(tint, vec3<f32>(1.0), 0.5) * shine * core * 0.6 * below;

        // Tentacles trailing below, waving as they go.
        let s = -local.y + 0.02;
        if (s > 0.0 && s < TENTACLE) {
            for (var k = 0; k < 5; k = k + 1) {
                let fk = f32(k);
                let root = (fk / 4.0 - 0.5) * 1.5 * w;
                let x = root * (1.0 - 0.3 * s / TENTACLE)
                    + 0.14 * s * sin(s * 2.8 - seconds * 1.4 + fk * 1.7 + phase);
                let d = abs(local.x - x) * size;
                let strand = 1.0 - smoothstep(pixel * 0.5, pixel * 1.6, d);
                colour = colour + tint * strand * (1.0 - s / TENTACLE) * shine * 0.55;
            }
        }
    }
    return colour;
}

/// The seafloor and the anemones on it.
fn seafloor(p: vec2<f32>, behind: vec3<f32>) -> vec3<f32> {
    let seconds = scene.view.z;
    let pixel = scene.motion.y;
    let hue = scene.light.x;
    let treble = scene.light.w;
    let ground = floor_height(p.x);
    let solid = 1.0 - smoothstep(ground - pixel, ground + pixel, p.y);
    let depth_in = max(ground - p.y, 0.0);
    let silt = mix(vec3<f32>(0.012, 0.028, 0.04), vec3<f32>(0.002, 0.006, 0.01), smoothstep(0.0, 0.08, depth_in));
    var colour = mix(behind, silt, solid);
    colour = colour + vec3<f32>(0.02, 0.06, 0.07) * solid * exp(-depth_in / 0.006);

    let spacing = 0.028;
    let index = floor(p.x / spacing);
    for (var k = -1; k <= 1; k = k + 1) {
        let c = index + f32(k);
        let seed = hash1(c * 4.3 + 2.0);
        if (seed < 0.35) {
            continue;
        }
        let x = (c + 0.5 + 0.6 * (hash1(c * 9.1) - 0.5)) * spacing;
        let tip = vec2<f32>(x, floor_height(x) + 0.004 + 0.008 * seed);
        let d = length(p - tip);
        let twinkle = 0.55 + 0.45 * sin(seconds * (0.8 + 2.2 * seed) + seed * 40.0);
        let glow = exp(-d * d / (0.00002 + 0.00004 * seed)) + exp(-d / 0.02) * 0.08;
        let tint = hue_to_rgb(hue + 0.3 + 0.1 * seed);
        colour = colour + tint * glow * twinkle * (0.15 + 1.4 * treble);
    }
    return colour;
}

struct March {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) vertex: u32) -> March {
    var corner = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0),
    );
    var out: March;
    let position = corner[vertex];
    out.clip = vec4<f32>(position, 0.0, 1.0);
    out.uv = position;
    return out;
}

@fragment
fn fs_march(in: March) -> @location(0) vec4<f32> {
    // Nothing measured is nothing drawn.
    if (scene.view.w < 0.5) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let aspect = scene.view.x;
    let p = vec2<f32>((in.uv.x * 0.5 + 0.5) * aspect, in.uv.y * 0.5 + 0.5);

    var colour = water(p) + snow(p, 0.0) + snow(p, 1.0);
    colour = colour + jellies(p);
    colour = seafloor(p, colour);
    colour = colour + snow(p, 2.0);
    return vec4<f32>(colour, 1.0);
}

@group(0) @binding(2) var marched: texture_2d<f32>;
@group(0) @binding(3) var marched_sampler: sampler;
// `[srgb_target, background r, g, b]`.
@group(0) @binding(4) var<uniform> present: vec4<f32>;

@fragment
fn fs_upscale(in: March) -> @location(0) vec4<f32> {
    let uv = in.uv * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5, 0.5);
    let marched_colour = textureSampleLevel(marched, marched_sampler, uv, 0.0).rgb;
    let mapped = vec3<f32>(1.0) - exp(-marched_colour * 1.3);
    let shown = present.yzw + mapped * (1.0 - present.yzw);
    return vec4<f32>(to_target(shown, present.x), 1.0);
}
