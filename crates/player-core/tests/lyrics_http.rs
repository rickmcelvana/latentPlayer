//! Lyrics over the wire (Phase 4 M6), against fake servers over real TCP.
//!
//! The parsers' own unit tests hold every payload shape to known answers. What
//! only this file can check is the request half: which endpoint is asked first,
//! when a second request is worth making and when it is not, and what LRCLIB is
//! actually sent.

mod common;

use common::{FakeServer, Reply};
use player_core::lyrics::http::lrclib_get;
use player_core::lyrics::lrclib::{LrclibError, LrclibQuery};
use player_core::subsonic::http::HttpClient;
use player_core::subsonic::{Credentials, Server, SubsonicError};

fn client(server: &FakeServer) -> HttpClient {
    HttpClient::new(
        Server::new(&server.base_url()).expect("a loopback address is a usable server address"),
        Credentials::Password {
            user: "rick".into(),
            password: "sesame".into(),
        },
    )
}

fn failure(code: u32) -> String {
    format!(
        r#"{{"subsonic-response":{{"status":"failed","version":"1.16.1","error":{{"code":{code},"message":"no"}}}}}}"#
    )
}

#[test]
fn an_opensubsonic_server_is_asked_by_id_once() {
    let server = FakeServer::start();
    server.on(
        "getLyricsBySongId",
        Reply::json(
            r#"{"subsonic-response":{"status":"ok","version":"1.16.1","openSubsonic":true,
            "lyricsList":{"structuredLyrics":[{"lang":"eng","synced":true,
            "line":[{"start":1500,"value":"first"},{"start":3000,"value":"second"}]}]}}}"#,
        ),
    );
    let lyrics = client(&server)
        .lyrics("s1", "Slint", "Good Morning, Captain")
        .unwrap()
        .unwrap();
    assert!(lyrics.synced);
    assert_eq!(lyrics.lines[0].start, Some(1.5));
    assert_eq!(server.request_count(), 1);
    assert_eq!(server.last().unwrap().param("id"), Some("s1"));
}

#[test]
fn an_old_server_is_asked_again_by_artist_and_title() {
    let server = FakeServer::start();
    server.on("getLyricsBySongId", Reply::json(&failure(0)));
    server.on(
        "getLyrics",
        Reply::json(
            r#"{"subsonic-response":{"status":"ok","version":"1.16.1",
            "lyrics":{"artist":"Slint","title":"Washer","value":"one\ntwo"}}}"#,
        ),
    );
    let lyrics = client(&server)
        .lyrics("s1", "Slint", "Washer")
        .unwrap()
        .unwrap();
    assert!(!lyrics.synced);
    assert_eq!(lyrics.lines.len(), 2);
    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].param("artist"), Some("Slint"));
    assert_eq!(seen[1].param("title"), Some("Washer"));
}

#[test]
fn a_refused_login_is_not_asked_twice() {
    let server = FakeServer::start();
    server.on("getLyricsBySongId", Reply::json(&failure(40)));
    let error = client(&server).lyrics("s1", "Slint", "Washer").unwrap_err();
    assert!(matches!(error, SubsonicError::Server { .. }));
    assert_eq!(server.request_count(), 1);
}

#[test]
fn lrclib_is_sent_the_signature_and_its_answers_are_read() {
    let server = FakeServer::start();
    server.on_path(
        "/api/get",
        Reply::json(
            r#"{"id":7,"instrumental":false,"plainLyrics":"a","syncedLyrics":"[00:02.00]a"}"#,
        ),
    );
    let query = LrclibQuery {
        artist: "Slint".into(),
        title: "Washer".into(),
        album: Some("Spiderland".into()),
        duration: Some(530.4),
    };
    let lyrics = lrclib_get(&server.base_url(), &query).unwrap().unwrap();
    assert_eq!(lyrics.lines[0].start, Some(2.0));
    let seen = server.last().unwrap();
    assert_eq!(seen.param("artist_name"), Some("Slint"));
    assert_eq!(seen.param("track_name"), Some("Washer"));
    assert_eq!(seen.param("album_name"), Some("Spiderland"));
    assert_eq!(seen.param("duration"), Some("530"));

    server.on_path(
        "/api/get",
        Reply::status(404, r#"{"name":"TrackNotFound"}"#),
    );
    assert_eq!(lrclib_get(&server.base_url(), &query), Ok(None));
    server.on_path("/api/get", Reply::status(429, ""));
    assert_eq!(
        lrclib_get(&server.base_url(), &query),
        Err(LrclibError::RateLimited)
    );
}
