// Rainy city window (2026-12-03): a city at night seen out of focus through a
// rain-streaked window.
//
// Everything is drawn in the plane of the glass, as a function of where on the
// window a pixel is (`p`, x across in units of the window's height, y up):
//
// - `city(p, blur)` is the scene outside, analytically out of focus -- every
//   light is a disc whose softness is `blur`. The skyline is the spectrum: each
//   building is a band, bass at the left, and its windows light floor by floor
//   up to that band's level. Traffic streams along the street at a speed the
//   loudness sets; streetlamps breathe on a believed beat; neon signs flicker
//   on onsets in the colour of the moment.
// - The glass in front: a light fog over the blurred city, beads of water
//   condensing and drying, and running drops that slide down and clear a trail
//   behind them. A drop is a lens: it shows the city *sharper and upside down*,
//   which is the whole look -- so inside a drop the city is evaluated again,
//   refracted and nearly in focus.
//
// The raymarched visuals' arrangement (`march.rs`): this pass into a texture
// this visual sizes, `fs_upscale` onto the surface. No derivatives (Tint) and a
// sine-free hash (see moonlit_ocean.wgsl).

struct Scene {
    // [aspect, srgb_target, seconds, has_spectrum]
    view: vec4<f32>,
    // [hue, onset envelope, beat swell, traffic clock]
    light: vec4<f32>,
    // [rain density, 0, 0, 0]
    rain: vec4<f32>,
    // The spectrum on this visual's axis, 0..1, four to a vector.
    levels: array<vec4<f32>, 8>,
};

@group(0) @binding(0) var<uniform> scene: Scene;

const POINTS: i32 = 32;
const BUILDINGS: f32 = 30.0;
const STREET: f32 = 0.2;
// How much of the city a drop's lens takes in, in window-heights either side.
const LENS: f32 = 0.16;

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

/// A box [lo, hi] convolved with a kernel `blur` wide: a difference of two
/// ramps rather than a product, so a defocused window spreads its light
/// instead of losing it, and neighbouring windows blend into one glow.
fn blurred_box(x: f32, lo: f32, hi: f32, blur: f32) -> f32 {
    let b = max(blur, 1e-4);
    return smoothstep(lo - b, lo + b, x) - smoothstep(hi - b, hi + b, x);
}

/// An out-of-focus point light: a disc whose radius and softness both grow
/// with `blur`, as a defocused light does, with the faint bright rim real
/// bokeh has.
fn bokeh(p: vec2<f32>, centre: vec2<f32>, radius: f32, blur: f32) -> f32 {
    let r = radius + blur * 0.9;
    let d = length(p - centre);
    let disc = 1.0 - smoothstep(r - blur * 0.5 - 0.001, r, d);
    let rim = smoothstep(r * 0.55, r, d) * 0.35;
    // Spread the same light over a bigger disc: a defocused light is dimmer.
    return disc * (1.0 + rim) * (radius * radius) / (r * r);
}

