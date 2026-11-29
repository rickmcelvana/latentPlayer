//! LRCLIB (lrclib.net): a free, keyless lyrics database, mostly synced lyrics.
//!
//! Opt-in (Phase 4 M6 decision 41): a lookup sends the track's artist, title,
//! album and length to a third party, so nothing here runs until the listener
//! turns it on. One endpoint, `GET /api/get`, matching a track by its signature;
//! LRCLIB answers only when the length agrees with its record to within two
//! seconds, which is why the duration is sent whenever it is known.
//!
//! LRCLIB asks clients to identify themselves: [`USER_AGENT`] natively, and the
//! `Lrclib-Client` header from a browser, where `User-Agent` cannot be set.

use serde::Deserialize;

use super::{parse_lrc, Lyrics};
use crate::subsonic::percent_encode;

/// The public instance.
pub const API_ROOT: &str = "https://lrclib.net";

/// How this app names itself to LRCLIB, which asks for a name, a version and a
/// homepage.
pub const USER_AGENT: &str = concat!(
    "LatentPlayer v",
    env!("CARGO_PKG_VERSION"),
    " (https://latentbeats.com)"
);

/// What is known about the track being looked up.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LrclibQuery {
    pub artist: String,
    pub title: String,
    pub album: Option<String>,
    /// Seconds. Sent rounded, and only when LRCLIB accepts it (1..=3600).
    pub duration: Option<f64>,
}

impl LrclibQuery {
    /// Whether there is enough to ask with: LRCLIB requires both names.
    pub fn is_askable(&self) -> bool {
        !self.artist.trim().is_empty() && !self.title.trim().is_empty()
    }
}

/// The `GET /api/get` URL for `query` under `root`.
pub fn get_url(root: &str, query: &LrclibQuery) -> String {
    let mut url = format!(
        "{}/api/get?artist_name={}&track_name={}",
        root.trim_end_matches('/'),
        percent_encode(query.artist.trim()),
        percent_encode(query.title.trim()),
    );
    if let Some(album) = query
        .album
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
    {
        url.push_str("&album_name=");
        url.push_str(&percent_encode(album));
    }
    if let Some(duration) = query.duration.filter(|d| d.is_finite()) {
        let seconds = duration.round();
        if (1.0..=3600.0).contains(&seconds) {
            url.push_str(&format!("&duration={seconds}"));
        }
    }
    url
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    #[serde(default)]
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

/// Why a lookup produced nothing to show, beyond "LRCLIB has no record".
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum LrclibError {
    #[error("could not reach LRCLIB: {0}")]
    Transport(String),
    #[error("LRCLIB is busy -- try again in a minute")]
    RateLimited,
    #[error("LRCLIB answered {0}")]
    Http(u16),
    #[error("LRCLIB's answer could not be read: {0}")]
    Malformed(String),
}

/// Reads LRCLIB's answer: `Ok(None)` when it has no record of the track.
///
/// Synced lyrics win over plain ones when a record has both.
pub fn parse_get(status: u16, body: &[u8]) -> Result<Option<Lyrics>, LrclibError> {
    match status {
        200 => {}
        404 => return Ok(None),
        429 => return Err(LrclibError::RateLimited),
        other => return Err(LrclibError::Http(other)),
    }
    let record: Record =
        serde_json::from_slice(body).map_err(|e| LrclibError::Malformed(e.to_string()))?;
    if let Some(lyrics) = record.synced_lyrics.as_deref().and_then(parse_lrc) {
        return Ok(Some(lyrics));
    }
    if let Some(lyrics) = record.plain_lyrics.as_deref().and_then(parse_lrc) {
        // Plain lyrics are plain even if a line happens to look like a timestamp.
        return Ok(Some(Lyrics {
            synced: false,
            ..lyrics
        }));
    }
    Ok(record.instrumental.then(Lyrics::instrumental))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query() -> LrclibQuery {
        LrclibQuery {
            artist: "Björk & Co".into(),
            title: "It's Oh So Quiet".into(),
            album: Some("Post".into()),
            duration: Some(218.6),
        }
    }

    #[test]
    fn the_url_carries_every_known_field_encoded() {
        assert_eq!(
            get_url("https://lrclib.net/", &query()),
            "https://lrclib.net/api/get?artist_name=Bj%C3%B6rk%20%26%20Co\
             &track_name=It%27s%20Oh%20So%20Quiet&album_name=Post&duration=219"
        );
    }

    #[test]
    fn unknown_or_out_of_range_fields_are_left_out() {
        let mut q = query();
        q.album = Some("  ".into());
        q.duration = Some(7200.0);
        assert!(!get_url(API_ROOT, &q).contains("album_name"));
        assert!(!get_url(API_ROOT, &q).contains("duration"));
        q.duration = Some(f64::NAN);
        assert!(!get_url(API_ROOT, &q).contains("duration"));
        assert!(!LrclibQuery::default().is_askable());
    }

    #[test]
    fn synced_wins_over_plain() {
        let body = br#"{"id":1,"instrumental":false,"plainLyrics":"one\ntwo","syncedLyrics":"[00:01.00]one\n[00:02.00]two"}"#;
        let lyrics = parse_get(200, body).unwrap().unwrap();
        assert!(lyrics.synced);
        assert_eq!(lyrics.lines.len(), 2);
    }

    #[test]
    fn plain_only_is_unsynced() {
        let body = br#"{"plainLyrics":"one\ntwo","syncedLyrics":null}"#;
        let lyrics = parse_get(200, body).unwrap().unwrap();
        assert!(!lyrics.synced);
    }

    #[test]
    fn an_instrumental_says_so() {
        let body = br#"{"instrumental":true,"plainLyrics":null,"syncedLyrics":null}"#;
        assert_eq!(parse_get(200, body).unwrap(), Some(Lyrics::instrumental()));
    }

    #[test]
    fn not_found_is_nothing_and_busy_is_an_error() {
        let body = br#"{"message":"Failed to find specified track","name":"TrackNotFound","statusCode":404}"#;
        assert_eq!(parse_get(404, body), Ok(None));
        assert_eq!(parse_get(429, b""), Err(LrclibError::RateLimited));
        assert_eq!(parse_get(503, b""), Err(LrclibError::Http(503)));
        assert!(matches!(
            parse_get(200, b"<html>"),
            Err(LrclibError::Malformed(_))
        ));
    }
}
