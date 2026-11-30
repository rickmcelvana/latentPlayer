//! MusicBrainz lookup on the desktop shell (Phase 4 M8b): the searches and the
//! release lookup over `player_core::musicbrainz::http`, and the two pure
//! steps -- matching files to a release, and the tags a recording gives -- that
//! the web shell runs through wasm instead.

use player_core::musicbrainz::{
    self, changes_for_recording, changes_for_track, match_files, FileFacts, RecordingMatch,
    Release, ReleaseSummary, API_ROOT,
};
use player_core::tagwrite::{NewCover, TagChanges};

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, musicbrainz::MusicBrainzError> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mb_search_recordings(
    title: String,
    artist: Option<String>,
    album: Option<String>,
) -> Result<Vec<RecordingMatch>, String> {
    let Some(url) =
        musicbrainz::recording_search_url(API_ROOT, &title, artist.as_deref(), album.as_deref())
    else {
        return Ok(Vec::new());
    };
    blocking(move || {
        let (status, body) = musicbrainz::http::get(&url)?;
        musicbrainz::parse_recording_search(status, &body)
    })
    .await
}

#[tauri::command]
pub async fn mb_search_releases(
    album: String,
    artist: Option<String>,
) -> Result<Vec<ReleaseSummary>, String> {
    let Some(url) = musicbrainz::release_search_url(API_ROOT, &album, artist.as_deref()) else {
        return Ok(Vec::new());
    };
    blocking(move || {
        let (status, body) = musicbrainz::http::get(&url)?;
        musicbrainz::parse_release_search(status, &body)
    })
    .await
}

#[tauri::command]
pub async fn mb_release(id: String) -> Result<Release, String> {
    let url = musicbrainz::release_url(API_ROOT, &id);
    blocking(move || {
        let (status, body) = musicbrainz::http::get(&url)?;
        musicbrainz::parse_release(status, &body)
    })
    .await
}

/// The tags `release` proposes for each file, matched by `match_files`: one
/// entry per file, `None` where no track fits it.
#[tauri::command]
pub fn mb_propose_album(files: Vec<FileFacts>, release: Release) -> Vec<Option<TagChanges>> {
    match_files(&files, &release)
        .into_iter()
        .map(|place| place.and_then(|(medium, track)| changes_for_track(&release, medium, track)))
        .collect()
}

/// The tags one recording on one of its releases gives a single file.
#[tauri::command]
pub fn mb_propose_track(recording: RecordingMatch, release: ReleaseSummary) -> TagChanges {
    changes_for_recording(&recording, &release)
}

/// A release's front cover, for `tagging::write_tags`. Only ever a Cover Art
/// Archive address: the URL comes from the frontend, and this must not become
/// a way to fetch anything at all.
pub fn fetch_cover(url: &str) -> Result<NewCover, String> {
    if !url.starts_with("https://coverartarchive.org/release/") {
        return Err("covers come from the Cover Art Archive only".into());
    }
    musicbrainz::http::get_cover(url).map_err(|e| e.to_string())
}
