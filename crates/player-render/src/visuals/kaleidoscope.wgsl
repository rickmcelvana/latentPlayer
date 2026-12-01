// Kaleidoscope (2026-12-01): an endless folded lattice, flown through.
//
// Space is tiled into cells, and inside each cell a point is folded back on
// itself a few times -- mirrored, sorted, turned and scaled -- which is what
// makes one small solid into a crystal with hundreds of faces. The folds' angles
// and offsets are the music (see `kaleidoscope.rs`, which turns the analyser's
// bands into the handful of numbers below), so the structure itself moves:
// bass thickens and spreads it, the mids turn the folds, the treble lights the
// veins along its edges, and an onset flares the light it gives off.
//
// A corridor is carved along the camera's path, so the eye can never be inside
// the lattice: the path is `path_at` below, and `kaleidoscope.rs` evaluates the
// same function for the camera, so the two cannot drift apart.
//
// Two pipelines, as the raymarched solid has: `fs_march` into an offscreen
// texture whose size this visual chooses, `fs_upscale` onto the surface.

struct Scene {
    eye: vec4<f32>,
    forward: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    // [tan_half_fov, aspect, srgb_target, seconds]
    view: vec4<f32>,
    // [x amplitude, x rate, y amplitude, y rate] -- the corridor's centre line.
    path: vec4<f32>,
    // [first fold angle, second fold angle, fold offset, beam thickness]
    fold: vec4<f32>,
    // [hue, glow, veins, has_spectrum]
    light: vec4<f32>,
    // [corridor radius, cell size, fog, beat swell]
    space: vec4<f32>,
}

@group(0) @binding(0) var<uniform> scene: Scene;

const MAX_STEPS: i32 = 110;
const FOLDS: i32 = 3;
const FOLD_SCALE: f32 = 2.2;
// Under one: folding and tiling both bend the distance estimate, and a full
// step at a glancing angle cuts through a thin beam.
const STEP_SCALE: f32 = 0.8;
const SURFACE: f32 = 0.0015;
const MAX_DISTANCE: f32 = 26.0;

fn rotate(v: vec2<f32>, angle: f32) -> vec2<f32> {
    let c = cos(angle);
    let s = sin(angle);
    return vec2<f32>(c * v.x - s * v.y, s * v.x + c * v.y);
}

/// The corridor's centre at depth `z`. `kaleidoscope.rs`'s `path_at` is the
/// same function, and the camera rides it.
fn path_at(z: f32) -> vec2<f32> {
    return vec2<f32>(
        scene.path.x * sin(z * scene.path.y),
        scene.path.z * cos(z * scene.path.w),
    );
}

struct Hit {
    distance: f32,
    // The orbit trap: how close the folded point came to the fold planes'
    // meeting line. Small along the crystal's edges, which is where the veins
    // are drawn.
    trap: f32,
    // The same idea unscaled -- where in the folded wedge this point ended up,
    // in the wedge's own units. Varies across a crystal rather than only along
    // its edges, so it is what chooses each facet's colour.
    orbit: f32,
    // Which crystal this is, hashed to 0..1, so neighbouring crystals take
    // neighbouring-but-different hues and the lattice reads as many pieces of
    // coloured glass rather than one tinted mass.
    cell: f32,
};

fn lattice(point: vec3<f32>) -> Hit {
    let cell = scene.space.y;
    // Crystals sit at the cells' centres, offset half a cell across and up so
    // the corridor -- which weaves about x = y = 0 -- runs *between* four of
    // them rather than through the middle of one.
    let shifted = point + vec3<f32>(0.5, 0.5, 0.0) * cell;
    let index = round(shifted / cell);
    var q = shifted - cell * index;
    var size = 1.0;
    var trap = 1e9;
    var orbit = 0.0;
    let offset = vec3<f32>(1.0, 0.7, 0.45) * scene.fold.z;
    for (var i = 0; i < FOLDS; i = i + 1) {
        q = abs(q);
        // Sort the axes, which is the Menger family's fold: every cell becomes
        // the same wedge of itself, mirrored round.
        if (q.x < q.y) { q = vec3<f32>(q.y, q.x, q.z); }
        if (q.x < q.z) { q = vec3<f32>(q.z, q.y, q.x); }
        if (q.y < q.z) { q = vec3<f32>(q.x, q.z, q.y); }
        let xy = rotate(q.xy, scene.fold.x);
        q = vec3<f32>(xy.x, xy.y, q.z);
        let xz = rotate(q.xz, scene.fold.y);
        q = vec3<f32>(xz.x, q.y, xz.y);
        q = q * FOLD_SCALE - offset * (FOLD_SCALE - 1.0);
        size = size * FOLD_SCALE;
        trap = min(trap, length(q.yz) / size);
        orbit = orbit + length(q) * 0.25;
    }
    // A thin box at the end of the folds: beams rather than blocks, so the
    // lattice is mostly air and the eye can see a long way into it.
    let extent = abs(q) - vec3<f32>(1.0, scene.fold.w, scene.fold.w);
    let box = length(max(extent, vec3<f32>(0.0))) + min(max(extent.x, max(extent.y, extent.z)), 0.0);
    var hit: Hit;
    hit.distance = box / size;
    hit.trap = trap;
    hit.orbit = orbit;
    hit.cell = fract(sin(dot(index, vec3<f32>(12.9898, 78.233, 37.719))) * 43758.5453);
    return hit;
}

