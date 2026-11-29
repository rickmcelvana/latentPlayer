// ReplayGain on the web shell (Phase 4 M2). Served at /replaygain.html; not part of
// the production bundle.
//
// Three claims. The worklet's copy of the arithmetic agrees with player-core's, case
// for case. A file's tags reach the worklet: decoded in wasm, carried in the shared
// buffer, applied by the worklet. And the gain changes at a gapless seam -- when the
// second track's first frame is played, not when the worker opened it a ring ahead
// (tasks/phase-4.md decision 9). Plus one the design rests on: the tap, which every
// meter reads, sees the audio before the gain.
import init, { WasmDecoder, measure_replay_gain, replay_gain_linear } from "./wasm/player_rt_wasm.js";
import {
  loadEncoded,
  pause,
  play,
  scopeWindow,
  setNextEncoded,
  setReplayGain,
  setVolume,
  transport,
} from "./playerEngine";
import { linearGain } from "./replayGainMath";

const out = document.getElementById("out") as HTMLPreElement;
let passed = 0;
let failed = 0;

function check(label: string, ok: boolean, detail: string) {
  if (ok) passed++;
  else failed++;
  out.textContent += `  [${ok ? "PASS" : "FAIL"}] ${label}: ${detail}\n`;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/// A stereo 16-bit WAV of a tone at `amplitude`, `seconds` long.
function wav(seconds: number, amplitude: number, hz = 440): Uint8Array {
  const rate = 44_100;
  const frames = Math.round(rate * seconds);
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
    const s = Math.round(Math.sin((2 * Math.PI * hz * i) / rate) * amplitude * 32767);
    v.setInt16(44 + i * 4, s, true);
    v.setInt16(46 + i * 4, s, true);
  }
  return new Uint8Array(buffer);
}

/// An ID3v2.3 tag of `TXXX` frames in front of `audio` -- what every ReplayGain
/// tagger writes, and the same construction as the Rust test in tags.rs.
function tagged(audio: Uint8Array, frames: Record<string, string>): Uint8Array {
  const enc = new TextEncoder();
  const bodies = Object.entries(frames).map(([description, value]) => {
    const body = new Uint8Array([0, ...enc.encode(description), 0, ...enc.encode(value)]);
    const frame = new Uint8Array(10 + body.length);
    frame.set(enc.encode("TXXX"), 0);
    new DataView(frame.buffer).setUint32(4, body.length);
    frame.set(body, 10);
    return frame;
  });
  const size = bodies.reduce((n, b) => n + b.length, 0);
  const header = new Uint8Array([
    ...enc.encode("ID3"), 3, 0, 0,
    (size >> 21) & 0x7f, (size >> 14) & 0x7f, (size >> 7) & 0x7f, size & 0x7f,
  ]);
  const outBytes = new Uint8Array(header.length + size + audio.length);
  outBytes.set(header, 0);
  let at = header.length;
  for (const b of bodies) {
    outBytes.set(b, at);
    at += b.length;
  }
  outBytes.set(audio, at);
  return outBytes;
}

async function waitFor(predicate: () => boolean, ms: number): Promise<boolean> {
  const until = performance.now() + ms;
  while (performance.now() < until) {
    if (predicate()) return true;
    await sleep(50);
  }
  return predicate();
}

