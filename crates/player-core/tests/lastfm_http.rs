//! Last.fm over the wire (Phase 4 M4b), against a fake endpoint that records what
//! arrived. Written before there is a real application key to test with: the
//! signature is held to independently computed MD5s in `lastfm.rs`'s unit tests,
//! and this holds the client to putting every parameter where Last.fm reads it --
//! a signed GET for the auth calls, a signed form POST for the writes -- and to
//! reading each kind of answer as the failure it is.

mod common;

use common::{FakeServer, Reply};
use player_core::listens::http::LastFmClient;
use player_core::listens::lastfm::{sign, AppKey};
use player_core::listens::Listen;

fn client(server: &FakeServer) -> LastFmClient {
    LastFmClient::with_root(
        &format!("{}/2.0/", server.base_url()),
        AppKey::from_parts(Some("the-key"), Some("the-secret")).unwrap(),
    )
}

/// A form body as name/value pairs, percent-decoded.
fn form(body: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8(body.to_vec()).unwrap();
    text.split('&')
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap();
            (decode(k), decode(v))
        })
        .collect()
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

fn get<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

/// The signature a request carries is the one its own parameters produce.
fn signature_holds(params: &[(String, String)]) -> bool {
    let unsigned: Vec<(String, String)> = params
        .iter()
        .filter(|(n, _)| n != "api_sig")
        .cloned()
        .collect();
    get(params, "api_sig") == Some(sign(&unsigned, "the-secret").as_str())
}

#[test]
fn signing_in_is_a_token_then_a_session_once_approved() {
    let server = FakeServer::start();
    server.on_path("/2.0/", Reply::json(r#"{"token":"tok123"}"#));
    let (token, url) = client(&server).begin().unwrap();
    assert_eq!(token, "tok123");
    assert_eq!(
        url,
        "https://www.last.fm/api/auth/?api_key=the-key&token=tok123"
    );
    let seen = server.last().unwrap();
    assert_eq!(seen.method, "GET");
    assert_eq!(seen.param("method"), Some("auth.getToken"));
    assert_eq!(seen.param("api_key"), Some("the-key"));
    assert!(signature_holds(&seen.params));

    server.on_path(
        "/2.0/",
        Reply::status(
            403,
            r#"{"message":"This token has not been authorized","error":14}"#,
        ),
    );
    assert_eq!(
        client(&server).session("tok123").unwrap(),
        None,
        "not yet approved"
    );

    server.on_path(
        "/2.0/",
        Reply::json(r#"{"session":{"subscriber":0,"name":"rick","key":"sk-1"}}"#),
    );
    let session = client(&server).session("tok123").unwrap().unwrap();
    assert_eq!(
        (session.user.as_str(), session.key.as_str()),
        ("rick", "sk-1")
    );
    let seen = server.last().unwrap();
    assert_eq!(seen.param("method"), Some("auth.getSession"));
    assert_eq!(seen.param("token"), Some("tok123"));
    assert!(signature_holds(&seen.params));
}

#[test]
fn plays_are_a_signed_form_post() {
    let server = FakeServer::start();
    server.on_path(
        "/2.0/",
        Reply::json(r#"{"scrobbles":{"@attr":{"accepted":2,"ignored":0}}}"#),
    );
    let listens = [
        Listen::new(
            Some("Sigur R\u{f3}s"),
            Some("Hopp\u{ed}polla"),
            Some("Takk..."),
            268.0,
            1_700_000_000,
        )
        .unwrap(),
        Listen::new(Some("AC/DC"), Some("T.N.T."), None, 0.0, 1_700_000_300).unwrap(),
    ];
    client(&server).scrobble("sk-1", &listens).unwrap();
    let seen = server.last().unwrap();
    assert_eq!(seen.method, "POST");
    assert!(seen.params.is_empty(), "nothing in the query string");
    let body = form(&seen.body);
    assert_eq!(get(&body, "method"), Some("track.scrobble"));
    assert_eq!(get(&body, "sk"), Some("sk-1"));
    assert_eq!(
        get(&body, "artist[0]"),
        Some("Sigur R\u{f3}s"),
        "UTF-8 survives the encoding"
    );
    assert_eq!(get(&body, "artist[1]"), Some("AC/DC"));
    assert_eq!(get(&body, "timestamp[1]"), Some("1700000300"));
    assert_eq!(get(&body, "format"), Some("json"));
    assert!(signature_holds(&body));
}

#[test]
fn a_revoked_session_is_credentials_and_an_outage_is_transient() {
    let server = FakeServer::start();
    let listen = Listen::new(Some("A"), Some("T"), None, 0.0, 1).unwrap();
    server.on_path(
        "/2.0/",
        Reply::status(
            403,
            r#"{"message":"Invalid session key - Please re-authenticate","error":9}"#,
        ),
    );
    let err = client(&server).now_playing("sk-1", &listen).unwrap_err();
    assert_eq!(err.kind(), "credentials");
    server.on_path(
        "/2.0/",
        Reply::status(
            503,
            r#"{"message":"Service Offline - This service is temporarily offline. Try again later.","error":11}"#,
        ),
    );
    let err = client(&server).scrobble("sk-1", &[listen]).unwrap_err();
    assert!(err.is_transient(), "{err}");
}
