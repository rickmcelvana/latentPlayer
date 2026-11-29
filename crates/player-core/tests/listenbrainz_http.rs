//! ListenBrainz over the wire (Phase 4 M4a), against a fake instance that records
//! what arrived.
//!
//! The unit tests in `listens/listenbrainz.rs` hold the bodies to known shapes.
//! What only this file can check is that the client puts them where the service
//! reads them -- the token in the `Authorization` header with its `Token ` prefix,
//! the JSON in a POST body to the right path -- and that each way the service can
//! answer comes back as the error that tells the shell what to do.

mod common;

use common::{FakeServer, Reply};
use player_core::listens::http::ListenBrainzClient;
use player_core::listens::listenbrainz::{ListenType, SUBMIT_PATH, VALIDATE_PATH};
use player_core::listens::{Listen, ListenError};

fn client(server: &FakeServer) -> ListenBrainzClient {
    ListenBrainzClient::with_root(&server.base_url(), " user-token \n")
}

fn listen(at: u64) -> Listen {
    Listen::new(
        Some("Boards of Canada"),
        Some("Roygbiv"),
        Some("Music Has the Right to Children"),
        150.0,
        at,
    )
    .unwrap()
}

#[test]
fn a_valid_token_names_its_user_and_travels_in_the_header() {
    let server = FakeServer::start();
    server.on_path(
        VALIDATE_PATH,
        Reply::json(r#"{"code":200,"message":"Token valid.","valid":true,"user_name":"rick"}"#),
    );
    assert_eq!(client(&server).validate().unwrap(), "rick");
    let seen = server.last().unwrap();
    assert_eq!(seen.method, "GET");
    assert_eq!(
        seen.authorization.as_deref(),
        Some("Token user-token"),
        "trimmed, prefixed"
    );
}

#[test]
fn an_invalid_token_is_a_credentials_error() {
    let server = FakeServer::start();
    server.on_path(
        VALIDATE_PATH,
        Reply::json(r#"{"code":200,"message":"Token invalid.","valid":false}"#),
    );
    let err = client(&server).validate().unwrap_err();
    assert_eq!(err.kind(), "credentials");
    assert!(!err.is_transient());
}

#[test]
fn plays_arrive_as_json_in_a_post_body() {
    let server = FakeServer::start();
    server.on_path(SUBMIT_PATH, Reply::json(r#"{"status":"ok"}"#));
    client(&server)
        .submit(
            ListenType::Plays,
            &[listen(1_700_000_000), listen(1_700_000_200)],
        )
        .unwrap();
    let seen = server.last().unwrap();
    assert_eq!(seen.method, "POST");
    assert_eq!(seen.authorization.as_deref(), Some("Token user-token"));
    let body: serde_json::Value = serde_json::from_slice(&seen.body).expect("the body is JSON");
    assert_eq!(body["listen_type"], "import");
    assert_eq!(body["payload"][1]["listened_at"], 1_700_000_200u64);
    assert_eq!(
        body["payload"][0]["track_metadata"]["track_name"],
        "Roygbiv"
    );
}

#[test]
fn a_refused_token_mid_session_is_credentials_and_a_busy_service_is_transient() {
    let server = FakeServer::start();
    server.on_path(
        SUBMIT_PATH,
        Reply::status(
            401,
            r#"{"code":401,"error":"Invalid authorization token."}"#,
        ),
    );
    let err = client(&server)
        .submit(ListenType::Plays, &[listen(1)])
        .unwrap_err();
    assert!(matches!(&err, ListenError::Credentials(m) if m == "Invalid authorization token."));

    server.on_path(SUBMIT_PATH, Reply::status(503, "down for maintenance"));
    let err = client(&server)
        .submit(ListenType::Plays, &[listen(1)])
        .unwrap_err();
    assert!(err.is_transient(), "{err}");
}

#[test]
fn a_service_that_is_not_there_is_transient() {
    // Nothing listens on port 9 on a test machine.
    let err = ListenBrainzClient::with_root("http://127.0.0.1:9", "t")
        .submit(ListenType::PlayingNow, &[listen(1)])
        .unwrap_err();
    assert_eq!(err.kind(), "transport");
    assert!(err.is_transient());
}
