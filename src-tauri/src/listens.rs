//! Scrobbling local files to the listening services (Phase 4 M4).
//!
//! The protocol is `player_core::listens`; this is the half with a clock, a
//! network, a lock and a disk. One `ScrobbleTracker` decides when a play counts
//! (decision 27), every play goes into a persisted `ListenQueue` before it is sent
//! (decision 29), and a single background flush at a time empties the queue in
//! batches. Nothing here runs on the main thread for longer than a lock.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use player_core::listens::http::ListenBrainzClient;
use player_core::listens::listenbrainz::{self, ListenType};
use player_core::listens::{Listen, ListenQueue};
use player_core::subsonic::scrobble::{ScrobbleAction, ScrobbleTracker};
use serde::{Deserialize, Serialize};

const KEYRING_SERVICE: &str = "latentPlayer (listening services)";
const LISTENBRAINZ_ACCOUNT: &str = "listenbrainz";
/// While plays are waiting, how often a tick tries again (decision 29).
const RETRY_EVERY: Duration = Duration::from_secs(5 * 60);

pub type SharedListens = Arc<Listens>;

pub struct Listens {
    state: Mutex<State>,
    flushing: AtomicBool,
    queue_path: PathBuf,
}

#[derive(Default)]
struct State {
    /// The ListenBrainz user token, once accepted (decision 32).
    token: Option<String>,
    /// Whose token it is, once the service has said.
    user: Option<String>,
    /// Set when the service refused the token; stops the flushing until the
    /// listener connects again.
    rejected: Option<String>,
    /// The last failure that was not a refusal, for the panel.
    last_error: Option<String>,
    queue: ListenQueue,
    tracker: ScrobbleTracker,
    last_flush: Option<Instant>,
}

impl Listens {
    /// Loads the queue and the stored token. The token is checked in the
    /// background (`start`), since that is a network round trip.
    pub fn open(data_dir: &std::path::Path) -> Self {
        let queue_path = data_dir.join("listens.json");
        let queue = std::fs::read_to_string(&queue_path)
            .map(|json| ListenQueue::from_json(&json))
            .unwrap_or_default();
        let token = keyring::v1::Entry::new(KEYRING_SERVICE, LISTENBRAINZ_ACCOUNT)
            .ok()
            .and_then(|entry| entry.get_password().ok());
        Self {
            state: Mutex::new(State {
                token,
                queue,
                ..State::default()
            }),
            flushing: AtomicBool::new(false),
            queue_path,
        }
    }

    fn save(&self, queue: &ListenQueue) {
        let temp = self.queue_path.with_extension("json.tmp");
        let written = std::fs::write(&temp, queue.to_json())
            .and_then(|()| std::fs::rename(&temp, &self.queue_path));
        if let Err(e) = written {
            eprintln!("saving the listen queue failed: {e}");
        }
    }
}

/// At launch: learn whose the stored token is, then send whatever the last
/// session left queued.
pub fn start(listens: SharedListens) {
    std::thread::spawn(move || {
        let Some(token) = listens.state.lock().unwrap().token.clone() else {
            return;
        };
        match ListenBrainzClient::new(&token).validate() {
            Ok(user) => listens.state.lock().unwrap().user = Some(user),
            Err(e) if e.kind() == "credentials" => {
                listens.state.lock().unwrap().rejected = Some(e.to_string());
                return;
            }
            // Offline at launch is normal; the flush below will fail quietly too
            // and the next play tries again.
            Err(e) => listens.state.lock().unwrap().last_error = Some(e.to_string()),
        }
        flush(&listens);
    });
}

/// Sends queued plays until the queue is empty or a request fails. At most one
/// runs at a time; a second call while one runs is a no-op, and the running one
/// picks up anything queued meanwhile.
fn flush(listens: &SharedListens) {
    if listens
        .flushing
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let listens = Arc::clone(listens);
    std::thread::spawn(move || {
        loop {
            let (token, batch) = {
                let mut state = listens.state.lock().unwrap();
                state.last_flush = Some(Instant::now());
                match (&state.token, &state.rejected) {
                    (Some(token), None) => (
                        token.clone(),
                        state.queue.batch(listenbrainz::BATCH).to_vec(),
                    ),
                    _ => break,
                }
            };
            if batch.is_empty() {
                break;
            }
            match ListenBrainzClient::new(&token).submit(ListenType::Plays, &batch) {
                Ok(()) => {
                    let mut state = listens.state.lock().unwrap();
                    state.queue.remove(batch.len());
                    state.last_error = None;
                    listens.save(&state.queue);
                }
                Err(e) => {
                    let mut state = listens.state.lock().unwrap();
                    if e.kind() == "credentials" {
                        state.rejected = Some(e.to_string());
                    } else {
                        state.last_error = Some(e.to_string());
                    }
                    if !e.is_transient() && e.kind() != "credentials" {
                        // A batch the service rejects for itself would block the
                        // queue for ever; it goes, and the rest can still arrive.
                        eprintln!("ListenBrainz refused {} plays: {e}", batch.len());
                        state.queue.remove(batch.len());
                        listens.save(&state.queue);
                        continue;
                    }
                    break;
                }
            }
        }
        listens.flushing.store(false, Ordering::Release);
    });
}