async function run() {
  out.textContent = "";
  passed = 0;
  failed = 0;
  await init();

  // --- the mirror ------------------------------------------------------------
  const tagSets: number[][] = [
    [-7.25, 0.977, -6.1, 0.999],
    [6, 0.8, NaN, NaN],
    [NaN, NaN, -3, 0.5],
    [-12, NaN, NaN, NaN],
    [NaN, NaN, NaN, NaN],
    [2.5, 0, 1, 2],
  ];
  let cases = 0;
  let worst = 0;
  for (const mode of [0, 1, 2]) {
    for (const preamp of [-20, -3, 0, 4.5, 30]) {
      for (const clip of [true, false]) {
        for (const t of tagSets) {
          const ts = linearGain(mode, preamp, clip, t[0], t[1], t[2], t[3]);
          const rs = replay_gain_linear(mode, preamp, clip, new Float32Array(t));
          worst = Math.max(worst, Math.abs(ts - rs) / Math.max(rs, 1e-9));
          cases++;
        }
      }
    }
  }
  check("the worklet's arithmetic agrees with player-core's", worst < 1e-5, `${cases} cases, worst relative difference ${worst.toExponential(2)}`);

  // --- the tags through wasm ---------------------------------------------------
  const tagsA = { REPLAYGAIN_TRACK_GAIN: "-3.00 dB", REPLAYGAIN_TRACK_PEAK: "0.5" };
  const tagsB = { REPLAYGAIN_TRACK_GAIN: "-9.00 dB", REPLAYGAIN_TRACK_PEAK: "0.5" };
  const fileA = tagged(wav(1.5, 0.5), tagsA);
  const fileB = tagged(wav(4, 0.5), tagsB);
  const decoder = WasmDecoder.create(fileA, "wav", 48_000, 2, NaN, NaN);
  const read = Array.from(decoder.replay_gain);
  decoder.free();
  check("the decoder reads the tags", read[0] === -3 && read[1] === 0.5 && Number.isNaN(read[2]), `[${read.join(", ")}]`);

  // --- the engine ---------------------------------------------------------------
  setVolume(0);
  setReplayGain(1, 0, true);
  await loadEncoded(fileA, "wav");
  setNextEncoded(fileB, "wav");
  await play();
  const firstOk = await waitFor(() => Math.abs(transport().replayGainDb + 3) < 0.05, 2000);
  check("track mode applies the first track's gain", firstOk, `${transport().replayGainDb.toFixed(2)} dB, expected -3.00`);

  // The tap holds the audio before the gain: a 0.5 tone reads 0.5 there, not 0.35.
  const window = scopeWindow(2048);
  const peak = window.reduce((m, s) => Math.max(m, Math.abs(s)), 0);
  check("the meters' tap sees the audio before the gain", Math.abs(peak - 0.5) < 0.02, `tap peak ${peak.toFixed(3)}, the file's 0.500`);

  // Still the first track's gain until its last frame has played, then the second's.
  const before = transport();
  check("the gain holds until the seam", before.trackIndex === 0 && Math.abs(before.replayGainDb + 3) < 0.05, `track ${before.trackIndex}, ${before.replayGainDb.toFixed(2)} dB, ${before.position.toFixed(2)}s in`);
  const seamOk = await waitFor(() => transport().trackIndex === 1, 4000);
  const after = transport();
  check("and switches at it", seamOk && Math.abs(after.replayGainDb + 9) < 0.05, `track ${after.trackIndex}, ${after.replayGainDb.toFixed(2)} dB, expected -9.00, ${after.position.toFixed(2)}s into it`);

  setReplayGain(0, 0, true);
  const offOk = await waitFor(() => Math.abs(transport().replayGainDb) < 0.05, 1000);
  check("turning it off mid-track applies at once", offOk, `${transport().replayGainDb.toFixed(2)} dB`);

  setReplayGain(2, 0, true);
  const albumOk = await waitFor(() => Math.abs(transport().replayGainDb + 9) < 0.05, 1000);
  check("album mode falls back to the track gain", albumOk, `${transport().replayGainDb.toFixed(2)} dB`);

  // --- measuring untagged files (M2b) -----------------------------------------
  //
  // EBU Tech 3341: a 1kHz sine at -20dBFS in both channels reads -20 LUFS, so
  // -18 LUFS asks for +2dB -- the figure player-core's own test asserts.
  const reference = measure_replay_gain(wav(6, 0.1, 1000), "wav");
  check(
    "an untagged reference tone measures to the EBU figure",
    reference[0] === 1 && Math.abs(reference[1] - 2) < 0.05 && Math.abs(reference[2] - 0.1) < 0.005,
    `kind ${reference[0]}, ${reference[1].toFixed(3)} dB, peak ${reference[2].toFixed(4)}`,
  );
  const taggedKind = measure_replay_gain(fileA, "wav")[0];
  check("a tagged file is not decoded to be measured", taggedKind === 0, `kind ${taggedKind}`);

  setReplayGain(1, 0, true);
  await loadEncoded(wav(2, 0.5), "wav", { gainDb: -6, peak: 0.5 });
  await play();
  const measuredOk = await waitFor(() => Math.abs(transport().replayGainDb + 6) < 0.05, 2000);
  check("a measurement levels a file with no tags", measuredOk, `${transport().replayGainDb.toFixed(2)} dB, expected -6.00`);
  await loadEncoded(fileA, "wav", { gainDb: -6, peak: 0.5 });
  await play();
  const tagsWinOk = await waitFor(() => Math.abs(transport().replayGainDb + 3) < 0.05, 2000);
  check("but never overrides a file's own tags", tagsWinOk, `${transport().replayGainDb.toFixed(2)} dB, expected the tag's -3.00`);

  pause();
  setReplayGain(0, 0, true);
  setVolume(1);
  out.textContent += `\n${passed}/${passed + failed} passed\n`;
}

document.getElementById("run")!.addEventListener("click", () => {
  void run().catch((e) => {
    out.textContent += `\nERROR: ${String(e)}\n`;
  });
});
