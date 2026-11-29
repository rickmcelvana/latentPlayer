//! ReplayGain (Phase 4 M2): per-track playback level from a file's tags.
//!
//! The tags are read once per track, off the same probe the decoder already makes, and
//! travel with the track's boundary so the level changes when its first sample reaches
//! the device rather than when the decoder opened it (tasks/phase-4.md decision 9). The
//! gain itself is applied after the analysis tap, beside the volume, so no meter ever
//! measures it (decision 8).
//!
//! The arithmetic here is mirrored, line for line, in `app/src/replayGain.ts` for the web
//! shell's AudioWorklet; `/replaygain.html` holds the two to each other.

use serde::{Deserialize, Serialize};
use symphonia::core::formats::FormatReader;
use symphonia::core::meta::{MetadataRevision, StandardTag};

/// The four values a file can carry. Gains in dB, peaks as linear sample magnitude
/// (1.0 = full scale). `None` where the file says nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ReplayGainTags {
    pub track_gain_db: Option<f32>,
    pub track_peak: Option<f32>,
    pub album_gain_db: Option<f32>,
    pub album_peak: Option<f32>,
}

impl ReplayGainTags {
    /// Folds one metadata revision's ReplayGain tags in, later revisions overwriting
    /// earlier ones (the order `tags::read_tags` explains).
    pub fn apply_revision(&mut self, revision: &MetadataRevision) {
        for tag in &revision.media.tags {
            match tag.std.as_ref() {
                Some(StandardTag::ReplayGainTrackGain(v)) => {
                    self.track_gain_db = parse_gain(v).or(self.track_gain_db)
                }
                Some(StandardTag::ReplayGainTrackPeak(v)) => {
                    self.track_peak = parse_peak(v).or(self.track_peak)
                }
                Some(StandardTag::ReplayGainAlbumGain(v)) => {
                    self.album_gain_db = parse_gain(v).or(self.album_gain_db)
                }
                Some(StandardTag::ReplayGainAlbumPeak(v)) => {
                    self.album_peak = parse_peak(v).or(self.album_peak)
                }
                _ => {}
            }
        }
    }

    /// True when the file carries a track or album gain -- the case a measurement
    /// is never needed for.
    pub fn has_gain(&self) -> bool {
        self.track_gain_db.is_some() || self.album_gain_db.is_some()
    }

    /// These tags, or `measured` when they carry no gain (Phase 4 decision 15).
    pub fn or_measured(self, measured: Option<ReplayGainTags>) -> Self {
        match measured {
            Some(measured) if !self.has_gain() => measured,
            _ => self,
        }
    }

    /// Everything a probed container's metadata log says, oldest revision first.
    pub fn from_format(format: &mut dyn FormatReader) -> Self {
        let mut tags = Self::default();
        let mut metadata = format.metadata();
        loop {
            if let Some(revision) = metadata.current() {
                tags.apply_revision(revision);
            }
            if metadata.pop().is_none() {
                break;
            }
        }
        tags
    }
}

/// Which gain to use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplayGainMode {
    #[default]
    Off,
    /// Each track at the same loudness. Falls back to the album gain.
    Track,
    /// Each album at the same loudness, its tracks keeping their relative levels. Falls
    /// back to the track gain.
    Album,
}

/// The listener's setting.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayGainSettings {
    pub mode: ReplayGainMode,
    /// Added to a tagged file's gain. Untagged files are not affected.
    pub preamp_db: f32,
    /// Limits the gain to `1 / peak` when the tags carry a peak, so boosting a quiet
    /// track never pushes its loudest sample past full scale.
    pub prevent_clipping: bool,
}

impl Default for ReplayGainSettings {
    fn default() -> Self {
        Self {
            mode: ReplayGainMode::Off,
            preamp_db: 0.0,
            prevent_clipping: true,
        }
    }
}

/// The preamp's range. Wider than any real use, narrow enough that a stray value
/// cannot make the output deafening.
pub const PREAMP_LIMIT_DB: f32 = 15.0;

/// The linear factor to play a track with these tags at, under these settings.
pub fn linear_gain(settings: &ReplayGainSettings, tags: &ReplayGainTags) -> f32 {
    let (gain_db, peak) = match settings.mode {
        ReplayGainMode::Off => return 1.0,
        ReplayGainMode::Track => (
            tags.track_gain_db.or(tags.album_gain_db),
            tags.track_peak.or(tags.album_peak),
        ),
        ReplayGainMode::Album => (
            tags.album_gain_db.or(tags.track_gain_db),
            tags.album_peak.or(tags.track_peak),
        ),
    };
    let Some(gain_db) = gain_db else {
        return 1.0;
    };
    let preamp = settings.preamp_db.clamp(-PREAMP_LIMIT_DB, PREAMP_LIMIT_DB);
    let mut linear = 10f32.powf((gain_db + preamp) / 20.0);
    if settings.prevent_clipping {
        if let Some(peak) = peak.filter(|p| *p > 0.0) {
            linear = linear.min(1.0 / peak);
        }
    }
    linear
}

