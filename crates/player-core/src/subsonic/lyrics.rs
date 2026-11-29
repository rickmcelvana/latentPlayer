//! A server track's lyrics (Phase 4 M6).
//!
//! Two endpoints, because there are two generations of the API:
//! `getLyricsBySongId` is OpenSubsonic's (the `songLyrics` extension) and answers
//! with *structured* lyrics -- synced lines with start times in milliseconds and
//! an offset -- for the exact track; `getLyrics` is the original API's, searching
//! by artist and title and answering with one block of text. A caller asks by id
//! first and falls back to the search only when the server does not know the
//! first endpoint ([`falls_back`]).

use serde::{Deserialize, Serialize};

use super::{Parsed, SubsonicError};
use crate::lyrics::{parse_lrc, LyricLine, Lyrics};

/// One lyrics request.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LyricsRequest {
    BySongId { id: String },
    ByArtistTitle { artist: String, title: String },
}

impl LyricsRequest {
    pub fn endpoint(&self) -> &'static str {
        match self {
            Self::BySongId { .. } => "getLyricsBySongId",
            Self::ByArtistTitle { .. } => "getLyrics",
        }
    }

    pub fn params(&self) -> Vec<(String, String)> {
        match self {
            Self::BySongId { id } => vec![("id".into(), id.clone())],
            Self::ByArtistTitle { artist, title } => vec![
                ("artist".into(), artist.clone()),
                ("title".into(), title.clone()),
            ],
        }
    }
}

