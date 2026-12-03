//! The OS media session (Phase 4 M1): Windows' SMTC, macOS Now Playing, Linux MPRIS.
//!
//! One `souvlaki` session, created once in `setup` against the main window. The OS
//! drives it from the media flyout, the lock screen and the keyboard's media keys --
//! every one of those platforms routes the keys to this same session, which is why no
//! global shortcut is registered for them (tasks/phase-4.md decision 2).
//!
//! Control flows one way each: what the OS asks for is emitted to the frontend as a
//! `media-control` event, because the frontend owns the queue (decision 3), and what is
//! playing comes back in through two commands, `media_now_playing` and
//! `media_playback`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};
use tauri::{AppHandle, Emitter, Manager};

use crate::servers;

/// The event the frontend listens for.
pub const CONTROL_EVENT: &str = "media-control";

/// How far a bare "seek forward/back" moves, when the OS does not say. Windows sends
/// these for the flyout's fast-forward and rewind buttons.
const SEEK_STEP_SECONDS: f64 = 10.0;

/// What the OS asked for, in the frontend's terms.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum Control {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,
    /// Move by this many seconds, negative for backwards.
    SeekBy {
        seconds: f64,
    },
    /// Go to this position, in seconds.
    SeekTo {
        seconds: f64,
    },
}

impl Control {
    /// The OS's event in the frontend's terms, or nothing for the ones this player has
    /// no use for (volume, shuffle, opening a URI, raising or quitting the window).
    fn from_event(event: MediaControlEvent) -> Option<Self> {
        Some(match event {
            MediaControlEvent::Play => Control::Play,
            MediaControlEvent::Pause => Control::Pause,
            MediaControlEvent::Toggle => Control::Toggle,
            MediaControlEvent::Next => Control::Next,
            MediaControlEvent::Previous => Control::Previous,
            MediaControlEvent::Stop => Control::Stop,
            MediaControlEvent::Seek(direction) => Control::SeekBy {
                seconds: signed(direction, SEEK_STEP_SECONDS),
            },
            MediaControlEvent::SeekBy(direction, by) => Control::SeekBy {
                seconds: signed(direction, by.as_secs_f64()),
            },
            MediaControlEvent::SetPosition(MediaPosition(at)) => Control::SeekTo {
                seconds: at.as_secs_f64(),
            },
            _ => return None,
        })
    }
}

fn signed(direction: SeekDirection, seconds: f64) -> f64 {
    match direction {
        SeekDirection::Forward => seconds,
        SeekDirection::Backward => -seconds,
    }
}

/// Where a track's cover art lives, as the frontend knows it: a library row's cover id
/// or a server's cover-art id. Resolved to a file here (decision 4).
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "camelCase")]
pub enum CoverRef {
    Library(String),
    Server(String),
}

/// The track now playing, as the OS should show it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NowPlaying {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration: f64,
    pub cover: Option<CoverRef>,
}

/// The managed session. No `updates` where the OS refused one; the player then simply
/// has no OS integration, which is not a reason to fail to start.
///
/// The controls themselves live on a thread of their own and are reached only through
/// `updates`, so no caller ever waits for them. That is the point: a souvlaki call can
/// wait on the main thread (opening a cover file, the SMTC's own updates), and when the
/// controls sat behind a mutex the main thread took for every playback push, a worker
/// holding that mutex through such a call and the main thread waiting on it froze the
/// app with the audio still playing.
#[derive(Default)]
pub struct MediaSession {
    updates: Option<Mutex<Sender<Update>>>,
    /// Bumped by every now-playing call, so a slow one (a server cover is fetched
    /// first) that finishes after a newer one is dropped instead of showing the wrong
    /// track.
    generation: Arc<AtomicU64>,
    /// The cover file currently shown, so a server cover written for one track can be
    /// removed when the next one replaces it.
    server_cover: Mutex<Option<PathBuf>>,
}

/// What the session's thread is asked to show.
enum Update {
    Metadata {
        generation: u64,
        title: String,
        artist: String,
        album: String,
        cover_url: Option<String>,
        duration: Option<Duration>,
    },
    Stopped {
        generation: u64,
    },
    Playback(MediaPlayback),
}

impl MediaSession {
    fn send(&self, update: Update) {
        if let Some(updates) = &self.updates {
            // A failed send means the session's thread is gone, i.e. the app is closing.
            let _ = updates.lock().unwrap().send(update);
        }
    }
}

