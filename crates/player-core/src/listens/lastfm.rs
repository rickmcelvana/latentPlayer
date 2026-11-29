//! Last.fm's API (Phase 4 M4b): signing, what to send, and how to read the answer.
//!
//! Every call goes to one endpoint with a `method` parameter. The ones that touch
//! an account are **signed**: every parameter except `format` and `callback`,
//! sorted by name, concatenated as name then value, the application's shared
//! secret appended, and the MD5 of that sent as `api_sig`. Reads are GETs with a
//! query string; writes are POSTs with the same parameters as a form body.
//!
//! Sign-in is the desktop flow on both shells (tasks/phase-4.md decision 33):
//! `auth.getToken`, the listener approves that token on last.fm in a browser, and
//! `auth.getSession` -- polled until they have -- returns a session key that does
//! not expire. Nothing needs a callback URL.
//!
//! Errors arrive as JSON `{"error": code, "message": ...}`, usually with HTTP 403,
//! so the code decides what kind of failure it is rather than the status.

use md5::{Digest, Md5};
use serde_json::Value;

use super::{Listen, ListenError};

pub const API_ROOT: &str = "https://ws.audioscrobbler.com/2.0/";
/// Where the listener approves a token.
pub const AUTH_PAGE: &str = "https://www.last.fm/api/auth/";
/// Plays per `track.scrobble`, Last.fm's own limit.
pub const BATCH: usize = 50;

/// The application's key and shared secret, from the build (decision 33).
#[derive(Clone, Debug)]
pub struct AppKey {
    pub api_key: String,
    pub secret: String,
}

impl AppKey {
    /// A key, when both halves are present and non-empty -- a build without them
    /// does not offer Last.fm at all.
    pub fn from_parts(api_key: Option<&str>, secret: Option<&str>) -> Option<Self> {
        let api_key = api_key.map(str::trim).filter(|s| !s.is_empty())?;
        let secret = secret.map(str::trim).filter(|s| !s.is_empty())?;
        Some(Self {
            api_key: api_key.to_string(),
            secret: secret.to_string(),
        })
    }
}

/// A signed-in account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub user: String,
    /// The session key: what every write is signed with. Does not expire.
    pub key: String,
}

pub type Params = Vec<(String, String)>;

