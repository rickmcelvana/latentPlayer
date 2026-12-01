// Moonlit ocean (2026-12-02): open sea at night under a low moon.
//
// The sea is the music's spectrum, the way a real sea is a spectrum of
// wavelengths: twelve wave trains from long swells to fine chop, each one's
// height following one band of the analyser (`moonlit_ocean.rs`), bass the
// swell and treble the ripples, each moving at the speed deep water moves a
// wave of its length. The moon's path on the water is not painted: it is the
// sky -- moon included -- reflected in those waves, so it breaks up exactly as
// the music roughens the surface.
//
// Two pipelines into one multisampled pass: `fs_sky` over the whole frame
// (sky, and the far sea past the end of the grid), then the water grid with
// depth. Every derivative-free: the water's normal is the wave sum's own
// analytic slope, so nothing here needs `fwidth` (see night_drive.wgsl).

const WAVES: u32 = 12u;

struct Scene {
    view_proj: mat4x4<f32>,
    // [eye xyz, seconds]
    eye: vec4<f32>,
    // [forward xyz, tan_half_fov]
    forward: vec4<f32>,
    // [right xyz, aspect]
    right: vec4<f32>,
    // [up xyz, radians per pixel]
    up: vec4<f32>,
    // [moon direction xyz, moon angular radius]
    moon: vec4<f32>,
    // [hue, onset envelope, treble, beat swell]
    light: vec4<f32>,
    // [srgb_target, columns, rows, largest crest]
    grid: vec4<f32>,
    // Per wave: [direction x, direction z, wavenumber, amplitude]
    waves: array<vec4<f32>, 12>,
    // Each wave's phase, four to a vector.
    phases: array<vec4<f32>, 3>,
};

@group(0) @binding(0) var<uniform> scene: Scene;

fn phase_of(i: u32) -> f32 {
    return scene.phases[i / 4u][i % 4u];
}

/// How much of wave `i` a surface sampled `spacing` apart can show: a wave
/// shorter than a few samples is aliasing, not detail, so it fades out rather
/// than shimmering.
fn resolvable(k: f32, spacing: f32, samples: f32) -> f32 {
    let wavelength = 6.2831853 / k;
    return clamp((wavelength / max(spacing, 1e-4) - samples) / samples, 0.0, 1.0);
}

/// The sea's height at a point, with waves shorter than `spacing` allows left
/// out.
fn height_at(p: vec2<f32>, spacing: f32) -> f32 {
    var h = 0.0;
    for (var i = 0u; i < WAVES; i = i + 1u) {
        let w = scene.waves[i];
        let fade = resolvable(w.z, spacing, 4.0);
        h = h + w.w * fade * sin(w.z * dot(w.xy, p) - phase_of(i));
    }
    return h;
}

/// The surface normal there, from the sum's analytic slope.
fn normal_at(p: vec2<f32>, spacing: f32) -> vec3<f32> {
    var slope = vec2<f32>(0.0);
    for (var i = 0u; i < WAVES; i = i + 1u) {
        let w = scene.waves[i];
        let fade = resolvable(w.z, spacing, 2.0);
        slope = slope + w.xy * (w.w * fade * w.z * cos(w.z * dot(w.xy, p) - phase_of(i)));
    }
    return normalize(vec3<f32>(-slope.x, 1.0, -slope.y));
}

