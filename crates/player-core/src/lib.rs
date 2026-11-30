//! `player-core` -- decode + (native) output. Shared by the Tauri desktop
//! shell directly and by `player-rt-wasm` for the web build. See
//! `ARCHITECTURE.md` and PLAN.md §5.

pub mod analysis;
pub mod channels;
pub mod crossfade;
pub mod decode;
pub mod eq;
pub mod error;
/// The desktop shell's library. Native only: a browser has handles rather than
/// paths, so the two shells cannot share a scanner (M7 decision 3).
#[cfg(not(target_arch = "wasm32"))]
pub mod library;
pub mod listens;
pub mod loudness;
pub mod lyrics;
pub mod musicbrainz;
pub mod onset;
pub mod phase;
#[cfg(not(target_arch = "wasm32"))]
pub mod playback;
/// Tracks read over HTTP (Phase 2 M2). Native-only for `subsonic::http`'s
/// reason: the web build fetches bytes in the browser and feeds them through
/// `InMemorySource` instead.
#[cfg(not(target_arch = "wasm32"))]
pub mod remote;
pub mod replaygain;
pub mod resample;
pub mod source;
pub mod spectrum;
pub mod stream;
/// The Subsonic/OpenSubsonic protocol (Phase 2). Cross-target and IO-free by
/// design -- the shells move the bytes, this decides what they mean.
pub mod subsonic;
pub mod tags;
pub mod tagwrite;
pub mod tap;
pub mod tempo;

pub use analysis::{
    MeterSnapshot, Meters, MusicalSnapshot, BAND_COUNT, FFT_SIZE, GONIOMETER_POINTS, MUSICAL_FIELDS,
};
pub use channels::{adapt_channels, ChannelShape};
pub use decode::{decode_all, DecodedAudio};
pub use eq::{
    magnitude_response, EqCoefficients, EqProcessor, EqSettings, BAND_FREQUENCIES, EQ_BANDS,
};
pub use error::PlayerError;
#[cfg(not(target_arch = "wasm32"))]
pub use library::{Library, LibraryTrack, Playlist, ScanSummary};
pub use loudness::{LoudnessMeter, LoudnessReading};
pub use phase::{goniometer_points, CorrelationMeter};
#[cfg(not(target_arch = "wasm32"))]
pub use playback::Playback;
#[cfg(not(target_arch = "wasm32"))]
pub use remote::RemoteSource;
pub use source::{InMemorySource, LocalFile, PlaybackSource};
pub use spectrum::SpectrumAnalyzer;
pub use stream::{buffering_after_frames, StreamingDecoder, BUFFERING_AFTER_SECONDS};
pub use subsonic::{Credentials, Server, SubsonicError};
pub use tags::{read_tags, CoverArt, TrackTags};
pub use tap::{AnalysisTap, TapCursor, TapRead};
