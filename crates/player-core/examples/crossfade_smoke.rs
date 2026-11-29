//! Live check of the crossfade (Phase 4 M3). Synthesises its own WAV files, so
//! it needs no fixture and no arguments:
//!
//!   cargo run -p player-core --example crossfade_smoke
//!
//! Opens the real default output device at zero volume -- the analysis tap is
//! ahead of the volume, so the checks see every sample and the room hears
//! nothing. The two tracks are told apart by frequency (220Hz, then 440Hz), and
//! each check measures what reached the device with a Goertzel filter rather
//! than trusting anything the engine reports about itself.
//!
//! What it holds the engine to (tasks/phase-4.md decisions 20-24): the track
//! changes when the fade begins, both tracks are heard through it, the level
//! does not dip, only the new track is left afterwards, a seek inside the fade
//! ends it, and a track queued as continuous is never faded at all.
//!
//! `/crossfade.html` is the web half, running the same checks against the same
//! fixtures.

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use player_core::{LocalFile, Playback};

const SRC_RATE: u32 = 44_100;
const FIRST_SECONDS: u32 = 6;
const SECOND_SECONDS: u32 = 6;
const FIRST_HZ: f32 = 220.0;
const SECOND_HZ: f32 = 440.0;
const AMPLITUDE: f32 = 0.5;
const FADE_SECONDS: f32 = 2.0;
/// Frames measured at a time: ~85ms at 48kHz, about nineteen cycles of the
/// lower tone, so the two frequencies are well resolved from each other.
const WINDOW_FRAMES: usize = 4096;

static FAILURES: AtomicU32 = AtomicU32::new(0);
static CHECKS: AtomicU32 = AtomicU32::new(0);

fn check(label: &str, ok: bool, detail: String) {
    CHECKS.fetch_add(1, Ordering::Relaxed);
    if !ok {
        FAILURES.fetch_add(1, Ordering::Relaxed);
    }
    println!("  [{}] {label}: {detail}", if ok { "PASS" } else { "FAIL" });
}

/// A 16-bit stereo WAV of a `hz` tone in both channels.
fn write_wav(path: &Path, seconds: u32, hz: f32) -> std::io::Result<()> {
    let frames = (SRC_RATE * seconds) as usize;
    let data_len = frames * 4;
    let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
    out.write_all(b"RIFF")?;
    out.write_all(&((36 + data_len) as u32).to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16u32.to_le_bytes())?;
    out.write_all(&1u16.to_le_bytes())?;
    out.write_all(&2u16.to_le_bytes())?;
    out.write_all(&SRC_RATE.to_le_bytes())?;
    out.write_all(&(SRC_RATE * 4).to_le_bytes())?;
    out.write_all(&4u16.to_le_bytes())?;
    out.write_all(&16u16.to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&(data_len as u32).to_le_bytes())?;
    for i in 0..frames {
        let t = 2.0 * std::f32::consts::PI * hz * i as f32 / SRC_RATE as f32;
        let s = (t.sin() * AMPLITUDE * 32_767.0) as i16;
        out.write_all(&s.to_le_bytes())?;
        out.write_all(&s.to_le_bytes())?;
    }
    out.flush()
}

/// The left channel of the most recent audio the device consumed.
fn left(playback: &Playback) -> Vec<f32> {
    let stride = playback.output_channels().max(1) as usize;
    playback
        .scope_window(WINDOW_FRAMES * stride)
        .iter()
        .step_by(stride)
        .copied()
        .collect()
}

