//! Looks at a visual: plays a synthetic piece of music at it and writes frames
//! out as PNGs, so a scene can be *seen* headlessly while it is being built.
//!
//! `cargo run --release -p player-render --example visual_look -- <visual-id>
//! <out-dir> [seconds] [width] [height] [frames]`
//!
//! Not a check -- `visual_smoke` is the check. The music here is a model rather
//! than audio through the analyser: a 120 BPM four-on-the-floor with a moving
//! bass line, a snare on two and four, offbeat hats and a slow pad, written
//! straight into the spectrum and the musical fields the host would hand a
//! visual. That is enough to judge a picture's composition, motion and colour,
//! which no readback figure does.

use std::f32::consts::{PI, TAU};
use std::path::PathBuf;

use player_render::{Musical, OffscreenRenderer, VisualFrame, VisualKind};

const BANDS: usize = 64;
const RATE: u32 = 48_000;
const FPS: f32 = 60.0;
const BPM: f32 = 120.0;

fn centres() -> Vec<f32> {
    (0..BANDS)
        .map(|i| 20.0 * (1000.0f32).powf(i as f32 / (BANDS - 1) as f32))
        .collect()
}

/// A bump on the log-frequency axis, in dB.
fn bump(hz: f32, centre: f32, octaves: f32, db: f32) -> f32 {
    let d = (hz / centre).log2() / octaves;
    db * (-d * d).exp()
}

/// The model's whole state at time `t`.
struct Moment {
    levels: Vec<f32>,
    musical: Musical,
    samples: Vec<f32>,
}