/// Creates the session and starts forwarding the OS's requests to the frontend.
/// Called once, from `setup`, on the main thread -- the controls are created there,
/// against the main window, and then handed to the session's own thread.
pub fn start(app: &AppHandle) -> MediaSession {
    let controls = match create(app) {
        Ok(controls) => controls,
        Err(e) => {
            eprintln!("no OS media session: {e}");
            return MediaSession::default();
        }
    };
    let (sender, receiver) = channel::<Update>();
    let generation = Arc::new(AtomicU64::new(0));
    let latest = Arc::clone(&generation);
    let spawned = std::thread::Builder::new()
        .name("media-session".into())
        .spawn(move || {
            let mut controls = controls;
            for update in receiver {
                let current = latest.load(Ordering::Acquire);
                let result = match update {
                    Update::Metadata { generation, .. } | Update::Stopped { generation }
                        if generation != current =>
                    {
                        continue
                    }
                    Update::Metadata {
                        title,
                        artist,
                        album,
                        cover_url,
                        duration,
                        ..
                    } => controls.set_metadata(MediaMetadata {
                        title: Some(&title),
                        artist: Some(&artist),
                        album: Some(&album),
                        cover_url: cover_url.as_deref(),
                        duration,
                    }),
                    Update::Stopped { .. } => controls.set_playback(MediaPlayback::Stopped),
                    Update::Playback(playback) => controls.set_playback(playback),
                };
                if let Err(e) = result {
                    eprintln!("OS media session: {e:?}");
                }
            }
        });
    match spawned {
        Ok(_) => MediaSession {
            updates: Some(Mutex::new(sender)),
            generation,
            server_cover: Mutex::new(None),
        },
        Err(e) => {
            eprintln!("no OS media session thread: {e}");
            MediaSession::default()
        }
    }
}

fn create(app: &AppHandle) -> Result<MediaControls, String> {
    #[cfg(target_os = "windows")]
    let hwnd = {
        let window = app
            .get_webview_window("main")
            .ok_or("the main window does not exist yet")?;
        Some(window.hwnd().map_err(|e| e.to_string())?.0)
    };
    #[cfg(not(target_os = "windows"))]
    let hwnd = None;

    let config = PlatformConfig {
        display_name: "Latent Player",
        dbus_name: "latentplayer",
        hwnd,
    };
    let mut controls = MediaControls::new(config).map_err(|e| format!("{e:?}"))?;
    let handle = app.clone();
    controls
        .attach(move |event| {
            if let Some(control) = Control::from_event(event) {
                // A failed emit means the window is gone, i.e. the app is closing.
                let _ = handle.emit(CONTROL_EVENT, control);
            }
        })
        .map_err(|e| format!("{e:?}"))?;
    controls
        .set_playback(MediaPlayback::Stopped)
        .map_err(|e| format!("{e:?}"))?;
    Ok(controls)
}

/// Tells the OS which track is playing. Asynchronous so that it never runs on the main
/// thread: setting a cover on Windows waits on a file being opened, and fetching a
/// server cover waits on the network.
#[tauri::command]
pub async fn media_now_playing(app: AppHandle, track: Option<NowPlaying>) -> Result<(), String> {
    let generation = app
        .state::<MediaSession>()
        .generation
        .fetch_add(1, Ordering::AcqRel)
        + 1;
    tauri::async_runtime::spawn_blocking(move || now_playing(&app, track, generation))
        .await
        .map_err(|e| e.to_string())
}

fn now_playing(app: &AppHandle, track: Option<NowPlaying>, generation: u64) {
    // The tray's tooltip names the same track (Phase 4 M5 decision 34).
    if let Some(tray) = app.try_state::<crate::tray::Tray>() {
        tray.set_track(
            track.as_ref().map(|t| t.title.as_str()),
            track.as_ref().and_then(|t| t.artist.as_deref()),
        );
    }
    let session = app.state::<MediaSession>();
    let Some(track) = track else {
        session.send(Update::Stopped { generation });
        return;
    };

    let cover = track
        .cover
        .as_ref()
        .and_then(|cover| cover_file(app, &session, cover));
    session.send(Update::Metadata {
        generation,
        title: track.title,
        // Always set: souvlaki leaves a field alone when given `None`, so a track
        // without an artist would otherwise show the previous track's.
        artist: track.artist.unwrap_or_default(),
        album: track.album.unwrap_or_default(),
        cover_url: cover.as_deref().map(file_url),
        duration: duration(track.duration),
    });
}

