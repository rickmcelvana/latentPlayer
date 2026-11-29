//! Scrobbling local files to the listening services (Phase 4 M4).
//!
//! The protocols are `player_core::listens`; this is the half with a clock, a
//! network, a lock and a disk. One `ScrobbleTracker` decides when a play counts
//! (decision 27). A play goes into the persisted queue of every service that is
//! set up (decision 29), and each service flushes its own queue on a background
//! thread, one batch at a time, so one service being down never holds up the
//! other. Nothing here holds a lock across a request.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use player_core::listens::http::{LastFmClient, ListenBrainzClient};
use player_core::listens::lastfm::AppKey;
use player_core::listens::listenbrainz::ListenType;
use player_core::listens::{Listen, ListenError, Queues, Service};
use player_core::subsonic::scrobble::{ScrobbleAction, ScrobbleTracker};
use serde::{Deserialize, Serialize};

const KEYRING_SERVICE: &str = "latentPlayer (listening services)";
/// While plays are waiting, how often a tick tries again (decision 29).
const RETRY_EVERY: Duration = Duration::from_secs(5 * 60);

/// This build's Last.fm application key, from the build environment (decision
/// 33): `LATENT_LASTFM_API_KEY` and `LATENT_LASTFM_SECRET`, set from GitHub
/// Actions secrets for releases. Without both, Last.fm is not offered.
pub fn lastfm_key() -> Option<AppKey> {
    AppKey::from_parts(
        option_env!("LATENT_LASTFM_API_KEY"),
        option_env!("LATENT_LASTFM_SECRET"),
    )
}

pub type SharedListens = Arc<Listens>;

pub struct Listens {
    state: Mutex<State>,
    flushing: [AtomicBool; 2],
    queue_path: PathBuf,
}

/// One service's account.
#[derive(Default)]
struct Account {
    /// The ListenBrainz user token, or the Last.fm session key -- stored only
    /// once accepted (decision 32).
    secret: Option<String>,
    /// Whose it is, once the service has said.
    user: Option<String>,
    /// Set when the service refused the credentials; stops that service's
    /// flushing until the listener signs in again.
    rejected: Option<String>,
    /// The last failure that was not a refusal, for the panel.
    last_error: Option<String>,
    last_flush: Option<Instant>,
}

#[derive(Default)]
struct State {
    accounts: [Account; 2],
    queues: Queues,
    tracker: ScrobbleTracker,
}

fn index(service: Service) -> usize {
    match service {
        Service::ListenBrainz => 0,
        Service::LastFm => 1,
    }
}

impl State {
    fn account(&self, service: Service) -> &Account {
        &self.accounts[index(service)]
    }

    fn account_mut(&mut self, service: Service) -> &mut Account {
        &mut self.accounts[index(service)]
    }
}

/// The keyring entry for a service. The Last.fm one holds the session key; the
/// user's name travels with it after a newline, since the session key alone
/// cannot be asked whose it is.
fn entry(service: Service) -> Option<keyring::v1::Entry> {
    keyring::v1::Entry::new(KEYRING_SERVICE, service.id()).ok()
}

impl Listens {
    /// Loads the queues and the stored credentials. ListenBrainz's token is
    /// checked in the background (`start`), since that is a network round trip.
    pub fn open(data_dir: &std::path::Path) -> Self {
        let queue_path = data_dir.join("listens.json");
        let queues = std::fs::read_to_string(&queue_path)
            .map(|json| Queues::from_json(&json))
            .unwrap_or_default();
        let mut state = State {
            queues,
            ..State::default()
        };
        for service in Service::ALL {
            let stored = entry(service).and_then(|e| e.get_password().ok());
            let account = state.account_mut(service);
            match (service, stored) {
                (Service::LastFm, Some(stored)) => {
                    let (key, user) = stored.split_once('\n').unwrap_or((&stored, ""));
                    account.secret = Some(key.to_string());
                    account.user = Some(user.to_string());
                }
                (_, stored) => account.secret = stored,
            }
        }
        // A session key stored by a build with Last.fm is useless to one without.
        if lastfm_key().is_none() {
            state.account_mut(Service::LastFm).secret = None;
        }
        Self {
            state: Mutex::new(state),
            flushing: [AtomicBool::new(false), AtomicBool::new(false)],
            queue_path,
        }
    }

    fn save(&self, queues: &Queues) {
        let temp = self.queue_path.with_extension("json.tmp");
        let written = std::fs::write(&temp, queues.to_json())
            .and_then(|()| std::fs::rename(&temp, &self.queue_path));
        if let Err(e) = written {
            eprintln!("saving the listen queue failed: {e}");
        }
    }
}

