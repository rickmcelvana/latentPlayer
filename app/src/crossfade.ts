// Adapter for crossfade (Phase 4 M3), in the shape of replayGain.ts: the engines
// mix, this file chooses the shell and remembers the setting between sessions.
//
// Natively the length is a Tauri command, held in the app state and handed to each
// new track's engine; on the web it goes to the worker, which hands it to each
// decoder. Either way the mixing is player-core's (`crossfade.rs`), in the
// producer, so nothing downstream -- meters, EQ, output -- changes.

import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./isTauri";
import { setCrossfade as setCrossfadeWeb } from "./playerEngine";

/// The lengths offered, in seconds; 0 is off (tasks/phase-4.md decision 25).
export const CROSSFADE_CHOICES = [0, 2, 4, 6, 8, 10] as const;

const STORAGE_KEY = "latentplayer.crossfade";

/// The length this browser or desktop profile last used, or off. Anything
/// unreadable, or not one of the choices, is off rather than an error.
export function stored(): number {
  try {
    const seconds = Number(localStorage.getItem(STORAGE_KEY));
    return (CROSSFADE_CHOICES as readonly number[]).includes(seconds) ? seconds : 0;
  } catch {
    return 0;
  }
}

/// Applies a length to the engine and remembers it.
export async function setCrossfade(seconds: number): Promise<void> {
  try {
    localStorage.setItem(STORAGE_KEY, String(seconds));
  } catch {
    // A full or disabled store costs persistence only.
  }
  if (isTauri()) {
    await invoke("set_crossfade", { seconds });
  } else {
    setCrossfadeWeb(seconds);
  }
}
