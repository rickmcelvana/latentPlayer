//! The desktop shell's transport for LRCLIB (Phase 4 M6): ureq, verifying
//! against the platform's trust store like every other client here. The web
//! shell sends the same request with `fetch`.

use std::time::Duration;

use super::lrclib::{self, LrclibError, LrclibQuery};
use super::Lyrics;
use crate::subsonic::http::platform_tls;

/// A lookup is for the track playing now; past this it is not worth waiting.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Asks LRCLIB at `root` (normally [`lrclib::API_ROOT`]) for `query`'s lyrics.
pub fn lrclib_get(root: &str, query: &LrclibQuery) -> Result<Option<Lyrics>, LrclibError> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .tls_config(platform_tls())
        .timeout_global(Some(TIMEOUT))
        .user_agent(lrclib::USER_AGENT)
        .build()
        .into();
    let mut response = agent
        .get(&lrclib::get_url(root, query))
        .call()
        .map_err(|e| LrclibError::Transport(e.to_string()))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_vec()
        .map_err(|e| LrclibError::Transport(e.to_string()))?;
    lrclib::parse_get(status, &body)
}
