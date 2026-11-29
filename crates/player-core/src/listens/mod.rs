//! Scrobbling to listening services (Phase 4 M4): ListenBrainz now, Last.fm next.
//!
//! The music server already hears about server tracks (Phase 2 M4) and forwards
//! them itself, so this is for local files (tasks/phase-4.md decision 26). Like
//! `subsonic`, the protocol is here and the transport is not (decision 28): this
//! module builds requests and reads answers, `http.rs` sends them natively with
//! ureq, and the web shell sends the same bytes with `fetch` through
//! `player-rt-wasm`. When a play counts is not decided here at all -- that is
//! `subsonic::scrobble::ScrobbleTracker`'s rule, shared (decision 27).
//!
//! [`ListenQueue`] is the one piece with state: every play is queued before it is
//! sent, so a play made offline arrives later instead of being lost (decision 29).

use serde::{Deserialize, Serialize};

#[cfg(not(target_arch = "wasm32"))]
pub mod http;
pub mod lastfm;
pub mod listenbrainz;

/// One play, as every service describes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listen {
    pub artist: String,
    pub track: String,
    #[serde(default)]
    pub album: Option<String>,
    /// Whole seconds, when known.
    #[serde(default)]
    pub duration_seconds: Option<u32>,
    /// When the play *began*, in seconds since the epoch -- what both services
    /// ask for, and not the moment it was sent.
    pub listened_at: u64,
}

impl Listen {
    /// A play of `track` by `artist`, or `None` when either is missing or blank:
    /// neither service accepts a play without both (decision 31).
    pub fn new(
        artist: Option<&str>,
        track: Option<&str>,
        album: Option<&str>,
        duration_seconds: f64,
        listened_at: u64,
    ) -> Option<Self> {
        let clean = |s: Option<&str>| s.map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        Some(Self {
            artist: clean(artist)?,
            track: clean(track)?,
            album: clean(album),
            duration_seconds: (duration_seconds.is_finite() && duration_seconds >= 1.0)
                .then(|| duration_seconds.round() as u32),
            listened_at,
        })
    }
}

/// Plays waiting to be sent, oldest first. Serialised whole to wherever the shell
/// keeps it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ListenQueue {
    pending: Vec<Listen>,
}

impl ListenQueue {
    /// The most plays kept waiting. Past this the oldest go: a listener offline
    /// for a month loses the start of it rather than the app growing without
    /// bound.
    pub const MAX_PENDING: usize = 2000;

    pub fn new() -> Self {
        Self::default()
    }

    /// Reads a queue back. Anything unreadable is an empty queue, not an error:
    /// a corrupt file should cost the plays in it, never stop the app starting.
    pub fn from_json(json: &str) -> Self {
        serde_json::from_str(json).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{\"pending\":[]}".to_string())
    }

    /// Queues a play. The same play twice -- same start time, artist and title --
    /// is one play, so a tick delivered twice cannot double-count.
    pub fn push(&mut self, listen: Listen) {
        let duplicate = self.pending.iter().any(|l| {
            l.listened_at == listen.listened_at
                && l.artist == listen.artist
                && l.track == listen.track
        });
        if duplicate {
            return;
        }
        self.pending.push(listen);
        if self.pending.len() > Self::MAX_PENDING {
            let excess = self.pending.len() - Self::MAX_PENDING;
            self.pending.drain(..excess);
        }
    }

    /// The oldest `n` plays, for one request.
    pub fn batch(&self, n: usize) -> &[Listen] {
        &self.pending[..n.min(self.pending.len())]
    }

    /// Forgets the oldest `n` plays, once a service has accepted them.
    pub fn remove(&mut self, n: usize) {
        self.pending.drain(..n.min(self.pending.len()));
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

/// The services a play can go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Service {
    ListenBrainz,
    LastFm,
}

impl Service {
    pub const ALL: [Service; 2] = [Service::ListenBrainz, Service::LastFm];

