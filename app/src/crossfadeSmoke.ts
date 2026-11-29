// Crossfade on the web shell (Phase 4 M3). Served at /crossfade.html; not part of
// the production bundle.
//
// The web half of `cargo run -p player-core --example crossfade_smoke`: the same
// fixtures (6s of 220Hz, then 6s of 440Hz, both at 0.5), the same 2s fade, the
// same eight claims, measured the same way -- a Goertzel filter over what the
// worklet's tap saw, not anything the engine reports about itself. The mixing is
// player-core's `crossfade.rs` on both shells; what this holds to account is the
// worker's half of the hand-off (when to fade, when to release the tail
// unfaded) and that the result reaches the output.
import init from "./wasm/player_rt_wasm.js";
import {
  loadEncoded,
  outputChannels,
  outputSampleRate,
  pause,
  play,
  scopeWindow,
  seek,
  setCrossfade,
  setNextEncoded,
  setVolume,
  transport,
} from "./playerEngine";

const out = document.getElementById("out") as HTMLPreElement;
let passed = 0;
let failed = 0;

function check(label: string, ok: boolean, detail: string) {
  if (ok) passed++;
  else failed++;
  out.textContent += `  [${ok ? "PASS" : "FAIL"}] ${label}: ${detail}\n`;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

const FIRST_SECONDS = 6;
const SECOND_SECONDS = 6;
const FIRST_HZ = 220;
const SECOND_HZ = 440;
const AMPLITUDE = 0.5;
const FADE_SECONDS = 2;
const WINDOW_FRAMES = 4096;

/// A stereo 16-bit WAV of a `hz` tone in both channels -- the native fixture.
function wav(seconds: number, hz: number): Uint8Array {
  const rate = 44_100;
  const frames = rate * seconds;
  const buffer = new ArrayBuffer(44 + frames * 4);
  const v = new DataView(buffer);
  const text = (o: number, s: string) => [...s].forEach((c, i) => v.setUint8(o + i, c.charCodeAt(0)));
  text(0, "RIFF");
  v.setUint32(4, 36 + frames * 4, true);
  text(8, "WAVEfmt ");
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, 2, true);
  v.setUint32(24, rate, true);
  v.setUint32(28, rate * 4, true);
  v.setUint16(32, 4, true);
  v.setUint16(34, 16, true);
  text(36, "data");
  v.setUint32(40, frames * 4, true);
  for (let i = 0; i < frames; i++) {
    // Truncated toward zero, as the native fixture's `as i16` does.
    const s = Math.trunc(Math.sin((2 * Math.PI * hz * i) / rate) * AMPLITUDE * 32767);
    v.setInt16(44 + i * 4, s, true);
    v.setInt16(46 + i * 4, s, true);
  }
  return new Uint8Array(buffer);
}

/// The left channel of the most recent audio the worklet played.
function left(): Float32Array {
  const stride = outputChannels();
  const window = scopeWindow(WINDOW_FRAMES * stride);
  const mono = new Float32Array(Math.floor(window.length / stride));
  for (let i = 0; i < mono.length; i++) mono[i] = window[i * stride];
  return mono;
}

/// The amplitude of the `hz` component: 0.5 for a full fixture tone, 0 absent.
function amplitude(samples: Float32Array, hz: number): number {
  const n = samples.length;
  if (n === 0) return 0;
  const w = (2 * Math.PI * hz) / outputSampleRate();
  const coeff = 2 * Math.cos(w);
  let s1 = 0;
  let s2 = 0;
  for (const x of samples) {
    const s0 = x + coeff * s1 - s2;
    s2 = s1;
    s1 = s0;
  }
  const power = s1 * s1 + s2 * s2 - coeff * s1 * s2;
  return (2 * Math.sqrt(Math.max(0, power))) / n;
}

function rms(samples: Float32Array): number {
  if (samples.length === 0) return 0;
  let sum = 0;
  for (const s of samples) sum += s * s;
  return Math.sqrt(sum / samples.length);
}

interface Transition {
  lastPosition: number;
  rmsRange: [number, number];
  captured: Float32Array[];
}

/// Plays until the track changes, then on to `after` seconds into the new one,
/// measuring the level all the way and capturing the audio at `captureAt`.
async function watch(after: number, captureAt: number[]): Promise<Transition | null> {
  const start = transport().trackIndex;
  const deadline = performance.now() + 20_000;
  let lastPosition = 0;
  let low = Infinity;
  let high = 0;
  let changed = false;
  const captured: Float32Array[] = [];
  while (performance.now() < deadline) {
    const t = transport();
    if (!changed && t.trackIndex > start) changed = true;
    if (!changed) lastPosition = t.position;
    if (changed || t.position >= FIRST_SECONDS - FADE_SECONDS - 1) {
      const level = rms(left());
      low = Math.min(low, level);
      high = Math.max(high, level);
    }
    if (changed && captured.length < captureAt.length && t.position >= captureAt[captured.length]) {
      captured.push(left());
    }
    if (changed && t.position >= after && captured.length === captureAt.length) {
      return { lastPosition, rmsRange: [low, high], captured };
    }
    await sleep(10);
  }
  return null;
}

