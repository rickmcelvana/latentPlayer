// Night drive (2026-12-02): a road at night through a landscape made of the
// spectrum. The gallery's first *scene*.
//
// The land either side of the road is a spectrum history, exactly as the
// waterfall keeps one -- a ring of rows in a texture, read here in the vertex
// shader -- mirrored about the road: treble is the low hills at the verge, bass
// the mountains at the edges. New rows rise at the horizon and roll towards the
// viewer, which is driving. Behind it all: a sky, stars and a striped sun.
//
// Two pipelines into one multisampled pass: `fs_sky` over the whole frame with
// no depth, then the terrain grid on top of it with depth.

struct Scene {
    view_proj: mat4x4<f32>,
    // [eye x, eye y, eye z, seconds]
    eye: vec4<f32>,
    // [half width, road half width, row spacing, mountain height]
    dims: vec4<f32>,
    // [srgb_target, columns, rows, head]
    grid: vec4<f32>,
    // [fraction, travelled rows (wrapped), axis points, gain_db]
    motion: vec4<f32>,
    // [hue, onset envelope, treble, bass]
    light: vec4<f32>,
    // [sun x, sun y, sun radius, aspect] -- the sun in clip space, y up
    sun: vec4<f32>,
    // [beat swell, range_db, 0, horizon y]
    sky: vec4<f32>,
};

@group(0) @binding(0) var<uniform> scene: Scene;
// dBFS on a fixed log-frequency axis (`night_drive.rs`), one row per moment.
@group(0) @binding(1) var history: texture_2d<f32>;

/// The dBFS at an axis position (0 = lowest frequency) and age (0 = newest),
/// linearly interpolated across the axis.
fn level_at(axis: f32, age: i32) -> f32 {
    let points = i32(scene.motion.z);
    let rows = i32(scene.grid.z);
    let head = i32(scene.grid.w);
    let j = clamp(age, 0, rows - 1);
    let row = (head + rows - j) % rows;
    let position = clamp(axis, 0.0, f32(points - 1));
    let low = i32(floor(position));
    let high = min(low + 1, points - 1);
    let a = textureLoad(history, vec2<i32>(low, row), 0).r;
    let b = textureLoad(history, vec2<i32>(high, row), 0).r;
    return mix(a, b, position - f32(low));
}

/// How tall the land stands at a distance `across` from the middle of the
/// road, for the row `age` rows old. Zero on the road; the spectrum's
/// treble end just past the verge and its bass end at the far edges, where the
/// land is also allowed to stand tallest -- mountains frame a road, they do not
/// crowd it.
/// Smooth value noise, for the shape of the land within what the spectrum
/// allows. Deterministic, so the same stretch of road is the same shape on
/// both shells and in every frame it is seen.
fn value_noise(p: vec2<f32>) -> f32 {
    let cell = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = fract(sin(dot(cell, vec2<f32>(127.1, 311.7))) * 43758.5453);
    let b = fract(sin(dot(cell + vec2<f32>(1.0, 0.0), vec2<f32>(127.1, 311.7))) * 43758.5453);
    let c = fract(sin(dot(cell + vec2<f32>(0.0, 1.0), vec2<f32>(127.1, 311.7))) * 43758.5453);
    let d = fract(sin(dot(cell + vec2<f32>(1.0, 1.0), vec2<f32>(127.1, 311.7))) * 43758.5453);
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn land_height(across: f32, age: i32) -> f32 {
    let road = scene.dims.y;
    let half = scene.dims.x;
    let out = abs(across) - road;
    if (out <= 0.0) {
        return 0.0;
    }
    let d = clamp(out / (half - road), 0.0, 1.0);
    let axis = (1.0 - d) * (scene.motion.z - 1.0);
    let db = level_at(axis, age);
    let level = clamp((db + scene.motion.w) / scene.sky.y + 1.0, 0.0, 1.0);
    let envelope = smoothstep(0.0, 0.12, d) * (0.18 + 0.82 * d * d);
    // The spectrum sets how tall the land may stand; the noise -- riding with
    // the land, keyed to the row's place along the road -- decides where within
    // that the peaks and passes are. Without it a steady spectrum is a set of
    // ridges running parallel to the road forever.
    let along = scene.motion.y - f32(age);
    let shape = value_noise(vec2<f32>(across * 0.9, along * 0.11)) * 0.65
        + value_noise(vec2<f32>(across * 2.1, along * 0.27)) * 0.35;
    return level * level * envelope * scene.dims.w * (0.25 + 0.95 * shape);
}

fn world_at(column: f32, age: f32) -> vec2<f32> {
    let across = (column / (scene.grid.y - 1.0) * 2.0 - 1.0) * scene.dims.x;
    let z = -(scene.grid.z - 1.0 - age - scene.motion.x) * scene.dims.z;
    return vec2<f32>(across, z);
}

struct LandOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) height: f32,
    @location(2) shade: f32,
    // Rows counted along the road since the drive began, wrapped: what the
    // grid's cross lines and the road's dashes are painted from, so they ride
    // with the land rather than sliding over it.
    @location(3) along: f32,
};

