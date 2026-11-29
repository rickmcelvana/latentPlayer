//! Crossfade (Phase 4 M3): the outgoing track's last seconds mixed into the
//! incoming track's first, in the producer, before the ring.
//!
//! Two pieces, used by both producers -- `playback::decoder_loop` natively and
//! the web's `WasmDecoder` -- so the shells cannot disagree about what a
//! crossfade is (tasks/phase-4.md decision 21):
//!
//! - [`Tail`] holds back the end of whatever is being decoded. It grows a little
//!   with every block rather than being collected at the end (decision 22): the
//!   native ring is about 170ms, so a producer that stopped pushing to gather
//!   seconds of audio would underrun. When the track ends, the held samples are
//!   exactly its last ones -- either the fade's outgoing half, or, when nothing
//!   fades, pushed as they are, which keeps the hand-off gapless sample for
//!   sample.
//! - [`Overlap`] mixes a taken tail into the incoming track's first blocks on an
//!   equal-power curve (decision 23).
//!
//! All counts here are interleaved samples in the output's shape, which is the
//! same for every track (the producers convert each one to it), so a tail from
//! one track can be mixed into the next without knowing either's source format.

use std::collections::VecDeque;
use std::f32::consts::FRAC_PI_2;

use crate::replaygain::{linear_gain, ReplayGainSettings, ReplayGainTags};

/// The longest crossfade either shell offers, in seconds. The setting is
/// clamped to it, which also bounds the memory a tail can hold.
pub const MAX_SECONDS: f32 = 10.0;

/// The tail length in frames for `seconds` at `out_rate`, clamped to
/// `0..=MAX_SECONDS`. Zero is off.
pub fn frames_for(seconds: f32, out_rate: u32) -> usize {
    if !seconds.is_finite() || seconds <= 0.0 {
        return 0;
    }
    (seconds.min(MAX_SECONDS) * out_rate as f32).round() as usize
}

/// The end of the track being decoded, held back from the ring.
pub struct Tail {
    held: VecDeque<f32>,
    channels: usize,
    /// How much to hold, in samples. Zero passes everything straight through.
    capacity: usize,
}

impl Tail {
    pub fn new(channels: u16) -> Self {
        Self {
            held: VecDeque::new(),
            channels: usize::from(channels.max(1)),
            capacity: 0,
        }
    }

    /// Sets how many frames to hold. Shrinking it releases the excess on the
    /// next [`pass`](Self::pass); zero turns holding off.
    pub fn set_capacity_frames(&mut self, frames: usize) {
        self.capacity = frames * self.channels;
    }

    /// Frames currently held.
    pub fn held_frames(&self) -> usize {
        self.held.len() / self.channels
    }

    /// Takes `block` in and appends to `out` whatever may go to the ring now,
    /// oldest first. Holds back at most half of `block` each time, until the
    /// tail is full -- so the producer always moves audio forward, at no less
    /// than half the rate it decodes.
    pub fn pass(&mut self, block: &[f32], out: &mut Vec<f32>) {
        let half_frames = block.len() / self.channels / 2;
        let room = self.capacity.saturating_sub(self.held.len());
        let keep = room.min(half_frames * self.channels);
        let target = (self.held.len() + keep).min(self.capacity);
        self.held.extend(block.iter().copied());
        let release = self.held.len() - target;
        out.extend(self.held.drain(..release));
    }

    /// Everything held, oldest first, leaving the tail empty.
    pub fn take(&mut self) -> Vec<f32> {
        self.held.drain(..).collect()
    }

    /// Forgets what is held, for a seek: the samples either side of one are
    /// unrelated, so a tail from before it is not this track's end.
    pub fn clear(&mut self) {
        self.held.clear();
    }
}

/// The outgoing track's gain relative to the incoming one's (decision 24).
///
/// From the boundary on, the output stage applies the incoming track's
/// ReplayGain to everything, the tail included; scaling the tail by this first
/// is what makes the outgoing track still fade at its own level.
pub fn tail_ratio(
    settings: &ReplayGainSettings,
    outgoing: &ReplayGainTags,
    incoming: &ReplayGainTags,
) -> f32 {
    let incoming = linear_gain(settings, incoming);
    if incoming <= 0.0 || !incoming.is_finite() {
        return 1.0;
    }
    linear_gain(settings, outgoing) / incoming
}