/// ReplayGain 2.0's reference loudness (Phase 4 decision 13).
pub const REFERENCE_LUFS: f32 = -18.0;

/// What measuring a file found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Measured {
    /// The file carries its own gain; nothing was decoded.
    Tagged,
    /// Its loudness, as a ReplayGain track gain and true peak.
    Loudness { gain_db: f32, peak: f32 },
    /// Silence (or too short to gate): no gain would mean anything.
    Silent,
}

impl Measured {
    /// As tags a source can carry, or `None` when there is nothing to apply.
    pub fn as_tags(&self) -> Option<ReplayGainTags> {
        match *self {
            Measured::Loudness { gain_db, peak } => Some(ReplayGainTags {
                track_gain_db: Some(gain_db),
                track_peak: Some(peak),
                album_gain_db: None,
                album_peak: None,
            }),
            _ => None,
        }
    }
}

/// Decodes `source` end to end through the BS.1770 meter the metering suite uses
/// and returns its ReplayGain -- or `Tagged` without decoding, when the file carries
/// its own (decision 15). Slow by nature (a whole file's decode); call it off the
/// audio path and off the UI thread.
pub fn measure(
    source: &dyn crate::source::PlaybackSource,
) -> Result<Measured, crate::error::PlayerError> {
    let mut decoder = crate::stream::StreamingDecoder::open(source)?;
    if decoder.replay_gain().has_gain() {
        return Ok(Measured::Tagged);
    }
    let mut meter =
        crate::loudness::LoudnessMeter::new(decoder.sample_rate(), decoder.channels().max(1));
    while let Some(block) = decoder.next_block()? {
        meter.push(block);
    }
    let reading = meter.reading();
    if reading.integrated <= crate::loudness::FLOOR_LUFS {
        return Ok(Measured::Silent);
    }
    let peak = 10f32.powf(reading.true_peak / 20.0);
    Ok(Measured::Loudness {
        gain_db: REFERENCE_LUFS - reading.integrated,
        peak,
    })
}

/// `"-6.54 dB"`, `"+2.1dB"`, `"-6.54"` -> dB. Anything else -> `None`.
pub fn parse_gain(value: &str) -> Option<f32> {
    let trimmed = value.trim();
    let number = trimmed
        .strip_suffix("dB")
        .or_else(|| trimmed.strip_suffix("db"))
        .or_else(|| trimmed.strip_suffix("DB"))
        .unwrap_or(trimmed)
        .trim();
    let gain: f32 = number.parse().ok()?;
    // Real gains sit within about +-30dB; a wild value is a broken tag, not an
    // instruction to play something 200dB louder.
    (gain.is_finite() && gain.abs() <= 60.0).then_some(gain)
}