@vertex
fn vs_land(@builtin(vertex_index) vertex_index: u32) -> LandOut {
    let columns = u32(scene.grid.y);
    let column = f32(vertex_index % columns);
    let age = i32(vertex_index / columns);
    let place = world_at(column, f32(age));
    let height = land_height(place.x, age);

    let dx = scene.dims.x * 2.0 / (scene.grid.y - 1.0);
    let dz = scene.dims.z;
    let left = land_height(place.x - dx, age);
    let right = land_height(place.x + dx, age);
    let nearer = land_height(place.x, age + 1);
    let further = land_height(place.x, age - 1);
    let normal = normalize(vec3<f32>(left - right, 2.0 * dx, further - nearer) * vec3<f32>(1.0, 1.0, dx / dz));

    var out: LandOut;
    let world = vec3<f32>(place.x, height, place.y);
    out.clip = scene.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    out.height = height / scene.dims.w;
    // Lit from the sun, low on the horizon ahead: the faces turned towards
    // the viewer are the ones it catches.
    let sun_dir = normalize(vec3<f32>(0.0, 0.35, -1.0));
    out.shade = 0.25 + 0.75 * max(dot(normal, sun_dir), 0.0);
    out.along = scene.motion.y - f32(age);
    return out;
}

/// An anti-aliased line at every whole number of `coordinate`, `width` pixels
/// wide, given how fast the coordinate changes per pixel. The derivative is
/// the caller's to take, at the top of the fragment shader: WGSL allows
/// `fwidth` only in uniform control flow, which Tint (the web) enforces and
/// naga (the desktop) does not -- so a derivative taken inside a branch
/// compiles on one shell and invalidates the whole shader on the other.
fn grid_line(coordinate: f32, per_pixel: f32, width: f32) -> f32 {
    let distance = abs(fract(coordinate - 0.5) - 0.5) / per_pixel;
    return 1.0 - smoothstep(width * 0.5, width * 0.5 + 1.0, distance);
}

/// The soft shoulder the raymarched visuals use, applied to land and sky alike
/// so the fog meets the sky it fades into: the sun and the neon keep their
/// shape where they are brightest instead of clipping flat.
fn shoulder(colour: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(1.0) - exp(-colour * 1.2);
}

/// The sky's colour at a clip-space height: deep violet overhead, warm at the
/// horizon. Shared by the fog, so the land fades into exactly the sky behind it.
fn sky_colour(y: f32) -> vec3<f32> {
    let above = clamp((y - scene.sky.w) / 1.2, 0.0, 1.0);
    let top = vec3<f32>(0.02, 0.01, 0.06);
    let middle = vec3<f32>(0.16, 0.03, 0.22);
    let horizon = vec3<f32>(0.55, 0.12, 0.35);
    let low = mix(horizon, middle, smoothstep(0.0, 0.25, above));
    return mix(low, top, smoothstep(0.2, 1.0, above));
}