/// Tells the OS whether the player is playing and where it is. Pushed on every change
/// of state and once a second while playing (decision 5). Runs on the main thread and
/// waits for nothing: the change is handed to the session's thread.
#[tauri::command]
pub fn media_playback(app: AppHandle, playing: bool, position: f64) -> Result<(), String> {
    if let Some(tray) = app.try_state::<crate::tray::Tray>() {
        tray.set_playing(playing);
    }
    let progress = Some(MediaPosition(duration(position).unwrap_or_default()));
    let playback = if playing {
        MediaPlayback::Playing { progress }
    } else {
        MediaPlayback::Paused { progress }
    };
    app.state::<MediaSession>().send(Update::Playback(playback));
    Ok(())
}

fn duration(seconds: f64) -> Option<Duration> {
    (seconds.is_finite() && seconds > 0.0).then(|| Duration::from_secs_f64(seconds))
}

/// The cover as a file the OS can open, or `None` when there is none to be had. Art is
/// decoration: any failure here leaves the OS showing no picture, never an error.
fn cover_file(app: &AppHandle, session: &MediaSession, cover: &CoverRef) -> Option<PathBuf> {
    match cover {
        CoverRef::Library(id) => {
            let library = app.try_state::<crate::SharedLibrary>()?;
            let guard = library.lock().unwrap();
            // Only a cover this app wrote, the same check the `cover://` handler makes.
            let known = guard
                .tracks()
                .iter()
                .any(|track| track.cover_id.as_deref() == Some(id.as_str()));
            let path = guard.cover_path(id);
            (known && path.is_file()).then_some(path)
        }
        CoverRef::Server(id) => {
            let server = app.try_state::<servers::SharedServer>()?;
            let covers = app.try_state::<servers::SharedCovers>()?;
            let art = servers::cover_art(&server, &covers, id).ok()?;
            let dir = app.path().app_cache_dir().ok()?.join("now-playing");
            std::fs::create_dir_all(&dir).ok()?;
            let path = dir.join(safe_file_name(id));
            std::fs::write(&path, &art.bytes).ok()?;
            let previous = session.server_cover.lock().unwrap().replace(path.clone());
            if let Some(previous) = previous.filter(|p| p != &path) {
                let _ = std::fs::remove_file(previous);
            }
            Some(path)
        }
    }
}

/// A server's id as a file name: anything outside `[A-Za-z0-9_-]` becomes `_`.
fn safe_file_name(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `file://` plus the path, which is the form souvlaki opens itself on Windows and the
/// form MPRIS and macOS expect.
fn file_url(path: &Path) -> String {
    format!("file://{}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_os_requests_become_the_frontends_actions() {
        assert_eq!(
            Control::from_event(MediaControlEvent::Toggle),
            Some(Control::Toggle)
        );
        assert_eq!(
            Control::from_event(MediaControlEvent::Seek(SeekDirection::Backward)),
            Some(Control::SeekBy {
                seconds: -SEEK_STEP_SECONDS
            })
        );
        assert_eq!(
            Control::from_event(MediaControlEvent::SetPosition(MediaPosition(
                Duration::from_millis(61_500)
            ))),
            Some(Control::SeekTo { seconds: 61.5 })
        );
        assert_eq!(Control::from_event(MediaControlEvent::SetVolume(0.5)), None);
    }

    #[test]
    fn controls_serialise_as_the_frontend_reads_them() {
        let json = serde_json::to_string(&Control::SeekBy { seconds: 10.0 }).unwrap();
        assert_eq!(json, r#"{"action":"seekBy","seconds":10.0}"#);
        assert_eq!(
            serde_json::to_string(&Control::Next).unwrap(),
            r#"{"action":"next"}"#
        );
    }

    #[test]
    fn a_cover_reference_reads_both_kinds() {
        let library: CoverRef = serde_json::from_str(r#"{"kind":"library","id":"ab12"}"#).unwrap();
        assert!(matches!(library, CoverRef::Library(id) if id == "ab12"));
        let server: CoverRef = serde_json::from_str(r#"{"kind":"server","id":"al-7"}"#).unwrap();
        assert!(matches!(server, CoverRef::Server(id) if id == "al-7"));
    }

    #[test]
    fn a_server_id_cannot_name_a_path() {
        assert_eq!(safe_file_name("../../etc/passwd"), "______etc_passwd");
        assert_eq!(safe_file_name("al-123_x"), "al-123_x");
    }

    #[test]
    fn no_duration_for_nothing_loaded() {
        assert_eq!(duration(0.0), None);
        assert_eq!(duration(f64::NAN), None);
        assert_eq!(duration(2.5), Some(Duration::from_millis(2500)));
    }
}
