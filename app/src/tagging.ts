// Tag editing and MusicBrainz lookup (Phase 4 M8), one adapter for both shells.
//
// The writer, the MusicBrainz requests and answers, the matching of files to a
// release and the tags that makes are all player-core (`tagwrite`,
// `musicbrainz`): Tauri commands natively, wasm on the web. What lives here is
// the web shell's transport -- `fetch`, MusicBrainz's one request a second,
// and writing a file back through its folder's handle -- and the types as they
// cross into TypeScript.
import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "./isTauri";
import { allFolders, allTracks, updateRows } from "./libraryStore";
import type { DoneResponse, ScanFile } from "./libraryWorker";
import init, {
  applyTagChanges,
  mbCoverUrl,
  mbMinIntervalMs,
  mbParseRecordings,
  mbParseRelease,
  mbParseReleases,
  mbProposeAlbum,
  mbProposeTrack,
  mbRecordingSearchUrl,
  mbReleaseSearchUrl,
  mbReleaseUrl,
} from "./wasm/player_rt_wasm.js";

/// `player_core::tagwrite::TagChanges`: absent leaves a field alone, an empty
/// string removes it, anything else sets it.
export interface TagChanges {
  title?: string;
  artist?: string;
  album?: string;
  albumArtist?: string;
  genre?: string;
  year?: string;
  trackNumber?: string;
  trackTotal?: string;
  discNumber?: string;
  discTotal?: string;
  mbRecordingId?: string;
  mbTrackId?: string;
  mbReleaseId?: string;
  mbReleaseGroupId?: string;
  mbArtistId?: string;
  mbAlbumArtistId?: string;
}

export interface TrackPlace {
  trackId: string;
  position: number;
  disc: number;
  discTrackCount: number | null;
  discCount: number | null;
}

export interface ReleaseSummary {
  id: string;
  score: number | null;
  title: string;
  artist: string;
  artistId: string | null;
  date: string | null;
  country: string | null;
  status: string | null;
  trackCount: number | null;
  format: string | null;
  releaseGroupId: string | null;
  kind: string | null;
  track: TrackPlace | null;
}

export interface RecordingMatch {
  id: string;
  score: number;
  title: string;
  artist: string;
  artistId: string | null;
  length: number | null;
  releases: ReleaseSummary[];
}

export interface ReleaseTrack {
  id: string;
  position: number;
  title: string;
  artist: string;
  artistId: string | null;
  length: number | null;
  recordingId: string | null;
}

export interface Release {
  id: string;
  title: string;
  artist: string;
  artistId: string | null;
  date: string | null;
  releaseGroupId: string | null;
  hasFrontCover: boolean;
  media: { position: number; format: string | null; tracks: ReleaseTrack[] }[];
}

/// What a local file says about itself, for matching it to a release.
export interface FileFacts {
  title: string | null;
  trackNumber: number | null;
  discNumber: number | null;
  duration: number | null;
}

export interface TagOutcome {
  id: string;
  error: string | null;
}

// ------------------------------------------------------------ MusicBrainz

let lastRequest = 0;

/// One MusicBrainz request, no sooner than a second after the last -- the
/// service's own limit, which the desktop's transport keeps too.
async function mbGet(url: string): Promise<{ status: number; body: Uint8Array }> {
  const wait = lastRequest + mbMinIntervalMs() - Date.now();
  if (wait > 0) await new Promise((r) => setTimeout(r, wait));
  lastRequest = Date.now();
  let response: Response;
  try {
    // A page cannot set User-Agent; MusicBrainz identifies a browser client by
    // its origin instead.
    response = await fetch(url, { mode: "cors", credentials: "omit", headers: { Accept: "application/json" } });
  } catch {
    throw new Error("could not reach MusicBrainz");
  }
  return { status: response.status, body: new Uint8Array(await response.arrayBuffer()) };
}

function unwrap<T>(json: string): T {
  const parsed = JSON.parse(json) as { ok: true; value: T } | { ok: false; error: string };
  if (!parsed.ok) throw new Error(parsed.error);
  return parsed.value;
}

export async function searchRecordings(
  title: string,
  artist: string | null,
  album: string | null,
): Promise<RecordingMatch[]> {
  if (isTauri()) return invoke<RecordingMatch[]>("mb_search_recordings", { title, artist, album });
  await init();
  const url = mbRecordingSearchUrl(title, artist ?? undefined, album ?? undefined);
  if (!url) return [];
  const { status, body } = await mbGet(url);
  return unwrap<RecordingMatch[]>(mbParseRecordings(status, body));
}

export async function searchReleases(album: string, artist: string | null): Promise<ReleaseSummary[]> {
  if (isTauri()) return invoke<ReleaseSummary[]>("mb_search_releases", { album, artist });
  await init();
  const url = mbReleaseSearchUrl(album, artist ?? undefined);
  if (!url) return [];
  const { status, body } = await mbGet(url);
  return unwrap<ReleaseSummary[]>(mbParseReleases(status, body));
}

export async function fetchRelease(id: string): Promise<Release> {
  if (isTauri()) return invoke<Release>("mb_release", { id });
  await init();
  const { status, body } = await mbGet(mbReleaseUrl(id));
  return unwrap<Release>(mbParseRelease(status, body));
}

/// What `release` proposes for each file, in order: `null` where no track fits.
export async function proposeAlbum(files: FileFacts[], release: Release): Promise<(TagChanges | null)[]> {
  if (isTauri()) return invoke<(TagChanges | null)[]>("mb_propose_album", { files, release });
  await init();
  return JSON.parse(mbProposeAlbum(JSON.stringify(files), JSON.stringify(release))) as (TagChanges | null)[];
}

