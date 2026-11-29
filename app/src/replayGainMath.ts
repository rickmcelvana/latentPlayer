// `player_core::replaygain::linear_gain`, mirrored for the web shell's AudioWorklet
// (Phase 4 M2). A worklet cannot call into wasm cheaply, and this is six lines of
// arithmetic, so it is written twice -- the way `eqFilter.ts` mirrors the EQ's
// difference equation -- and `/replaygain.html` holds the two to each other.
//
// Kept free of imports so the worklet bundle stays a worklet bundle.

/// 0 off, 1 track, 2 album -- `ReplayGainMode` in Rust.
export type ReplayGainModeIndex = 0 | 1 | 2;

/// `PREAMP_LIMIT_DB` in replaygain.rs.
export const PREAMP_LIMIT_DB = 15;

/// The linear factor for a track with these tags (track gain dB, track peak,
/// album gain dB, album peak; NaN = absent) under this setting.
export function linearGain(
  mode: number,
  preampDb: number,
  preventClipping: boolean,
  trackGain: number,
  trackPeak: number,
  albumGain: number,
  albumPeak: number,
): number {
  if (mode !== 1 && mode !== 2) return 1;
  const or = (a: number, b: number) => (Number.isNaN(a) ? b : a);
  const gainDb = mode === 1 ? or(trackGain, albumGain) : or(albumGain, trackGain);
  const peak = mode === 1 ? or(trackPeak, albumPeak) : or(albumPeak, trackPeak);
  if (Number.isNaN(gainDb)) return 1;
  const preamp = Math.min(Math.max(preampDb, -PREAMP_LIMIT_DB), PREAMP_LIMIT_DB);
  let linear = Math.pow(10, (gainDb + preamp) / 20);
  if (preventClipping && peak > 0) linear = Math.min(linear, 1 / peak);
  return linear;
}