/// The amplitude of the `hz` component of `samples` -- 0.5 for a full-level
/// fixture tone, 0 for one that is absent.
fn amplitude(samples: &[f32], hz: f32, rate: u32) -> f32 {
    let n = samples.len();
    if n == 0 {
        return 0.0;
    }
    let w = 2.0 * std::f32::consts::PI * hz / rate as f32;
    let coeff = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f32, 0.0f32);
    for &x in samples {
        let s0 = x + coeff * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    let power = s1 * s1 + s2 * s2 - coeff * s1 * s2;
    2.0 * power.max(0.0).sqrt() / n as f32
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// What the hand-off looked like.
struct Transition {
    /// The outgoing track's last position before the track changed.
    last_position: f64,
    /// The lowest and highest RMS seen from a second before it to `after`.
    rms_range: (f32, f32),
    /// The audio reaching the device as the new track passed each of the
    /// positions asked for.
    captured: Vec<Vec<f32>>,
}

/// Plays until the track changes, then on to `after` seconds into the new
/// track, measuring the level all the way.
fn watch(playback: &Playback, after: f64, capture_at: &[f64]) -> Option<Transition> {
    let start = playback.track_index();
    let mut captured = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut last_position = 0.0;
    let mut rms_range = (f32::MAX, 0.0f32);
    let mut changed = false;
    while Instant::now() < deadline {
        let position = playback.position_seconds();
        if !changed && playback.track_index() > start {
            changed = true;
        }
        if !changed {
            last_position = position;
        }
        // From a second before the expected change until `after` into the new
        // track -- the fade and a second either side of it.
        let near =
            (!changed && position >= FIRST_SECONDS as f64 - FADE_SECONDS as f64 - 1.0) || changed;
        if near {
            let level = rms(&left(playback));
            rms_range = (rms_range.0.min(level), rms_range.1.max(level));
        }
        if changed && captured.len() < capture_at.len() && position >= capture_at[captured.len()] {
            captured.push(left(playback));
        }
        if changed && position >= after && captured.len() == capture_at.len() {
            return Some(Transition {
                last_position,
                rms_range,
                captured,
            });
        }
        sleep(Duration::from_millis(10));
    }
    None
}

fn main() {
    let dir = std::env::temp_dir();
    let first = dir.join("latentplayer_crossfade_first.wav");
    let second = dir.join("latentplayer_crossfade_second.wav");
    write_wav(&first, FIRST_SECONDS, FIRST_HZ).expect("failed to write the first WAV");
    write_wav(&second, SECOND_SECONDS, SECOND_HZ).expect("failed to write the second WAV");

    // --- a crossfaded hand-off ---------------------------------------------
    let playback = Playback::open(Box::new(LocalFile::new(&first))).expect("failed to open output");
    let rate = playback.output_sample_rate();
    playback.set_volume(0.0);
    playback.set_crossfade(FADE_SECONDS);
    playback.set_next(Box::new(LocalFile::new(&second)));
    println!(
        "device:  {} ch @ {rate} Hz, {FADE_SECONDS}s crossfade",
        playback.output_channels()
    );
    playback.play();

    let mid_at = FADE_SECONDS as f64 / 2.0;
    let past_at = FADE_SECONDS as f64 + 0.5;
    let Some(transition) = watch(&playback, FADE_SECONDS as f64 + 1.0, &[mid_at, past_at]) else {
        check(
            "the hand-off happens",
            false,
            "no track change in 20s".into(),
        );
        return;
    };
    let expected = FIRST_SECONDS as f64 - FADE_SECONDS as f64;
    check(
        "the track changes when the fade begins",
        (transition.last_position - expected).abs() < 0.15,
        format!(
            "last position in the first track {:.3}s, the fade starts at {expected:.1}s",
            transition.last_position
        ),
    );

    let mid = &transition.captured[0];
    let (low, high) = (
        amplitude(mid, FIRST_HZ, rate),
        amplitude(mid, SECOND_HZ, rate),
    );
    check(
        "both tracks are heard halfway through it",
        low > 0.25 && high > 0.25 && (low - high).abs() < 0.1,
        format!("220Hz at {low:.3}, 440Hz at {high:.3} (equal power: ~0.354 each)"),
    );

    let past = &transition.captured[1];
    let (low, high) = (
        amplitude(past, FIRST_HZ, rate),
        amplitude(past, SECOND_HZ, rate),
    );
    check(
        "only the new track is left after it",
        low < 0.01 && (high - AMPLITUDE).abs() < 0.03,
        format!("220Hz at {low:.4}, 440Hz at {high:.3}"),
    );

    let watched = spread_db(transition.rms_range);
    check(
        "the level does not dip across it",
        watched < 1.0,
        format!(
            "RMS {:.3} to {:.3} from a second before to past the end, {watched:.2}dB apart",
            transition.rms_range.0, transition.rms_range.1
        ),
    );

    // --- a seek inside the fade ends it -------------------------------------
    drop(playback);
    let playback = Playback::open(Box::new(LocalFile::new(&first))).expect("failed to open output");
    playback.set_volume(0.0);
    playback.set_crossfade(FADE_SECONDS);
    playback.set_next(Box::new(LocalFile::new(&second)));
    playback.play();
    if watch(&playback, 0.3, &[]).is_some() {
        playback.seek(0.5);
        sleep(Duration::from_millis(400));
        let after = left(&playback);
        let (low, high) = (
            amplitude(&after, FIRST_HZ, rate),
            amplitude(&after, SECOND_HZ, rate),
        );
        check(
            "a seek inside the fade lands in the new track alone",
            low < 0.01 && (high - AMPLITUDE).abs() < 0.03 && playback.track_index() == 1,
            format!(
                "220Hz at {low:.4}, 440Hz at {high:.3}, track {} at {:.2}s",
                playback.track_index(),
                playback.position_seconds()
            ),
        );
    } else {
        check("a seek inside the fade", false, "no hand-off".into());
    }

    // --- a continuous album is never faded -----------------------------------
    drop(playback);
    let playback = Playback::open(Box::new(LocalFile::new(&first))).expect("failed to open output");
    playback.set_volume(0.0);
    playback.set_crossfade(FADE_SECONDS);
    playback.set_next_gapless(Box::new(LocalFile::new(&second)));
    playback.play();
    match watch(&playback, 0.25, &[0.25]) {
        Some(gapless) => {
            let low = amplitude(&gapless.captured[0], FIRST_HZ, rate);
            check(
                "a track queued gapless follows at the very end",
                (gapless.last_position - FIRST_SECONDS as f64).abs() < 0.15,
                format!(
                    "last position in the first track {:.3}s of {FIRST_SECONDS}s",
                    gapless.last_position
                ),
            );
            check(
                "and is not faded into",
                low < 0.01 && gapless.rms_range.0 > 0.3,
                format!(
                    "220Hz at {low:.4} a quarter second in; lowest RMS across the seam {:.3}",
                    gapless.rms_range.0
                ),
            );
        }
        None => check("a gapless hand-off", false, "no track change".into()),
    }

    // --- off is off -------------------------------------------------------------
    drop(playback);
    let playback = Playback::open(Box::new(LocalFile::new(&first))).expect("failed to open output");
    playback.set_volume(0.0);
    playback.set_crossfade(FADE_SECONDS);
    playback.set_crossfade(0.0);
    playback.set_next(Box::new(LocalFile::new(&second)));
    playback.play();
    match watch(&playback, 0.1, &[]) {
        Some(off) => check(
            "turned off, the hand-off is at the end",
            (off.last_position - FIRST_SECONDS as f64).abs() < 0.15,
            format!("last position in the first track {:.3}s", off.last_position),
        ),
        None => check("turned off", false, "no track change".into()),
    }

    let (failures, checks) = (
        FAILURES.load(Ordering::Relaxed),
        CHECKS.load(Ordering::Relaxed),
    );
    println!("\n{}/{checks} passed", checks - failures);
    if failures > 0 {
        std::process::exit(1);
    }
}

/// The spread of a level range, in dB.
fn spread_db((low, high): (f32, f32)) -> f32 {
    if low <= 0.0 {
        return f32::INFINITY;
    }
    20.0 * (high / low).log10()
}