/// `api_sig` for `params`: Last.fm's signature, over everything but `format` and
/// `callback`, sorted by name.
pub fn sign(params: &[(String, String)], secret: &str) -> String {
    let mut sorted: Vec<&(String, String)> = params
        .iter()
        .filter(|(name, _)| name != "format" && name != "callback")
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Md5::new();
    for (name, value) in sorted {
        hasher.update(name.as_bytes());
        hasher.update(value.as_bytes());
    }
    hasher.update(secret.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `params` with the method, the key, the signature and `format=json` added.
fn signed(method: &str, mut params: Params, key: &AppKey) -> Params {
    params.push(("method".into(), method.into()));
    params.push(("api_key".into(), key.api_key.clone()));
    let sig = sign(&params, &key.secret);
    params.push(("api_sig".into(), sig));
    params.push(("format".into(), "json".into()));
    params
}

/// `auth.getToken`, as a GET.
pub fn get_token_params(key: &AppKey) -> Params {
    signed("auth.getToken", Vec::new(), key)
}

/// The page where the listener approves `token`.
pub fn auth_url(key: &AppKey, token: &str) -> String {
    format!(
        "{AUTH_PAGE}?api_key={}&token={}",
        encode(&key.api_key),
        encode(token)
    )
}

/// `auth.getSession` for an approved token, as a GET.
pub fn get_session_params(key: &AppKey, token: &str) -> Params {
    signed("auth.getSession", vec![("token".into(), token.into())], key)
}

/// `track.updateNowPlaying`, as a POST.
pub fn now_playing_params(key: &AppKey, session_key: &str, listen: &Listen) -> Params {
    let mut params = vec![
        ("sk".to_string(), session_key.to_string()),
        ("artist".to_string(), listen.artist.clone()),
        ("track".to_string(), listen.track.clone()),
    ];
    if let Some(album) = &listen.album {
        params.push(("album".into(), album.clone()));
    }
    if let Some(seconds) = listen.duration_seconds {
        params.push(("duration".into(), seconds.to_string()));
    }
    signed("track.updateNowPlaying", params, key)
}

/// `track.scrobble` for up to [`BATCH`] plays, as a POST, each play's fields
/// indexed `[0]`, `[1]`...
pub fn scrobble_params(key: &AppKey, session_key: &str, listens: &[Listen]) -> Params {
    let mut params = vec![("sk".to_string(), session_key.to_string())];
    for (i, listen) in listens.iter().take(BATCH).enumerate() {
        params.push((format!("artist[{i}]"), listen.artist.clone()));
        params.push((format!("track[{i}]"), listen.track.clone()));
        params.push((format!("timestamp[{i}]"), listen.listened_at.to_string()));
        if let Some(album) = &listen.album {
            params.push((format!("album[{i}]"), album.clone()));
        }
        if let Some(seconds) = listen.duration_seconds {
            params.push((format!("duration[{i}]"), seconds.to_string()));
        }
    }
    signed("track.scrobble", params, key)
}

/// Parameters as a query string or a form body -- the same encoding for both.
pub fn encode_params(params: &[(String, String)]) -> String {
    params
        .iter()
        .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Percent-encodes everything but RFC 3986's unreserved characters.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for byte in s.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Reads `auth.getToken`'s answer.
pub fn parse_token(status: u16, body: &str) -> Result<String, ListenError> {
    let value = read(status, body)?;
    value
        .get("token")
        .and_then(Value::as_str)
        .map(String::from)
        .ok_or_else(|| ListenError::Malformed(format!("no token in: {body}")))
}

/// Reads `auth.getSession`'s answer: the session, or `None` while the listener
/// has not yet approved the token (error 14) -- the answer a poll expects most
/// of the time, and not a failure.
pub fn parse_session(status: u16, body: &str) -> Result<Option<Session>, ListenError> {
    let value = match read(status, body) {
        Ok(value) => value,
        Err(ListenError::Service { code: 14, .. }) => return Ok(None),
        Err(e) => return Err(e),
    };
    let session = value
        .get("session")
        .ok_or_else(|| ListenError::Malformed(format!("no session in: {body}")))?;
    let field = |name: &str| {
        session
            .get(name)
            .and_then(Value::as_str)
            .map(String::from)
            .ok_or_else(|| ListenError::Malformed(format!("no session {name} in: {body}")))
    };
    Ok(Some(Session {
        user: field("name")?,
        key: field("key")?,
    }))
}

/// Reads `track.scrobble` or `track.updateNowPlaying`'s answer. A play Last.fm
/// *ignores* -- too old, or filtered -- is still a delivered request, so it is
/// success here: sending it again would be ignored again.
pub fn parse_write(status: u16, body: &str) -> Result<(), ListenError> {
    read(status, body).map(|_| ())
}

/// Error codes, by what to do about them.
fn error(code: u64, message: String) -> ListenError {
    match code {
        // Invalid session key / authentication failed / token expired: sign in
        // again.
        4 | 9 | 15 => ListenError::Credentials(message),
        // Service offline, temporarily unavailable, rate limited, operation
        // failed ("most likely the backend service failed. Please try again").
        8 | 11 | 16 | 29 => ListenError::Service {
            code: code as u32,
            message,
            transient: true,
        },
        _ => ListenError::Service {
            code: code as u32,
            message,
            transient: false,
        },
    }
}

fn read(status: u16, body: &str) -> Result<Value, ListenError> {
    let value: Option<Value> = serde_json::from_str(body).ok();
    if let Some(code) = value
        .as_ref()
        .and_then(|v| v.get("error"))
        .and_then(Value::as_u64)
    {
        let message = value
            .as_ref()
            .and_then(|v| v.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("no message")
            .to_string();
        return Err(error(code, message));
    }
    match (status, value) {
        (200..=299, Some(value)) => Ok(value),
        // Not the API's JSON at all: a bot check or a proxy in the way.
        (status, None) => Err(super::listenbrainz::not_the_api(status)),
        (status, Some(_)) => Err(ListenError::Http {
            status,
            message: body.chars().take(200).collect(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> AppKey {
        AppKey::from_parts(Some("xxxxxxxx"), Some("ilovecher")).unwrap()
    }

    fn param<'a>(params: &'a Params, name: &str) -> Option<&'a str> {
        params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn the_signature_matches_an_independent_md5() {
        // Expected values computed with Python's hashlib, not with this code.
        let params = get_session_params(&key(), "yyyyyy");
        assert_eq!(
            param(&params, "api_sig"),
            Some("1333ebf6f7dec747486b6ce965cca66b")
        );
        assert_eq!(
            param(&params, "format"),
            Some("json"),
            "sent, but not signed"
        );

        let listen = Listen {
            artist: "Sigur R\u{f3}s".into(),
            track: "Hopp\u{ed}polla".into(),
            album: None,
            duration_seconds: None,
            listened_at: 1_700_000_000,
        };
        let k = AppKey::from_parts(Some("k"), Some("secret")).unwrap();
        let params = scrobble_params(&k, "s", &[listen]);
        assert_eq!(
            param(&params, "api_sig"),
            Some("64f8361b64ca49e912c98f8142784d52"),
            "UTF-8 bytes, sorted by name, indexed fields"
        );
    }

    #[test]
    fn a_batch_indexes_each_play_and_stops_at_fifty() {
        let listens: Vec<Listen> = (0..60)
            .map(|i| Listen::new(Some("A"), Some("T"), Some("Al"), 200.0, 1000 + i).unwrap())
            .collect();
        let params = scrobble_params(&key(), "sk", &listens);
        assert_eq!(param(&params, "timestamp[0]"), Some("1000"));
        assert_eq!(param(&params, "timestamp[49]"), Some("1049"));
        assert_eq!(param(&params, "timestamp[50]"), None);
        assert_eq!(param(&params, "album[3]"), Some("Al"));
        assert_eq!(param(&params, "duration[3]"), Some("200"));
        assert_eq!(param(&params, "method"), Some("track.scrobble"));
    }

    #[test]
    fn now_playing_leaves_out_what_is_unknown() {
        let listen = Listen::new(Some("A"), Some("T"), None, 0.0, 1).unwrap();
        let params = now_playing_params(&key(), "sk", &listen);
        assert_eq!(param(&params, "album"), None);
        assert_eq!(param(&params, "duration"), None);
        assert_eq!(param(&params, "timestamp"), None);
        assert_eq!(param(&params, "sk"), Some("sk"));
    }

    #[test]
    fn parameters_are_percent_encoded() {
        let params = vec![
            ("artist[0]".to_string(), "AC/DC & Friends".to_string()),
            ("track[0]".to_string(), "Hopp\u{ed}polla".to_string()),
        ];
        assert_eq!(
            encode_params(&params),
            "artist%5B0%5D=AC%2FDC%20%26%20Friends&track%5B0%5D=Hopp%C3%ADpolla"
        );
        assert_eq!(
            auth_url(&key(), "t k"),
            "https://www.last.fm/api/auth/?api_key=xxxxxxxx&token=t%20k"
        );
    }

    #[test]
    fn a_session_arrives_once_the_token_is_approved() {
        let waiting = r#"{"message":"This token has not been authorized","error":14}"#;
        assert_eq!(parse_session(403, waiting), Ok(None));
        let ok = r#"{"session":{"subscriber":0,"name":"rick","key":"d580d57f32848f5dcf574d1ce18d78b2"}}"#;
        assert_eq!(
            parse_session(200, ok).unwrap(),
            Some(Session {
                user: "rick".into(),
                key: "d580d57f32848f5dcf574d1ce18d78b2".into()
            })
        );
        let expired =
            r#"{"message":"Unauthorized Token - This token has not been issued","error":15}"#;
        assert_eq!(
            parse_session(403, expired).unwrap_err().kind(),
            "credentials"
        );
    }

    #[test]
    fn errors_are_read_by_code_not_status() {
        // The real answer to a request with no valid key, taken from the service.
        let bad_key = r#"{"message":"Invalid API key - You must be granted a valid key by last.fm","error":10}"#;
        let e = parse_token(403, bad_key).unwrap_err();
        assert_eq!(e.kind(), "service");
        assert!(!e.is_transient());
        let session = r#"{"message":"Invalid session key - Please re-authenticate","error":9}"#;
        assert_eq!(parse_write(403, session).unwrap_err().kind(), "credentials");
        let busy = r#"{"message":"Rate Limit Exceeded","error":29}"#;
        assert!(parse_write(429, busy).unwrap_err().is_transient());
        assert!(parse_write(502, "<html>bad gateway</html>")
            .unwrap_err()
            .is_transient());
        assert_eq!(parse_token(200, r#"{"token":"abc"}"#).unwrap(), "abc");
    }

    #[test]
    fn an_ignored_play_is_still_delivered() {
        let ignored = r##"{"scrobbles":{"scrobble":{"ignoredMessage":{"code":"1","#text":"Artist was ignored"}},"@attr":{"ignored":1,"accepted":0}}}"##;
        assert_eq!(parse_write(200, ignored), Ok(()));
    }

    #[test]
    fn a_build_without_both_halves_has_no_key() {
        assert!(AppKey::from_parts(Some("k"), None).is_none());
        assert!(AppKey::from_parts(Some(" "), Some("s")).is_none());
        assert!(AppKey::from_parts(None, Some("s")).is_none());
    }
}
