//! ListenBrainz's API (Phase 4 M4a): what to send, and how to read the answer.
//!
//! Two endpoints are all a scrobbler needs. `POST /1/submit-listens` takes a JSON
//! body whose `listen_type` says what it is -- `playing_now` (one listen, no
//! timestamp), `single` (one play) or `import` (several, which is what a queue
//! flush is) -- and `GET /1/validate-token` says whether a user token is good and
//! whose it is. Both authenticate with `Authorization: Token <user token>`, the
//! token each listener copies from their own ListenBrainz settings page; there is
//! no application key and nothing to register.

use serde_json::{json, Value};

use super::{Listen, ListenError};

/// The public instance. Kept a parameter everywhere so a test can point the
/// client at a fake one, and a self-hosted instance could be supported later.
pub const API_ROOT: &str = "https://api.listenbrainz.org";
pub const SUBMIT_PATH: &str = "/1/submit-listens";
pub const VALIDATE_PATH: &str = "/1/validate-token";

/// Plays per `import` request. ListenBrainz allows far more; a hundred keeps a
/// request small enough that one bad network moment costs little.
pub const BATCH: usize = 100;

/// What this client calls itself in every listen's `additional_info`.
pub const CLIENT_NAME: &str = "Latent Player";

/// What kind of submission a body is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenType {
    PlayingNow,
    /// Plays: `single` for one, `import` for several -- chosen by the count.
    Plays,
}

/// The value of the `Authorization` header for `token`.
pub fn auth_header(token: &str) -> String {
    format!("Token {}", token.trim())
}

/// The JSON body for a submission. `PlayingNow` sends only the first listen and
/// leaves out its timestamp, as the API requires.
pub fn submit_body(kind: ListenType, listens: &[Listen]) -> String {
    let payload: Vec<Value> = match kind {
        ListenType::PlayingNow => listens
            .iter()
            .take(1)
            .map(|l| listen_json(l, false))
            .collect(),
        ListenType::Plays => listens.iter().map(|l| listen_json(l, true)).collect(),
    };
    let listen_type = match kind {
        ListenType::PlayingNow => "playing_now",
        ListenType::Plays if payload.len() == 1 => "single",
        ListenType::Plays => "import",
    };
    json!({ "listen_type": listen_type, "payload": payload }).to_string()
}

fn listen_json(listen: &Listen, with_time: bool) -> Value {
    let mut info = json!({
        "media_player": CLIENT_NAME,
        "submission_client": CLIENT_NAME,
        "submission_client_version": env!("CARGO_PKG_VERSION"),
    });
    if let Some(seconds) = listen.duration_seconds {
        info["duration_ms"] = json!(u64::from(seconds) * 1000);
    }
    let mut metadata = json!({
        "artist_name": listen.artist,
        "track_name": listen.track,
        "additional_info": info,
    });
    if let Some(album) = &listen.album {
        metadata["release_name"] = json!(album);
    }
    let mut out = json!({ "track_metadata": metadata });
    if with_time {
        out["listened_at"] = json!(listen.listened_at);
    }
    out
}

/// Reads `validate-token`'s answer: the user the token belongs to.
pub fn parse_validate(status: u16, body: &str) -> Result<String, ListenError> {
    let value = read(status, body)?;
    if value.get("valid").and_then(Value::as_bool) != Some(true) {
        return Err(ListenError::Credentials(message(
            &value,
            "that token is not valid",
        )));
    }
    value
        .get("user_name")
        .and_then(Value::as_str)
        .map(String::from)
        .ok_or_else(|| ListenError::Malformed("no user_name in a valid answer".into()))
}

/// Reads `submit-listens`' answer: `{"status": "ok"}` or an error.
pub fn parse_submit(status: u16, body: &str) -> Result<(), ListenError> {
    let value = read(status, body)?;
    match value.get("status").and_then(Value::as_str) {
        Some("ok") => Ok(()),
        _ => Err(ListenError::Malformed(format!("unexpected answer: {body}"))),
    }
}

/// The status and the JSON together: a 401 is the credentials whatever the body
/// says, any other non-2xx is the service's own error with its message.
fn read(status: u16, body: &str) -> Result<Value, ListenError> {
    // Not the API's JSON at all: a bot check or a proxy in the way, whatever the
    // status says. Transient, so the plays wait rather than go.
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return Err(not_the_api(status));
    };
    match status {
        200..=299 => Ok(value),
        401 | 403 => Err(ListenError::Credentials(message(
            &value,
            "the token was refused",
        ))),
        _ => Err(ListenError::Http {
            status,
            message: message(&value, "no message"),
        }),
    }
}

