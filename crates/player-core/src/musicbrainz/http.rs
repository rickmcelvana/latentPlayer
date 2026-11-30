//! The desktop shell's transport for MusicBrainz and the Cover Art Archive
//! (Phase 4 M8b): ureq on the platform's trust store, named as MusicBrainz
//! asks, and never more than one request a second -- MusicBrainz's own limit,
//! which it enforces by refusing clients that ignore it.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{MusicBrainzError, MIN_INTERVAL_MS, USER_AGENT};
use crate::subsonic::http::platform_tls;
use crate::tagwrite::NewCover;

const TIMEOUT: Duration = Duration::from_secs(20);

/// When the last request went out, shared by every caller in the process.
static LAST: Mutex<Option<Instant>> = Mutex::new(None);

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .tls_config(platform_tls())
        .timeout_global(Some(TIMEOUT))
        .user_agent(USER_AGENT)
        .build()
        .into()
}

/// Waits out the rest of the second since the last request, then claims it.
fn throttle() {
    let mut last = LAST.lock().unwrap();
    if let Some(at) = *last {
        let wait = Duration::from_millis(MIN_INTERVAL_MS).saturating_sub(at.elapsed());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
    *last = Some(Instant::now());
}

/// GETs `url` from MusicBrainz: the status and the body, for a `parse_*`.
pub fn get(url: &str) -> Result<(u16, Vec<u8>), MusicBrainzError> {
    throttle();
    let mut response = agent()
        .get(url)
        .header("Accept", "application/json")
        .call()
        .map_err(|e| MusicBrainzError::Transport(e.to_string()))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_vec()
        .map_err(|e| MusicBrainzError::Transport(e.to_string()))?;
    Ok((status, body))
}

/// A cover image from the Cover Art Archive (which redirects to archive.org;
/// ureq follows). The Archive is not MusicBrainz's web service and has no
/// rate limit of its own, so this is not throttled.
pub fn get_cover(url: &str) -> Result<NewCover, MusicBrainzError> {
    let mut response = agent()
        .get(url)
        .call()
        .map_err(|e| MusicBrainzError::Transport(e.to_string()))?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(if status == 404 {
            MusicBrainzError::NotFound
        } else {
            MusicBrainzError::Http(status)
        });
    }
    let media_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let data = response
        .body_mut()
        .with_config()
        .limit(20 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| MusicBrainzError::Transport(e.to_string()))?;
    Ok(NewCover { data, media_type })
}