fn moment(t: f32, dt: f32, centres: &[f32], last_beat: &mut i64) -> Moment {
    let beat = t * BPM / 60.0;
    let phase = beat.fract();
    let bar_beat = beat.rem_euclid(4.0);
    let kick = (-phase * 9.0).exp();
    let snare_phase = ((bar_beat - 1.0).rem_euclid(2.0)) / 1.0;
    let snare = if snare_phase < 1.0 {
        (-snare_phase * 7.0).exp()
    } else {
        0.0
    };
    let hat = (-((beat + 0.5).fract()) * 14.0).exp();
    let bass_notes = [55.0, 55.0, 65.4, 49.0];
    let bass_hz = bass_notes[((beat / 4.0) as usize) % 4];
    let pad = 0.5 + 0.5 * (t * 0.31).sin();
    // A build every 16 beats: the top end opens up.
    let build = ((beat / 16.0).fract()).powf(2.0);

    let levels = centres
        .iter()
        .map(|&hz| {
            let tilt = -38.0 - 10.0 * (hz / 1000.0).log2().max(0.0);
            let mut db = tilt;
            db += bump(hz, 60.0, 0.7, 30.0 * kick);
            db += bump(hz, bass_hz, 0.25, 24.0) + bump(hz, bass_hz * 2.0, 0.25, 14.0);
            db += bump(hz, 1500.0, 1.6, 22.0 * snare);
            db += bump(hz, 9000.0, 0.8, 26.0 * hat * (0.6 + 0.4 * build));
            db += bump(hz, 440.0 * (1.0 + 0.5 * pad), 1.0, 12.0 + 6.0 * pad);
            db += bump(hz, 3000.0, 1.0, 10.0 * build);
            let wobble = (hz * 0.013 + t * 3.1).sin() * 1.5;
            (db + wobble).clamp(-120.0, 0.0)
        })
        .collect();

    let beat_index = beat.floor() as i64;
    let onset = if beat_index != *last_beat {
        *last_beat = beat_index;
        1.0
    } else {
        0.0
    };

    let musical = Musical {
        bpm: BPM,
        beat_confidence: 0.85,
        beat_phase: phase,
        onset,
        transient: (kick * 0.9 + snare * 0.6 + hat * 0.3).min(1.0),
        centroid_hz: 1200.0 + 2500.0 * hat + 1500.0 * build,
    };

    // A short stereo window ending at `t`, for the visuals that read samples.
    let frames = ((dt * RATE as f32) as usize).max(1024);
    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let s = t - (frames - i) as f32 / RATE as f32;
        let b = s * BPM / 60.0;
        let k = (-b.fract() * 9.0).exp();
        let kick_wave = (TAU * (50.0 + 80.0 * k) * s).sin() * k * 0.6;
        let bass_wave = (TAU * bass_hz * s).sin() * 0.3;
        let pad_wave = (TAU * 440.0 * s).sin() * 0.08 + (TAU * 660.0 * s + PI / 3.0).sin() * 0.06;
        let left = kick_wave + bass_wave + pad_wave;
        let right = kick_wave + bass_wave * 0.9 + (TAU * 440.0 * s + 0.7).sin() * 0.08;
        samples.push(left);
        samples.push(right);
    }

    Moment {
        levels,
        musical,
        samples,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let id = args
        .first()
        .map(String::as_str)
        .unwrap_or("spectrogram-waterfall");
    let out = PathBuf::from(args.get(1).map(String::as_str).unwrap_or("look"));
    let seconds: f32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(8.0);
    let width: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1280);
    let height: u32 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(720);
    let shots: usize = args.get(5).and_then(|s| s.parse().ok()).unwrap_or(4);

    let kind = VisualKind::from_id(id).unwrap_or_else(|| {
        let ids: Vec<_> = VisualKind::ALL.iter().map(|k| k.id()).collect();
        panic!("unknown visual {id:?}; one of {ids:?}")
    });
    std::fs::create_dir_all(&out).expect("output folder");
    let mut renderer =
        pollster::block_on(OffscreenRenderer::new(width, height, kind)).expect("renderer");

    let centres = centres();
    let dt = 1.0 / FPS;
    let total = (seconds * FPS) as usize;
    // Shots spread over the second half, where history-keeping visuals are
    // full -- or over the whole run with `LOOK_ALL=1`, for a visual whose
    // trouble is something that happens over time.
    let from = if std::env::var("LOOK_ALL").is_ok() {
        0
    } else {
        total / 2
    };
    let shot_frames: Vec<usize> = (0..shots)
        .map(|i| from + (total - from - 1) * i / shots.max(2).saturating_sub(1).max(1))
        .map(|f| f.min(total - 1))
        .collect();
    let mut last_beat = -1;
    for f in 0..total {
        let t = f as f32 * dt;
        let m = moment(t, dt, &centres, &mut last_beat);
        let frame = VisualFrame::new(&m.samples, 2, RATE, dt)
            .with_spectrum(&m.levels, &centres)
            .with_musical(m.musical);
        if shot_frames.contains(&f) {
            let pixels = renderer.draw_to_pixels(&frame).expect("draw");
            let path = out.join(format!("{id}-{f:05}.png"));
            image::save_buffer(&path, &pixels, width, height, image::ColorType::Rgba8)
                .expect("write png");
            // `LOOK_CROP=x,y,w,h`: also save that region, four times larger,
            // for a detail too small to judge in the whole frame.
            if let Ok(crop) = std::env::var("LOOK_CROP") {
                let v: Vec<u32> = crop.split(',').filter_map(|n| n.parse().ok()).collect();
                if let [x, y, w, h] = v[..] {
                    let full = image::RgbaImage::from_raw(width, height, pixels.clone())
                        .expect("an image");
                    let region = image::imageops::crop_imm(&full, x, y, w, h).to_image();
                    let big = image::imageops::resize(
                        &region,
                        w * 4,
                        h * 4,
                        image::imageops::FilterType::Nearest,
                    );
                    big.save(out.join(format!("{id}-{f:05}-crop.png")))
                        .expect("write crop");
                }
            }
            // Mean and spread of brightness, so a picture that has collapsed
            // into one flat colour shows up as a number, not only by eye.
            let luma: Vec<f32> = pixels
                .chunks(4)
                .map(|p| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32)
                .collect();
            let mean = luma.iter().sum::<f32>() / luma.len() as f32;
            let spread =
                (luma.iter().map(|l| (l - mean).powi(2)).sum::<f32>() / luma.len() as f32).sqrt();
            println!(
                "{}  t={t:.1}s  mean {mean:.1}  spread {spread:.1}",
                path.display()
            );
        } else {
            renderer.draw(&frame);
        }
    }

    // `LOOK_TIME=1`: sixty frames, each read back so the GPU is waited on --
    // compare against the vectorscope at the same size, which pays the same
    // readback, to see what a scene itself costs.
    if std::env::var("LOOK_TIME").is_ok() {
        let m = moment(seconds, dt, &centres, &mut last_beat);
        let frame = VisualFrame::new(&m.samples, 2, RATE, dt)
            .with_spectrum(&m.levels, &centres)
            .with_musical(m.musical);
        renderer.draw_to_pixels(&frame).expect("warm up");
        let start = std::time::Instant::now();
        for _ in 0..60 {
            renderer.draw_to_pixels(&frame).expect("draw");
        }
        let ms = start.elapsed().as_secs_f64() * 1000.0 / 60.0;
        println!("{id} at {width}x{height}: {ms:.2}ms a frame, readback included");
    }
}
