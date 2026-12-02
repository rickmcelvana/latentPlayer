// Starfield warp (2026-12-03): flying through a field of stars at warp, past a
// nebula, toward a bright core.
//
// Drawn in polar coordinates around the vanishing point rather than as
// geometry. Each of four layers divides the circle into angular lanes; each
// lane holds one star at a time, which falls from far away toward the viewer
// along its lane on the travel clock, and when it passes the viewer the next
// star in that lane takes its place at a new angle and distance. A star at
// lateral distance `l` and depth `d` sits at radius `FOCAL * l / d`, and its
// streak runs back to where it was `streak` depth units ago -- so the streaks
// lengthen with speed exactly as motion blur would.
//
// - The spectrum wraps round the view: bass straight down, treble straight
//   up, mirrored left and right. A star is as bright as its direction's band.
// - Travel speed and streak length come from Rust (loudness, plus a surge on
//   onsets); the roll is a slow constant turn of the field.
// - The nebula is 3D gradient noise sampled along a tunnel, flowing past on
//   the same clock, in the centroid's colours.
// - The core at the vanishing point glows with the bass and the beat.
//
// The raymarched visuals' arrangement (`march.rs`): this pass into a texture
// this visual sizes, `fs_upscale` onto the surface. No derivatives (Tint) and
// sine-free hashes (see moonlit_ocean.wgsl).

struct Scene {
    // [aspect, srgb_target, seconds, has_spectrum]
    view: vec4<f32>,
    // [travel clock, streak length, roll, pixel size]
    motion: vec4<f32>,
    // [hue, onset envelope, beat swell, bass]
    light: vec4<f32>,
    // [loudness, 0, 0, 0]
    extra: vec4<f32>,
    // The spectrum on this visual's axis, 0..1, four to a vector.
    levels: array<vec4<f32>, 8>,
};

@group(0) @binding(0) var<uniform> scene: Scene;

const POINTS: i32 = 32;
const PI: f32 = 3.14159265;
const TAU: f32 = 6.28318531;
const LAYERS: i32 = 4;
// How far away a star is born, in depth units.
const DEPTH: f32 = 8.0;
// The projection: radius on screen for a lateral distance at a depth.
const FOCAL: f32 = 0.9;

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

fn hash3(p: vec3<f32>) -> vec3<f32> {
    var q = fract(p * vec3<f32>(0.1031, 0.1030, 0.0973));
    q = q + dot(q, q.yxz + 33.33);
    return fract((q.xxy + q.yxx) * q.zyx) * 2.0 - 1.0;
}

/// Gradient noise in 3D, roughly -0.7..0.7.
fn gnoise(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let c000 = dot(hash3(i), f);
    let c100 = dot(hash3(i + vec3<f32>(1.0, 0.0, 0.0)), f - vec3<f32>(1.0, 0.0, 0.0));
    let c010 = dot(hash3(i + vec3<f32>(0.0, 1.0, 0.0)), f - vec3<f32>(0.0, 1.0, 0.0));
    let c110 = dot(hash3(i + vec3<f32>(1.0, 1.0, 0.0)), f - vec3<f32>(1.0, 1.0, 0.0));
    let c001 = dot(hash3(i + vec3<f32>(0.0, 0.0, 1.0)), f - vec3<f32>(0.0, 0.0, 1.0));
    let c101 = dot(hash3(i + vec3<f32>(1.0, 0.0, 1.0)), f - vec3<f32>(1.0, 0.0, 1.0));
    let c011 = dot(hash3(i + vec3<f32>(0.0, 1.0, 1.0)), f - vec3<f32>(0.0, 1.0, 1.0));
    let c111 = dot(hash3(i + vec3<f32>(1.0, 1.0, 1.0)), f - vec3<f32>(1.0, 1.0, 1.0));
    let x00 = mix(c000, c100, u.x);
    let x10 = mix(c010, c110, u.x);
    let x01 = mix(c001, c101, u.x);
    let x11 = mix(c011, c111, u.x);
    return mix(mix(x00, x10, u.y), mix(x01, x11, u.y), u.z);
}

/// Where a screen direction sits on the spectrum: 0 straight down, 1 straight
/// up, the same on both sides.
fn axis_for(angle: f32) -> f32 {
    return acos(clamp(-sin(angle), -1.0, 1.0)) / PI;
}