/// The tags `recording` on `release` gives a single file.
export async function proposeTrack(recording: RecordingMatch, release: ReleaseSummary): Promise<TagChanges> {
  if (isTauri()) return invoke<TagChanges>("mb_propose_track", { recording, release });
  await init();
  return JSON.parse(mbProposeTrack(JSON.stringify(recording), JSON.stringify(release))) as TagChanges;
}

/// The Cover Art Archive address of a release's front cover.
export async function coverAddress(releaseId: string): Promise<string> {
  await init();
  return mbCoverUrl(releaseId);
}

/// A URL an `<img>` can show for a release's front cover. Both shells serve
/// the page with `Cross-Origin-Embedder-Policy: require-corp`, under which a
/// plain cross-origin `<img>` is blocked (the Archive redirects to archive.org,
/// which sends no `Cross-Origin-Resource-Policy`), so the cover is fetched in
/// CORS mode -- the Archive allows it -- and shown as a blob URL, on the
/// desktop as on the web.
export async function coverPreview(releaseId: string): Promise<string> {
  const url = await coverAddress(releaseId);
  const response = await fetch(url, { mode: "cors", credentials: "omit" });
  if (!response.ok) throw new Error(`no cover (${response.status})`);
  return URL.createObjectURL(await response.blob());
}

// ---------------------------------------------------------------- writing

/// Writes each edit to its library file and re-reads the rows. One failure
/// does not stop the others. `coverReleaseId`, when given, embeds that
/// release's front cover in every edited file.
export async function writeTags(
  edits: { id: string; changes: TagChanges }[],
  coverReleaseId: string | null,
): Promise<TagOutcome[]> {
  const coverUrl = coverReleaseId ? await coverAddress(coverReleaseId) : null;
  if (isTauri()) return invoke<TagOutcome[]>("write_tags", { edits, coverUrl });
  return writeTagsWeb(edits, coverUrl);
}

async function writeTagsWeb(edits: { id: string; changes: TagChanges }[], coverUrl: string | null): Promise<TagOutcome[]> {
  const rows = await allTracks();
  const folders = await allFolders();
  const byId = new Map(rows.map((r) => [r.id, r]));
  const touched = new Set(edits.map((e) => byId.get(e.id)?.folderId).filter((id): id is string => !!id));

  // Write permission first, while the click that started this still counts as
  // the listener's gesture: a folder added for reading was only granted that.
  const writable = new Map<string, FileSystemDirectoryHandle>();
  for (const folderId of touched) {
    const handle = folders.find((f) => f.id === folderId)?.handle;
    if (!handle) continue;
    const mode = { mode: "readwrite" as const };
    if ((await handle.queryPermission(mode)) === "granted" || (await handle.requestPermission(mode)) === "granted") {
      writable.set(folderId, handle);
    }
  }

  await init();
  let cover: { bytes: Uint8Array; type: string } | null = null;
  if (coverUrl) {
    const response = await fetch(coverUrl, { mode: "cors", credentials: "omit" });
    if (!response.ok) throw new Error(`the cover could not be fetched (${response.status})`);
    const blob = await response.blob();
    cover = { bytes: new Uint8Array(await blob.arrayBuffer()), type: blob.type };
  }

  const outcomes: TagOutcome[] = [];
  const rescan = new Map<string, ScanFile[]>();
  for (const edit of edits) {
    const row = byId.get(edit.id);
    const handle = row && writable.get(row.folderId);
    if (!row) {
      outcomes.push({ id: edit.id, error: "this track is no longer in the library" });
      continue;
    }
    if (!handle) {
      outcomes.push({ id: edit.id, error: "permission to change files in its folder was not granted" });
      continue;
    }
    try {
      let dir = handle;
      for (const segment of row.relativePath.slice(0, -1)) dir = await dir.getDirectoryHandle(segment);
      const fileHandle = await dir.getFileHandle(row.relativePath[row.relativePath.length - 1]);
      const original = new Uint8Array(await (await fileHandle.getFile()).arrayBuffer());
      const tagged = applyTagChanges(original, JSON.stringify(edit.changes), cover?.bytes, cover?.type);
      // `createWritable` writes to a swap file and replaces the original only
      // on `close`, so a failure part way leaves the file as it was.
      const stream = await fileHandle.createWritable();
      await stream.write(tagged as BlobPart);
      await stream.close();
      const list = rescan.get(row.folderId) ?? [];
      list.push({ relativePath: row.relativePath, file: await fileHandle.getFile() });
      rescan.set(row.folderId, list);
      outcomes.push({ id: edit.id, error: null });
    } catch (e) {
      outcomes.push({ id: edit.id, error: e instanceof Error ? e.message : String(e) });
    }
  }

  // The written files' rows, read again by the same worker a scan uses.
  for (const [folderId, files] of rescan) {
    const done = await readFiles(folderId, files);
    const covers = new Map(done.covers.map((c) => [c.id, new Blob([c.bytes as BlobPart], { type: c.mediaType })]));
    await updateRows(done.tracks, covers);
  }
  return outcomes;
}

function readFiles(folderId: string, files: ScanFile[]): Promise<DoneResponse> {
  return new Promise((resolve, reject) => {
    const worker = new Worker(new URL("./libraryWorker.ts", import.meta.url), { type: "module" });
    worker.onmessage = (e: MessageEvent<DoneResponse | { type: "progress" } | { type: "error"; message: string }>) => {
      if (e.data.type === "progress") return;
      worker.terminate();
      if (e.data.type === "error") reject(new Error(e.data.message));
      else resolve(e.data);
    };
    worker.onerror = (event) => {
      worker.terminate();
      reject(new Error(event.message || "the library worker failed"));
    };
    worker.postMessage({ type: "scan", folderId, files });
  });
}
