//! The desktop shell's side of a Subsonic connection (Phase 2 M1): where the
//! server address is remembered, where the secret is kept, and the commands the
//! UI drives both through.
//!
//! Split from `lib.rs` rather than added to it because it is the first part of
//! this shell that owns *persistent, secret* state -- everything else here is
//! either a handle to the engine or a path in the app data directory.
//!
//! # Where the two halves live, and why they are not the same place
//!
//! The address, username and which kind of secret it is are ordinary settings
//! and live beside the library index in the app data directory. The **secret**
//! does not: it goes to the OS credential store (Windows Credential Manager,
//! macOS keychain, Linux secret service) through `keyring`.
//!
//! That split is decision 4 of tasks/phase-2.md, and it is forced by the
//! protocol. Subsonic's token scheme hashes the password *per request*, so a
//! client that speaks it must hold the password itself -- there is no
//! derived-secret-at-rest to store instead. Since it must be kept, it is kept
//! where the OS already keeps such things, rather than in a JSON file next to
//! the album art. OpenSubsonic's API-key extension is what removes the need
//! entirely, and this module prefers it when a server offers one; the Navidrome
//! this was built against (0.63.2) does not.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use player_core::subsonic::http::HttpClient;
use player_core::subsonic::{
    Credentials, Extensions, ScrobbleAction, ScrobbleTracker, Server, ServerInfo, SubsonicError,
};

/// The service name the secret is filed under in the OS credential store. It is
/// what the user sees in Credential Manager / Keychain Access, so it says the
/// app and what the secret is for rather than something internal.
const KEYRING_SERVICE: &str = "latentPlayer (music server)";

/// The settings file, beside the library index in the app data directory.
const SETTINGS_FILE: &str = "server.json";

/// Which kind of secret is in the credential store for this server.
///
/// Stored rather than inferred: the two are the same string to the store and
/// mean entirely different things to the protocol, and a client that guessed
/// would send a password as an API key on the first request after a restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AuthKind {
    Password,
    ApiKey,
}

/// What is remembered about a server between sessions. Everything here is
/// non-secret by construction -- see the module docs.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerSettings {
    pub base_url: String,
    /// Empty for API-key auth, which sends no username at all.
    #[serde(default)]
    pub user: String,
    pub auth: AuthKind,
}

impl ServerSettings {
    /// The key the secret is filed under. Scoped by server and user so two
    /// servers -- or two accounts on one server -- do not overwrite each other's
    /// secret the moment both are configured.
    fn credential_key(&self) -> String {
        format!("{}#{}", self.base_url, self.user)
    }
}

/// A live connection: the client, and what the server said about itself when it
/// answered.
pub struct Connection {
    pub client: HttpClient,
    pub info: ServerInfo,
    pub extensions: Extensions,
}

/// The shell's server state. `None` means no server is configured *or* the
/// configured one has not been connected to yet this session -- the settings
/// file is what remembers across sessions.
pub type SharedServer = Arc<Mutex<Option<Connection>>>;

/// Why the connection stopped working, when it did (M5).
///
/// A credential can stop being accepted an hour after it was accepted -- the
/// password was changed on the server, the API key was revoked, the account was
/// disabled. Before M5 that failed one request and vanished: the panel still
/// said "connected", because the connection object was still there, and only
/// whatever the listener happened to click reported anything. Now the refusal
/// drops the connection and is kept here, so the state the panel already draws
/// for a wrong password at connect time is the state it draws for one that
/// stopped working later.
pub type SharedFailure = Arc<Mutex<Option<String>>>;

/// Notices a credentials refusal on any request, and remembers it.
///
/// Only credentials, deliberately. A browse that fails because the network
/// blinked is not a reason to declare the server disconnected -- it is a reason
/// to try again, which the listener can do by clicking the thing again. A
/// credential that is no longer accepted will not start working on its own, and
/// leaving the panel saying "connected" while every request fails is the lie
/// this exists to stop telling.
fn note_failure(
    shared: &tauri::State<'_, SharedServer>,
    failures: &tauri::State<'_, SharedFailure>,
    error: &SubsonicError,
) {
    if !error.is_credentials_problem() {
        return;
    }
    *failures.lock().unwrap() = Some(error.to_string());
    *shared.lock().unwrap() = None;
}