    /// The name both shells use for it.
    pub fn id(self) -> &'static str {
        match self {
            Service::ListenBrainz => "listenbrainz",
            Service::LastFm => "lastfm",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }

    /// Plays per request.
    pub fn batch(self) -> usize {
        match self {
            Service::ListenBrainz => listenbrainz::BATCH,
            Service::LastFm => lastfm::BATCH,
        }
    }
}

/// One queue per service (M4b): a play goes to each service that is set up,
/// and each sends at its own pace -- one being down must not hold up the other.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Queues {
    #[serde(default)]
    listenbrainz: ListenQueue,
    #[serde(default)]
    lastfm: ListenQueue,
}

impl Queues {
    /// Reads queues back. M4a's file held a single queue, which was
    /// ListenBrainz's, and is read as that; anything unreadable is empty.
    pub fn from_json(json: &str) -> Self {
        let value: serde_json::Value = match serde_json::from_str(json) {
            Ok(value) => value,
            Err(_) => return Self::default(),
        };
        if value.get("pending").is_some() {
            return Self {
                listenbrainz: ListenQueue::from_json(json),
                lastfm: ListenQueue::default(),
            };
        }
        serde_json::from_value(value).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn get(&self, service: Service) -> &ListenQueue {
        match service {
            Service::ListenBrainz => &self.listenbrainz,
            Service::LastFm => &self.lastfm,
        }
    }

    pub fn get_mut(&mut self, service: Service) -> &mut ListenQueue {
        match service {
            Service::ListenBrainz => &mut self.listenbrainz,
            Service::LastFm => &mut self.lastfm,
        }
    }
}

/// Why a request to a listening service did not succeed, in terms of what to do
/// about it -- the `subsonic::FailureKind` idea, for these services.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ListenError {
    /// Nothing answered, or the answer never arrived.
    #[error("could not reach the service: {0}")]
    Transport(String),
    /// The credentials were refused. The one failure that stops the queue
    /// flushing: sending the same plays with the same token again is pointless.
    #[error("the service did not accept the credentials: {0}")]
    Credentials(String),
    /// The service answered with an error of its own, in its own JSON.
    #[error("the service answered HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("the service's answer could not be read: {0}")]
    Malformed(String),
    /// The service answered with an error code of its own (Last.fm's), and
    /// whether that code means "try again later".
    #[error("the service refused: {message} (error {code})")]
    Service {
        code: u32,
        message: String,
        transient: bool,
    },
}

