//! Lyrics (Phase 4 M6): what a track's words are, and when each line is sung.
//!
//! Three places a track's lyrics can come from, all ending in one [`Lyrics`]:
//! LRC text (a `.lrc` file beside the track, or a lyrics tag -- which in practice
//! carries LRC as often as plain text), a Subsonic server's answer
//! (`subsonic::lyrics`), and LRCLIB ([`lrclib`], opt-in). Which one wins is the
//! frontend's `lyrics.ts`, because it is a sequence of asynchronous lookups on
//! both shells; what each one *means* is here, on both shells, so a `.lrc` file
//! cannot sync differently on the desktop than in a browser.
//!
//! Cross-target and IO-free, like `subsonic` and `listens`: the desktop's
//! transport for LRCLIB is [`http`], the web's is `fetch` in `lyrics.ts`.

use serde::{Deserialize, Serialize};

pub mod lrclib;

#[cfg(not(target_arch = "wasm32"))]
pub mod http;

/// One line of lyrics.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    /// When the line begins, in seconds from the start of the track, with any
    /// offset the source declared already applied. `None` in unsynced lyrics.
    pub start: Option<f64>,
    /// The words. Empty for a deliberate gap -- an instrumental break in synced
    /// lyrics, a stanza break in plain ones.
    pub text: String,
}

/// A track's lyrics.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lyrics {
    /// True when every line carries a start time, sorted by it.
    pub synced: bool,
    /// The source says the track has no words. Distinct from "no lyrics found":
    /// LRCLIB records instrumentals, and saying so beats a search that seems to
    /// have failed.
    pub instrumental: bool,
    pub lines: Vec<LyricLine>,
}

impl Lyrics {
    /// An instrumental, with no lines.
    pub fn instrumental() -> Self {
        Self {
            synced: false,
            instrumental: true,
            lines: Vec::new(),
        }
    }

    /// The line being sung at `position` seconds: the last one that has begun.
    /// `None` before the first line, and always for unsynced lyrics.
    pub fn active_line(&self, position: f64) -> Option<usize> {
        if !self.synced {
            return None;
        }
        let begun = self
            .lines
            .partition_point(|line| line.start.is_some_and(|start| start <= position));
        begun.checked_sub(1)
    }
}

