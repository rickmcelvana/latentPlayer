//! Lyrics on the desktop shell (Phase 4 M6): the local file's own (a `.lrc`
//! beside it, else its lyrics tag) and LRCLIB's. A server track's lyrics are
//! `servers::server_lyrics`, beside every other call to the server. Which source
//! wins is `app/src/lyrics.ts`, shared with the web shell; what each one means is
//! `player_core::lyrics`.

use std::path::{Path, PathBuf};

use player_core::lyrics::lrclib::{self, LrclibQuery};
use player_core::lyrics::{decode_text, parse_lrc, Lyrics};
use player_core::source::LocalFile;
use player_core::tags::read_tags;
use serde::Serialize;

/// What a local file offers: its lyrics if it has any, where they came from, and
/// the names an online lookup would need -- a file added straight from disk has
/// no library row to read them from.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalLyrics {
    pub lyrics: Option<Lyrics>,
    /// `"file"` for a `.lrc` beside the track, `"tags"` for its lyrics tag.
    pub source: Option<&'static str>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
}

/// `path`'s own lyrics.
#[tauri::command]
pub async fn local_lyrics(path: String) -> Result<LocalLyrics, String> {
    tauri::async_runtime::spawn_blocking(move || read_local(Path::new(&path)))
        .await
        .map_err(|e| e.to_string())
}

fn read_local(path: &Path) -> LocalLyrics {
    // Tags first only because the names come from there; a sidecar still wins.
    let tags = read_tags(&LocalFile::new(path)).ok();
    let mut found = LocalLyrics {
        title: tags.as_ref().and_then(|t| t.title.clone()),
        artist: tags.as_ref().and_then(|t| t.artist.clone()),
        album: tags.as_ref().and_then(|t| t.album.clone()),
        ..LocalLyrics::default()
    };
    if let Some(lyrics) = sidecar(path).and_then(|bytes| parse_lrc(&decode_text(&bytes))) {
        found.lyrics = Some(lyrics);
        found.source = Some("file");
    } else if let Some(lyrics) = tags
        .and_then(|t| t.lyrics)
        .and_then(|text| parse_lrc(&text))
    {
        found.lyrics = Some(lyrics);
        found.source = Some("tags");
    }
    found
}

/// The `.lrc` file beside `path` with the same stem, whatever the case of its
/// extension -- `Song.LRC` is as common as `Song.lrc`, and only one of the two
/// is found by asking for it on a case-sensitive filesystem.
fn sidecar(path: &Path) -> Option<Vec<u8>> {
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let dir: PathBuf = path.parent()?.to_path_buf();
    let exact = dir.join(format!("{stem}.lrc"));
    if let Ok(bytes) = std::fs::read(&exact) {
        return Some(bytes);
    }
    std::fs::read_dir(&dir).ok()?.flatten().find_map(|entry| {
        let candidate = entry.path();
        let matches = candidate
            .file_stem()
            .is_some_and(|s| s.to_string_lossy() == stem)
            && candidate
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lrc"));
        matches.then(|| std::fs::read(&candidate).ok()).flatten()
    })
}

/// LRCLIB's lyrics for `query` (opt-in: the frontend only calls this once the
/// listener has turned online lookups on). `None` when LRCLIB has no record.
#[tauri::command]
pub async fn lrclib_lyrics(query: LrclibQuery) -> Result<Option<Lyrics>, String> {
    if !query.is_askable() {
        return Ok(None);
    }
    tauri::async_runtime::spawn_blocking(move || {
        player_core::lyrics::http::lrclib_get(lrclib::API_ROOT, &query)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sidecar_is_found_whatever_the_case_of_its_extension() {
        let dir = std::env::temp_dir().join(format!("latent-lyrics-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let track = dir.join("Song.flac");
        std::fs::write(&track, b"not audio").unwrap();
        assert!(read_local(&track).lyrics.is_none());

        std::fs::write(dir.join("Song.LRC"), b"[00:01.00]hello").unwrap();
        let found = read_local(&track);
        assert_eq!(found.source, Some("file"));
        assert!(found.lyrics.unwrap().synced);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
