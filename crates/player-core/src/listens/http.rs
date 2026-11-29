//! The desktop shell's transport for the listening services (Phase 4 M4): ureq,
//! verifying against the platform's trust store like the Subsonic client. The
//! web shell sends the same bodies with `fetch`.

use std::time::Duration;

use super::listenbrainz::{self, ListenType};
use super::{Listen, ListenError};
use crate::subsonic::http::platform_tls;

/// How long one request may take. A scrobble is never urgent, and a stuck one
/// holds up the queue behind it.
const TIMEOUT: Duration = Duration::from_secs(15);

/// A ListenBrainz client for one user token.
#[derive(Clone)]
pub struct ListenBrainzClient {
    agent: ureq::Agent,
    root: String,
    token: String,
}

impl ListenBrainzClient {
    /// A client for the public instance.
    pub fn new(token: &str) -> Self {
        Self::with_root(listenbrainz::API_ROOT, token)
    }

    /// A client for the instance at `root` -- a fake one, in the tests.
    pub fn with_root(root: &str, token: &str) -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .tls_config(platform_tls())
            .timeout_global(Some(TIMEOUT))
            .build();
        Self {
            agent: config.into(),
            root: root.trim_end_matches('/').to_string(),
            token: token.trim().to_string(),
        }
    }

    /// The user the token belongs to, or why it is not accepted.
    pub fn validate(&self) -> Result<String, ListenError> {
        let response = self
            .agent
            .get(&format!("{}{}", self.root, listenbrainz::VALIDATE_PATH))
            .header("Authorization", &listenbrainz::auth_header(&self.token))
            .call();
        let (status, body) = read(response)?;
        listenbrainz::parse_validate(status, &body)
    }

    /// Sends plays, or a now-playing.
    pub fn submit(&self, kind: ListenType, listens: &[Listen]) -> Result<(), ListenError> {
        let response = self
            .agent
            .post(&format!("{}{}", self.root, listenbrainz::SUBMIT_PATH))
            .header("Authorization", &listenbrainz::auth_header(&self.token))
            .header("Content-Type", "application/json")
            .send(listenbrainz::submit_body(kind, listens));
        let (status, body) = read(response)?;
        listenbrainz::parse_submit(status, &body)
    }
}

fn read(
    response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<(u16, String), ListenError> {
    let mut response = response.map_err(|e| ListenError::Transport(e.to_string()))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|e| ListenError::Transport(e.to_string()))?;
    Ok((status, body))
}
