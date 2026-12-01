// Aurora (2026-12-03): northern lights over a frozen lake.
//
// The curtains are the spectrum laid across the sky -- bass at the left,
// treble at the right -- and each stretch of curtain hangs as tall and burns
// as bright as its band is loud (`aurora.rs` resamples and follows the bands).
// They are drawn the way a real aurora looks from the ground: thin glowing
// sheets seen through, so the march steps up through a stack of layers and
// gathers light wherever a sheet passes, which is what gives the vertical rays
// and the sense of depth. The lake is ice: it reflects the sky through a faint
// ripple of cracks, with a dark ridge of mountains on the far shore.
//
// Two pipelines, the raymarched visuals' arrangement: `fs_march` into a
// texture this visual sizes, `fs_upscale` onto the surface. No derivatives
// anywhere (Tint; see night_drive.wgsl), and a sine-free hash (see
// moonlit_ocean.wgsl).

struct Scene {
    // [eye xyz, seconds]
    eye: vec4<f32>,
    // [forward xyz, tan_half_fov]
    forward: vec4<f32>,
    // [right xyz, aspect]
    right: vec4<f32>,
    // [up xyz, tallest curtain (0..1 of the way to the ceiling)]
    up: vec4<f32>,
    // [hue, onset envelope, treble, beat swell]
    light: vec4<f32>,
    // [flow, srgb_target, has_spectrum, mean level]
    motion: vec4<f32>,
    // The spectrum on this visual's axis, 0..1, four to a vector.
    levels: array<vec4<f32>, 8>,
};

@group(0) @binding(0) var<uniform> scene: Scene;

const POINTS: i32 = 32;
const LAYERS: i32 = 48;
// The aurora's floor and ceiling, and how far across the sky the spectrum is
// laid, in world units. Its floor is far above the lake; only the ratios to
// the distances below matter.
const FLOOR: f32 = 9.0;
const CEILING: f32 = 46.0;
const SPAN: f32 = 190.0;

fn level_at(axis: f32) -> f32 {
    let position = clamp(axis, 0.0, 1.0) * f32(POINTS - 1);
    let low = i32(floor(position));
    let high = min(low + 1, POINTS - 1);
    let a = scene.levels[low / 4][low % 4];
    let b = scene.levels[high / 4][high % 4];
    let f = position - f32(low);
    return mix(a, b, f * f * (3.0 - 2.0 * f));
}

