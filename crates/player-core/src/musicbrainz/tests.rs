//! Against trimmed copies of real MusicBrainz answers (`fixtures/`, fetched
//! 2026-11-29; MusicBrainz's core data is CC0): Björk's *Post*, 1995 UK CD.

use super::*;

const RECORDING_SEARCH: &str = include_str!("fixtures/recording_search.json");
const RELEASE_SEARCH: &str = include_str!("fixtures/release_search.json");
const RELEASE: &str = include_str!("fixtures/release.json");

fn post() -> Release {
    parse_release(200, RELEASE.as_bytes()).unwrap()
}

fn file(title: &str, track: Option<u32>, duration: Option<f64>) -> FileFacts {
    FileFacts {
        title: Some(title.into()),
        track_number: track,
        disc_number: None,
        duration,
    }
}

#[test]
fn search_urls_quote_and_encode_their_terms() {
    let url =
        recording_search_url(API_ROOT, "It's \"Oh\" So Quiet", Some("Björk"), Some("  ")).unwrap();
    assert!(url.starts_with("https://musicbrainz.org/ws/2/recording?query="));
    assert!(url.ends_with("&limit=10&fmt=json"));
    let query = url
        .split("query=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();
    // recording:"It's \"Oh\" So Quiet" AND artist:"Björk" -- an empty album is left out.
    assert_eq!(
        query,
        "recording%3A%22It%27s%20%5C%22Oh%5C%22%20So%20Quiet%22%20AND%20artist%3A%22Bj%C3%B6rk%22"
    );
    assert!(recording_search_url(API_ROOT, " ", None, None).is_none());
    assert!(release_search_url(API_ROOT, "Post", None)
        .unwrap()
        .contains("release%3A%22Post%22"));
    assert_eq!(
        release_url(API_ROOT, "0119ac37-0ba6-490a-ac2f-c04b38b09164"),
        "https://musicbrainz.org/ws/2/release/0119ac37-0ba6-490a-ac2f-c04b38b09164?inc=recordings+artist-credits+release-groups+media&fmt=json"
    );
}

#[test]
fn a_recording_search_knows_where_the_song_sits_on_each_release() {
    let found = parse_recording_search(200, RECORDING_SEARCH.as_bytes()).unwrap();
    let hyperballad = &found[0];
    assert_eq!(hyperballad.title, "Hyperballad");
    assert_eq!(hyperballad.artist, "Björk");
    assert_eq!(hyperballad.score, 100);
    assert!((hyperballad.length.unwrap() - 305.586).abs() < 0.001);
    let livebox = &hyperballad.releases[1];
    assert_eq!(livebox.title, "Livebox");
    let place = livebox.track.as_ref().unwrap();
    assert_eq!(
        (place.position, place.disc, place.disc_track_count),
        (7, 2, Some(13))
    );
    // An empty date is no date.
    assert_eq!(hyperballad.releases[0].date, None);
}

#[test]
fn a_release_search_lists_editions() {
    let found = parse_release_search(200, RELEASE_SEARCH.as_bytes()).unwrap();
    assert_eq!(found[0].title, "Post");
    assert_eq!(found[0].date.as_deref(), Some("1995-06-13"));
    assert_eq!(found[0].format.as_deref(), Some("CD"));
    assert_eq!(found[0].track_count, Some(11));
    assert_eq!(found[0].kind.as_deref(), Some("Album"));
    assert!(found[0].track.is_none());
}

#[test]
fn a_release_has_every_track_in_seconds() {
    let release = post();
    assert_eq!(release.title, "Post");
    assert_eq!(release.date.as_deref(), Some("1995-06-09"));
    assert!(release.has_front_cover);
    assert_eq!(release.media.len(), 1);
    let tracks = &release.media[0].tracks;
    assert_eq!(tracks.len(), 11);
    assert_eq!(tracks[1].title, "Hyper\u{2010}Ballad");
    assert!((tracks[1].length.unwrap() - 321.533).abs() < 0.001);
    assert!(tracks[1].recording_id.is_some());
}

#[test]
fn files_match_by_number_title_and_length() {
    let release = post();
    let files = [
        // Track numbers right: matched by them.
        file("Army of Me", Some(1), Some(234.0)),
        // No number, punctuation differs from the release's: matched by title.
        file("Hyperballad", None, Some(321.0)),
        file("Its Oh So Quiet", None, None),
        // A wrong number but the right title and length beats the number alone.
        file("Isobel", Some(9), Some(347.0)),
        // Nothing like any track: left alone rather than guessed.
        file("Some Interview", None, Some(1.0)),
    ];
    let matched = match_files(&files, &release);
    assert_eq!(matched[0], Some((0, 0)));
    assert_eq!(matched[1], Some((0, 1)));
    assert_eq!(matched[2], Some((0, 3)));
    assert_eq!(matched[3], Some((0, 6)));
    assert_eq!(matched[4], None);
}

#[test]
fn no_track_is_given_to_two_files() {
    let release = post();
    let files = [file("Enjoy", None, None), file("Enjoy", None, None)];
    let matched = match_files(&files, &release);
    assert_eq!(matched.iter().filter(|m| m.is_some()).count(), 1);
}

#[test]
fn a_release_track_makes_picard_style_tags() {
    let release = post();
    let changes = changes_for_track(&release, 0, 2).unwrap();
    assert_eq!(changes.title.as_deref(), Some("The Modern Things"));
    assert_eq!(changes.artist.as_deref(), Some("Björk"));
    assert_eq!(changes.album.as_deref(), Some("Post"));
    assert_eq!(changes.year.as_deref(), Some("1995-06-09"));
    assert_eq!(changes.track_number.as_deref(), Some("3"));
    assert_eq!(changes.track_total.as_deref(), Some("11"));
    assert_eq!(changes.disc_number.as_deref(), Some("1"));
    assert_eq!(changes.disc_total.as_deref(), Some("1"));
    assert_eq!(changes.mb_release_id.as_deref(), Some(release.id.as_str()));
    assert_eq!(
        changes.mb_recording_id.as_deref(),
        Some("c13c35df-b6d6-4a48-9f05-91cc1308407b")
    );
    assert_eq!(
        changes.mb_album_artist_id.as_deref(),
        Some("87c5dedd-371d-4a53-9f7f-80522fb7f3cb")
    );
    assert!(
        changes.genre.is_none(),
        "genre is the listener's, never overwritten"
    );
    assert!(changes_for_track(&release, 1, 0).is_none());
}

#[test]
fn a_recording_on_a_release_makes_tags_for_one_file() {
    let found = parse_recording_search(200, RECORDING_SEARCH.as_bytes()).unwrap();
    let changes = changes_for_recording(&found[0], &found[0].releases[1]);
    assert_eq!(changes.title.as_deref(), Some("Hyperballad"));
    assert_eq!(changes.album.as_deref(), Some("Livebox"));
    assert_eq!(changes.track_number.as_deref(), Some("7"));
    assert_eq!(changes.disc_number.as_deref(), Some("2"));
    assert_eq!(changes.year.as_deref(), Some("2003"));
}

#[test]
fn a_busy_or_missing_answer_is_said() {
    let busy =
        br#"{"error": "The MusicBrainz web server is currently busy. Please try again later."}"#;
    assert_eq!(parse_release(503, busy), Err(MusicBrainzError::RateLimited));
    assert_eq!(parse_release(404, b"{}"), Err(MusicBrainzError::NotFound));
    assert!(matches!(
        parse_release_search(200, b"<html>"),
        Err(MusicBrainzError::Malformed(_))
    ));
}
