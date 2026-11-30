//! MusicBrainz lookup for the tag editor (Phase 4 M8b).
//!
//! IO-free and cross-target, like `subsonic` and `lyrics`: what to ask
//! (the WS/2 URLs, with their Lucene queries), what the answers mean (the three
//! JSON shapes), which file is which track of a release, and what tags that
//! makes. The desktop's transport is [`http`], rate-limited and named as
//! MusicBrainz asks; the web's is `fetch` in `tagEditor.ts`.
//!
//! Searching sends the artist, title and album to musicbrainz.org; it only
//! happens when the listener presses the lookup button (decision 52).

use serde::{Deserialize, Serialize};

use crate::subsonic::percent_encode;
use crate::tagwrite::TagChanges;

#[cfg(not(target_arch = "wasm32"))]
pub mod http;

/// The public web service.
pub const API_ROOT: &str = "https://musicbrainz.org/ws/2";

/// How this app names itself: MusicBrainz asks every client for an
/// application name, a version and a way to reach its authors, and throttles
/// or blocks anonymous ones.
pub const USER_AGENT: &str = concat!(
    "LatentPlayer/",
    env!("CARGO_PKG_VERSION"),
    " ( https://latentbeats.com )"
);

/// MusicBrainz allows one request a second from a client; this is that second.
pub const MIN_INTERVAL_MS: u64 = 1000;

/// How many results a search asks for.
const SEARCH_LIMIT: u32 = 10;

/// One found recording: a song as performed, with the releases it appears on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingMatch {
    pub id: String,
    pub score: u32,
    pub title: String,
    pub artist: String,
    pub artist_id: Option<String>,
    /// Seconds.
    pub length: Option<f64>,
    pub releases: Vec<ReleaseSummary>,
}

/// A release as a search lists it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseSummary {
    pub id: String,
    pub score: Option<u32>,
    pub title: String,
    pub artist: String,
    pub artist_id: Option<String>,
    pub date: Option<String>,
    pub country: Option<String>,
    pub status: Option<String>,
    pub track_count: Option<u32>,
    /// The media, as MusicBrainz names them: `CD`, `2×CD`, `Digital Media`.
    pub format: Option<String>,
    pub release_group_id: Option<String>,
    /// `Album`, `Single`, `EP`...
    pub kind: Option<String>,
    /// Where the searched recording sits on this release, when the release
    /// came from a recording search.
    pub track: Option<TrackPlace>,
}

/// A recording's place on one release.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackPlace {
    pub track_id: String,
    pub position: u32,
    pub disc: u32,
    pub disc_track_count: Option<u32>,
    pub disc_count: Option<u32>,
}