/// At launch: learn whose the stored ListenBrainz token is, then send whatever
/// the last session left queued, to every service.
pub fn start(listens: SharedListens) {
    std::thread::spawn(move || {
        let token = listens.state.lock().unwrap().accounts[0].secret.clone();
        if let Some(token) = token {
            match ListenBrainzClient::new(&token).validate() {
                Ok(user) => listens.state.lock().unwrap().accounts[0].user = Some(user),
                Err(e) => record_failure(&listens, Service::ListenBrainz, &e),
            }
        }
        for service in Service::ALL {
            flush(&listens, service);
        }
    });
}

fn record_failure(listens: &Listens, service: Service, error: &ListenError) {
    let mut state = listens.state.lock().unwrap();
    let account = state.account_mut(service);
    if error.kind() == "credentials" {
        account.rejected = Some(error.to_string());
    } else {
        account.last_error = Some(error.to_string());
    }
}

/// Sends plays the way `service` takes them.
fn send(service: Service, secret: &str, listens: &[Listen]) -> Result<(), ListenError> {
    match service {
        Service::ListenBrainz => ListenBrainzClient::new(secret).submit(ListenType::Plays, listens),
        Service::LastFm => match lastfm_key() {
            Some(key) => LastFmClient::new(key).scrobble(secret, listens),
            None => Err(ListenError::Malformed(
                "this build has no Last.fm key".into(),
            )),
        },
    }
}