/// The city outside, at a given defocus.
fn city(p: vec2<f32>, blur: f32) -> vec3<f32> {
    let aspect = scene.view.x;
    let seconds = scene.view.z;
    let hue = scene.light.x;
    let onset = scene.light.y;
    let swell = scene.light.z;

    // Sky: an orange glow of city light near the skyline, deep blue above.
    var colour = mix(vec3<f32>(0.14, 0.07, 0.05), vec3<f32>(0.012, 0.014, 0.035), smoothstep(0.35, 1.0, p.y));

    // The skyline. Each building is one band of the spectrum, bass at the
    // left; its windows light floor by floor up to that band's level.
    let width = aspect / BUILDINGS;
    let index = floor(p.x / width);
    for (var k = -1; k <= 1; k = k + 1) {
        let b = index + f32(k);
        let gap = width * (0.03 + 0.12 * hash1(b * 3.1 + 7.0));
        let x0 = b * width + gap;
        let x1 = (b + 1.0) * width - gap;
        let height = 0.44 + 0.42 * hash1(b * 1.7 + 3.0) * (0.6 + 0.4 * sin(b * 0.37) * sin(b * 0.37));
        let body = blurred_box(p.x, x0, x1, blur) * (1.0 - smoothstep(height - blur, height + blur, p.y));
        let shade = vec3<f32>(0.012, 0.012, 0.02) + vec3<f32>(0.02, 0.012, 0.008) * (1.0 - smoothstep(STREET, height, p.y));
        colour = mix(colour, shade, body);

        // Windows: a grid on the facade, lit from the ground floor up to the
        // band's level with a little unevenness so it reads as a building and
        // not as a bar.
        let axis = (b + 0.5) / BUILDINGS;
        let level = level_at(axis);
        let columns = 4.0;
        let column_width = (x1 - x0) / columns;
        let row_height = 0.024;
        let floors = max(floor((height - STREET - 0.02) / row_height), 1.0);
        let base = STREET + 0.01;
        let near = vec2<f32>(floor((p.x - x0) / column_width), floor((p.y - base) / row_height));
        // Every pane near enough to reach this pixel at this defocus.
        for (var j = -2; j <= 2; j = j + 1) {
            for (var i = -2; i <= 2; i = i + 1) {
                let cell = near + vec2<f32>(f32(i), f32(j));
                if (cell.x < 0.0 || cell.x > columns - 1.0 || cell.y < 0.0 || cell.y > floors - 1.0) {
                    continue;
                }
                let seed = hash2(cell + vec2<f32>(b * 13.0, 0.0));
                let up = (cell.y + 0.5) / floors;
                if (up > level * 1.05 - 0.08 + 0.12 * seed || seed < 0.12) {
                    continue;
                }
                let pane = blurred_box(p.x, x0 + (cell.x + 0.22) * column_width, x0 + (cell.x + 0.78) * column_width, blur)
                    * blurred_box(p.y, base + (cell.y + 0.25) * row_height, base + (cell.y + 0.7) * row_height, blur);
                let warm = vec3<f32>(1.0, 0.72, 0.4);
                let cool = vec3<f32>(0.6, 0.78, 1.0);
                let tone = mix(warm, cool, step(0.72, hash2(cell + vec2<f32>(b, 91.0))));
                colour = colour + tone * pane * (1.0 + 0.8 * seed);
            }
        }
    }

    // Neon signs low on the buildings, in the colour of the moment, flickering
    // on onsets.
    for (var s = 0; s < 4; s = s + 1) {
        let fs = f32(s);
        let centre = vec2<f32>(aspect * (0.14 + 0.24 * fs) + 0.05 * hash1(fs + 4.0), 0.27 + 0.07 * hash1(fs + 9.0));
        let size = vec2<f32>(0.05 + 0.03 * hash1(fs + 2.0), 0.014);
        let flicker = 0.75 + 0.25 * sin(seconds * (7.0 + fs * 3.0) + fs) * onset;
        let tint = hue_to_rgb(hue + fs * 0.13);
        let inside = blurred_box(p.x, centre.x - size.x, centre.x + size.x, blur)
            * blurred_box(p.y, centre.y - size.y, centre.y + size.y, blur);
        let distance = length(max(abs(p - centre) - size, vec2<f32>(0.0)));
        let glow = exp(-distance / (0.012 + blur));
        colour = colour + tint * (inside * 1.6 + glow * 0.35) * flicker * (0.8 + 1.2 * onset);
    }

    // The street: wet tarmac that reflects what is above it.
    if (p.y < STREET) {
        colour = vec3<f32>(0.012, 0.012, 0.018);
    }

    // Streetlamps, breathing on the beat, and their long reflections.
    let spacing = 0.34;
    let lamp_index = floor(p.x / spacing);
    for (var k = 0; k <= 1; k = k + 1) {
        let i = lamp_index + f32(k);
        let lamp = vec2<f32>((i + 0.25) * spacing, 0.37);
        let warmth = vec3<f32>(1.0, 0.62, 0.28) * (1.4 + 0.6 * swell);
        colour = colour + warmth * bokeh(p, lamp, 0.016, blur) * 1.6;
        if (p.y < STREET) {
            let mirrored = vec2<f32>(lamp.x, 2.0 * STREET - lamp.y + 0.06);
            let stretched = vec2<f32>(p.x, mirrored.y + (p.y - mirrored.y) * 0.3);
            colour = colour + warmth * bokeh(stretched, mirrored, 0.016, blur) * 0.5;
        }
    }

    // Traffic: headlights coming one way on the near lane, tail lights going
    // the other on the far one, at a speed the music's loudness sets.
    let clock = scene.light.w;
    for (var lane = 0; lane < 2; lane = lane + 1) {
        let near = lane == 0;
        let y = select(0.16, 0.11, near);
        let size = select(0.007, 0.011, near);
        let direction = select(1.0, -1.0, near);
        let along = p.x + direction * clock * select(0.6, 0.9, near);
        let cell_size = 0.22;
        let cell = floor(along / cell_size);
        let lamp_colour = select(vec3<f32>(1.0, 0.12, 0.06) * 1.3, vec3<f32>(1.0, 0.93, 0.8) * 1.6, near);
        for (var k = -1; k <= 1; k = k + 1) {
            let c = cell + f32(k);
            if (hash1(c * 5.3 + f32(lane) * 17.0) < 0.35) {
                continue;
            }
            let x = (c + 0.3 + 0.4 * hash1(c * 2.9 + f32(lane))) * cell_size;
            let pair = select(0.018, 0.026, near);
            for (var side = -1; side <= 1; side = side + 2) {
                let centre = vec2<f32>(x + f32(side) * pair, y);
                let q = vec2<f32>(along, p.y);
                colour = colour + lamp_colour * bokeh(q, centre, size, blur);
                if (p.y < y) {
                    let streak = vec2<f32>(along, y - (y - p.y) * 0.25);
                    colour = colour + lamp_colour * bokeh(streak, centre - vec2<f32>(0.0, 0.002), size, blur) * 0.35;
                }
            }
        }
    }
    return colour;
}