/// Whether a failed `getLyricsBySongId` means "ask the old way instead": the
/// server answered, in its own envelope, that it could not do it -- which is how
/// a server without the extension says so. A transport failure or a refused
/// login is not worth a second request.
pub fn falls_back(error: &SubsonicError) -> bool {
    matches!(error, SubsonicError::Server { code, .. } if !code.is_credentials_problem())
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListPayload {
    #[serde(default)]
    lyrics_list: LyricsList,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LyricsList {
    #[serde(default)]
    structured_lyrics: Vec<Structured>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Structured {
    #[serde(default)]
    synced: bool,
    #[serde(default)]
    line: Vec<WireLine>,
    /// Milliseconds; positive makes lyrics appear sooner.
    #[serde(default)]
    offset: f64,
    /// `main`, `translation` or `pronunciation`; only sent when asked for.
    kind: Option<String>,
}

#[derive(Deserialize)]
struct WireLine {
    #[serde(default)]
    value: String,
    /// Milliseconds from the start of the track.
    start: Option<f64>,
}

#[derive(Default, Deserialize)]
struct TextPayload {
    #[serde(default)]
    lyrics: TextLyrics,
}

#[derive(Default, Deserialize)]
struct TextLyrics {
    #[serde(default)]
    value: String,
}

/// Reads the answer to `request`: `None` when the server has no lyrics for it.
pub fn parse_lyrics(
    request: &LyricsRequest,
    bytes: &[u8],
) -> Result<Parsed<Option<Lyrics>>, SubsonicError> {
    match request {
        LyricsRequest::BySongId { .. } => {
            let parsed = super::parse::<ListPayload>(bytes)?;
            let payload = choose(parsed.payload.lyrics_list.structured_lyrics);
            Ok(Parsed {
                info: parsed.info,
                payload,
            })
        }
        LyricsRequest::ByArtistTitle { .. } => {
            let parsed = super::parse::<TextPayload>(bytes)?;
            Ok(Parsed {
                info: parsed.info,
                // Plain text by definition, though some servers hand back LRC.
                payload: parse_lrc(&parsed.payload.lyrics.value),
            })
        }
    }
}

/// The best of a server's lyrics for one track: the main words rather than a
/// translation, synced rather than not, otherwise the first.
fn choose(all: Vec<Structured>) -> Option<Lyrics> {
    let main = |s: &Structured| s.kind.as_deref().is_none_or(|k| k == "main");
    let best = all
        .iter()
        .position(|s| main(s) && s.synced)
        .or_else(|| all.iter().position(main))?;
    let chosen = all.into_iter().nth(best)?;
    let synced = chosen.synced && chosen.line.iter().all(|l| l.start.is_some());
    let mut lines: Vec<LyricLine> = chosen
        .line
        .into_iter()
        .map(|l| LyricLine {
            start: if synced {
                l.start.map(|ms| ((ms - chosen.offset) / 1000.0).max(0.0))
            } else {
                None
            },
            text: l.value.trim().to_string(),
        })
        .collect();
    if synced {
        lines.sort_by(|a, b| a.start.unwrap_or(0.0).total_cmp(&b.start.unwrap_or(0.0)));
    }
    lines.iter().any(|l| !l.text.is_empty()).then_some(Lyrics {
        synced,
        instrumental: false,
        lines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subsonic::ErrorCode;

    fn by_id() -> LyricsRequest {
        LyricsRequest::BySongId { id: "s1".into() }
    }

    #[test]
    fn structured_lyrics_become_seconds_with_the_offset_applied() {
        let body = br#"{"subsonic-response":{"status":"ok","version":"1.16.1","openSubsonic":true,
            "lyricsList":{"structuredLyrics":[
              {"lang":"xxx","synced":false,"line":[{"value":"plain"}]},
              {"lang":"eng","synced":true,"offset":500,"line":[
                {"start":1000,"value":"one"},{"start":2500,"value":"two "}]}]}}}"#;
        let lyrics = parse_lyrics(&by_id(), body).unwrap().payload.unwrap();
        assert!(lyrics.synced);
        assert_eq!(lyrics.lines[0].start, Some(0.5));
        assert_eq!(lyrics.lines[1].start, Some(2.0));
        assert_eq!(lyrics.lines[1].text, "two");
    }

    #[test]
    fn a_translation_never_beats_the_main_words() {
        let body = br#"{"subsonic-response":{"status":"ok","version":"1.16.1",
            "lyricsList":{"structuredLyrics":[
              {"lang":"fra","synced":true,"kind":"translation","line":[{"start":0,"value":"un"}]},
              {"lang":"eng","synced":false,"kind":"main","line":[{"value":"one"}]}]}}}"#;
        let lyrics = parse_lyrics(&by_id(), body).unwrap().payload.unwrap();
        assert!(!lyrics.synced);
        assert_eq!(lyrics.lines[0].text, "one");
        assert_eq!(lyrics.lines[0].start, None);
    }

    #[test]
    fn no_lyrics_is_none_on_either_endpoint() {
        let empty = br#"{"subsonic-response":{"status":"ok","version":"1.16.1","lyricsList":{}}}"#;
        assert_eq!(parse_lyrics(&by_id(), empty).unwrap().payload, None);
        let text_request = LyricsRequest::ByArtistTitle {
            artist: "a".into(),
            title: "t".into(),
        };
        let empty_text = br#"{"subsonic-response":{"status":"ok","version":"1.16.1","lyrics":{}}}"#;
        assert_eq!(
            parse_lyrics(&text_request, empty_text).unwrap().payload,
            None
        );
        let text = br#"{"subsonic-response":{"status":"ok","version":"1.16.1","lyrics":{"artist":"a","title":"t","value":"one\ntwo"}}}"#;
        let lyrics = parse_lyrics(&text_request, text).unwrap().payload.unwrap();
        assert_eq!(lyrics.lines.len(), 2);
    }

    #[test]
    fn only_a_server_refusal_falls_back() {
        let unknown = SubsonicError::Server {
            code: ErrorCode::from_code(0),
            message: "unknown endpoint".into(),
        };
        assert!(falls_back(&unknown));
        let login = SubsonicError::Server {
            code: ErrorCode::from_code(40),
            message: "wrong username or password".into(),
        };
        assert!(!falls_back(&login));
        assert!(!falls_back(&SubsonicError::Malformed("x".into())));
    }

    #[test]
    fn requests_name_their_parameters() {
        assert_eq!(by_id().endpoint(), "getLyricsBySongId");
        assert_eq!(by_id().params(), vec![("id".to_string(), "s1".to_string())]);
        let text = LyricsRequest::ByArtistTitle {
            artist: "a".into(),
            title: "t".into(),
        };
        assert_eq!(text.endpoint(), "getLyrics");
        assert_eq!(text.params().len(), 2);
    }
}