/// Sends `service`'s queued plays until its queue is empty or a request fails.
/// One flush per service at a time; a second call while one runs is a no-op,
/// and the running one picks up anything queued meanwhile.
fn flush(listens: &SharedListens, service: Service) {
    let flag = &listens.flushing[index(service)];
    if flag
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let listens = Arc::clone(listens);
    std::thread::spawn(move || {
        loop {
            let (secret, batch) = {
                let mut state = listens.state.lock().unwrap();
                let batch = state.queues.get(service).batch(service.batch()).to_vec();
                let account = state.account_mut(service);
                account.last_flush = Some(Instant::now());
                match (&account.secret, &account.rejected) {
                    (Some(secret), None) => (secret.clone(), batch),
                    _ => break,
                }
            };
            if batch.is_empty() {
                break;
            }
            match send(service, &secret, &batch) {
                Ok(()) => {
                    let mut state = listens.state.lock().unwrap();
                    state.queues.get_mut(service).remove(batch.len());
                    state.account_mut(service).last_error = None;
                    listens.save(&state.queues);
                }
                Err(e) => {
                    record_failure(&listens, service, &e);
                    if e.refuses_the_plays() {
                        // A batch the service rejects for itself would block the
                        // queue for ever; it goes, and the rest can still arrive.
                        eprintln!("{} refused {} plays: {e}", service.id(), batch.len());
                        let mut state = listens.state.lock().unwrap();
                        state.queues.get_mut(service).remove(batch.len());
                        listens.save(&state.queues);
                        continue;
                    }
                    break;
                }
            }
        }
        listens.flushing[index(service)].store(false, Ordering::Release);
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

/// One service, for the panel.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceState {
    id: &'static str,
    /// Whether this build can offer it at all (Last.fm needs a key).
    available: bool,
    /// Whose account is in use; `Some("")` while that is not yet known, `None`
    /// when there is none.
    user: Option<String>,
    rejected: Option<String>,
    last_error: Option<String>,
    pending: usize,
}

#[tauri::command]
pub fn listens_state(listens: tauri::State<SharedListens>) -> Vec<ServiceState> {
    let state = listens.state.lock().unwrap();
    Service::ALL
        .into_iter()
        .map(|service| {
            let account = state.account(service);
            ServiceState {
                id: service.id(),
                available: service != Service::LastFm || lastfm_key().is_some(),
                user: account
                    .secret
                    .as_ref()
                    .map(|_| account.user.clone().unwrap_or_default()),
                rejected: account.rejected.clone(),
                last_error: account.last_error.clone(),
                pending: state.queues.get(service).len(),
            }
        })
        .collect()
}

/// Keeps accepted credentials and sends whatever was waiting.
fn signed_in(listens: &SharedListens, service: Service, secret: String, user: String) {
    {
        let mut state = listens.state.lock().unwrap();
        let account = state.account_mut(service);
        account.secret = Some(secret);
        account.user = Some(user);
        account.rejected = None;
        account.last_error = None;
    }
    flush(listens, service);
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
    entry(Service::ListenBrainz)
        .ok_or_else(|| "the credential store is not available".to_string())?
        .set_password(&token)
        .map_err(|e| format!("the token was accepted but could not be stored: {e}"))?;
    signed_in(&listens, Service::ListenBrainz, token, user.clone());
    Ok(user)
}

/// The Last.fm sign-in's first step (decision 33): a token for the listener to
/// approve, and the approval page -- opened in the system browser here, and
/// returned so the panel can show it in case the browser did not come forward.
#[derive(Serialize)]
pub struct LastFmBegin {
    token: String,
    url: String,
}

#[tauri::command]
pub async fn lastfm_begin(app: tauri::AppHandle) -> Result<LastFmBegin, String> {
    let key = lastfm_key().ok_or("this build was made without a Last.fm key")?;
    let (token, url) = tauri::async_runtime::spawn_blocking(move || LastFmClient::new(key).begin())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    use tauri_plugin_opener::OpenerExt;
    if let Err(e) = app.opener().open_url(&url, None::<&str>) {
        eprintln!("opening the Last.fm approval page failed: {e}");
    }
    Ok(LastFmBegin { token, url })
}

/// The sign-in's second step, polled by the panel: the user's name once they
/// have approved `token` on last.fm, `None` until then.
#[tauri::command]
pub async fn lastfm_finish(
    token: String,
    listens: tauri::State<'_, SharedListens>,
) -> Result<Option<String>, String> {
    let key = lastfm_key().ok_or("this build was made without a Last.fm key")?;
    let session =
        tauri::async_runtime::spawn_blocking(move || LastFmClient::new(key).session(&token))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
    let Some(session) = session else {
        return Ok(None);
    };
    entry(Service::LastFm)
        .ok_or_else(|| "the credential store is not available".to_string())?
        .set_password(&format!("{}\n{}", session.key, session.user))
        .map_err(|e| format!("signed in, but the session could not be stored: {e}"))?;
    signed_in(&listens, Service::LastFm, session.key, session.user.clone());
    Ok(Some(session.user))
}

/// Forgets a service's credentials. Its queued plays are kept, for a later
/// sign-in.
#[tauri::command]
pub fn listens_disconnect(service: String, listens: tauri::State<SharedListens>) {
    let Some(service) = Service::from_id(&service) else {
        return;
    };
    if let Some(entry) = entry(service) {
        let _ = entry.delete_credential();
    }
    let mut state = listens.state.lock().unwrap();
    let account = state.account_mut(service);
    account.secret = None;
    account.user = None;
    account.rejected = None;
}

/// Opens a page in the system browser -- the panel's links to the services'
/// own settings pages. Only those hosts, so this is no general-purpose opener.
#[tauri::command]
pub fn open_service_page(url: String, app: tauri::AppHandle) -> Result<(), String> {
    const ALLOWED: [&str; 2] = ["https://listenbrainz.org/", "https://www.last.fm/"];
    if !ALLOWED.iter().any(|prefix| url.starts_with(prefix)) {
        return Err("not a listening service's page".into());
    }
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(&url, None::<&str>)
        .map_err(|e| e.to_string())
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
        // Signed in, and not refused: who hears about this play.
        let services: Vec<(Service, String)> = Service::ALL
            .into_iter()
            .filter_map(|service| {
                let account = state.account(service);
                match (&account.secret, &account.rejected) {
                    (Some(secret), None) => Some((service, secret.clone())),
                    _ => None,
                }
            })
            .collect();
        match action {
            ScrobbleAction::NowPlaying { .. } => {
                // Best effort, never queued (decision 30).
                for (service, secret) in services {
                    let listen = listen.clone();
                    std::thread::spawn(move || {
                        let _ = match service {
                            Service::ListenBrainz => ListenBrainzClient::new(&secret)
                                .submit(ListenType::PlayingNow, &[listen]),
                            Service::LastFm => match lastfm_key() {
                                Some(key) => LastFmClient::new(key).now_playing(&secret, &listen),
                                None => Ok(()),
                            },
                        };
                    });
                }
                done.push("nowPlaying".to_string());
            }
            ScrobbleAction::Submit { .. } => {
                // Every service with an account, refused or not: a refused one
                // keeps its plays until the listener signs in again.
                for service in Service::ALL {
                    if state.account(service).secret.is_some() {
                        state.queues.get_mut(service).push(listen.clone());
                        queued = true;
                    }
                }
                if queued {
                    listens.save(&state.queues);
                    done.push("queued".to_string());
                }
            }
        }
    }
    let due: Vec<Service> = Service::ALL
        .into_iter()
        .filter(|&service| {
            let waiting = !state.queues.get(service).is_empty();
            let last = state.account(service).last_flush;
            waiting && (queued || last.is_none_or(|at| at.elapsed() >= RETRY_EVERY))
        })
        .collect();
    drop(state);
    for service in due {
        flush(&listens, service);
    }
    done
}