/// The outgoing and incoming gains at `t` through a fade, `0..=1`: a cosine
/// and a sine, whose squares sum to one, so two unrelated signals keep their
/// combined power the whole way across.
pub fn gains(t: f32) -> (f32, f32) {
    let a = t.clamp(0.0, 1.0) * FRAC_PI_2;
    (a.cos(), a.sin())
}

/// A taken tail being mixed into the start of the incoming track.
pub struct Overlap {
    tail: Vec<f32>,
    /// Samples of the tail already mixed.
    pos: usize,
    channels: usize,
    frames: usize,
    ratio: f32,
}

impl Overlap {
    /// `tail` is a [`Tail::take`]; the fade lasts exactly as long as it does.
    pub fn new(tail: Vec<f32>, channels: u16, ratio: f32) -> Self {
        let channels = usize::from(channels.max(1));
        let frames = tail.len() / channels;
        Self {
            tail,
            pos: 0,
            channels,
            frames,
            ratio,
        }
    }

    pub fn is_done(&self) -> bool {
        self.pos >= self.frames * self.channels
    }

    /// Fades `incoming` in and the tail out across as much of it as the tail
    /// still covers, in place. Past the tail's end `incoming` is untouched.
    pub fn mix(&mut self, incoming: &mut [f32]) {
        let mut i = 0;
        while i + self.channels <= incoming.len() && !self.is_done() {
            let (out_gain, in_gain) = self.gains_at(self.pos / self.channels);
            for ch in 0..self.channels {
                let tail = self.tail[self.pos + ch] * self.ratio;
                incoming[i + ch] = incoming[i + ch] * in_gain + tail * out_gain;
            }
            i += self.channels;
            self.pos += self.channels;
        }
    }

