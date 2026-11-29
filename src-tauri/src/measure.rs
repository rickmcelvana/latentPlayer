//! The background loudness measurer (Phase 4 M2b).
//!
//! Decodes, one file at a time, every library row ReplayGain knows nothing about
//! yet, and records the result on the row (tasks/phase-4.md decisions 13-15). One
//! thread, started at launch and again after a scan, and never on the audio path or
//! the main thread. The library's lock is held only to pick the next row and to
//! record a result -- never across a decode, which can take a second or more.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use player_core::library::{file_stamp, Loudness};
use player_core::replaygain::{self, Measured};
use player_core::LocalFile;
use serde::{Deserialize, Serialize};

use crate::SharedLibrary;

/// Whether the measurer thread is running, so a second start is a no-op.
#[derive(Default)]
pub struct Measurer {
    running: Arc<AtomicBool>,
}

/// How often measured results are written to disk. Batched, because each save
/// rewrites the whole index.
const SAVE_EVERY: Duration = Duration::from_secs(5);

/// Starts measuring if it is not already running.
pub fn start(library: SharedLibrary, measurer: &Measurer) {
    if measurer
        .running
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let running = Arc::clone(&measurer.running);
    let spawned = std::thread::Builder::new()
        .name("loudness-measure".to_string())
        .spawn(move || {
            run(&library);
            running.store(false, Ordering::Release);
            // A scan may have added rows between the last pick and the flag
            // clearing; look once more so they are not left until next launch.
            let pending = library.lock().unwrap().next_unmeasured().is_some();
            if pending
                && running
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                run(&library);
                running.store(false, Ordering::Release);
            }
        });
    if spawned.is_err() {
        measurer.running.store(false, Ordering::Release);
    }
}

fn run(library: &SharedLibrary) {
    let mut unsaved = false;
    let mut last_save = Instant::now();
    loop {
        let next: Option<(String, PathBuf)> = library.lock().unwrap().next_unmeasured();
        let Some((id, path)) = next else { break };

        // Stamped before decoding, so the stamp is of the bytes measured.
        let stamp = file_stamp(&path);
        let loudness = match replaygain::measure(&LocalFile::new(&path)) {
            Ok(Measured::Tagged) => Loudness::Tagged,
            Ok(Measured::Loudness { gain_db, peak }) => Loudness::Measured { gain_db, peak },
            Ok(Measured::Silent) => Loudness::Silent,
            Err(e) => {
                eprintln!("measuring {} failed: {e}", path.display());
                Loudness::Failed
            }
        };

        let mut guard = library.lock().unwrap();
        guard.record_loudness(&id, loudness, stamp);
        unsaved = true;
        if last_save.elapsed() >= SAVE_EVERY {
            if let Err(e) = guard.save() {
                eprintln!("saving loudness measurements failed: {e}");
            }
            unsaved = false;
            last_save = Instant::now();
        }
    }
    if unsaved {
        if let Err(e) = library.lock().unwrap().save() {
            eprintln!("saving loudness measurements failed: {e}");
        }
    }
}

/// How far the measurer has got, for the library panel.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoudnessProgress {
    /// Rows whose loudness is known (tagged, measured, silent or failed).
    pub known: usize,
    pub total: usize,
}

#[tauri::command]
pub fn loudness_progress(library: tauri::State<SharedLibrary>) -> LoudnessProgress {
    let (known, total) = library.lock().unwrap().loudness_progress();
    LoudnessProgress { known, total }
}

/// A row's measured gain, as the frontend sends it with a track to play.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeasuredGain {
    pub gain_db: f32,
    pub peak: f32,
}

impl MeasuredGain {
    /// `source`, carrying this measurement for `StreamingDecoder` to fall back on
    /// when the file has no gain tag of its own (decision 16).
    pub fn wrap(
        measured: Option<MeasuredGain>,
        source: Box<dyn player_core::PlaybackSource>,
    ) -> Box<dyn player_core::PlaybackSource> {
        match measured.and_then(|m| {
            Measured::Loudness {
                gain_db: m.gain_db,
                peak: m.peak,
            }
            .as_tags()
        }) {
            Some(tags) => Box::new(player_core::source::MeasuredSource {
                inner: source,
                measured: tags,
            }),
            None => source,
        }
    }
}