impl ListenError {
    /// Worth sending again later: the network, or the service being briefly
    /// unwell or rate limiting. A 4xx other than those is the request itself.
    ///
    /// An answer that is not the API's JSON at all -- a "verifying your browser"
    /// page, a proxy's error page -- is `Transport`, so transient, whatever its
    /// status: ListenBrainz has been seen serving a bot check to the desktop
    /// client intermittently, and a play must never be dropped over one.
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Transport(_) => true,
            Self::Http { status, .. } => *status >= 500 || *status == 408 || *status == 429,
            Self::Service { transient, .. } => *transient,
            Self::Credentials(_) | Self::Malformed(_) => false,
        }
    }

    /// Whether a failure means the service looked at these plays and refused them
    /// for themselves -- the only failure a queue may drop a batch for, since
    /// sending it again would be refused again. Everything else keeps the plays.
    pub fn refuses_the_plays(&self) -> bool {
        match self {
            Self::Http { .. } | Self::Service { .. } => !self.is_transient(),
            Self::Transport(_) | Self::Credentials(_) | Self::Malformed(_) => false,
        }
    }

    /// A short, stable name for the shells: `transport`, `credentials`, `http`,
    /// `malformed` -- so neither reads message text to decide what to show.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Transport(_) => "transport",
            Self::Credentials(_) => "credentials",
            Self::Http { .. } => "http",
            Self::Malformed(_) => "malformed",
            Self::Service { .. } => "service",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listen(at: u64) -> Listen {
        Listen::new(Some("Artist"), Some("Title"), None, 200.0, at).unwrap()
    }

    #[test]
    fn a_play_needs_an_artist_and_a_title() {
        assert!(Listen::new(None, Some("t"), None, 0.0, 1).is_none());
        assert!(Listen::new(Some("  "), Some("t"), None, 0.0, 1).is_none());
        assert!(Listen::new(Some("a"), Some(""), None, 0.0, 1).is_none());
        let l = Listen::new(Some(" a "), Some("t"), Some(" "), 183.6, 9).unwrap();
        assert_eq!(
            (l.artist.as_str(), l.album.clone(), l.duration_seconds),
            ("a", None, Some(184))
        );
        assert_eq!(
            Listen::new(Some("a"), Some("t"), None, 0.0, 1)
                .unwrap()
                .duration_seconds,
            None
        );
    }

    #[test]
    fn the_queue_keeps_order_and_forgets_what_was_sent() {
        let mut q = ListenQueue::new();
        for at in 0..5 {
            q.push(listen(at));
        }
        assert_eq!(
            q.batch(2).iter().map(|l| l.listened_at).collect::<Vec<_>>(),
            [0, 1]
        );
        q.remove(2);
        assert_eq!(
            q.batch(10)
                .iter()
                .map(|l| l.listened_at)
                .collect::<Vec<_>>(),
            [2, 3, 4]
        );
        q.remove(99);
        assert!(q.is_empty());
    }

    #[test]
    fn the_same_play_twice_is_one_play() {
        let mut q = ListenQueue::new();
        q.push(listen(7));
        q.push(listen(7));
        assert_eq!(q.len(), 1);
    }

    #[test]
    fn a_full_queue_drops_the_oldest() {
        let mut q = ListenQueue::new();
        for at in 0..(ListenQueue::MAX_PENDING as u64 + 5) {
            q.push(listen(at));
        }
        assert_eq!(q.len(), ListenQueue::MAX_PENDING);
        assert_eq!(q.batch(1)[0].listened_at, 5);
    }

    #[test]
    fn the_queue_survives_a_round_trip_and_a_corrupt_file_is_empty() {
        let mut q = ListenQueue::new();
        q.push(listen(1));
        assert_eq!(ListenQueue::from_json(&q.to_json()), q);
        assert!(ListenQueue::from_json("not json").is_empty());
    }

    #[test]
    fn m4a_s_single_queue_is_read_as_listenbrainz_s() {
        let mut old = ListenQueue::new();
        old.push(listen(3));
        let queues = Queues::from_json(&old.to_json());
        assert_eq!(queues.get(Service::ListenBrainz).len(), 1);
        assert!(queues.get(Service::LastFm).is_empty());
        let mut both = Queues::default();
        both.get_mut(Service::LastFm).push(listen(4));
        assert_eq!(Queues::from_json(&both.to_json()), both);
        assert_eq!(Queues::from_json("garbage"), Queues::default());
    }

    #[test]
    fn only_a_refusal_in_the_service_s_own_words_drops_plays() {
        assert!(ListenError::Http {
            status: 400,
            message: String::new()
        }
        .refuses_the_plays());
        assert!(!ListenError::Http {
            status: 503,
            message: String::new()
        }
        .refuses_the_plays());
        assert!(!ListenError::Malformed("x".into()).refuses_the_plays());
        assert!(!ListenError::Transport("x".into()).refuses_the_plays());
        assert!(!ListenError::Credentials("x".into()).refuses_the_plays());
    }

    #[test]
    fn only_the_network_and_the_service_being_unwell_are_retried() {
        assert!(ListenError::Transport("x".into()).is_transient());
        for status in [500, 503, 429, 408] {
            assert!(ListenError::Http {
                status,
                message: String::new()
            }
            .is_transient());
        }
        assert!(!ListenError::Http {
            status: 400,
            message: String::new()
        }
        .is_transient());
        assert!(!ListenError::Credentials("x".into()).is_transient());
    }
}
