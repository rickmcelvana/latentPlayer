// The listening services (Phase 4 M4): one shape for both shells. Natively the
// state, the queues and the network are src-tauri/src/listens.rs; on the web they
// are listensWeb.ts. Either way what counts as a play, what is sent and how it is
// signed are player-core's, and only local files come through here -- a server
// track is scrobbled to the server, which forwards it (tasks/phase-4.md decision 26).

import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./isTauri";
import {
  connectListenBrainzWeb,
  disconnectWeb,
  lastfmBeginWeb,
  lastfmFinishWeb,
  listenTickWeb,
  listensStateWeb,
} from "./listensWeb";
import type { PlaylistTrack } from "./playlist";

export type ServiceId = "listenbrainz" | "lastfm";

/// What a play is of, from the library row's tags.
export interface ListenMeta {
  artist: string | null;
  title: string | null;
  album: string | null;
}

export interface ServiceState {
  id: ServiceId;
  /// Whether this build offers the service at all -- Last.fm needs a key baked
  /// in at build time (decision 33).
  available: boolean;
  /// Whose account is in use, "" while not yet known, null when signed out.
  user: string | null;
  /// Why the service refused the credentials, when it did.
  rejected: string | null;
  /// The last failure that was not a refusal -- usually being offline.
  lastError: string | null;
  /// Plays waiting to be sent.
  pending: number;
}

export async function listensState(): Promise<ServiceState[]> {
  return isTauri() ? invoke<ServiceState[]>("listens_state") : listensStateWeb();
}

/// Checks a ListenBrainz user token; keeps it if the service accepts it.
export async function connectListenBrainz(token: string): Promise<string> {
  return isTauri() ? invoke<string>("listenbrainz_connect", { token }) : connectListenBrainzWeb(token);
}

/// Starts signing in to Last.fm: the desktop opens the approval page in the
/// system browser itself; the web opens it here, in a new tab, from the click
/// that started this. Returns the token to poll with and the page, in case.
export async function lastfmBegin(): Promise<{ token: string; url: string }> {
  if (isTauri()) return invoke<{ token: string; url: string }>("lastfm_begin");
  // Opened before the request, while the click still counts as a user gesture;
  // pointed at the page once the token is in hand.
  const tab = window.open("about:blank", "_blank");
  try {
    const begun = await lastfmBeginWeb();
    if (tab) tab.location.href = begun.url;
    return begun;
  } catch (e) {
    tab?.close();
    throw e;
  }
}

/// Polled while signing in: the user's name once they approve, else null.
export async function lastfmFinish(token: string): Promise<string | null> {
  return isTauri() ? invoke<string | null>("lastfm_finish", { token }) : lastfmFinishWeb(token);
}

export async function disconnectService(service: ServiceId): Promise<void> {
  return isTauri() ? invoke("listens_disconnect", { service }) : disconnectWeb(service);
}

/// Opens a service's own page -- in the system browser on the desktop, where a
/// link in the webview opens nothing.
export function openServicePage(url: string): void {
  if (isTauri()) void invoke("open_service_page", { url });
  else window.open(url, "_blank", "noopener,noreferrer");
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