@fragment
fn fs_land(in: LandOut) -> @location(0) vec4<f32> {
    let hue = scene.light.x;
    let onset = scene.light.y;
    let road = scene.dims.y;
    let across = abs(in.world.x);
    let distance = -in.world.z;

    // Every derivative first, in uniform control flow (see `grid_line`).
    let across_per_pixel = max(fwidth(across), 1e-4);
    let cross_coordinate = in.along / 2.0;
    let cross_per_pixel = max(fwidth(cross_coordinate), 1e-4);
    let along_coordinate = in.world.x / (scene.dims.x * 2.0 / 32.0);
    let along_per_pixel = max(fwidth(along_coordinate), 1e-4);

    // The road: dark tarmac, a neon edge either side and dashes down the
    // middle that run past at the speed the land does.
    let edge = 1.0 - smoothstep(0.0, across_per_pixel * 1.5, abs(across - road * 0.94));
    let dash = step(0.5, fract(in.along / 6.0));
    let centre = (1.0 - smoothstep(0.0, across_per_pixel * 1.2, across - road * 0.025)) * dash;
    let tarmac = vec3<f32>(0.035, 0.03, 0.06)
        + vec3<f32>(1.0, 0.45, 0.85) * edge * (1.4 + onset)
        + vec3<f32>(1.0, 0.85, 0.5) * centre * 1.2;

    // The land: a dark body that warms with height, and the neon grid --
    // lines along the road at every few columns and across it every other
    // row -- whose glow is the onset envelope.
    let body = mix(vec3<f32>(0.03, 0.01, 0.07), vec3<f32>(0.30, 0.05, 0.32), in.height);
    let line = max(
        grid_line(cross_coordinate, cross_per_pixel, 1.2),
        grid_line(along_coordinate, along_per_pixel, 1.2),
    );
    let neon = mix(hue_to_rgb(hue - 0.12), hue_to_rgb(hue + 0.08), in.height);
    let land = body * in.shade + neon * line * (0.8 + 1.6 * onset + 0.6 * in.height);

    var colour = select(land, tarmac, across < road);

    // Fog into the sky's own horizon, so the land ends in haze rather than at
    // an edge. Nearly nothing close by, everything at the far row.
    let far = (scene.grid.z - 1.0) * scene.dims.z;
    let fog = smoothstep(far * 0.35, far * 0.98, distance);
    colour = mix(colour, sky_colour(scene.sky.w), fog);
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
    // At the far plane, so the land always draws over it.
    out.clip = vec4<f32>(position, 1.0, 1.0);
    out.uv = position;
    return out;
}

fn hash(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    let seconds = scene.eye.w;
    let aspect = scene.sun.w;
    var colour = sky_colour(in.uv.y);

    // Stars, above the horizon only: one candidate per cell of a grid in
    // screen space, most of them dark, the rest twinkling faster and brighter
    // with the treble.
    let cells = vec2<f32>(in.uv.x * aspect, in.uv.y) * 70.0;
    let cell = floor(cells);
    let seed = hash(cell);
    if (seed > 0.93 && in.uv.y > scene.sky.w + 0.04) {
        let centre = vec2<f32>(hash(cell + 7.0), hash(cell + 13.0)) * 0.6 + 0.2;
        let spot = length(fract(cells) - centre);
        let twinkle = 0.55 + 0.45 * sin(seconds * (1.5 + 4.0 * scene.light.z) + seed * 60.0);
        let brightness = (0.35 + 1.6 * scene.light.z) * twinkle;
        let fade = smoothstep(scene.sky.w, scene.sky.w + 0.4, in.uv.y);
        colour = colour + vec3<f32>(0.9, 0.85, 1.0) * smoothstep(0.12, 0.0, spot) * brightness * fade;
    }

    // The sun: a disc sitting on the far edge of the land, yellow at the top
    // and pink below, cut by horizontal bands that thicken towards its foot
    // and drift down. The beat swells it; the bass makes it burn.
    let to_sun = vec2<f32>((in.uv.x - scene.sun.x) * aspect, in.uv.y - scene.sun.y);
    let radius = scene.sun.z;
    let r = length(to_sun) / radius;
    let height_in_sun = to_sun.y / radius;
    let gradient = mix(vec3<f32>(0.95, 0.08, 0.45), vec3<f32>(1.0, 0.62, 0.12), clamp(height_in_sun * 0.6 + 0.45, 0.0, 1.0));
    // The bands: none in the top of the disc, opening into wider gaps towards
    // its foot, drifting slowly down.
    let band = fract(height_in_sun * 6.0 - seconds * 0.12);
    let gap = clamp((0.45 - height_in_sun) / 1.0, 0.0, 1.0) * 0.6;
    let cut = step(gap, band);
    let disc = (1.0 - smoothstep(0.985, 1.0, r)) * cut;
    let burn = 0.75 + 0.6 * scene.light.w + 0.35 * scene.sky.x;
    colour = mix(colour, gradient * burn, disc);
    // Its glow, which reaches further on a loud beat.
    let halo = exp(-max(r - 1.0, 0.0) * (3.2 - 1.2 * scene.sky.x)) * (1.0 - disc);
    colour = colour + vec3<f32>(1.0, 0.3, 0.5) * halo * 0.35 * (0.7 + 0.6 * scene.light.w);

    return vec4<f32>(to_target(shoulder(colour), scene.grid.x), 1.0);
}
