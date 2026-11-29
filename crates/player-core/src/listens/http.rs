//! The desktop shell's transport for the listening services (Phase 4 M4): ureq,
//! verifying against the platform's trust store like the Subsonic client. The
//! web shell sends the same bodies with `fetch`.

use std::time::Duration;

use super::lastfm::{self, AppKey, Session};
use super::listenbrainz::{self, ListenType};
use super::{Listen, ListenError};
use crate::subsonic::http::platform_tls;

/// What the desktop client calls itself. MetaBrainz asks API clients to say who
/// they are; the default `ureq/x.y` reads like a scraper.
const USER_AGENT: &str = concat!("LatentPlayer/", env!("CARGO_PKG_VERSION"));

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
            .user_agent(USER_AGENT)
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

/// A Last.fm client for this build's application key (M4b).
#[derive(Clone)]
pub struct LastFmClient {
    agent: ureq::Agent,
    root: String,
    key: AppKey,
}

impl LastFmClient {
    pub fn new(key: AppKey) -> Self {
        Self::with_root(lastfm::API_ROOT, key)
    }

    /// A client for the endpoint at `root` -- a fake one, in the tests.
    pub fn with_root(root: &str, key: AppKey) -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .tls_config(platform_tls())
            .timeout_global(Some(TIMEOUT))
            .user_agent(USER_AGENT)
            .build();
        Self {
            agent: config.into(),
            root: root.to_string(),
            key,
        }
    }

    /// Step one of signing in: a token for the listener to approve, and the
    /// page where they approve it.
    pub fn begin(&self) -> Result<(String, String), ListenError> {
        let (status, body) = self.get(lastfm::get_token_params(&self.key))?;
        let token = lastfm::parse_token(status, &body)?;
        let url = lastfm::auth_url(&self.key, &token);
        Ok((token, url))
    }

    /// Step two, polled: the session once the listener has approved `token`,
    /// `None` until then.
    pub fn session(&self, token: &str) -> Result<Option<Session>, ListenError> {
        let (status, body) = self.get(lastfm::get_session_params(&self.key, token))?;
        lastfm::parse_session(status, &body)
    }

    pub fn now_playing(&self, session_key: &str, listen: &Listen) -> Result<(), ListenError> {
        let (status, body) =
            self.post(lastfm::now_playing_params(&self.key, session_key, listen))?;
        lastfm::parse_write(status, &body)
    }

    pub fn scrobble(&self, session_key: &str, listens: &[Listen]) -> Result<(), ListenError> {
        let (status, body) = self.post(lastfm::scrobble_params(&self.key, session_key, listens))?;
        lastfm::parse_write(status, &body)
    }

    fn get(&self, params: lastfm::Params) -> Result<(u16, String), ListenError> {
        let url = format!("{}?{}", self.root, lastfm::encode_params(&params));
        read(self.agent.get(&url).call())
    }

    fn post(&self, params: lastfm::Params) -> Result<(u16, String), ListenError> {
        read(
            self.agent
                .post(&self.root)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .send(lastfm::encode_params(&params)),
        )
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