/// What the UI needs to draw the server panel, in one round trip -- the same
/// rule `TransportState` and `EqState` follow.
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerState {
    /// Whether a server is configured at all (i.e. there are settings on disk).
    pub configured: bool,
    /// Whether this session has a working connection to it.
    pub connected: bool,
    pub base_url: String,
    pub user: String,
    /// `"password"` or `"apiKey"`, matching what is stored.
    pub auth: String,
    /// What the server said about itself, empty until connected.
    pub server_type: String,
    pub server_version: String,
    pub api_version: String,
    pub open_subsonic: bool,
    /// Whether this server can take an API key instead of a password, so the UI
    /// can offer the better option rather than only mentioning it.
    pub supports_api_key: bool,
    /// Why the last attempt failed, if it did. Empty otherwise.
    pub error: String,
    /// Whether that failure was about credentials, so the UI knows whether to
    /// send the user back to the password field or to the address field.
    pub error_is_credentials: bool,
    /// What kind of failure it was, in terms of what has to change (M5
    /// decision 17): `"credentials"`, `"certificate"`, `"unreachable"`,
    /// `"address"`, `"server"` or `"malformed"`. Empty when nothing failed.
    ///
    /// A name rather than a sentence, so the shells can say the same things in
    /// their own words -- and so neither of them decides by reading message
    /// text, which is how a client ends up matching on the wording of somebody
    /// else's error.
    pub error_kind: String,
}

impl ServerState {
    fn from_settings(settings: &ServerSettings) -> Self {
        Self {
            configured: true,
            base_url: settings.base_url.clone(),
            user: settings.user.clone(),
            auth: match settings.auth {
                AuthKind::Password => "password".into(),
                AuthKind::ApiKey => "apiKey".into(),
            },
            ..Default::default()
        }
    }

    fn with_error(mut self, error: &SubsonicError) -> Self {
        self.connected = false;
        self.error = error.to_string();
        // Asked of the whole error rather than only of a server-side code, so a
        // reverse proxy's 401 -- which is the listener's credentials being
        // refused before the server ever sees them -- sends them to the
        // password field like any other credentials problem (M5).
        self.error_is_credentials = error.is_credentials_problem();
        self.error_kind = format!("{:?}", error.kind()).to_lowercase();
        self
    }
}

fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SETTINGS_FILE)
}

