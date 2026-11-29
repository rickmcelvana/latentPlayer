// The listening services (Phase 4 M4): one shape for both shells. Natively the
// state, the queue and the network are src-tauri/src/listens.rs; on the web they
// are listensWeb.ts. Either way what counts as a play and what is sent are
// player-core's, and only local files come through here -- a server track is
// scrobbled to the server, which forwards it (tasks/phase-4.md decision 26).

import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./isTauri";
import {
  connectListenBrainzWeb,
  disconnectListenBrainzWeb,
  listenTickWeb,
  listensStateWeb,
} from "./listensWeb";
import type { PlaylistTrack } from "./playlist";

/// What a play is of, from the library row's tags.
export interface ListenMeta {
  artist: string | null;
  title: string | null;
  album: string | null;
}

export interface ListensState {
  /// Whose ListenBrainz token is in use, "" while not yet known, null when none.
  listenbrainz: string | null;
  /// Why the service refused the token, when it did.
  rejected: string | null;
  /// The last failure that was not a refusal -- usually being offline.
  lastError: string | null;
  /// Plays waiting to be sent.
  pending: number;
}

export async function listensState(): Promise<ListensState> {
  return isTauri() ? invoke<ListensState>("listens_state") : listensStateWeb();
}

/// Checks a ListenBrainz user token; keeps it if the service accepts it.
export async function connectListenBrainz(token: string): Promise<string> {
  return isTauri() ? invoke<string>("listenbrainz_connect", { token }) : connectListenBrainzWeb(token);
}

export async function disconnectListenBrainz(): Promise<void> {
  return isTauri() ? invoke("listenbrainz_disconnect") : disconnectListenBrainzWeb();
}

/// One second of playback. `track` is what is playing, or null; a server track
/// is passed as nothing playing, since the server scrobbles it.
export async function listenTick(
  track: PlaylistTrack | null,
  positionSeconds: number,
  durationSeconds: number,
  playing: boolean,
): Promise<string[]> {
  const local = track && !track.server ? track : null;
  const key = local ? `local:${local.id}` : null;
  const meta: ListenMeta | null = local?.meta
    ? { artist: local.meta.artist, title: local.meta.title, album: local.meta.album }
    : null;
  if (isTauri()) {
    return invoke<string[]>("listen_tick", {
      key,
      meta,
      positionSeconds,
      durationSeconds,
      playing,
      nowMs: Date.now(),
    });
  }
  return listenTickWeb(key, meta, positionSeconds, durationSeconds, playing);
}