    /// The rest of the tail, faded out against silence, for an incoming track
    /// that ended before its fade did. Appends to `out`; done afterwards.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        while !self.is_done() {
            let (out_gain, _) = self.gains_at(self.pos / self.channels);
            for ch in 0..self.channels {
                out.push(self.tail[self.pos + ch] * self.ratio * out_gain);
            }
            self.pos += self.channels;
        }
    }

    /// Frame `frame`'s gains, sampled at the frame's centre so a fade of any
    /// length is symmetric: neither end is quite silent nor quite full.
    fn gains_at(&self, frame: usize) -> (f32, f32) {
        gains((frame as f32 + 0.5) / self.frames as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replaygain::ReplayGainMode;

    fn ramp(n: usize, from: f32) -> Vec<f32> {
        (0..n).map(|i| from + i as f32).collect()
    }

    #[test]
    fn a_tail_that_is_not_faded_is_the_input_exactly() {
        // The gapless guarantee: holding back and then flushing changes nothing
        // but when samples arrive.
        let mut tail = Tail::new(2);
        tail.set_capacity_frames(300);
        let mut out = Vec::new();
        let mut input = Vec::new();
        for block in 0..40 {
            let b = ramp(2 * 37, (block * 74) as f32);
            input.extend_from_slice(&b);
            tail.pass(&b, &mut out);
        }
        assert_eq!(tail.held_frames(), 300);
        out.extend(tail.take());
        assert_eq!(out, input);
    }

    #[test]
    fn at_most_half_of_each_block_is_held() {
        let mut tail = Tail::new(2);
        tail.set_capacity_frames(10_000);
        let mut out = Vec::new();
        tail.pass(&vec![0.0; 2 * 100], &mut out);
        assert_eq!(out.len(), 2 * 50, "the ring still gets half");
        assert_eq!(tail.held_frames(), 50);
    }

    #[test]
    fn a_full_tail_passes_everything_on_and_a_smaller_one_lets_go() {
        let mut tail = Tail::new(1);
        tail.set_capacity_frames(10);
        let mut out = Vec::new();
        for _ in 0..10 {
            tail.pass(&[1.0; 8], &mut out);
        }
        assert_eq!(tail.held_frames(), 10);
        out.clear();
        tail.pass(&[1.0; 8], &mut out);
        assert_eq!(out.len(), 8, "full: as much out as in");

        tail.set_capacity_frames(0);
        out.clear();
        tail.pass(&[1.0; 8], &mut out);
        assert_eq!(out.len(), 18, "turned off: everything held comes out");
        assert_eq!(tail.held_frames(), 0);
    }

    #[test]
    fn the_curve_keeps_power_constant() {
        for i in 0..=100 {
            let (a, b) = gains(i as f32 / 100.0);
            assert!((a * a + b * b - 1.0).abs() < 1e-6);
        }
        assert_eq!(gains(0.0), (1.0, 0.0));
        let (a, b) = gains(1.0);
        assert!(a.abs() < 1e-6 && (b - 1.0).abs() < 1e-6);
    }

    #[test]
    fn an_overlap_fades_one_into_the_other() {
        let frames = 1000;
        let mut overlap = Overlap::new(vec![1.0; frames], 1, 1.0);
        let mut incoming = vec![1.0; 1500];
        overlap.mix(&mut incoming);
        assert!(overlap.is_done());
        // Mostly the tail at the start, mostly the incoming track at the end,
        // both at -3dB in the middle -- and past the tail, untouched.
        let (a0, b0) = gains(0.5 / frames as f32);
        assert!((incoming[0] - (a0 + b0)).abs() < 1e-6);
        let mid = incoming[frames / 2];
        assert!((mid - std::f32::consts::SQRT_2).abs() < 1e-2, "{mid}");
        assert!(incoming[frames..].iter().all(|&s| s == 1.0));
    }

    #[test]
    fn an_overlap_spans_blocks_and_scales_the_tail() {
        let mut overlap = Overlap::new(vec![1.0; 2 * 100], 2, 0.5);
        let mut whole = vec![0.0; 2 * 100];
        Overlap::new(vec![1.0; 2 * 100], 2, 0.5).mix(&mut whole);
        let mut pieces = Vec::new();
        for _ in 0..4 {
            let mut block = vec![0.0; 2 * 25];
            overlap.mix(&mut block);
            pieces.extend(block);
        }
        assert_eq!(pieces, whole, "the curve does not restart at a block");
        // Silent incoming: what is left is the tail at half level, fading.
        assert!((whole[0] - 0.5 * gains(0.005).0).abs() < 1e-6);
    }

    #[test]
    fn an_incoming_track_shorter_than_the_fade_still_finishes_it() {
        let mut overlap = Overlap::new(vec![1.0; 100], 1, 1.0);
        let mut block = vec![0.0; 30];
        overlap.mix(&mut block);
        let mut rest = Vec::new();
        overlap.finish(&mut rest);
        assert_eq!(rest.len(), 70);
        assert!(overlap.is_done());
        assert!(rest.windows(2).all(|w| w[1] <= w[0]), "still falling");
    }

    #[test]
    fn the_tail_ratio_is_the_two_gains() {
        let settings = ReplayGainSettings {
            mode: ReplayGainMode::Track,
            preamp_db: 0.0,
            prevent_clipping: false,
        };
        let tags = |gain: f32| ReplayGainTags {
            track_gain_db: Some(gain),
            ..ReplayGainTags::default()
        };
        let ratio = tail_ratio(&settings, &tags(-3.0), &tags(-9.0));
        assert!((20.0 * ratio.log10() - 6.0).abs() < 1e-4);
        let off = ReplayGainSettings::default();
        assert_eq!(tail_ratio(&off, &tags(-3.0), &tags(-9.0)), 1.0);
    }

    #[test]
    fn seconds_become_frames_within_bounds() {
        assert_eq!(frames_for(0.0, 48_000), 0);
        assert_eq!(frames_for(-1.0, 48_000), 0);
        assert_eq!(frames_for(f32::NAN, 48_000), 0);
        assert_eq!(frames_for(2.0, 44_100), 88_200);
        assert_eq!(frames_for(60.0, 48_000), 480_000);
    }
}