/// A release in full, with every track.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub artist_id: Option<String>,
    pub date: Option<String>,
    pub release_group_id: Option<String>,
    /// Whether the Cover Art Archive holds a front cover for it.
    pub has_front_cover: bool,
    pub media: Vec<Medium>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Medium {
    pub position: u32,
    pub format: Option<String>,
    pub tracks: Vec<ReleaseTrack>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseTrack {
    pub id: String,
    pub position: u32,
    pub title: String,
    pub artist: String,
    pub artist_id: Option<String>,
    /// Seconds.
    pub length: Option<f64>,
    pub recording_id: Option<String>,
}

/// What a local file says about itself, for matching it to a release's track.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileFacts {
    pub title: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub duration: Option<f64>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum MusicBrainzError {
    #[error("could not reach MusicBrainz: {0}")]
    Transport(String),
    #[error("MusicBrainz is busy -- try again in a few seconds")]
    RateLimited,
    #[error("MusicBrainz has no such release")]
    NotFound,
    #[error("MusicBrainz answered {0}")]
    Http(u16),
    #[error("MusicBrainz's answer could not be read: {0}")]
    Malformed(String),
}

// ---------------------------------------------------------------- requests

/// A Lucene phrase: quoted, with the two characters that can break out of a
/// phrase escaped.
fn phrase(text: &str) -> String {
    let escaped = text.trim().replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn query(terms: &[(&str, Option<&str>)]) -> String {
    terms
        .iter()
        .filter_map(|(field, value)| {
            let value = (*value)?.trim();
            (!value.is_empty()).then(|| format!("{field}:{}", phrase(value)))
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// Searches recordings by title, artist and (optionally) album. `None` when
/// there is no title to search for.
pub fn recording_search_url(
    root: &str,
    title: &str,
    artist: Option<&str>,
    album: Option<&str>,
) -> Option<String> {
    if title.trim().is_empty() {
        return None;
    }
    let q = query(&[
        ("recording", Some(title)),
        ("artist", artist),
        ("release", album),
    ]);
    Some(format!(
        "{}/recording?query={}&limit={SEARCH_LIMIT}&fmt=json",
        root.trim_end_matches('/'),
        percent_encode(&q)
    ))
}

/// Searches releases by album title and (optionally) artist.
pub fn release_search_url(root: &str, album: &str, artist: Option<&str>) -> Option<String> {
    if album.trim().is_empty() {
        return None;
    }
    let q = query(&[("release", Some(album)), ("artist", artist)]);
    Some(format!(
        "{}/release?query={}&limit={SEARCH_LIMIT}&fmt=json",
        root.trim_end_matches('/'),
        percent_encode(&q)
    ))
}

/// One release with every track, its artists and its release group.
pub fn release_url(root: &str, id: &str) -> String {
    format!(
        "{}/release/{}?inc=recordings+artist-credits+release-groups+media&fmt=json",
        root.trim_end_matches('/'),
        percent_encode(id)
    )
}

/// The release's front cover at 500px on the Cover Art Archive, which answers
/// with a redirect to the image.
pub fn cover_url(release_id: &str) -> String {
    format!(
        "https://coverartarchive.org/release/{}/front-500",
        percent_encode(release_id)
    )
}

// ----------------------------------------------------------------- answers

#[derive(Deserialize, Default)]
struct WireCredit {
    #[serde(default)]
    name: String,
    #[serde(default)]
    joinphrase: String,
    artist: Option<WireArtist>,
}

#[derive(Deserialize, Default)]
struct WireArtist {
    id: Option<String>,
}

/// An artist credit as one line -- "Simon & Garfunkel", "A feat. B" -- and the
/// first artist's id.
fn credit(credits: &[WireCredit]) -> (String, Option<String>) {
    let name = credits
        .iter()
        .map(|c| format!("{}{}", c.name, c.joinphrase))
        .collect::<String>();
    let id = credits.first().and_then(|c| c.artist.as_ref()?.id.clone());
    (name.trim().to_string(), id)
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
struct WireReleaseGroup {
    id: Option<String>,
    primary_type: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
struct WireTrack {
    #[serde(default)]
    id: String,
    position: Option<u32>,
    number: Option<String>,
    #[serde(default)]
    title: String,
    length: Option<f64>,
    #[serde(default)]
    artist_credit: Vec<WireCredit>,
    recording: Option<WireRecordingRef>,
}

#[derive(Deserialize, Default)]
struct WireRecordingRef {
    id: Option<String>,
    #[serde(default)]
    title: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
struct WireMedium {
    position: Option<u32>,
    format: Option<String>,
    track_count: Option<u32>,
    /// A release lookup names the list `tracks`, a search names it `track`.
    #[serde(default, alias = "track")]
    tracks: Vec<WireTrack>,
    track_offset: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
struct WireCoverArt {
    #[serde(default)]
    front: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
struct WireRelease {
    #[serde(default)]
    id: String,
    score: Option<u32>,
    #[serde(default)]
    title: String,
    date: Option<String>,
    country: Option<String>,
    status: Option<String>,
    track_count: Option<u32>,
    #[serde(default)]
    artist_credit: Vec<WireCredit>,
    release_group: Option<WireReleaseGroup>,
    #[serde(default)]
    media: Vec<WireMedium>,
    cover_art_archive: Option<WireCoverArt>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
struct WireRecording {
    #[serde(default)]
    id: String,
    score: Option<u32>,
    #[serde(default)]
    title: String,
    length: Option<f64>,
    #[serde(default)]
    artist_credit: Vec<WireCredit>,
    #[serde(default)]
    releases: Vec<WireRelease>,
}

#[derive(Deserialize)]
struct RecordingSearch {
    #[serde(default)]
    recordings: Vec<WireRecording>,
}

#[derive(Deserialize)]
struct ReleaseSearch {
    #[serde(default)]
    releases: Vec<WireRelease>,
}

/// "CD", or "2×CD" for a double album, from the media's formats.
fn format_of(media: &[WireMedium]) -> Option<String> {
    let first = media.first()?.format.clone()?;
    if media
        .iter()
        .all(|m| m.format.as_deref() == Some(first.as_str()))
        && media.len() > 1
    {
        Some(format!("{}×{first}", media.len()))
    } else if media.len() == 1 {
        Some(first)
    } else {
        Some(
            media
                .iter()
                .filter_map(|m| m.format.clone())
                .collect::<Vec<_>>()
                .join(" + "),
        )
    }
}

fn summary(release: WireRelease, recording_id: Option<&str>) -> ReleaseSummary {
    let (artist, artist_id) = credit(&release.artist_credit);
    let disc_count = (!release.media.is_empty()).then_some(release.media.len() as u32);
    // In a recording search each medium carries the one track that is the
    // recording, with its place on the release.
    let track = recording_id.and_then(|_| {
        release.media.iter().find_map(|medium| {
            let track = medium.tracks.first()?;
            let position = track
                .number
                .as_deref()
                .and_then(|n| n.parse().ok())
                .or(track.position)
                .or(medium.track_offset.map(|o| o + 1))?;
            Some(TrackPlace {
                track_id: track.id.clone(),
                position,
                disc: medium.position.unwrap_or(1),
                disc_track_count: medium.track_count,
                disc_count,
            })
        })
    });
    ReleaseSummary {
        id: release.id,
        score: release.score,
        title: release.title,
        artist,
        artist_id,
        date: release.date.filter(|d| !d.is_empty()),
        country: release.country,
        status: release.status,
        track_count: release.track_count,
        format: format_of(&release.media),
        release_group_id: release.release_group.as_ref().and_then(|g| g.id.clone()),
        kind: release.release_group.and_then(|g| g.primary_type),
        track,
    }
}

fn status_error(status: u16) -> Option<MusicBrainzError> {
    match status {
        200 => None,
        404 => Some(MusicBrainzError::NotFound),
        429 | 503 => Some(MusicBrainzError::RateLimited),
        other => Some(MusicBrainzError::Http(other)),
    }
}

fn json<T: for<'de> Deserialize<'de>>(status: u16, body: &[u8]) -> Result<T, MusicBrainzError> {
    if let Some(error) = status_error(status) {
        return Err(error);
    }
    serde_json::from_slice(body).map_err(|e| MusicBrainzError::Malformed(e.to_string()))
}

pub fn parse_recording_search(
    status: u16,
    body: &[u8],
) -> Result<Vec<RecordingMatch>, MusicBrainzError> {
    let search: RecordingSearch = json(status, body)?;
    Ok(search
        .recordings
        .into_iter()
        .map(|r| {
            let (artist, artist_id) = credit(&r.artist_credit);
            let id = r.id.clone();
            RecordingMatch {
                releases: r
                    .releases
                    .into_iter()
                    .map(|rel| summary(rel, Some(&id)))
                    .collect(),
                id: r.id,
                score: r.score.unwrap_or(0),
                title: r.title,
                artist,
                artist_id,
                length: r.length.map(|ms| ms / 1000.0),
            }
        })
        .collect())
}

pub fn parse_release_search(
    status: u16,
    body: &[u8],
) -> Result<Vec<ReleaseSummary>, MusicBrainzError> {
    let search: ReleaseSearch = json(status, body)?;
    Ok(search
        .releases
        .into_iter()
        .map(|r| summary(r, None))
        .collect())
}

pub fn parse_release(status: u16, body: &[u8]) -> Result<Release, MusicBrainzError> {
    let release: WireRelease = json(status, body)?;
    let (artist, artist_id) = credit(&release.artist_credit);
    let media = release
        .media
        .into_iter()
        .enumerate()
        .map(|(index, medium)| Medium {
            position: medium.position.unwrap_or(index as u32 + 1),
            format: medium.format,
            tracks: medium
                .tracks
                .into_iter()
                .enumerate()
                .map(|(i, track)| {
                    let (track_artist, track_artist_id) = credit(&track.artist_credit);
                    let recording_title = track.recording.as_ref().map(|r| r.title.clone());
                    ReleaseTrack {
                        position: track.position.unwrap_or(i as u32 + 1),
                        title: if track.title.is_empty() {
                            recording_title.unwrap_or_default()
                        } else {
                            track.title
                        },
                        artist: if track_artist.is_empty() {
                            artist.clone()
                        } else {
                            track_artist
                        },
                        artist_id: track_artist_id.or_else(|| artist_id.clone()),
                        length: track.length.map(|ms| ms / 1000.0),
                        recording_id: track.recording.and_then(|r| r.id),
                        id: track.id,
                    }
                })
                .collect(),
        })
        .collect();
    Ok(Release {
        id: release.id,
        title: release.title,
        artist,
        artist_id,
        date: release.date.filter(|d| !d.is_empty()),
        release_group_id: release.release_group.and_then(|g| g.id),
        has_front_cover: release.cover_art_archive.is_some_and(|c| c.front),
        media,
    })
}

// ------------------------------------------------------ matching and tags

/// Lower case, letters and digits only: "Don't Stop (Remastered)" and
/// "dont stop remastered" compare equal.
fn normalise(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// How alike two titles are, 0 to 1: equal, one inside the other, or the
/// share of words they have in common.
fn title_likeness(a: &str, b: &str) -> f64 {
    let (a, b) = (normalise(a), normalise(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    if a.contains(&b) || b.contains(&a) {
        return 0.7;
    }
    let words_a: std::collections::HashSet<&str> = a.split(' ').collect();
    let words_b: std::collections::HashSet<&str> = b.split(' ').collect();
    let common = words_a.intersection(&words_b).count() as f64;
    0.6 * common / words_a.len().max(words_b.len()) as f64
}

/// How well `file` fits `track` on disc `disc` of a release with `discs` media.
fn fit(file: &FileFacts, disc: u32, discs: usize, track: &ReleaseTrack) -> f64 {
    let mut score = 0.0;
    let same_disc = file
        .disc_number
        .map_or(discs == 1 || disc == 1, |d| d == disc);
    // A number alone clears the bar, but a matching title and length outweigh
    // it: a file numbered wrongly is more common than two tracks sharing a
    // title and a length.
    if file.track_number == Some(track.position) && same_disc {
        score += 1.0;
    }
    if let Some(title) = &file.title {
        score += title_likeness(title, &track.title);
    }
    if let (Some(a), Some(b)) = (file.duration, track.length) {
        let off = (a - b).abs();
        score += if off < 3.0 {
            0.6
        } else if off < 10.0 {
            0.2
        } else {
            0.0
        };
    }
    score
}

/// Which track of `release` each of `files` is: `(medium index, track index)`
/// into `release.media`, or `None` for a file that fits nothing well.
///
/// Every pairing is scored -- the same track and disc number, a matching title,
/// a length within a few seconds -- and the best pairs
/// are taken greedily, no track given to two files. A file that only matches
/// by length is not trusted with a track (it needs a score over 0.6).
pub fn match_files(files: &[FileFacts], release: &Release) -> Vec<Option<(usize, usize)>> {
    let discs = release.media.len();
    let mut pairs: Vec<(f64, usize, usize, usize)> = Vec::new();
    for (f, file) in files.iter().enumerate() {
        for (m, medium) in release.media.iter().enumerate() {
            for (t, track) in medium.tracks.iter().enumerate() {
                let score = fit(file, medium.position, discs, track);
                if score > 0.6 {
                    pairs.push((score, f, m, t));
                }
            }
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out = vec![None; files.len()];
    let mut taken = std::collections::HashSet::new();
    for (_, f, m, t) in pairs {
        if out[f].is_none() && taken.insert((m, t)) {
            out[f] = Some((m, t));
        }
    }
    out
}

/// The tags a release gives its track `(medium, track)`.
pub fn changes_for_track(release: &Release, medium: usize, track: usize) -> Option<TagChanges> {
    let disc = release.media.get(medium)?;
    let entry = disc.tracks.get(track)?;
    Some(TagChanges {
        title: Some(entry.title.clone()),
        artist: Some(entry.artist.clone()),
        album: Some(release.title.clone()),
        album_artist: Some(release.artist.clone()),
        year: release.date.clone(),
        track_number: Some(entry.position.to_string()),
        track_total: Some(disc.tracks.len().to_string()),
        disc_number: Some(disc.position.to_string()),
        disc_total: Some(release.media.len().to_string()),
        mb_recording_id: entry.recording_id.clone(),
        mb_track_id: Some(entry.id.clone()),
        mb_release_id: Some(release.id.clone()),
        mb_release_group_id: release.release_group_id.clone(),
        mb_artist_id: entry.artist_id.clone(),
        mb_album_artist_id: release.artist_id.clone(),
        ..TagChanges::default()
    })
}

/// The tags one recording on one of its releases gives a single file -- the
/// one-track lookup, which needs no second request.
pub fn changes_for_recording(recording: &RecordingMatch, release: &ReleaseSummary) -> TagChanges {
    let place = release.track.as_ref();
    TagChanges {
        title: Some(recording.title.clone()),
        artist: Some(recording.artist.clone()),
        album: Some(release.title.clone()),
        album_artist: Some(release.artist.clone()),
        year: release.date.clone(),
        track_number: place.map(|p| p.position.to_string()),
        track_total: place
            .and_then(|p| p.disc_track_count)
            .map(|n| n.to_string()),
        disc_number: place.map(|p| p.disc.to_string()),
        disc_total: place.and_then(|p| p.disc_count).map(|n| n.to_string()),
        mb_recording_id: Some(recording.id.clone()),
        mb_track_id: place.map(|p| p.track_id.clone()),
        mb_release_id: Some(release.id.clone()),
        mb_release_group_id: release.release_group_id.clone(),
        mb_artist_id: recording.artist_id.clone(),
        mb_album_artist_id: release.artist_id.clone(),
        ..TagChanges::default()
    }
}

#[cfg(test)]
mod tests;