struct Drop {
    // How much of this pixel is water, 0..1.
    cover: f32,
    // The drop's centre on the glass, in `p`.
    centre: vec2<f32>,
    // Where in the drop this pixel is, -1..1 across its radius.
    offset: vec2<f32>,
    // How much the fog is wiped away here (running drops' trails).
    clear: f32,
};

/// Beads of water sitting on the glass: one per cell at most, condensing and
/// drying on a slow clock of their own.
fn beads(p: vec2<f32>, density: f32) -> Drop {
    var out: Drop;
    out.cover = 0.0;
    out.centre = vec2<f32>(0.0);
    out.offset = vec2<f32>(0.0);
    out.clear = 0.0;
    let scale = 26.0;
    let q = p * scale;
    let cell = floor(q);
    let seed = hash2(cell);
    if (seed > 0.3 + 0.6 * density) {
        return out;
    }
    let life = fract(scene.view.z * (0.02 + 0.03 * hash2(cell + 3.0)) + seed * 7.0);
    let fade = smoothstep(0.0, 0.15, life) * (1.0 - smoothstep(0.75, 1.0, life));
    let centre = cell + vec2<f32>(0.25, 0.25) + 0.5 * vec2<f32>(hash2(cell + 11.0), hash2(cell + 23.0));
    let radius = (0.07 + 0.16 * hash2(cell + 5.0)) * fade;
    let offset = (q - centre) / max(radius, 1e-3);
    let d = length(offset);
    if (d >= 1.0) {
        return out;
    }
    out.cover = 1.0 - smoothstep(0.75, 1.0, d);
    out.centre = centre / scale;
    out.offset = offset;
    return out;
}