/// A hash with no `sin` in it (Dave Hoskins' "hash without sine"). The usual
/// `fract(sin(dot(p, k)) * 43758.5)` leans on `sin` staying exact at arguments
/// in the tens of thousands, which GPU `sin` does not: neighbouring noise cells
/// came out correlated and the clouds showed straight-edged facets.
fn hash2(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

/// Gradient noise, 0..1. Not value noise: value noise thresholded -- which is
/// how both the clouds and the foam use it -- shows its grid as blocks, and
/// the first look at this scene had square foam and rectangular clouds.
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

/// Four octaves, each turned against the last so no axis lines up.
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

/// How much cloud lies along a direction: a layer at a fixed height, drifting
/// slowly. Zero at and below the horizon.
fn cloud_cover(direction: vec3<f32>) -> f32 {
    if (direction.y <= 0.01) {
        return 0.0;
    }
    let reach = 1.0 / direction.y;
    let place = direction.xz * reach * 0.9 + vec2<f32>(scene.eye.w * 0.035, scene.eye.w * 0.01);
    let density = fbm(place * 0.45);
    // Thinner towards the horizon so it stays a sky rather than a wall.
    return smoothstep(0.5, 0.72, density) * smoothstep(0.02, 0.2, direction.y);
}

/// The night sky along a direction, without stars: the gradient, the moon and
/// its halo, and the clouds the moon lights. What the water reflects.
fn sky(direction: vec3<f32>) -> vec3<f32> {
    let elevation = clamp(direction.y, 0.0, 1.0);
    let tint = hue_to_rgb(scene.light.x) * 0.02;
    let horizon = vec3<f32>(0.05, 0.08, 0.15) + tint;
    let zenith = vec3<f32>(0.004, 0.008, 0.025);
    var colour = mix(horizon, zenith, pow(elevation, 0.45));

    let moon_dir = scene.moon.xyz;
    let towards = dot(direction, moon_dir);
    let radius = scene.moon.w;
    let off = acos(clamp(towards, -1.0, 1.0));
    // The halo, wider and brighter on a believed beat.
    let swell = scene.light.w;
    colour = colour + vec3<f32>(0.55, 0.62, 0.8) * exp(-off / (radius * (2.6 + 0.8 * swell))) * (0.35 + 0.15 * swell);
    colour = colour + vec3<f32>(0.25, 0.3, 0.45) * exp(-off / (radius * 9.0)) * 0.25;

    // The disc, with a little shading so it reads as a body.
    let disc = 1.0 - smoothstep(radius * 0.96, radius, off);
    let local = (direction - moon_dir * towards) / radius;
    let maria = fbm(local.xy * 2.2 + vec2<f32>(4.0, 1.0)) * 0.3;
    colour = mix(colour, vec3<f32>(1.0, 0.97, 0.9) * (1.9 - maria), disc);

    // Clouds: dark against the sky, silver where the moon is behind them.
    let cover = cloud_cover(direction);
    let lit = exp(-off / (radius * 5.0));
    let cloud = vec3<f32>(0.03, 0.04, 0.07) + vec3<f32>(0.6, 0.65, 0.8) * lit * 0.9;
    colour = mix(colour, cloud, cover * 0.85);
    return colour;
}

/// The colour of the sea seen flat, far off along a view direction -- what the
/// water's own fog fades to and what the sky pass draws past the end of the
/// grid, so the two meet without a seam.
fn far_sea(view: vec3<f32>) -> vec3<f32> {
    let flat_view = normalize(vec3<f32>(view.x, min(view.y, -0.002), view.z));
    let reflected = reflect(flat_view, vec3<f32>(0.0, 1.0, 0.0));
    let fresnel = 0.02 + 0.98 * pow(1.0 - max(-flat_view.y, 0.0), 5.0);
    return mix(vec3<f32>(0.004, 0.012, 0.024), sky(reflected), fresnel);
}

/// The soft shoulder every scene here uses, applied to sea and sky alike.
fn shoulder(colour: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(1.0) - exp(-colour * 1.25);
}

struct WaterOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
};

/// Where grid vertex (column, row) lies on the calm sea: rows bunched near the
/// viewer and spread towards the horizon, columns widening with distance so the
/// grid always covers the frustum.
fn grid_place(column: f32, row: f32) -> vec2<f32> {
    let t = row / (scene.grid.z - 1.0);
    let z = -(0.6 + 110.0 * pow(t, 1.9));
    let across = (column / (scene.grid.y - 1.0) * 2.0 - 1.0) * (4.0 + 1.45 * -z);
    return vec2<f32>(across + scene.eye.x, z);
}

@vertex
fn vs_water(@builtin(vertex_index) vertex_index: u32) -> WaterOut {
    let columns = u32(scene.grid.y);
    let column = f32(vertex_index % columns);
    let row = f32(vertex_index / columns);
    let place = grid_place(column, row);
    // The grid's own spacing here, so only waves it can carry displace it; the
    // fragment shader shades the rest.
    let next = grid_place(column + 1.0, row + 1.0);
    let spacing = max(abs(next.x - place.x), abs(next.y - place.y));
    let height = height_at(place, spacing);

    var out: WaterOut;
    let world = vec3<f32>(place.x, height, place.y);
    out.clip = scene.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    return out;
}