async function begin(first: Uint8Array, second: Uint8Array, seconds: number, crossfade: boolean) {
  await loadEncoded(first, "wav");
  setVolume(0);
  setCrossfade(seconds);
  setNextEncoded(second, "wav", undefined, crossfade);
  await play();
}

async function run() {
  out.textContent = "";
  passed = 0;
  failed = 0;
  await init();
  const first = wav(FIRST_SECONDS, FIRST_HZ);
  const second = wav(SECOND_SECONDS, SECOND_HZ);

  // --- a crossfaded hand-off -------------------------------------------------
  await begin(first, second, FADE_SECONDS, true);
  out.textContent += `output: ${outputChannels()} ch @ ${outputSampleRate()} Hz, ${FADE_SECONDS}s crossfade\n`;
  const transition = await watch(FADE_SECONDS + 1, [FADE_SECONDS / 2, FADE_SECONDS + 0.5]);
  if (!transition) {
    check("the hand-off happens", false, "no track change in 20s");
  } else {
    const expected = FIRST_SECONDS - FADE_SECONDS;
    check(
      "the track changes when the fade begins",
      Math.abs(transition.lastPosition - expected) < 0.15,
      `last position in the first track ${transition.lastPosition.toFixed(3)}s, the fade starts at ${expected.toFixed(1)}s`,
    );
    const [mid, past] = transition.captured;
    let lowHz = amplitude(mid, FIRST_HZ);
    let highHz = amplitude(mid, SECOND_HZ);
    check(
      "both tracks are heard halfway through it",
      lowHz > 0.25 && highHz > 0.25 && Math.abs(lowHz - highHz) < 0.1,
      `220Hz at ${lowHz.toFixed(3)}, 440Hz at ${highHz.toFixed(3)} (equal power: ~0.354 each)`,
    );
    lowHz = amplitude(past, FIRST_HZ);
    highHz = amplitude(past, SECOND_HZ);
    check(
      "only the new track is left after it",
      lowHz < 0.01 && Math.abs(highHz - AMPLITUDE) < 0.03,
      `220Hz at ${lowHz.toFixed(4)}, 440Hz at ${highHz.toFixed(3)}`,
    );
    const [low, high] = transition.rmsRange;
    const spread = low > 0 ? 20 * Math.log10(high / low) : Infinity;
    check(
      "the level does not dip across it",
      spread < 1,
      `RMS ${low.toFixed(3)} to ${high.toFixed(3)} from a second before to past the end, ${spread.toFixed(2)}dB apart`,
    );
  }

  // --- a seek inside the fade ends it ------------------------------------------
  await begin(first, second, FADE_SECONDS, true);
  if (await watch(0.3, [])) {
    await seek(0.5);
    await sleep(400);
    const after = left();
    const lowHz = amplitude(after, FIRST_HZ);
    const highHz = amplitude(after, SECOND_HZ);
    const t = transport();
    check(
      "a seek inside the fade lands in the new track alone",
      lowHz < 0.01 && Math.abs(highHz - AMPLITUDE) < 0.03 && t.trackIndex === 1,
      `220Hz at ${lowHz.toFixed(4)}, 440Hz at ${highHz.toFixed(3)}, track ${t.trackIndex} at ${t.position.toFixed(2)}s`,
    );
  } else {
    check("a seek inside the fade", false, "no hand-off");
  }

  // --- a continuous album is never faded ------------------------------------------
  await begin(first, second, FADE_SECONDS, false);
  const gapless = await watch(0.25, [0.25]);
  if (gapless) {
    check(
      "a track queued gapless follows at the very end",
      Math.abs(gapless.lastPosition - FIRST_SECONDS) < 0.15,
      `last position in the first track ${gapless.lastPosition.toFixed(3)}s of ${FIRST_SECONDS}s`,
    );
    const lowHz = amplitude(gapless.captured[0], FIRST_HZ);
    check(
      "and is not faded into",
      lowHz < 0.01 && gapless.rmsRange[0] > 0.3,
      `220Hz at ${lowHz.toFixed(4)} a quarter second in; lowest RMS across the seam ${gapless.rmsRange[0].toFixed(3)}`,
    );
  } else {
    check("a gapless hand-off", false, "no track change");
  }

  // --- off is off ----------------------------------------------------------------
  await begin(first, second, 0, true);
  const off = await watch(0.1, []);
  check(
    "turned off, the hand-off is at the end",
    off !== null && Math.abs(off.lastPosition - FIRST_SECONDS) < 0.15,
    off ? `last position in the first track ${off.lastPosition.toFixed(3)}s` : "no track change",
  );

  pause();
  setCrossfade(0);
  setVolume(1);
  out.textContent += `\n${passed}/${passed + failed} passed\n`;
}

document.getElementById("run")!.addEventListener("click", () => {
  void run().catch((e) => {
    out.textContent += `\nERROR: ${String(e)}\n`;
  });
});
