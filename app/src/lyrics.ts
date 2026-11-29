// Finding a track's lyrics (Phase 4 M6), the same way on both shells.
//
// What each source *means* is Rust (`player_core::lyrics`): LRC parsing, the
// server's structured lyrics, LRCLIB's answer. What lives here is the order they
// are asked in, which is a run of asynchronous lookups and so belongs beside the
// UI that waits on them (tasks/phase-4.md decision 40):
//
// 1. The track's own: a server track asks its server; a local file has a `.lrc`
//    beside it, else its lyrics tag.
// 2. Synced lyrics there are the answer.
// 3. Otherwise, only if the listener has turned online lookups on (decision 41),
//    LRCLIB -- whose synced lyrics beat the track's own plain ones.
// 4. Whatever plain lyrics turned up, the track's own first.
import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./isTauri";
import { sidecarBytes } from "./library";
import type { Lyrics } from "./lyricsTypes";
import type { PlaylistTrack } from "./playlist";
import { lyrics as serverLyricsWeb } from "./subsonicWeb";
import init, {
  WasmTags,
  decodeLyricsText,
  lrclibClient,
  lrclibResult,
  lrclibUrl,
  parseLrc,
} from "./wasm/player_rt_wasm.js";

export type { LyricLine, Lyrics } from "./lyricsTypes";

/// Where a track's lyrics came from, which the panel says.
export type LyricsSource = "file" | "tags" | "server" | "lrclib";

export interface FoundLyrics {
  lyrics: Lyrics;
  source: LyricsSource;
}

export interface LyricsResult {
  found: FoundLyrics | null;
  /// Why an online lookup failed, when it did and nothing else was found.
  error: string | null;
}

const ONLINE_KEY = "lyrics.online";

/// Whether LRCLIB lookups are on. Off unless the listener turned them on.
export function onlineLookups(): boolean {
  return localStorage.getItem(ONLINE_KEY) === "1";
}

export function setOnlineLookups(on: boolean): void {
  localStorage.setItem(ONLINE_KEY, on ? "1" : "0");
}

/// The line being sung at `position`: the last one that has begun, or -1 before
/// the first and always for unsynced lyrics. `Lyrics::active_line`'s rule.
export function activeLine(lyrics: Lyrics, position: number): number {
  if (!lyrics.synced) return -1;
  let low = 0;
  let high = lyrics.lines.length;
  while (low < high) {
    const mid = (low + high) >> 1;
    if ((lyrics.lines[mid].start ?? Infinity) <= position) low = mid + 1;
    else high = mid;
  }
  return low - 1;
}

/// The names an online lookup asks with.
interface Names {
  title: string | null;
  artist: string | null;
  album: string | null;
}

/// A track's own lyrics, and the names its tags give.
interface Own {
  found: FoundLyrics | null;
  names: Names;
}

// One answer per track per session, so skipping back and forth asks nothing
// twice. Failures are not kept: the next play may succeed.
const cache = new Map<string, Promise<LyricsResult>>();

function cacheKey(track: PlaylistTrack, online: boolean): string {
  const id = track.server
    ? `server:${track.server.id}`
    : track.libraryId
      ? `library:${track.libraryId}`
      : track.path
        ? `path:${track.path}`
        : `file:${track.file?.name}:${track.file?.size}:${track.file?.lastModified}`;
  return `${id}|${online ? "online" : "local"}`;
}

/// Finds `track`'s lyrics. `duration` is the transport's, in seconds -- what
/// LRCLIB matches a record's length against.
export function findLyrics(track: PlaylistTrack, duration: number, online: boolean): Promise<LyricsResult> {
  const key = cacheKey(track, online);
  let pending = cache.get(key);
  if (!pending) {
    pending = resolve(track, duration, online);
    cache.set(key, pending);
    pending.then(
      (result) => result.error && cache.delete(key),
      () => cache.delete(key),
    );
  }
  return pending;
}