/// Reads LRC -- or plain text, which is what LRC without timestamps is.
///
/// What it accepts, from what lyrics files and tags actually contain:
/// - `[mm:ss]`, `[mm:ss.x]`, `[mm:ss.xx]`, `[mm:ss.xxx]`, and `[mm:ss:xx]` (a
///   colon before the hundredths, which some taggers write); minutes may exceed
///   59.
/// - Several timestamps on one line (`[00:12.00][01:15.00]chorus`), the format's
///   way of repeating a line -- one entry per timestamp, then sorted.
/// - `[offset:+/-ms]`: positive makes lyrics appear *sooner*, as LRC defines it
///   and as OpenSubsonic's `offset` does too.
/// - Metadata tags (`[ar:...]`, `[ti:...]`, `[length:...]`) are skipped, and
///   enhanced LRC's word timings (`<mm:ss.xx>`) are stripped from the words.
///
/// A file with any timestamped line is synced, and its untimed lines are
/// dropped (they are credits and stray headers far more often than lyrics).
/// Returns `None` when there are no words at all.
pub fn parse_lrc(text: &str) -> Option<Lyrics> {
    let mut timed: Vec<(f64, String)> = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    let mut offset_ms: f64 = 0.0;

    for raw in text.lines() {
        let line = raw.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        let mut rest = line;
        let mut stamps: Vec<f64> = Vec::new();
        let mut had_tag = false;

        // Leading `[...]` groups: timestamps or metadata.
        while let Some(body) = rest.strip_prefix('[') {
            let Some(close) = body.find(']') else { break };
            let tag = &body[..close];
            if let Some(seconds) = parse_timestamp(tag) {
                stamps.push(seconds);
            } else if let Some((key, value)) = tag.split_once(':') {
                if !key.chars().all(|c| c.is_ascii_alphabetic()) || key.is_empty() {
                    break;
                }
                if key.eq_ignore_ascii_case("offset") {
                    if let Ok(ms) = value.trim().trim_start_matches('+').parse::<f64>() {
                        offset_ms = ms;
                    }
                }
            } else {
                break;
            }
            had_tag = true;
            rest = body[close + 1..].trim_start();
        }

        let words = strip_word_timings(rest).trim().to_string();
        if !stamps.is_empty() {
            for start in stamps {
                timed.push((start, words.clone()));
            }
        } else if !had_tag {
            plain.push(words);
        }
    }

    let lyrics = if !timed.is_empty() {
        // Stable, so repeated timestamps keep the file's order.
        timed.sort_by(|a, b| a.0.total_cmp(&b.0));
        Lyrics {
            synced: true,
            instrumental: false,
            lines: timed
                .into_iter()
                .map(|(start, text)| LyricLine {
                    start: Some((start - offset_ms / 1000.0).max(0.0)),
                    text,
                })
                .collect(),
        }
    } else {
        // Leading and trailing blank lines are formatting, not stanza breaks.
        let first = plain.iter().position(|l| !l.is_empty())?;
        let last = plain.iter().rposition(|l| !l.is_empty())?;
        Lyrics {
            synced: false,
            instrumental: false,
            lines: plain[first..=last]
                .iter()
                .map(|text| LyricLine {
                    start: None,
                    text: text.clone(),
                })
                .collect(),
        }
    };

    lyrics
        .lines
        .iter()
        .any(|l| !l.text.is_empty())
        .then_some(lyrics)
}

/// A `.lrc` file's bytes as text. Lyrics files are UTF-8 nowadays, but older ones
/// are UTF-16 with a byte-order mark or a legacy single-byte encoding; the
/// second is read as Latin-1 rather than dropped, since a mangled accent beats no
/// lyrics.
pub fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], from: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|&p| from(p)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => text.to_string(),
            Err(_) => bytes.iter().map(|&b| b as char).collect(),
        },
    }
}

/// `mm:ss`, `mm:ss.f+` or `mm:ss:ff` to seconds.
fn parse_timestamp(tag: &str) -> Option<f64> {
    let (minutes, rest) = tag.split_once(':')?;
    if minutes.is_empty() || !minutes.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let (seconds, fraction) = match rest.split_once(['.', ':']) {
        Some((s, f)) => (s, Some(f)),
        None => (rest, None),
    };
    if seconds.len() != 2 || !seconds.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut total = minutes.parse::<f64>().ok()? * 60.0 + seconds.parse::<f64>().ok()?;
    if let Some(fraction) = fraction {
        if fraction.is_empty() || !fraction.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        total += fraction.parse::<f64>().ok()? / 10f64.powi(fraction.len() as i32);
    }
    Some(total)
}

