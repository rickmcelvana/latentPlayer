// Adapter for ReplayGain (Phase 4 M2), in the shape of eq.ts: the engines apply it,
// this file chooses the shell and remembers the setting between sessions.
//
// Natively the setting is a Tauri command, held in the app state and applied to each
// new track's engine; on the web it goes to the worker, which writes it into each
// buffer the worklet reads. Either way the gain acts after the meters (tasks/phase-4.md
// decision 8), so nothing here changes what any meter reads.

import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./isTauri";
import { setReplayGain as setReplayGainWeb } from "./playerEngine";

export type ReplayGainMode = "off" | "track" | "album";

export interface ReplayGainSettings {
  mode: ReplayGainMode;
  /// Added to a tagged file's gain. Not yet offered in the UI (decision 12).
  preampDb: number;
  /// Caps the gain at `1 / peak` when the tags carry a peak.
  preventClipping: boolean;
}

const STORAGE_KEY = "latentplayer.replayGain";

/// Off, 0dB preamp, clipping protection on -- `ReplayGainSettings::default` in Rust.
export function defaults(): ReplayGainSettings {
  return { mode: "off", preampDb: 0, preventClipping: true };
}

/// The setting this browser or desktop profile last used, or the defaults. Anything
/// unreadable is the defaults, not an error.
export function stored(): ReplayGainSettings {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return defaults();
    const parsed = JSON.parse(raw) as Partial<ReplayGainSettings>;
    const base = defaults();
    return {
      mode: parsed.mode === "track" || parsed.mode === "album" ? parsed.mode : "off",
      preampDb:
        typeof parsed.preampDb === "number" && Number.isFinite(parsed.preampDb)
          ? parsed.preampDb
          : base.preampDb,
      preventClipping: parsed.preventClipping !== false,
    };
  } catch {
    return defaults();
  }
}

/// Applies a setting to the engine and remembers it.
export async function setReplayGain(settings: ReplayGainSettings): Promise<void> {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(settings));
  } catch {
    // A full or disabled store costs persistence only.
  }
  if (isTauri()) {
    await invoke("set_replay_gain", { settings });
  } else {
    const mode = settings.mode === "track" ? 1 : settings.mode === "album" ? 2 : 0;
    setReplayGainWeb(mode, settings.preampDb, settings.preventClipping);
  }
}