fn scene_at(point: vec3<f32>) -> Hit {
    var hit = lattice(point);
    // The corridor: everything within its radius of the path is empty space.
    let corridor = scene.space.x - length(point.xy - path_at(point.z));
    hit.distance = max(hit.distance, corridor);
    return hit;
}

fn normal_at(point: vec3<f32>) -> vec3<f32> {
    // The tetrahedral form: four evaluations rather than six, and the lattice is
    // the expensive part of this shader.
    let e = vec2<f32>(0.0015, -0.0015);
    return normalize(
        e.xyy * scene_at(point + e.xyy).distance
        + e.yyx * scene_at(point + e.yyx).distance
        + e.yxy * scene_at(point + e.yxy).distance
        + e.xxx * scene_at(point + e.xxx).distance
    );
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
    // Nothing measured is nothing drawn, the rule every visual here keeps.
    if (scene.light.w < 0.5) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    let direction = normalize(
        scene.forward.xyz
        + scene.right.xyz * in.uv.x * scene.view.x * scene.view.y
        + scene.up.xyz * in.uv.y * scene.view.x
    );
    let eye = scene.eye.xyz;

    var travelled = 0.0;
    var hit = false;
    var steps = 0;
    var glow = 0.0;
    var result: Hit;
    for (var step = 0; step < MAX_STEPS; step = step + 1) {
        let point = eye + direction * travelled;
        result = scene_at(point);
        // Light given off by the lattice itself, gathered along the ray: the
        // nearer the ray passes, the more it collects. What an onset flares.
        glow = glow + exp(-max(result.distance, 0.0) * 12.0) * exp(-travelled * 0.09);
        if (result.distance < SURFACE * (1.0 + travelled * 0.6)) {
            hit = true;
            break;
        }
        travelled = travelled + result.distance * STEP_SCALE;
        steps = step;
        if (travelled > MAX_DISTANCE) {
            break;
        }
    }

    let hue = scene.light.x;
    let glow_colour = hue_to_rgb(hue - 0.22);
    var colour = glow_colour * glow * scene.light.y * 0.07;
    // A faint haze of the moment's colour where the lattice fades into the
    // distance, so far crystals stand out as silhouettes rather than vanishing
    // into the same black as the gaps between them.
    let haze = hue_to_rgb(hue - 0.3) * 0.05;

    if (hit) {
        let point = eye + direction * travelled;
        let normal = normal_at(point);
        // A light carried by the eye, so the lattice is lit wherever it is
        // looked at, and a second from above for shape.
        let to_eye = -direction;
        let head = max(dot(normal, to_eye), 0.0);
        let key = max(dot(normal, normalize(vec3<f32>(0.3, 0.9, 0.2))), 0.0);
        let halfway = normalize(to_eye + normalize(vec3<f32>(0.3, 0.9, 0.2)));
        let specular = pow(max(dot(normal, halfway), 0.0), 32.0);
        // Crevices are dark: how hard the march worked to get here is a cheap
        // and honest occlusion term.
        let occlusion = clamp(1.0 - f32(steps) / f32(MAX_STEPS), 0.0, 1.0);

        // Two hues either side of the moment's own, chosen per facet by the
        // trap -- the faceting is the kaleidoscope.
        // The faceting is the kaleidoscope: each facet takes a hue a little
        // way round the wheel from the moment's own, by where the folds left it.
        let facet = sin(result.orbit * 2.4 + scene.view.w * 0.25);
        let body = hue_to_rgb(hue + (result.cell - 0.5) * 0.5 + facet * 0.08);
        let body_soft = mix(body, vec3<f32>(1.0), 0.15);
        var surface = body_soft * (0.10 + 1.1 * head * head + 0.4 * key) * occlusion
            + vec3<f32>(1.0) * specular * 0.6 * occlusion;

        // Veins: contour lines through the folded wedge, faintly lit at rest
        // and blazing with the treble. They are what makes a crystal read as
        // cut glass rather than as a lump.
        let contour = abs(fract(result.orbit * 3.0 - scene.view.w * 0.15) - 0.5);
        let vein = smoothstep(0.06, 0.0, contour);
        surface = surface + hue_to_rgb(hue + 0.18) * vein * (0.35 + scene.light.z * 3.0);

        let fog = exp(-travelled * scene.space.z);
        colour = colour + surface * fog + haze * (1.0 - fog);
    } else {
        colour = colour + haze;
    }

    // The beat, as a breath of light over the whole frame rather than a flash.
    colour = colour * (1.3 + 0.3 * scene.space.w);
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
    // The raymarched solid's soft shoulder, for its reason: the brightest part
    // of the frame is the loudest part of the music and should keep its shape.
    let mapped = vec3<f32>(1.0) - exp(-marched_colour);
    let shown = present.yzw + mapped * (1.0 - present.yzw);
    return vec4<f32>(to_target(shown, present.x), 1.0);
}
