//! Counting plays of library files (Phase 4 M7), for smart playlists.
//!
//! A third `ScrobbleTracker` beside the server's and the listening services':
//! the same rule for what a play is (half the track or four minutes, in time
//! actually heard), held apart from both because neither runs for every local
//! library track -- the server's sees only server tracks, and the services'
//! only matter once an account exists. A counted play lands on the library row
//! as a play count and a last-played time, on this machine only (decision 46).

use std::sync::{Arc, Mutex};

use player_core::subsonic::scrobble::{ScrobbleAction, ScrobbleTracker};

use crate::SharedLibrary;

#[derive(Default)]
pub struct PlayCounter(Mutex<ScrobbleTracker>);

/// One second of playback. `key` is `"<queue entry>:<library id>"` -- the entry
/// so the same track queued twice in a row is two plays, the library id so a
/// counted play knows which row to land on -- or `None` when nothing from the
/// library is playing. Returns `"played:<library id>"` for each play counted.
#[tauri::command]
pub fn library_play_tick(
    key: Option<String>,
    position_seconds: f64,
    duration_seconds: f64,
    playing: bool,
    now_ms: f64,
    counter: tauri::State<PlayCounter>,
    library: tauri::State<SharedLibrary>,
) -> Vec<String> {
    let actions = counter.0.lock().unwrap().observe(
        key.as_deref(),
        position_seconds,
        duration_seconds,
        playing,
        now_ms.max(0.0) as u64,
    );
    let mut played = Vec::new();
    for action in actions {
        let ScrobbleAction::Submit { id, time_ms } = action else {
            continue;
        };
        let Some((_, library_id)) = id.split_once(':') else {
            continue;
        };
        let library_id = library_id.to_string();
        played.push(format!("played:{library_id}"));
        // Off this thread: this command runs on the main one, and a scan holds
        // the library's lock for as long as it walks a folder.
        let library = Arc::clone(library.inner());
        std::thread::spawn(move || {
            let mut library = library.lock().unwrap();
            if library.record_play(&library_id, time_ms / 1000) {
                if let Err(e) = library.save() {
                    log::warn!("could not save a play count: {e}");
                }
            }
        });
    }
    played
}
