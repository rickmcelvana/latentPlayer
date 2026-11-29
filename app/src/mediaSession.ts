// The OS media session (Phase 4 M1): what the OS shows as playing, and the
// requests it sends back -- from its media flyout, its lock screen and the
// keyboard's media keys, which every platform routes to the same session
// (tasks/phase-4.md decision 2).
//
// Natively that is src-tauri's `media.rs` (SMTC, Now Playing, MPRIS); on the web
// it is the browser's Media Session API. The app sees one shape either way and
// stays the owner of the queue (decision 3): a request arrives here as a
// `MediaControl`, and App.tsx turns it into the call its own button makes.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { isTauri } from "./isTauri";
import { coverUrl } from "./library";
import type { CoverRef } from "./playlist";
import { serverCoverUrl } from "./server";

export type MediaControl =
  | { action: "play" }
  | { action: "pause" }
  | { action: "toggle" }
  | { action: "next" }
  | { action: "previous" }
  | { action: "stop" }
  /// Move by this many seconds, negative for backwards.
  | { action: "seekBy"; seconds: number }
  /// Go to this position, in seconds.
  | { action: "seekTo"; seconds: number };

/// The track now playing, as the OS should show it.
export interface NowPlaying {
  title: string;
  artist: string | null;
  album: string | null;
  duration: number;
  cover: CoverRef | null;
}

/// How far the browser's "seek forward/back" moves when it does not say --
/// matching the desktop shell's `SEEK_STEP_SECONDS`.
const SEEK_STEP_SECONDS = 10;

/// Calls `handler` for every request the OS sends. Returns the unsubscribe.
export function onMediaControl(handler: (control: MediaControl) => void): () => void {
  // Development builds only: lets a check drive the very handler the OS would,
  // since no automation can press a real media key or click the OS's flyout.
  if (import.meta.env.DEV) {
    (window as { __latentMediaControl?: typeof handler }).__latentMediaControl = handler;
  }
  if (isTauri()) {
    const pending = listen<MediaControl>("media-control", (event) => handler(event.payload));
    return () => void pending.then((unlisten) => unlisten());
  }
  return attachWebHandlers(handler);
}

/// Tells the OS which track is playing, or that nothing is.
export function setNowPlaying(track: NowPlaying | null): void {
  if (isTauri()) {
    void invoke("media_now_playing", { track }).catch(() => {});
    return;
  }
  void setWebNowPlaying(track);
}

/// Tells the OS whether the player is playing and where it is.
export function setMediaPlayback(playing: boolean, position: number, duration: number): void {
  if (isTauri()) {
    void invoke("media_playback", { playing, position }).catch(() => {});
    return;
  }
  setWebPlayback(playing, position, duration);
}

// ---- the web shell ----

function attachWebHandlers(handler: (control: MediaControl) => void): () => void {
  if (!("mediaSession" in navigator)) return () => {};
  const session = navigator.mediaSession;
  const actions: [MediaSessionAction, MediaSessionActionHandler][] = [
    ["play", () => handler({ action: "play" })],
    ["pause", () => handler({ action: "pause" })],
    ["stop", () => handler({ action: "stop" })],
    ["nexttrack", () => handler({ action: "next" })],
    ["previoustrack", () => handler({ action: "previous" })],
    ["seekbackward", (d) => handler({ action: "seekBy", seconds: -(d.seekOffset ?? SEEK_STEP_SECONDS) })],
    ["seekforward", (d) => handler({ action: "seekBy", seconds: d.seekOffset ?? SEEK_STEP_SECONDS })],
    ["seekto", (d) => d.seekTime !== undefined && handler({ action: "seekTo", seconds: d.seekTime })],
  ];
  for (const [action, fn] of actions) {
    try {
      session.setActionHandler(action, fn);
    } catch {
      // A browser that does not know an action throws; the others still work.
    }
  }
  return () => {
    for (const [action] of actions) {
      try {
        session.setActionHandler(action, null);
      } catch {
        // As above.
      }
    }
  };
}

/// Guards against a slow cover lookup for one track landing after the next
/// track's metadata.
let nowPlayingGeneration = 0;

async function setWebNowPlaying(track: NowPlaying | null): Promise<void> {
  if (!("mediaSession" in navigator)) return;
  const generation = ++nowPlayingGeneration;
  if (!track) {
    navigator.mediaSession.metadata = null;
    navigator.mediaSession.playbackState = "none";
    return;
  }
  const art = await webCoverUrl(track.cover).catch(() => null);
  if (generation !== nowPlayingGeneration) return;
  navigator.mediaSession.metadata = new MediaMetadata({
    title: track.title,
    artist: track.artist ?? "",
    album: track.album ?? "",
    artwork: art ? [{ src: art }] : [],
  });
}

function webCoverUrl(cover: CoverRef | null): Promise<string | null> {
  if (!cover) return Promise.resolve(null);
  return cover.kind === "library" ? coverUrl(cover.id) : serverCoverUrl(cover.id);
}

function setWebPlayback(playing: boolean, position: number, duration: number): void {
  if (!("mediaSession" in navigator)) return;
  const session = navigator.mediaSession;
  session.playbackState = playing ? "playing" : "paused";
  if (Number.isFinite(duration) && duration > 0) {
    try {
      session.setPositionState({
        duration,
        position: Math.min(Math.max(position, 0), duration),
        playbackRate: 1,
      });
    } catch {
      // Out-of-range values throw; the next tick corrects them.
    }
  }
  keepAlive(playing);
}

// Chrome exposes a media session -- and routes media keys to it -- only for a
// playing media element, and this app's audio is an AudioWorklet, which it does
// not count (decision 7). So a silent element plays alongside the player and
// pauses with it. It carries no audio; the worklet path is untouched.

let silent: HTMLAudioElement | null = null;

function keepAlive(playing: boolean): void {
  if (!playing) {
    silent?.pause();
    return;
  }
  if (!silent) {
    silent = new Audio(URL.createObjectURL(silentWav(10)));
    silent.loop = true;
  }
  if (silent.paused) void silent.play().catch(() => {});
}

/// `seconds` of digital silence as an 8kHz mono 8-bit WAV. Ten seconds is past
/// the five Chrome requires of a media element before it takes audio focus.
function silentWav(seconds: number): Blob {
  const rate = 8000;
  const samples = rate * seconds;
  const buffer = new ArrayBuffer(44 + samples);
  const view = new DataView(buffer);
  const text = (offset: number, value: string) => {
    for (let i = 0; i < value.length; i++) view.setUint8(offset + i, value.charCodeAt(i));
  };
  text(0, "RIFF");
  view.setUint32(4, 36 + samples, true);
  text(8, "WAVE");
  text(12, "fmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true); // PCM
  view.setUint16(22, 1, true); // mono
  view.setUint32(24, rate, true);
  view.setUint32(28, rate, true); // bytes per second
  view.setUint16(32, 1, true); // block align
  view.setUint16(34, 8, true); // bits per sample
  text(36, "data");
  view.setUint32(40, samples, true);
  new Uint8Array(buffer, 44).fill(128); // unsigned 8-bit: 128 is zero
  return new Blob([buffer], { type: "audio/wav" });
}