/// The nebula: gas in a tunnel round the line of flight, flowing past.
fn nebula(r: f32, field_angle: f32) -> vec3<f32> {
    let hue = scene.light.x;
    let loudness = scene.extra.x;
    let clock = scene.motion.x;
    // Depth along the tunnel: the edge of the screen is near, the centre far.
    // Clamped at the centre, where a tunnel's depth runs away to infinity and
    // the noise would shimmer.
    let depth = clock * 0.12 + 0.55 / (r + 0.18);
    let around = vec2<f32>(cos(field_angle), sin(field_angle)) * 1.4;
    let q = vec3<f32>(around, depth);
    let n = gnoise(q) + 0.5 * gnoise(q * 2.1 + vec3<f32>(5.2, 1.3, 7.7));
    let wisps = gnoise(q * 4.3 + vec3<f32>(9.1, 3.3, 2.2));
    let gas = smoothstep(-0.3, 0.7, n + 0.15 * wisps);
    let tone = mix(hue_to_rgb(hue), hue_to_rgb(hue + 0.18), smoothstep(-0.4, 0.4, wisps));
    let reach = smoothstep(0.04, 0.45, r);
    return tone * gas * gas * reach * (0.22 + 0.3 * loudness + 0.25 * scene.light.y);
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
    let clock = scene.motion.x;
    let streak = scene.motion.y;
    let roll = scene.motion.z;
    let pixel = scene.motion.w;
    let hue = scene.light.x;
    let onset = scene.light.y;
    let swell = scene.light.z;
    let bass = scene.light.w;

    let p = vec2<f32>(in.uv.x * aspect, in.uv.y);
    let r = length(p);
    let angle = atan2(p.y, p.x);
    let field_angle = angle - roll;

    var colour = nebula(r, field_angle);

    // The core: a far bright cluster at the vanishing point, burning with the
    // bass and swelling on the beat.
    let core_tint = mix(vec3<f32>(1.0, 0.92, 0.82), hue_to_rgb(hue), 0.3);
    colour = colour + core_tint * (exp(-r * r / 0.0025) * (0.35 + 0.8 * bass + 0.5 * swell)
        + exp(-r / 0.12) * (0.05 + 0.08 * bass + 0.08 * swell));

    let white = vec3<f32>(0.78, 0.86, 1.0);
    for (var layer = 0; layer < LAYERS; layer = layer + 1) {
        let fl = f32(layer);
        let lanes = 70.0 + 55.0 * fl;
        let u = (field_angle / TAU + 0.5) * lanes;
        let base = floor(u);
        for (var k = -1; k <= 1; k = k + 1) {
            var lane = base + f32(k);
            lane = lane - lanes * floor(lane / lanes);
            let id = lane + fl * 1000.0;
            // Each lane's stars run on the travel clock from their own start.
            let t = clock / DEPTH + hash1(id * 7.13 + 1.7);
            let cycle = floor(t);
            let d = DEPTH * (1.0 - fract(t));
            let pick = vec2<f32>(id, cycle);
            let star_angle = ((lane + 0.1 + 0.8 * hash2(pick)) / lanes - 0.5) * TAU;
            let lateral = 0.12 + 1.1 * hash2(pick + vec2<f32>(31.7, 5.3));
            let head = FOCAL * lateral / max(d, 0.04);
            let tail = FOCAL * lateral / (d + streak);
            let width = pixel * (0.9 + 1.6 * clamp(1.0 / d - 0.2, 0.0, 1.0));
            if (r < tail - 2.0 * pixel || r > head + width + 2.0 * pixel) {
                continue;
            }
            let delta = field_angle - star_angle;
            let along = r * cos(delta);
            let across = r * abs(sin(delta));
            let line = 1.0 - smoothstep(width * 0.5, width * 0.5 + pixel, across);
            let span = smoothstep(tail - pixel, tail + pixel, along)
                * (1.0 - smoothstep(head, head + width, along));
            if (line * span <= 0.0) {
                continue;
            }
            // Brightest at the head; born faint far away; brighter as it nears.
            let ramp = clamp((along - tail) / max(head - tail, pixel), 0.0, 1.0);
            let born = 1.0 - smoothstep(0.7 * DEPTH, DEPTH, d);
            let near = clamp(1.6 / (d + 0.6), 0.0, 2.2);
            let axis = axis_for(star_angle + roll);
            let level = level_at(axis);
            // White-hot at the head, the colour of the moment down the tail.
            let colour_of_tail = hue_to_rgb(hue + 0.3 * (axis - 0.5));
            let tint = mix(colour_of_tail, white, smoothstep(0.55, 1.0, ramp));
            let shine = (0.12 + 1.5 * level) * (1.0 + 0.4 * swell + 0.6 * onset);
            colour = colour + tint * line * span * (0.2 + 0.8 * ramp * ramp) * born * near * shine;
        }
    }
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
    let mapped = vec3<f32>(1.0) - exp(-marched_colour * 1.2);
    let shown = present.yzw + mapped * (1.0 - present.yzw);
    return vec4<f32>(to_target(shown, present.x), 1.0);
}