/// The error for an answer that is not the API's: transient by construction.
pub(crate) fn not_the_api(status: u16) -> ListenError {
    ListenError::Transport(format!(
        "the service answered HTTP {status} with a web page rather than the API \
         (a browser check or a proxy); trying again later"
    ))
}

fn message(value: &Value, fallback: &str) -> String {
    value
        .get("error")
        .or_else(|| value.get("message"))
        .and_then(Value::as_str)
        .unwrap_or(fallback)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listen(at: u64) -> Listen {
        Listen::new(
            Some("Massive Attack"),
            Some("Teardrop"),
            Some("Mezzanine"),
            330.0,
            at,
        )
        .unwrap()
    }

    #[test]
    fn one_play_is_a_single_with_its_start_time() {
        let body: Value =
            serde_json::from_str(&submit_body(ListenType::Plays, &[listen(1_700_000_000)]))
                .unwrap();
        assert_eq!(body["listen_type"], "single");
        let l = &body["payload"][0];
        assert_eq!(l["listened_at"], 1_700_000_000u64);
        assert_eq!(l["track_metadata"]["artist_name"], "Massive Attack");
        assert_eq!(l["track_metadata"]["track_name"], "Teardrop");
        assert_eq!(l["track_metadata"]["release_name"], "Mezzanine");
        assert_eq!(
            l["track_metadata"]["additional_info"]["duration_ms"],
            330_000
        );
        assert_eq!(
            l["track_metadata"]["additional_info"]["submission_client"],
            CLIENT_NAME
        );
    }

    #[test]
    fn several_plays_are_an_import() {
        let body: Value =
            serde_json::from_str(&submit_body(ListenType::Plays, &[listen(1), listen(2)])).unwrap();
        assert_eq!(body["listen_type"], "import");
        assert_eq!(body["payload"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn playing_now_is_one_listen_with_no_time() {
        let body: Value = serde_json::from_str(&submit_body(
            ListenType::PlayingNow,
            &[listen(1), listen(2)],
        ))
        .unwrap();
        assert_eq!(body["listen_type"], "playing_now");
        assert_eq!(body["payload"].as_array().unwrap().len(), 1);
        assert!(body["payload"][0].get("listened_at").is_none());
    }

    #[test]
    fn an_album_and_a_length_are_left_out_when_unknown() {
        let bare = Listen::new(Some("a"), Some("t"), None, 0.0, 5).unwrap();
        let body: Value = serde_json::from_str(&submit_body(ListenType::Plays, &[bare])).unwrap();
        let m = &body["payload"][0]["track_metadata"];
        assert!(m.get("release_name").is_none());
        assert!(m["additional_info"].get("duration_ms").is_none());
    }

    #[test]
    fn a_valid_token_names_its_user() {
        let ok = r#"{"code":200,"message":"Token valid.","valid":true,"user_name":"rick"}"#;
        assert_eq!(parse_validate(200, ok).unwrap(), "rick");
        let bad = r#"{"code":200,"message":"Token invalid.","valid":false}"#;
        assert!(
            matches!(parse_validate(200, bad), Err(ListenError::Credentials(m)) if m == "Token invalid.")
        );
    }

    #[test]
    fn answers_are_read_by_status_first() {
        assert_eq!(parse_submit(200, r#"{"status":"ok"}"#), Ok(()));
        assert!(matches!(
            parse_submit(401, r#"{"code":401,"error":"Invalid authorization token."}"#),
            Err(ListenError::Credentials(m)) if m == "Invalid authorization token."
        ));
        let busy = parse_submit(429, "rate limited").unwrap_err();
        assert!(busy.is_transient());
        assert!(matches!(
            parse_submit(400, r#"{"error":"bad"}"#),
            Err(ListenError::Http { status: 400, .. })
        ));
        let page =
            parse_submit(200, "<!DOCTYPE html><title>Verifying your browser</title>").unwrap_err();
        assert!(
            page.is_transient() && !page.refuses_the_plays(),
            "a bot check keeps the plays"
        );
        let page = parse_submit(403, "<html>blocked</html>").unwrap_err();
        assert_eq!(
            page.kind(),
            "transport",
            "an HTML 403 is not the token being refused"
        );
    }

    #[test]
    fn the_header_trims_a_pasted_token() {
        assert_eq!(auth_header("  abc \n"), "Token abc");
    }
}