async function resolve(track: PlaylistTrack, duration: number, online: boolean): Promise<LyricsResult> {
  const own = await ownLyrics(track).catch(
    (): Own => ({ found: null, names: { title: null, artist: null, album: null } }),
  );
  if (own.found?.lyrics.synced || own.found?.lyrics.instrumental || !online) {
    return { found: own.found, error: null };
  }
  const names = {
    title: track.meta?.title ?? own.names.title,
    artist: track.meta?.artist ?? own.names.artist,
    album: track.meta?.album ?? own.names.album,
  };
  if (!names.title || !names.artist) return { found: own.found, error: null };
  try {
    const fetched = await lrclib(names, duration);
    if (fetched && (fetched.synced || fetched.instrumental || !own.found)) {
      return { found: { lyrics: fetched, source: "lrclib" }, error: null };
    }
    return { found: own.found, error: null };
  } catch (e) {
    return { found: own.found, error: own.found ? null : String(e instanceof Error ? e.message : e) };
  }
}

async function ownLyrics(track: PlaylistTrack): Promise<Own> {
  const none: Names = { title: null, artist: null, album: null };
  if (track.server) {
    const artist = track.meta?.artist ?? "";
    const title = track.meta?.title ?? "";
    const lyrics = isTauri()
      ? await invoke<Lyrics | null>("server_lyrics", { id: track.server.id, artist, title })
      : await serverLyricsWeb(track.server.id, artist, title);
    return { found: lyrics ? { lyrics, source: "server" } : null, names: none };
  }
  if (isTauri()) {
    if (!track.path) return { found: null, names: none };
    const local = await invoke<{
      lyrics: Lyrics | null;
      source: "file" | "tags" | null;
      title: string | null;
      artist: string | null;
      album: string | null;
    }>("local_lyrics", { path: track.path });
    return {
      found: local.lyrics && local.source ? { lyrics: local.lyrics, source: local.source } : null,
      names: { title: local.title, artist: local.artist, album: local.album },
    };
  }
  return ownLyricsWeb(track);
}

/// The web shell's local lookup: the sidecar through the library folder's
/// handle (a file picked on its own has no folder to look in), then the tags.
async function ownLyricsWeb(track: PlaylistTrack): Promise<Own> {
  await init();
  const parse = (text: string) => JSON.parse(parseLrc(text)) as Lyrics | null;
  let found: FoundLyrics | null = null;
  if (track.libraryId) {
    const bytes = await sidecarBytes(track.libraryId);
    const lyrics = bytes && parse(decodeLyricsText(bytes));
    if (lyrics) found = { lyrics, source: "file" };
  }
  const names: Names = { title: null, artist: null, album: null };
  if (track.file) {
    const name = track.file.name;
    const extension = name.includes(".") ? name.slice(name.lastIndexOf(".") + 1) : undefined;
    const tags = WasmTags.read(new Uint8Array(await track.file.arrayBuffer()), extension);
    try {
      names.title = tags.title ?? null;
      names.artist = tags.artist ?? null;
      names.album = tags.album ?? null;
      const text = tags.lyrics;
      const lyrics = !found && text ? parse(text) : null;
      if (lyrics) found = { lyrics, source: "tags" };
    } finally {
      tags.free();
    }
  }
  return { found, names };
}

/// LRCLIB's lyrics for a track, through each shell's own transport.
async function lrclib(names: Names, duration: number): Promise<Lyrics | null> {
  const query = {
    artist: names.artist ?? "",
    title: names.title ?? "",
    album: names.album,
    duration: Number.isFinite(duration) && duration > 0 ? duration : null,
  };
  if (isTauri()) return invoke<Lyrics | null>("lrclib_lyrics", { query });
  await init();
  const url = lrclibUrl(JSON.stringify(query));
  if (!url) return null;
  let response: Response;
  try {
    // `Lrclib-Client` because a page may not set User-Agent; LRCLIB asks
    // browser clients to identify themselves this way.
    response = await fetch(url, { mode: "cors", credentials: "omit", headers: { "Lrclib-Client": lrclibClient() } });
  } catch {
    throw new Error("could not reach LRCLIB");
  }
  const parsed = JSON.parse(lrclibResult(response.status, new Uint8Array(await response.arrayBuffer()))) as
    | { ok: true; lyrics: Lyrics | null }
    | { ok: false; error: string };
  if (!parsed.ok) throw new Error(parsed.error);
  return parsed.lyrics;
}