/// What a play is of, from the library row's tags.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListenMeta {
    pub artist: Option<String>,
    pub title: Option<String>,
    pub album: Option<String>,
}

/// The listening services, for the panel.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListensState {
    /// Whose ListenBrainz token is in use; `Some("")` while that is not yet known.
    listenbrainz: Option<String>,
    rejected: Option<String>,
    last_error: Option<String>,
    pending: usize,
}

#[tauri::command]
pub fn listens_state(listens: tauri::State<SharedListens>) -> ListensState {
    let state = listens.state.lock().unwrap();
    ListensState {
        listenbrainz: state
            .token
            .as_ref()
            .map(|_| state.user.clone().unwrap_or_default()),
        rejected: state.rejected.clone(),
        last_error: state.last_error.clone(),
        pending: state.queue.len(),
    }
}

/// Checks a ListenBrainz token and, if the service accepts it, keeps it and
/// sends whatever was waiting (decision 32). Returns the user's name.
#[tauri::command]
pub async fn listenbrainz_connect(
    token: String,
    listens: tauri::State<'_, SharedListens>,
) -> Result<String, String> {
    let token = token.trim().to_string();
    let check = token.clone();
    let user =
        tauri::async_runtime::spawn_blocking(move || ListenBrainzClient::new(&check).validate())
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
    keyring::v1::Entry::new(KEYRING_SERVICE, LISTENBRAINZ_ACCOUNT)
        .and_then(|entry| entry.set_password(&token))
        .map_err(|e| format!("the token was accepted but could not be stored: {e}"))?;
    {
        let mut state = listens.state.lock().unwrap();
        state.token = Some(token);
        state.user = Some(user.clone());
        state.rejected = None;
        state.last_error = None;
    }
    flush(&listens);
    Ok(user)
}

/// Forgets the token. Queued plays are kept, for a later connection.
#[tauri::command]
pub fn listenbrainz_disconnect(listens: tauri::State<SharedListens>) {
    if let Ok(entry) = keyring::v1::Entry::new(KEYRING_SERVICE, LISTENBRAINZ_ACCOUNT) {
        let _ = entry.delete_credential();
    }
    let mut state = listens.state.lock().unwrap();
    state.token = None;
    state.user = None;
    state.rejected = None;
}

/// One second of playback, for a local file (decision 26). `key` names the
/// playlist entry, or is `None` when nothing local is playing; `meta` is its
/// tags. Returns what it did, as `"nowPlaying"`/`"queued"`, for the checks.
#[tauri::command]
pub fn listen_tick(
    key: Option<String>,
    meta: Option<ListenMeta>,
    position_seconds: f64,
    duration_seconds: f64,
    playing: bool,
    now_ms: f64,
    listens: tauri::State<SharedListens>,
) -> Vec<String> {
    let now_ms = now_ms.max(0.0) as u64;
    let mut done = Vec::new();
    let mut state = listens.state.lock().unwrap();
    let actions = state.tracker.observe(
        key.as_deref(),
        position_seconds,
        duration_seconds,
        playing,
        now_ms,
    );
    let mut queued = false;
    for action in actions {
        let started_ms = match action {
            ScrobbleAction::NowPlaying { .. } => now_ms,
            ScrobbleAction::Submit { time_ms, .. } => time_ms,
        };
        let Some(listen) = meta.as_ref().and_then(|m| {
            Listen::new(
                m.artist.as_deref(),
                m.title.as_deref(),
                m.album.as_deref(),
                duration_seconds,
                started_ms / 1000,
            )
        }) else {
            continue;
        };
        match action {
            ScrobbleAction::NowPlaying { .. } => {
                // Best effort, never queued (decision 30).
                if let (Some(token), None) = (state.token.clone(), &state.rejected) {
                    std::thread::spawn(move || {
                        let _ = ListenBrainzClient::new(&token)
                            .submit(ListenType::PlayingNow, &[listen]);
                    });
                }
                done.push("nowPlaying".to_string());
            }
            ScrobbleAction::Submit { .. } => {
                state.queue.push(listen);
                listens.save(&state.queue);
                queued = true;
                done.push("queued".to_string());
            }
        }
    }
    let retry_due = !state.queue.is_empty()
        && state
            .last_flush
            .is_none_or(|at| at.elapsed() >= RETRY_EVERY);
    drop(state);
    if queued || retry_due {
        flush(&listens);
    }
    done
}
