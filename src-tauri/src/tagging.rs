//! Tag editing on the desktop shell (Phase 4 M8): writes library files' tags
//! with `player_core::tagwrite`, then re-reads their rows so the library shows
//! what is now in the files.

use player_core::tagwrite::{write_file, TagChanges};
use serde::{Deserialize, Serialize};

use crate::SharedLibrary;

/// One file's changes, by library row.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagEdit {
    pub id: String,
    pub changes: TagChanges,
}

/// What happened to one file: `error` is `None` when it was written.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagOutcome {
    pub id: String,
    pub error: Option<String>,
}

/// Writes every edit, one file at a time, and answers for each. A file that
/// fails (read-only, moved, an unsupported format) does not stop the others --
/// an album where one track is locked should still get the other eleven.
///
/// `cover_url` is a front cover to embed in every file (M8b), fetched once.
#[tauri::command]
pub async fn write_tags(
    edits: Vec<TagEdit>,
    cover_url: Option<String>,
    library: tauri::State<'_, SharedLibrary>,
) -> Result<Vec<TagOutcome>, String> {
    let library = std::sync::Arc::clone(library.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let cover = match cover_url {
            Some(url) => Some(crate::musicbrainz::fetch_cover(&url)?),
            None => None,
        };
        let mut outcomes = Vec::with_capacity(edits.len());
        for edit in edits {
            // The library's lock is held only to look the path up and to
            // update the row -- never across the file write, which a large
            // FLAC makes slow enough to stall everything else that reads rows.
            let path = library.lock().unwrap().path_of(&edit.id);
            let error = match path {
                None => Some("this track is no longer in the library".to_string()),
                Some(path) => write_file(&path, &edit.changes, cover.as_ref())
                    .err()
                    .map(|e| e.to_string()),
            };
            if error.is_none() {
                if let Err(e) = library.lock().unwrap().reread(&edit.id) {
                    log::warn!("tags written but the row could not be re-read: {e}");
                }
            }
            outcomes.push(TagOutcome { id: edit.id, error });
        }
        if let Err(e) = library.lock().unwrap().save() {
            log::warn!("could not save the library after tagging: {e}");
        }
        Ok::<_, String>(outcomes)
    })
    .await
    .map_err(|e| e.to_string())?
}