@fragment
fn fs_water(in: WaterOut) -> @location(0) vec4<f32> {
    let eye = scene.eye.xyz;
    let to_point = in.world - eye;
    let distance = length(to_point);
    let view = to_point / distance;
    // How much sea one pixel covers, stretched at grazing angles: the
    // resolution the normal is allowed to have.
    let footprint = distance * scene.up.w / max(-view.y, 0.04);
    let normal = normal_at(in.world.xz, footprint);

    let reflected = reflect(view, normal);
    let upward = normalize(vec3<f32>(reflected.x, max(reflected.y, 0.003), reflected.z));
    let fresnel = 0.02 + 0.98 * pow(1.0 - max(dot(-view, normal), 0.0), 5.0);
    // The height here, per pixel rather than interpolated across a triangle --
    // the foam thresholds it, and a threshold of a linear interpolation draws
    // the mesh's own straight edges.
    let surface = height_at(in.world.xz, footprint);
    let crest = clamp(surface / max(scene.grid.w, 1e-3) * 0.5 + 0.5, 0.0, 1.0);
    // Deep water, a little teal where light passes through a crest.
    let deep = vec3<f32>(0.004, 0.012, 0.024) + vec3<f32>(0.0, 0.035, 0.045) * crest * crest;
    var colour = mix(deep, sky(upward), fresnel);

    // Glitter: the moon caught in facets tilted just so. Sharper and brighter
    // with the treble, which is what roughens the surface into facets.
    let glint = pow(max(dot(upward, scene.moon.xyz), 0.0), 900.0);
    colour = colour + vec3<f32>(1.0, 0.95, 0.85) * glint * (2.5 + 4.0 * scene.light.z);

    // Foam on the highest crests, thrown up by onsets and broken by noise.
    let onset = scene.light.y;
    let breakup = fbm(in.world.xz * 1.6 + vec2<f32>(scene.eye.w * 0.2, 0.0));
    let foam = smoothstep(0.66 - 0.2 * onset, 0.92, crest) * smoothstep(0.45, 0.7, breakup) * (0.25 + 0.75 * onset);
    colour = mix(colour, vec3<f32>(0.55, 0.62, 0.72), foam * 0.7);

    // Fade to the far sea at the end of the grid.
    let haze = smoothstep(45.0, 105.0, -in.world.z);
    colour = mix(colour, far_sea(view), haze);
    return vec4<f32>(to_target(shoulder(colour), scene.grid.x), 1.0);
}

struct SkyOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) vertex: u32) -> SkyOut {
    var corner = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0),
    );
    var out: SkyOut;
    let position = corner[vertex];
    out.clip = vec4<f32>(position, 1.0, 1.0);
    out.uv = position;
    return out;
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    let direction = normalize(
        scene.forward.xyz
        + scene.right.xyz * in.uv.x * scene.forward.w * scene.right.w
        + scene.up.xyz * in.uv.y * scene.forward.w
    );
    if (direction.y < 0.0) {
        return vec4<f32>(to_target(shoulder(far_sea(direction)), scene.grid.x), 1.0);
    }
    var colour = sky(direction);

    // Stars, in direction space so they hold still as the frame changes shape,
    // behind the clouds, twinkling with the treble.
    let cells = vec2<f32>(atan2(direction.x, -direction.z), asin(direction.y)) * 160.0;
    let cell = floor(cells);
    let seed = hash2(cell);
    if (seed > 0.94) {
        let centre = vec2<f32>(hash2(cell + 7.0), hash2(cell + 13.0)) * 0.6 + 0.2;
        let spot = length(fract(cells) - centre);
        let twinkle = 0.55 + 0.45 * sin(scene.eye.w * (1.3 + 4.0 * scene.light.z) + seed * 60.0);
        let brightness = (0.3 + 1.4 * scene.light.z) * twinkle * smoothstep(0.02, 0.2, direction.y);
        let clear = 1.0 - cloud_cover(direction);
        colour = colour + vec3<f32>(0.85, 0.88, 1.0) * smoothstep(0.14, 0.0, spot) * brightness * clear;
    }
    return vec4<f32>(to_target(shoulder(colour), scene.grid.x), 1.0);
}