/// Removes enhanced LRC's `<mm:ss.xx>` word timings, leaving the words.
fn strip_word_timings(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        let after = &rest[open + 1..];
        match after.find('>') {
            Some(close) if parse_timestamp(&after[..close]).is_some() => {
                out.push_str(&rest[..open]);
                rest = &after[close + 1..];
            }
            _ => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    // Word timings sit between words, so stripping them can leave doubled spaces.
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn starts(lyrics: &Lyrics) -> Vec<f64> {
        lyrics.lines.iter().map(|l| l.start.unwrap()).collect()
    }

    fn texts(lyrics: &Lyrics) -> Vec<&str> {
        lyrics.lines.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn reads_every_timestamp_precision() {
        let lyrics =
            parse_lrc("[00:01]one\n[00:02.5]two\n[00:03.25]three\n[00:04.125]four\n[01:05:50]five")
                .unwrap();
        assert!(lyrics.synced);
        assert_eq!(starts(&lyrics), vec![1.0, 2.5, 3.25, 4.125, 65.5]);
        assert_eq!(texts(&lyrics), vec!["one", "two", "three", "four", "five"]);
    }

    #[test]
    fn repeated_timestamps_are_one_entry_each_in_time_order() {
        let lyrics = parse_lrc("[00:10.00][00:30.00]chorus\n[00:20.00]verse").unwrap();
        assert_eq!(starts(&lyrics), vec![10.0, 20.0, 30.0]);
        assert_eq!(texts(&lyrics), vec!["chorus", "verse", "chorus"]);
    }

    #[test]
    fn positive_offset_makes_lyrics_sooner() {
        let lyrics = parse_lrc("[offset:+500]\n[00:10.00]a\n[00:00.20]b").unwrap();
        // Clamped at the start of the track rather than going negative.
        assert_eq!(starts(&lyrics), vec![0.0, 9.5]);
        let later = parse_lrc("[offset:-250]\n[00:10.00]a").unwrap();
        assert_eq!(starts(&later), vec![10.25]);
    }

    #[test]
    fn metadata_and_untimed_lines_are_skipped_in_synced_files() {
        let text = "\u{feff}[ar:Someone]\n[ti:Song]\n[length: 03:12]\nLyrics by someone\n\
                    [00:01.00]first\n[00:02.00]\n[00:03.00]third";
        let lyrics = parse_lrc(text).unwrap();
        assert_eq!(texts(&lyrics), vec!["first", "", "third"]);
    }

    #[test]
    fn enhanced_word_timings_are_stripped() {
        let lyrics = parse_lrc("[00:01.00]<00:01.00>Hello <00:01.50>there <00:02.00>").unwrap();
        assert_eq!(texts(&lyrics), vec!["Hello there"]);
    }

    #[test]
    fn plain_text_is_unsynced_and_keeps_its_stanza_breaks() {
        let lyrics = parse_lrc("\n\nLine one\r\nLine two\r\n\r\nLine three\n\n").unwrap();
        assert!(!lyrics.synced);
        assert_eq!(
            texts(&lyrics),
            vec!["Line one", "Line two", "", "Line three"]
        );
        assert!(lyrics.lines.iter().all(|l| l.start.is_none()));
        assert_eq!(lyrics.active_line(10.0), None);
    }

    #[test]
    fn brackets_in_plain_text_are_words() {
        let lyrics = parse_lrc("[Chorus]\nla la [la]").unwrap();
        assert!(!lyrics.synced);
        assert_eq!(texts(&lyrics), vec!["[Chorus]", "la la [la]"]);
    }

    #[test]
    fn nothing_to_show_is_none() {
        assert_eq!(parse_lrc(""), None);
        assert_eq!(parse_lrc("  \n\n"), None);
        assert_eq!(parse_lrc("[ar:Someone]\n[ti:Song]"), None);
        assert_eq!(parse_lrc("[00:01.00]\n[00:02.00]"), None);
    }

    #[test]
    fn lyrics_files_decode_in_every_encoding_they_arrive_in() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFcaf\xC3\xA9"), "café");
        assert_eq!(decode_text(b"\xFF\xFEc\0a\0f\0\xE9\0"), "café");
        assert_eq!(decode_text(b"\xFE\xFF\0c\0a\0f\0\xE9"), "café");
        assert_eq!(decode_text(b"caf\xE9"), "café");
        assert_eq!(decode_text("[00:01.00]é".as_bytes()), "[00:01.00]é");
    }

    #[test]
    fn active_line_is_the_last_one_begun() {
        let lyrics = parse_lrc("[00:01.00]a\n[00:02.00]b\n[00:03.00]c").unwrap();
        assert_eq!(lyrics.active_line(0.5), None);
        assert_eq!(lyrics.active_line(1.0), Some(0));
        assert_eq!(lyrics.active_line(2.99), Some(1));
        assert_eq!(lyrics.active_line(300.0), Some(2));
    }
}