/// `"0.988"` -> 0.988. Must be positive and finite.
pub fn parse_peak(value: &str) -> Option<f32> {
    let peak: f32 = value.trim().parse().ok()?;
    (peak.is_finite() && peak > 0.0).then_some(peak)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(
        track: Option<f32>,
        tpeak: Option<f32>,
        album: Option<f32>,
        apeak: Option<f32>,
    ) -> ReplayGainTags {
        ReplayGainTags {
            track_gain_db: track,
            track_peak: tpeak,
            album_gain_db: album,
            album_peak: apeak,
        }
    }

    fn settings(mode: ReplayGainMode) -> ReplayGainSettings {
        ReplayGainSettings {
            mode,
            ..ReplayGainSettings::default()
        }
    }

    /// A stereo 16-bit WAV of a 1kHz sine at `amplitude` (1.0 = full scale).
    fn sine_wav(seconds: f32, amplitude: f32) -> crate::source::InMemorySource {
        let rate = 48_000u32;
        let frames = (rate as f32 * seconds) as usize;
        let mut out = Vec::with_capacity(44 + frames * 4);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((36 + frames * 4) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 4).to_le_bytes());
        out.extend_from_slice(&4u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&((frames * 4) as u32).to_le_bytes());
        for i in 0..frames {
            let t = i as f32 / rate as f32;
            let s = ((2.0 * std::f32::consts::PI * 1000.0 * t).sin() * amplitude * 32767.0) as i16;
            out.extend_from_slice(&s.to_le_bytes());
            out.extend_from_slice(&s.to_le_bytes());
        }
        crate::source::InMemorySource::new(out, Some("wav".to_string()))
    }

    /// EBU Tech 3341's first test signal: a 1kHz sine at -23dBFS in both channels
    /// reads -23.0 LUFS. So one at -20dBFS reads -20 LUFS, and ReplayGain 2.0
    /// (-18 LUFS) asks for +2dB of it.
    #[test]
    fn measures_a_reference_tone_to_the_ebu_figure() {
        let measured = measure(&sine_wav(6.0, 0.1)).unwrap();
        let Measured::Loudness { gain_db, peak } = measured else {
            panic!("expected a loudness, got {measured:?}");
        };
        assert!((gain_db - 2.0).abs() < 0.05, "gain {gain_db}");
        assert!((peak - 0.1).abs() < 0.005, "peak {peak}");
    }

    #[test]
    fn silence_measures_as_silent() {
        assert_eq!(measure(&sine_wav(3.0, 0.0)).unwrap(), Measured::Silent);
    }

    #[test]
    fn a_measurement_reaches_the_decoder_under_the_files_own_tags() {
        let measured = ReplayGainTags {
            track_gain_db: Some(4.0),
            track_peak: Some(0.2),
            album_gain_db: None,
            album_peak: None,
        };
        let source = crate::source::MeasuredSource {
            inner: Box::new(sine_wav(0.5, 0.1)),
            measured,
        };
        let decoder = crate::stream::StreamingDecoder::open(&source).unwrap();
        assert_eq!(decoder.replay_gain(), measured);
        // And a file's own gain is never replaced by one.
        let own = tags(Some(-2.0), None, None, None);
        assert_eq!(own.or_measured(Some(measured)), own);
    }

    #[test]
    fn gain_strings_parse_the_ways_taggers_write_them() {
        assert_eq!(parse_gain("-6.54 dB"), Some(-6.54));
        assert_eq!(parse_gain("+2.10 dB"), Some(2.1));
        assert_eq!(parse_gain("-6.54dB"), Some(-6.54));
        assert_eq!(parse_gain(" -3 "), Some(-3.0));
        assert_eq!(parse_gain("loud"), None);
        assert_eq!(parse_gain("-250 dB"), None);
        assert_eq!(parse_peak("0.988"), Some(0.988));
        assert_eq!(parse_peak("0"), None);
        assert_eq!(parse_peak("-1"), None);
    }

    #[test]
    fn off_and_untagged_leave_the_level_alone() {
        let t = tags(Some(-9.0), Some(0.9), None, None);
        assert_eq!(linear_gain(&settings(ReplayGainMode::Off), &t), 1.0);
        assert_eq!(
            linear_gain(&settings(ReplayGainMode::Track), &ReplayGainTags::default()),
            1.0
        );
    }

    #[test]
    fn track_mode_applies_the_track_gain() {
        let t = tags(Some(-6.0), Some(0.5), Some(-3.0), Some(0.6));
        let g = linear_gain(&settings(ReplayGainMode::Track), &t);
        assert!((g - 10f32.powf(-6.0 / 20.0)).abs() < 1e-6);
    }

    #[test]
    fn each_mode_falls_back_to_the_other() {
        let album_only = tags(None, None, Some(-3.0), None);
        let track_only = tags(Some(-5.0), None, None, None);
        let db = |g: f32| 20.0 * g.log10();
        assert!(
            (db(linear_gain(&settings(ReplayGainMode::Track), &album_only)) + 3.0).abs() < 1e-4
        );
        assert!(
            (db(linear_gain(&settings(ReplayGainMode::Album), &track_only)) + 5.0).abs() < 1e-4
        );
    }

    #[test]
    fn clipping_protection_caps_a_boost_at_the_peak() {
        // +6dB would double the level; a peak of 0.8 allows only 1.25x.
        let t = tags(Some(6.0), Some(0.8), None, None);
        let g = linear_gain(&settings(ReplayGainMode::Track), &t);
        assert!((g - 1.25).abs() < 1e-6, "{g}");
        let unprotected = ReplayGainSettings {
            prevent_clipping: false,
            ..settings(ReplayGainMode::Track)
        };
        assert!((linear_gain(&unprotected, &t) - 10f32.powf(0.3)).abs() < 1e-5);
    }

    #[test]
    fn the_preamp_adds_and_is_clamped() {
        let t = tags(Some(-10.0), None, None, None);
        let s = ReplayGainSettings {
            preamp_db: 4.0,
            ..settings(ReplayGainMode::Track)
        };
        assert!((20.0 * linear_gain(&s, &t).log10() + 6.0).abs() < 1e-4);
        let wild = ReplayGainSettings {
            preamp_db: 100.0,
            prevent_clipping: false,
            ..settings(ReplayGainMode::Track)
        };
        assert!((20.0 * linear_gain(&wild, &t).log10() - 5.0).abs() < 1e-4);
    }
}