/// Drops running down the glass, one lane per column, each leaving a trail of
/// tiny beads and a stripe of clear glass behind it.
fn runners(p: vec2<f32>, density: f32) -> Drop {
    var out: Drop;
    out.cover = 0.0;
    out.centre = vec2<f32>(0.0);
    out.offset = vec2<f32>(0.0);
    out.clear = 0.0;
    let column_width = 0.042;
    let column = floor(p.x / column_width);
    let seed = hash1(column * 7.7 + 1.0);
    // Columns join in as the rain gets heavier, fading in rather than
    // appearing, so a change in the music never pops a drop into being.
    let running = smoothstep(seed - 0.08, seed + 0.08, 0.15 + density * 0.85);
    if (running <= 0.0) {
        return out;
    }
    let speed = 0.06 + 0.1 * hash1(column * 3.3 + 2.0);
    let phase = scene.view.z * speed + seed * 5.0;
    // Stick and slip: a drop pauses and lurches rather than sliding evenly.
    let step_count = floor(phase);
    let within = fract(phase);
    let travel = step_count + smoothstep(0.2, 0.8, within);
    // Each column steps its own distance from its own start, or every drop on
    // the window would pause at the same few heights.
    let stride = 0.22 + 0.14 * hash1(column * 5.1 + 4.0);
    let head = 1.15 - fract(travel * stride + seed * 3.7) * 1.4;
    let wobble = sin(p.y * 31.0 + seed * 20.0) * 0.004 + sin(p.y * 13.0 + seed * 9.0) * 0.006;
    let x = (column + 0.5) * column_width + wobble;
    let local = vec2<f32>((p.x - x) / 0.013, (p.y - head) / 0.018);
    let d = length(local);
    if (d < 1.0) {
        out.cover = (1.0 - smoothstep(0.7, 1.0, d)) * running;
        out.centre = vec2<f32>(x, head);
        out.offset = local;
        out.clear = running;
        return out;
    }
    // The trail above the drop: clear glass fading with height, dotted with
    // the small beads a running drop leaves behind.
    let above = p.y - head;
    if (above > 0.0 && above < 0.4) {
        let across = abs(p.x - x) / 0.007;
        let stripe = (1.0 - smoothstep(0.6, 1.0, across)) * exp(-above * 6.0);
        out.clear = stripe * running;
        let slot = floor(above / 0.022);
        let in_slot = vec2<f32>((p.x - x) / 0.0035, (above - (slot + 0.5) * 0.022) / 0.0035);
        let bead = length(in_slot);
        if (bead < 1.0 && hash1(slot + column * 11.0) < 0.7) {
            let shrink = exp(-above * 4.0);
            out.cover = (1.0 - smoothstep(0.6, 1.0, bead)) * running * shrink;
            out.centre = vec2<f32>(x, head + (slot + 0.5) * 0.022);
            out.offset = in_slot;
        }
    }
    return out;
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
    let density = scene.rain.x;

    // The glass: the city well out of focus, under a light fog.
    let running = runners(p, density);
    let fog = 0.55 * (1.0 - running.clear);
    let defocus = mix(0.007, 0.024, fog / 0.55);
    var colour = city(p, defocus);
    colour = mix(colour, colour * 0.75 + vec3<f32>(0.02, 0.022, 0.03), fog);

    // Water on it: whichever drop covers this pixel more is the lens here.
    let sitting = beads(p, density);
    var drop = sitting;
    if (running.cover > sitting.cover) {
        drop = running;
    }
    if (drop.cover > 0.0) {
        // A drop is a wide-angle lens: it shows a good stretch of the city,
        // sharp and upside down.
        let through = city(drop.centre - drop.offset * LENS, 0.004);
        // Light bends away at the edge of a bead, so its rim goes dark; the
        // sky catches a highlight up and to the left.
        let d = length(drop.offset);
        let edge = 1.0 - 0.75 * smoothstep(0.55, 1.0, d);
        let glint = exp(-dot(drop.offset - vec2<f32>(-0.35, 0.42), drop.offset - vec2<f32>(-0.35, 0.42)) * 28.0);
        // Water is clear: some of the glow behind the bead comes through it
        // too, which keeps a bead over a dark facade from reading as a hole.
        let water = (through * 1.3 + colour * 0.6) * edge + vec3<f32>(0.35, 0.38, 0.45) * glint;
        colour = mix(colour, water, drop.cover);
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
    let mapped = vec3<f32>(1.0) - exp(-marched_colour * 1.3);
    let shown = present.yzw + mapped * (1.0 - present.yzw);
    return vec4<f32>(to_target(shown, present.x), 1.0);
}