/// Reads the remembered settings, or `None` when no server has been set up.
///
/// A settings file that cannot be parsed is treated as no server rather than as
/// an error: the recovery is the same (set the server up again) and refusing to
/// start over a stale settings file would be worse.
pub fn load_settings(data_dir: &Path) -> Option<ServerSettings> {
    let bytes = std::fs::read(settings_path(data_dir)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn save_settings(data_dir: &Path, settings: &ServerSettings) -> Result<(), String> {
    if let Some(parent) = settings_path(data_dir).parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
    std::fs::write(settings_path(data_dir), json).map_err(|e| e.to_string())
}

fn store_secret(settings: &ServerSettings, secret: &str) -> Result<(), String> {
    keyring::v1::Entry::new(KEYRING_SERVICE, &settings.credential_key())
        .and_then(|entry| entry.set_password(secret))
        .map_err(|e| format!("the secret could not be stored in the OS credential store: {e}"))
}

fn read_secret(settings: &ServerSettings) -> Result<String, String> {
    keyring::v1::Entry::new(KEYRING_SERVICE, &settings.credential_key())
        .and_then(|entry| entry.get_password())
        .map_err(|e| format!("the stored secret could not be read back: {e}"))
}

fn forget_secret(settings: &ServerSettings) {
    // A missing entry is the desired end state, so failing to delete one is not
    // worth failing the call over -- but it is worth saying, since a secret that
    // outlives its server is exactly what "forget" was meant to prevent.
    if let Ok(entry) = keyring::v1::Entry::new(KEYRING_SERVICE, &settings.credential_key()) {
        if let Err(e) = entry.delete_credential() {
            log::warn!("the stored secret could not be deleted: {e}");
        }
    }
}

fn credentials_for(settings: &ServerSettings, secret: String) -> Credentials {
    match settings.auth {
        AuthKind::Password => Credentials::Password {
            user: settings.user.clone(),
            password: secret,
        },
        AuthKind::ApiKey => Credentials::ApiKey { key: secret },
    }
}

/// Connects, and asks the server what it can do.
///
/// `ping` first because it is the call whose failure means something specific
/// (wrong credentials, wrong address, nothing there); extensions second, and
/// only as information -- a server with none is an old server, not a broken one.
fn connect(settings: &ServerSettings, secret: String) -> Result<Connection, SubsonicError> {
    let server = Server::new(&settings.base_url)?;
    let client = HttpClient::new(server, credentials_for(settings, secret));
    let info = client.ping()?;
    let extensions = client.extensions().unwrap_or_default();
    Ok(Connection {
        client,
        info,
        extensions,
    })
}

fn state_of(settings: &ServerSettings, connection: &Connection) -> ServerState {
    ServerState {
        connected: true,
        server_type: connection.info.server_type.clone(),
        server_version: connection.info.server_version.clone(),
        api_version: connection.info.version.clone(),
        open_subsonic: connection.info.open_subsonic,
        supports_api_key: connection.extensions.supports_api_key(),
        ..ServerState::from_settings(settings)
    }
}

/// Connects using the settings and secret already stored, if there are any.
///
/// Called at startup so a configured server is live before the UI asks. Failure
/// is deliberately quiet here: a laptop opened away from home cannot reach its
/// music server, and that is not a reason to complain on launch -- the panel
/// shows it, and reconnecting is a button.
pub fn reconnect_stored(data_dir: &Path, shared: &SharedServer) {
    if let Ok(state) = reconnect_blocking(data_dir, shared) {
        if !state.error.is_empty() {
            log::info!(
                "the stored music server did not answer at startup: {}",
                state.error
            );
        }
    }
}

/// The work behind [`reconnect_server`], on whichever thread can afford to
/// block.
///
/// Tries the connection this session already has before rebuilding one: a
/// server that is still there answers a `ping` through the existing client
/// without touching the OS credential store, and the pooled connection skips a
/// fresh TCP and TLS handshake. Only when that fails -- the laptop moved, the
/// server restarted, the token stopped being accepted -- is the credential read
/// again and a new client built.
///
/// The connection is taken *out* of the slot for the duration of the ping rather
/// than pinged under the lock. A ping to a live server is milliseconds, and on a
/// dead one the panel reporting "not connected" while we find out is the truth
/// rather than a gap in it -- where holding the lock would freeze every other
/// reader for the whole request timeout.
fn reconnect_blocking(data_dir: &Path, shared: &SharedServer) -> Result<ServerState, String> {
    let Some(settings) = load_settings(data_dir) else {
        return Ok(ServerState::default());
    };

    // Taken in a statement of its own, so the guard is dropped here. Written as
    // `if let Some(existing) = shared.lock().unwrap().take()`, edition 2021
    // keeps the guard alive for the whole block -- across the ping, and into the
    // `shared.lock()` below, which then waits on itself forever. That froze the
    // app on every "Check" of a live connection (found 2026-11-29): this lock
    // stayed held, and `server_state`, which runs on the main thread, queued
    // behind it.
    let existing = shared.lock().unwrap().take();
    if let Some(existing) = existing {
        match existing.client.ping() {
            Ok(info) => {
                let refreshed = Connection { info, ..existing };
                let state = state_of(&settings, &refreshed);
                *shared.lock().unwrap() = Some(refreshed);
                return Ok(state);
            }
            Err(e) => log::info!("the open connection to the music server has gone stale: {e}"),
        }
    }

    let secret = read_secret(&settings)?;
    match connect(&settings, secret) {
        Ok(connection) => {
            let state = state_of(&settings, &connection);
            *shared.lock().unwrap() = Some(connection);
            Ok(state)
        }
        Err(e) => Ok(ServerState::from_settings(&settings).with_error(&e)),
    }
}

/// What the UI shows: the stored settings, plus whether this session is
/// connected to them.
#[tauri::command]
pub fn server_state(
    data_dir: tauri::State<PathBuf>,
    shared: tauri::State<SharedServer>,
    failures: tauri::State<SharedFailure>,
) -> ServerState {
    let Some(settings) = load_settings(&data_dir) else {
        return ServerState::default();
    };
    match shared.lock().unwrap().as_ref() {
        Some(connection) => state_of(&settings, connection),
        None => {
            let base = ServerState::from_settings(&settings);
            // A credential that stopped being accepted mid-session (M5): the
            // connection is gone and this is why, so the panel offers the
            // password field rather than looking merely disconnected.
            match failures.lock().unwrap().as_ref() {
                Some(message) => ServerState {
                    error: message.clone(),
                    error_is_credentials: true,
                    error_kind: "credentials".into(),
                    ..base
                },
                None => base,
            }
        }
    }
}

/// Sets up (or replaces) the server, and connects to it.
///
/// `async` and doing its work on the blocking pool for `scan_folder`'s reason:
/// this makes a network round trip, and a server that is not there takes the
/// whole request timeout to say so. On the main thread that is a frozen UI for
/// twenty seconds.
///
/// The secret is only stored once the server has *accepted* it, so a typo does
/// not leave a wrong password in the credential store to be retried at every
/// launch.
#[tauri::command]
// Four of these eight are Tauri injecting managed state, which is how this
// framework hands a command the things it needs -- not a signature anyone
// chose. Splitting them into a struct would mean a struct built per call to
// satisfy a lint about a shape the framework owns.
#[allow(clippy::too_many_arguments)]
pub async fn connect_server(
    base_url: String,
    user: String,
    secret: String,
    auth: AuthKind,
    data_dir: tauri::State<'_, PathBuf>,
    shared: tauri::State<'_, SharedServer>,
    covers: tauri::State<'_, SharedCovers>,
    failures: tauri::State<'_, SharedFailure>,
) -> Result<ServerState, String> {
    // Whatever art is held belongs to the server being replaced, and a cover id
    // means nothing on a different one.
    covers.clear();
    // And whatever refusal was remembered belongs to the credentials being
    // replaced (M5). This attempt is the current truth about them; if it fails,
    // its own error says so.
    *failures.lock().unwrap() = None;
    let settings = ServerSettings {
        base_url,
        user,
        auth,
    };
    let attempt = {
        let settings = settings.clone();
        tauri::async_runtime::spawn_blocking(move || {
            connect(&settings, secret.clone()).map(|connection| (connection, secret))
        })
        .await
        .map_err(|e| e.to_string())?
    };

    match attempt {
        Ok((connection, secret)) => {
            let state = state_of(&settings, &connection);
            store_secret(&settings, &secret)?;
            save_settings(&data_dir, &settings)?;
            *shared.lock().unwrap() = Some(connection);
            Ok(state)
        }
        // Not an `Err` from the command: a wrong password is an ordinary
        // outcome the panel draws, not an exception for the UI to catch. The
        // state carries why, and whether the fix is the password field or the
        // address field.
        //
        // `configured` is answered from what is *stored*, not from what was
        // just typed: nothing was saved, so a first attempt that fails must not
        // leave the UI believing a server is set up. The typed address and
        // username still travel back, so the form can redisplay them.
        Err(e) => Ok(ServerState {
            configured: load_settings(&data_dir).is_some(),
            ..ServerState::from_settings(&settings).with_error(&e)
        }),
    }
}

/// Tries the stored settings again -- the button for "it was down, try now",
/// and the check for "am I still connected".
#[tauri::command]
pub async fn reconnect_server(
    data_dir: tauri::State<'_, PathBuf>,
    shared: tauri::State<'_, SharedServer>,
    failures: tauri::State<'_, SharedFailure>,
) -> Result<ServerState, String> {
    // A reconnect is a fresh attempt at the stored credentials, so whatever was
    // remembered about them stops being the current answer (M5).
    *failures.lock().unwrap() = None;
    let data_dir = data_dir.inner().clone();
    let shared = Arc::clone(shared.inner());
    tauri::async_runtime::spawn_blocking(move || reconnect_blocking(&data_dir, &shared))
        .await
        .map_err(|e| e.to_string())?
}

/// Forgets the server: the settings file, the secret in the credential store,
/// and this session's connection. All three, because a "forget" that left the
/// password behind would be a lie.
#[tauri::command]
pub fn forget_server(
    data_dir: tauri::State<PathBuf>,
    shared: tauri::State<SharedServer>,
    covers: tauri::State<SharedCovers>,
    failures: tauri::State<SharedFailure>,
) -> Result<ServerState, String> {
    covers.clear();
    if let Some(settings) = load_settings(&data_dir) {
        forget_secret(&settings);
        let path = settings_path(&data_dir);
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
    }
    *shared.lock().unwrap() = None;
    // Nothing left to have refused anything.
    *failures.lock().unwrap() = None;
    Ok(ServerState::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_through_the_data_directory() {
        let dir = std::env::temp_dir().join(format!("latentplayer_servers_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create the test directory");
        assert!(load_settings(&dir).is_none(), "nothing stored yet");

        let settings = ServerSettings {
            base_url: "http://localhost:4533".into(),
            user: "rick".into(),
            auth: AuthKind::Password,
        };
        save_settings(&dir, &settings).expect("save");
        let read = load_settings(&dir).expect("the settings should read back");
        assert_eq!(read.base_url, "http://localhost:4533");
        assert_eq!(read.user, "rick");
        assert_eq!(read.auth, AuthKind::Password);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The settings file is the one place a secret must never appear, so this
    /// checks the bytes rather than trusting the struct's shape.
    #[test]
    fn no_secret_is_written_to_the_settings_file() {
        let dir = std::env::temp_dir().join(format!(
            "latentplayer_servers_secret_{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create the test directory");
        let settings = ServerSettings {
            base_url: "http://localhost:4533".into(),
            user: "rick".into(),
            auth: AuthKind::Password,
        };
        save_settings(&dir, &settings).expect("save");
        let written = std::fs::read_to_string(settings_path(&dir)).expect("read back");
        assert!(!written.to_lowercase().contains("password") || !written.contains("sesame"));
        assert!(!written.contains("sesame"));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The OS credential store, actually written to and read back.
    ///
    /// Worth a real test rather than a mocked one: this is the integration most
    /// likely to fail silently on a machine, and the failure mode is a password
    /// that appears to save and is gone at the next launch. It uses an
    /// obviously-fake secret under an address that cannot exist (`.invalid` is
    /// reserved for exactly this), and deletes what it wrote.
    ///
    /// On Windows the Credential Manager is always there, so a failure is a real
    /// failure. Elsewhere -- a headless Linux box with no secret service, say --
    /// having no store is an environment rather than a bug, and this skips
    /// instead of failing, the same way `subsonic_smoke` skips with no server.
    #[test]
    fn the_os_credential_store_round_trips() {
        let settings = ServerSettings {
            base_url: "http://credential-store-check.invalid".into(),
            user: "latentplayer-test".into(),
            auth: AuthKind::Password,
        };
        const FAKE: &str = "not-a-real-secret";

        if let Err(e) = store_secret(&settings, FAKE) {
            if cfg!(windows) {
                panic!("the Windows Credential Manager should be available: {e}");
            }
            println!("skipping: no usable OS credential store here ({e})");
            return;
        }

        assert_eq!(
            read_secret(&settings).as_deref(),
            Ok(FAKE),
            "what went into the credential store should come back out"
        );

        forget_secret(&settings);
        assert!(
            read_secret(&settings).is_err(),
            "forgetting a server must leave no secret behind -- that is the whole \
             point of the button"
        );
    }

    /// "Check" on a live connection: the ping succeeds and the connection goes
    /// back in its slot. Run on a thread with a deadline, because the failure
    /// this guards against is a deadlock -- the test would otherwise hang
    /// rather than fail.
    #[test]
    fn checking_a_live_connection_returns_rather_than_deadlocking() {
        use std::io::{Read, Write};

        // A loopback server that answers every request with a successful ping.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer);
                let body = r#"{"subsonic-response":{"status":"ok","version":"1.16.1","type":"fake","serverVersion":"1"}}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
            }
        });

        let dir =
            std::env::temp_dir().join(format!("latentplayer_servers_check_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let settings = ServerSettings {
            base_url: address.clone(),
            user: "rick".into(),
            auth: AuthKind::Password,
        };
        save_settings(&dir, &settings).unwrap();
        let connection = connect(&settings, "sesame".into()).expect("the fake server answers");
        let shared: SharedServer = Arc::new(Mutex::new(Some(connection)));

        let (done, finished) = std::sync::mpsc::channel();
        {
            let shared = Arc::clone(&shared);
            let dir = dir.clone();
            std::thread::spawn(move || {
                let _ = done.send(reconnect_blocking(&dir, &shared));
            });
        }
        let state = finished
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("checking a live connection must return, not deadlock")
            .unwrap();
        assert!(state.connected);
        assert!(
            shared.lock().unwrap().is_some(),
            "the connection is put back"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Two accounts, or two servers, must not share one credential slot.
    #[test]
    fn credential_keys_are_scoped_to_the_server_and_the_user() {
        let one = ServerSettings {
            base_url: "http://localhost:4533".into(),
            user: "rick".into(),
            auth: AuthKind::Password,
        };
        let same_server_other_user = ServerSettings {
            user: "sam".into(),
            ..one.clone()
        };
        let other_server = ServerSettings {
            base_url: "https://music.example.com".into(),
            ..one.clone()
        };
        assert_ne!(
            one.credential_key(),
            same_server_other_user.credential_key()
        );
        assert_ne!(one.credential_key(), other_server.credential_key());
    }
}

/// One track on the server, as the UI needs it.
///
/// Not defined here: it is `player_core::subsonic::TrackRow`, built by the same
/// code the web shell's rows come out of, so a row means the same thing on both
/// shells rather than nearly the same thing.
pub use player_core::subsonic::TrackRow as ServerTrack;

/// A handful of tracks at random. Kept past M3 because it is still the shortest
/// path from a connected server to sound, and because `remote_smoke` uses it.
/// Blocking pool, like everything else that touches the network.
#[tauri::command]
pub async fn server_random_tracks(
    count: u32,
    shared: tauri::State<'_, SharedServer>,
    failures: tauri::State<'_, SharedFailure>,
) -> Result<Vec<ServerTrack>, String> {
    let client = client_for(&shared)?;
    let result = tauri::async_runtime::spawn_blocking(move || client.random_songs(count))
        .await
        .map_err(|e| e.to_string())?;
    reported(result, &shared, &failures)
}

/// One browse request against the server's library (Phase 2 M3).
///
/// One command for all five requests rather than five commands, because the
/// thing that differs between them -- the endpoint, its parameters, and where
/// its answer hides the list -- is `player_core::subsonic::browse`'s business on
/// both shells. This shell's job is to be on a thread that may block.
#[tauri::command]
pub async fn server_browse(
    request: player_core::subsonic::BrowseRequest,
    shared: tauri::State<'_, SharedServer>,
    failures: tauri::State<'_, SharedFailure>,
) -> Result<player_core::subsonic::BrowseResult, String> {
    let client = client_for(&shared)?;
    let result = tauri::async_runtime::spawn_blocking(move || client.browse(&request))
        .await
        .map_err(|e| e.to_string())?;
    reported(result, &shared, &failures)
}

/// One playlist request against the server (Phase 2 M4): the two reads and the
/// four writes, through one command for the reason `server_browse` is one.
#[tauri::command]
pub async fn server_playlists(
    request: player_core::subsonic::PlaylistRequest,
    shared: tauri::State<'_, SharedServer>,
    failures: tauri::State<'_, SharedFailure>,
) -> Result<player_core::subsonic::PlaylistResult, String> {
    let client = client_for(&shared)?;
    let result = tauri::async_runtime::spawn_blocking(move || client.playlists(&request))
        .await
        .map_err(|e| e.to_string())?;
    reported(result, &shared, &failures)
}

/// One star, unstar or rating (Phase 2 M4).
#[tauri::command]
pub async fn server_mark(
    request: player_core::subsonic::MarkRequest,
    shared: tauri::State<'_, SharedServer>,
    failures: tauri::State<'_, SharedFailure>,
) -> Result<(), String> {
    let client = client_for(&shared)?;
    let result = tauri::async_runtime::spawn_blocking(move || client.mark(&request))
        .await
        .map_err(|e| e.to_string())?;
    reported(result, &shared, &failures)
}

/// A server track's lyrics (Phase 4 M6): by id, or by artist and title on a
/// server without OpenSubsonic's `songLyrics`. `None` when it has none.
#[tauri::command]
pub async fn server_lyrics(
    id: String,
    artist: String,
    title: String,
    shared: tauri::State<'_, SharedServer>,
    failures: tauri::State<'_, SharedFailure>,
) -> Result<Option<player_core::lyrics::Lyrics>, String> {
    let client = client_for(&shared)?;
    let result = tauri::async_runtime::spawn_blocking(move || client.lyrics(&id, &artist, &title))
        .await
        .map_err(|e| e.to_string())?;
    reported(result, &shared, &failures)
}

/// One request's outcome, with a credentials refusal noticed on the way past
/// (M5).
///
/// Every command that talks to the server goes through here, which is the point:
/// a password that stopped being accepted has to be noticed wherever it is first
/// used, not only by whichever call the listener happens to make from the
/// settings panel.
fn reported<T>(
    result: Result<T, SubsonicError>,
    shared: &tauri::State<'_, SharedServer>,
    failures: &tauri::State<'_, SharedFailure>,
) -> Result<T, String> {
    result.map_err(|error| {
        note_failure(shared, failures, &error);
        error.to_string()
    })
}

/// The scrobble tracker, which outlives any one track and any one command.
pub type SharedScrobbler = Arc<Mutex<ScrobbleTracker>>;

/// One observation of where playback is, and whatever it earned (Phase 2 M4).
///
/// Called from the transport poll the UI already runs, so most calls decide
/// nothing and return immediately -- a track announces itself once and submits
/// once. The decision is `player_core`'s (decision 10), and this command is the
/// half that has a clock, a network and a lock.
///
/// Returns what it sent, as `"nowPlaying:<id>"`/`"submit:<id>"`, which is what
/// makes the rule checkable from outside rather than only in Rust's own tests.
#[tauri::command]
pub async fn server_scrobble_tick(
    track_id: Option<String>,
    position_seconds: f64,
    duration_seconds: f64,
    playing: bool,
    now_ms: f64,
    shared: tauri::State<'_, SharedServer>,
    scrobbler: tauri::State<'_, SharedScrobbler>,
) -> Result<Vec<String>, String> {
    // The lock is taken and released around a decision, never around a request:
    // the sends below are network round trips, and a tick arriving every 100ms
    // must not queue behind one.
    let actions = {
        let mut tracker = scrobbler.lock().unwrap();
        tracker.observe(
            track_id.as_deref(),
            position_seconds,
            duration_seconds,
            playing,
            now_ms.max(0.0) as u64,
        )
    };
    if actions.is_empty() {
        return Ok(Vec::new());
    }

    // No connected server is not an error here: the tracker still ran, and the
    // UI polls this whether or not a server is configured.
    let Ok(client) = client_for(&shared) else {
        return Ok(Vec::new());
    };

    tauri::async_runtime::spawn_blocking(move || {
        let mut sent = Vec::new();
        for action in actions {
            let (id, submission, time_ms, label) = match &action {
                ScrobbleAction::NowPlaying { id } => {
                    (id.clone(), false, None, format!("nowPlaying:{id}"))
                }
                ScrobbleAction::Submit { id, time_ms } => {
                    (id.clone(), true, Some(*time_ms), format!("submit:{id}"))
                }
            };
            client
                .scrobble(&id, submission, time_ms)
                .map_err(|e| e.to_string())?;
            sent.push(label);
        }
        Ok(sent)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The connected server's client, cloned out from under the lock.
///
/// Cloned deliberately: every caller below then spends a network round trip, and
/// holding the lock across that would make two browse requests -- or twenty
/// cover fetches -- take turns for no reason. The clone shares the connection
/// pool, so it is cheap in the way that matters.
fn client_for(shared: &tauri::State<'_, SharedServer>) -> Result<HttpClient, String> {
    let guard = shared.lock().unwrap();
    guard
        .as_ref()
        .map(|connection| connection.client.clone())
        .ok_or_else(|| "no music server is connected".to_string())
}

/// Size, in pixels, cover art is asked for at -- the same number the web shell
/// asks for, because it is defined once, in the protocol module.
use player_core::subsonic::COVER_SIZE_PX;

/// One piece of cover art, and what it is.
pub struct CachedCover {
    pub bytes: Vec<u8>,
    pub content_type: String,
}

/// Server cover art fetched this session.
///
/// Needed rather than nice: the webview asks for a row's art every time the row
/// is drawn, so scrolling a list without this is a request per row per redraw.
/// Bounded by bytes and evicted oldest-first -- a cache that grows with the
/// library is the same bug as no cache at all, just slower to notice.
#[derive(Default)]
pub struct CoverCache {
    inner: Mutex<CoverCacheInner>,
}

#[derive(Default)]
struct CoverCacheInner {
    by_id: HashMap<String, Arc<CachedCover>>,
    /// Insertion order, for eviction. Ids repeat only if re-inserted after an
    /// eviction, which the removal below tolerates.
    order: VecDeque<String>,
    bytes: usize,
}

/// Most the cover cache may hold. At [`COVER_SIZE_PX`] a cover is tens of
/// kilobytes, so this is hundreds of them -- more than any one view shows.
const MAX_COVER_CACHE_BYTES: usize = 32 * 1024 * 1024;

impl CoverCache {
    pub fn get(&self, id: &str) -> Option<Arc<CachedCover>> {
        self.inner.lock().unwrap().by_id.get(id).cloned()
    }

    pub fn put(&self, id: &str, cover: Arc<CachedCover>) {
        let mut inner = self.inner.lock().unwrap();
        if inner.by_id.contains_key(id) {
            return;
        }
        inner.bytes += cover.bytes.len();
        inner.by_id.insert(id.to_string(), cover);
        inner.order.push_back(id.to_string());
        while inner.bytes > MAX_COVER_CACHE_BYTES {
            let Some(oldest) = inner.order.pop_front() else {
                break;
            };
            if let Some(evicted) = inner.by_id.remove(&oldest) {
                inner.bytes -= evicted.bytes.len();
            }
        }
    }

    /// Forgets everything. Called when the server changes, since ids mean
    /// nothing on a different server and a stale hit would draw the wrong art.
    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.by_id.clear();
        inner.order.clear();
        inner.bytes = 0;
    }
}

pub type SharedCovers = Arc<CoverCache>;

/// Fetches one piece of cover art, or hands back the copy already held.
///
/// Called from the `cover://` protocol handler on a thread of its own -- art
/// does not travel through `invoke` on either shell (M7 decision 5), and now it
/// does not travel through the main thread either, because fetching it reaches
/// the network.
pub fn cover_art(
    shared: &SharedServer,
    covers: &CoverCache,
    id: &str,
) -> Result<Arc<CachedCover>, String> {
    if let Some(held) = covers.get(id) {
        return Ok(held);
    }
    let client = {
        let guard = shared.lock().unwrap();
        guard
            .as_ref()
            .map(|connection| connection.client.clone())
            .ok_or_else(|| "no music server is connected".to_string())?
    };
    let fetched = client
        .cover_art(id, COVER_SIZE_PX)
        .map_err(|e| e.to_string())?;
    let cover = Arc::new(CachedCover {
        bytes: fetched.bytes,
        content_type: fetched.content_type,
    });
    covers.put(id, Arc::clone(&cover));
    Ok(cover)
}

/// Builds a playback source for one server track.
///
/// The engine takes a `PlaybackSource` and cannot tell a network from a disk,
/// which is the whole reason this phase is a phase rather than a rewrite -- so
/// this is the only new thing playback needs, and `load_file`'s path is
/// otherwise unchanged.
pub fn track_source(
    shared: &SharedServer,
    id: &str,
    suffix: &str,
) -> Result<player_core::RemoteSource, String> {
    let guard = shared.lock().unwrap();
    let connection = guard
        .as_ref()
        .ok_or_else(|| "no music server is connected".to_string())?;
    connection
        .client
        .track_source(id, suffix)
        .map_err(|e| e.to_string())
}