fn hash2(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn gradient_noise(p: vec2<f32>) -> f32 {
    let cell = floor(p);
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let a = hash2(cell) * 6.2831853;
    let b = hash2(cell + vec2<f32>(1.0, 0.0)) * 6.2831853;
    let c = hash2(cell + vec2<f32>(0.0, 1.0)) * 6.2831853;
    let d = hash2(cell + vec2<f32>(1.0, 1.0)) * 6.2831853;
    let na = dot(vec2<f32>(cos(a), sin(a)), f);
    let nb = dot(vec2<f32>(cos(b), sin(b)), f - vec2<f32>(1.0, 0.0));
    let nc = dot(vec2<f32>(cos(c), sin(c)), f - vec2<f32>(0.0, 1.0));
    let nd = dot(vec2<f32>(cos(d), sin(d)), f - vec2<f32>(1.0, 1.0));
    return mix(mix(na, nb, u.x), mix(nc, nd, u.x), u.y) * 0.75 + 0.5;
}

fn fbm(p: vec2<f32>) -> f32 {
    var total = 0.0;
    var amplitude = 0.5;
    var q = p;
    for (var i = 0; i < 4; i = i + 1) {
        total = total + amplitude * gradient_noise(q);
        q = vec2<f32>(0.8 * q.x - 0.6 * q.y, 0.6 * q.x + 0.8 * q.y) * 2.03 + vec2<f32>(17.0, 9.0);
        amplitude = amplitude * 0.5;
    }
    return total / 0.9375;
}

/// Where along the spectrum a point in the sky is: its place across, left to
/// right.
fn axis_of(x: f32) -> f32 {
    return x / SPAN + 0.5;
}

/// How much curtain stands over a point on the ground: three thin sheets
/// folding across the sky, each streaked with the fine vertical rays real
/// curtains have. 0..1.
///
/// `spread` is how far the ray moves across the ground between one layer and
/// the next. Near the horizon that is several times a sheet's thickness, so a
/// sheet would be caught by some layers and missed by the next -- which drew
/// as diagonal hatching. Each sheet is widened by the step it is sampled at,
/// with its brightness scaled to keep its total light, so every layer sees it.
fn curtain(p: vec2<f32>, spread: f32) -> f32 {
    let flow = scene.motion.x;
    let swell = 1.0 + 0.3 * scene.light.w;
    var total = 0.0;
    for (var b = 0; b < 3; b = b + 1) {
        let fb = f32(b);
        let depth = -78.0 - 26.0 * fb;
        // Deep folds, so each sheet bends towards the viewer and back: where it
        // is seen edge-on it gathers far more light, which is what draws a
        // curtain's bright folded lines rather than a flat wash.
        let fold = (22.0 + 6.0 * fb) * swell * sin(p.x * (0.055 + 0.015 * fb) + flow * (0.6 + 0.25 * fb) + fb * 2.1)
            + 18.0 * (gradient_noise(vec2<f32>(p.x * 0.03 + fb * 7.0, flow * 0.15)) - 0.5);
        let distance = abs(p.y - (depth + fold));
        let thickness = 2.2 + fb;
        let widened = thickness + 0.55 * spread * spread;
        let sheet = exp(-distance * distance / widened) * sqrt(thickness / widened);
        // The fine vertical rays: three sines at unrelated rates, which reads
        // as irregular streaking for a fraction of a noise lookup's cost.
        let x = p.x + fb * 31.0;
        let rays = 0.4 + 0.6 * clamp(
            0.5 + 0.22 * sin(x * 0.71 + flow * 0.9) + 0.18 * sin(x * 1.37 - flow * 1.3) + 0.12 * sin(x * 2.93 + flow * 0.4),
            0.0, 1.0);
        total = total + sheet * rays * (1.0 - 0.25 * fb);
    }
    return total;
}

/// The aurora's light along a ray, gathered up through `layers` layers --
/// fewer for the ice's reflection, which the ice blurs anyway.
fn aurora(origin: vec3<f32>, direction: vec3<f32>, jitter: f32, layers: i32) -> vec3<f32> {
    if (direction.y < 0.015) {
        return vec3<f32>(0.0);
    }
    let hue = scene.light.x;
    let low = vec3<f32>(0.1, 1.0, 0.45);
    let high = mix(vec3<f32>(0.55, 0.2, 0.95), hue_to_rgb(hue), 0.35);
    var light = vec3<f32>(0.0);
    let step_height = (CEILING - FLOOR) / f32(layers);
    let spread = step_height * sqrt(max(1.0 - direction.y * direction.y, 0.0)) / direction.y;
    // No layer above the tallest curtain the spectrum can hang right now can
    // gather anything, so the march stops there.
    let highest = min(i32(ceil(scene.up.w * f32(layers))) + 1, layers);
    for (var i = 0; i < highest; i = i + 1) {
        let rise = (f32(i) + jitter) / f32(layers);
        let height = FLOOR + (CEILING - FLOOR) * rise;
        let reach = (height - origin.y) / direction.y;
        let p = origin + direction * reach;
        let level = level_at(axis_of(p.x));
        // How far up this stretch of curtain hangs: its band's level.
        let top = 0.12 + 0.88 * level;
        if (rise > top) {
            continue;
        }
        let along = rise / top;
        // Brightest at the lower hem, fading up the sheet.
        let profile = exp(-along * 2.2) * smoothstep(0.0, 0.05, along) * (0.25 + 0.75 * level);
        let amount = curtain(p.xz, spread) * profile;
        let colour = mix(low, high, smoothstep(0.2, 0.95, along));
        light = light + colour * amount * exp(-reach * 0.004);
    }
    let flare = 1.0 + 1.4 * scene.light.y;
    return light * (24.0 / f32(layers)) * flare;
}

/// The far shore's ridge, as an elevation above the horizon by azimuth.
fn ridge(direction: vec3<f32>) -> f32 {
    let azimuth = atan2(direction.x, -direction.z);
    return 0.01 + 0.09 * fbm(vec2<f32>(azimuth * 2.2, 3.0)) * fbm(vec2<f32>(azimuth * 6.0, 7.0)) * 1.6;
}

/// The sky along a direction: gradient, stars, the aurora and the mountains.
/// `stars` is off for reflections, where the ice would only smear them.
fn sky(direction: vec3<f32>, jitter: f32, stars: bool, layers: i32) -> vec3<f32> {
    let elevation = clamp(direction.y, 0.0, 1.0);
    let ambient = vec3<f32>(0.006, 0.03, 0.018) * scene.motion.w;
    var colour = mix(vec3<f32>(0.012, 0.025, 0.045), vec3<f32>(0.002, 0.004, 0.012), pow(elevation, 0.5)) + ambient;

    let edge = ridge(direction);
    if (direction.y < edge) {
        // The mountains: nearly black, their tops caught faintly by the aurora.
        let rim = smoothstep(edge - 0.01, edge, direction.y);
        return vec3<f32>(0.004, 0.006, 0.01) + ambient * (0.3 + 1.2 * rim);
    }

    let lights = aurora(scene.eye.xyz, direction, jitter, layers);
    if (stars) {
        let cells = vec2<f32>(atan2(direction.x, -direction.z), asin(direction.y)) * 170.0;
        let cell = floor(cells);
        let seed = hash2(cell);
        if (seed > 0.94) {
            let centre = vec2<f32>(hash2(cell + 7.0), hash2(cell + 13.0)) * 0.6 + 0.2;
            let spot = length(fract(cells) - centre);
            let twinkle = 0.55 + 0.45 * sin(scene.eye.w * (1.2 + 4.0 * scene.light.z) + seed * 60.0);
            let veil = exp(-dot(lights, vec3<f32>(1.0)) * 2.0);
            let brightness = (0.35 + 1.3 * scene.light.z) * twinkle * veil * smoothstep(0.01, 0.15, direction.y - edge);
            colour = colour + vec3<f32>(0.85, 0.9, 1.0) * smoothstep(0.14, 0.0, spot) * brightness;
        }
    }
    return colour + lights;
}

/// The frozen lake where a ray meets it.
fn ice(direction: vec3<f32>, jitter: f32) -> vec3<f32> {
    let eye = scene.eye.xyz;
    let reach = eye.y / -direction.y;
    let p = eye + direction * reach;
    // Ice is nearly a mirror with a slow ripple frozen into it.
    let ripple = vec2<f32>(
        gradient_noise(p.xz * 0.35) - 0.5,
        gradient_noise(p.xz * 0.35 + vec2<f32>(19.0, 3.0)) - 0.5,
    );
    let normal = normalize(vec3<f32>(ripple.x * 0.014, 1.0, ripple.y * 0.014));
    var reflected = reflect(direction, normal);
    reflected.y = max(reflected.y, 0.002);
    let fresnel = 0.25 + 0.65 * pow(1.0 - max(-direction.y, 0.0), 4.0);
    var colour = sky(normalize(reflected), jitter, false, LAYERS / 2) * fresnel;

    // Cracks and patches of snow, both lit by the aurora's own glow and lost
    // with distance.
    let near = exp(-reach * 0.03);
    let crack = smoothstep(0.012, 0.0, abs(gradient_noise(p.xz * 0.45) - 0.5)) * near;
    let snow = smoothstep(0.6, 0.75, fbm(p.xz * 0.12 + vec2<f32>(40.0, 0.0))) * near;
    let glow = vec3<f32>(0.03, 0.1, 0.07) * scene.motion.w + vec3<f32>(0.015, 0.02, 0.028);
    colour = colour + glow * (crack * 0.2 + snow * 1.0);
    colour = colour + vec3<f32>(0.004, 0.007, 0.012);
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
    if (scene.motion.z < 0.5) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let direction = normalize(
        scene.forward.xyz
        + scene.right.xyz * in.uv.x * scene.forward.w * scene.right.w
        + scene.up.xyz * in.uv.y * scene.forward.w
    );
    // A per-pixel offset into the layers, so their spacing is not visible as
    // bands. Interleaved gradient noise rather than a hash: it spreads the
    // offsets evenly over every small neighbourhood, so after the upscale's
    // filter it reads as smooth light instead of the sparkle a white-noise
    // offset left. Fixed per pixel, not per frame, so it cannot crawl.
    let pixel = floor(in.clip.xy);
    let jitter = fract(52.9829189 * fract(0.06711056 * pixel.x + 0.00583715 * pixel.y));
    if (direction.y < 0.0) {
        return vec4<f32>(ice(direction, jitter), 1.0);
    }
    return vec4<f32>(sky(direction, jitter, true, LAYERS), 1.0);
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
