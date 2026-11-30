// Tag editing on the web shell (Phase 4 M8). Served at /tags.html; not part of
// the production bundle.
//
// The native half is `player-core`'s `tagwrite` and `musicbrainz` unit tests
// (lofty writing, symphonia reading back; real MusicBrainz answers) and the
// desktop run over the debug port. This page holds the wasm build to the same
// claims: a file written by `applyTagChanges` reads back through `WasmTags`;
// MusicBrainz answers -- from a fake service in the page -- are read, matched
// to files and turned into tags, one request a second; and the real
// `writeTags` rewrites a file through a folder handle and updates its row.
// The folder is in this origin's private file system (which a page may write
// without asking), its row in the library's IndexedDB; both are removed again.
import init, { WasmTags, applyTagChanges } from "./wasm/player_rt_wasm.js";
import { allTracks, deleteFolder, hashHex, recordPlay, replaceFolder, type StoredTrack } from "./libraryStore";
import { fetchRelease, proposeAlbum, searchReleases, writeTags } from "./tagging";

const out = document.getElementById("out") as HTMLPreElement;
let passed = 0;
let failed = 0;

function check(label: string, ok: boolean, detail: string) {
  if (ok) passed++;
  else failed++;
  out.textContent += `  [${ok ? "PASS" : "FAIL"}] ${label}: ${detail}\n`;
}

function wav(frames: number): Uint8Array {
  const bytes = new Uint8Array(44 + frames * 4);
  const v = new DataView(bytes.buffer);
  const ascii = (at: number, s: string) => [...s].forEach((c, i) => v.setUint8(at + i, c.charCodeAt(0)));
  ascii(0, "RIFF");
  v.setUint32(4, 36 + frames * 4, true);
  ascii(8, "WAVEfmt ");
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, 2, true);
  v.setUint32(24, 44_100, true);
  v.setUint32(28, 44_100 * 4, true);
  v.setUint16(32, 4, true);
  v.setUint16(34, 16, true);
  ascii(36, "data");
  v.setUint32(40, frames * 4, true);
  return bytes;
}

/// Silent MPEG-1 Layer III frames, as `tagwrite.rs`'s tests build them.
function mp3(frames: number): Uint8Array {
  const bytes = new Uint8Array(frames * 417);
  for (let i = 0; i < frames; i++) bytes.set([0xff, 0xfb, 0x90, 0x64], i * 417);
  return bytes;
}

const everything = {
  title: "Hyperballad",
  artist: "Björk",
  album: "Post",
  albumArtist: "Björk",
  genre: "Electronic",
  year: "1995",
  trackNumber: "3",
  discNumber: "1",
};

function readBack(bytes: Uint8Array, ext: string) {
  const tags = WasmTags.read(bytes, ext);
  try {
    return {
      title: tags.title,
      artist: tags.artist,
      album: tags.album,
      albumArtist: tags.albumArtist,
      genre: tags.genre,
      year: tags.year,
      track: tags.trackNumber,
      cover: tags.coverData?.length ?? 0,
    };
  } finally {
    tags.free();
  }
}

const release = {
  id: "rel-1",
  title: "Post",
  date: "1995-06-09",
  "artist-credit": [{ name: "Björk", joinphrase: "", artist: { id: "artist-1" } }],
  "release-group": { id: "group-1", "primary-type": "Album" },
  "cover-art-archive": { front: true },
  media: [
    {
      position: 1,
      format: "CD",
      "track-count": 3,
      tracks: [
        { id: "t1", position: 1, number: "1", title: "Army of Me", length: 234093, recording: { id: "r1", title: "Army of Me" } },
        { id: "t2", position: 2, number: "2", title: "Hyper‐Ballad", length: 321533, recording: { id: "r2", title: "Hyper-Ballad" } },
        { id: "t3", position: 3, number: "3", title: "It’s Oh So Quiet", length: 218733, recording: { id: "r3", title: "It's Oh So Quiet" } },
      ],
    },
  ],
};

async function run() {
  out.textContent = "";
  passed = 0;
  failed = 0;
  await init();

  out.textContent += "Writing, through the same Rust the desktop runs\n";
  const tagged = applyTagChanges(mp3(20), JSON.stringify(everything), undefined, undefined);
  const mp3Back = readBack(tagged, "mp3");
  check(
    "an MP3 written in wasm reads back",
    mp3Back.title === "Hyperballad" && mp3Back.artist === "Björk" && mp3Back.year === 1995 && mp3Back.track === 3,
    JSON.stringify(mp3Back),
  );
  const wavBack = readBack(applyTagChanges(wav(4410), JSON.stringify(everything), undefined, undefined), "wav");
  check("a WAV written in wasm reads back", wavBack.title === "Hyperballad" && wavBack.albumArtist === "Björk", JSON.stringify(wavBack));
  const retitled = readBack(applyTagChanges(tagged, JSON.stringify({ title: "Isobel", genre: "" }), undefined, undefined), "mp3");
  check(
    "untouched fields stay, an empty value removes",
    retitled.title === "Isobel" && retitled.genre === undefined && retitled.album === "Post",
    JSON.stringify(retitled),
  );
  const jpeg = new Uint8Array([0xff, 0xd8, 0xff, 0xe0, 1, 2, 3]);
  const covered = readBack(applyTagChanges(tagged, "{}", jpeg, "image/jpeg"), "mp3");
  check("a cover is embedded", covered.cover === jpeg.length, `${covered.cover} bytes`);
  let refused = "";
  try {
    applyTagChanges(new TextEncoder().encode("not audio"), JSON.stringify(everything), undefined, undefined);
  } catch (e) {
    refused = String(e);
  }
  check("something that is not audio is refused", refused !== "", refused);

  out.textContent += "\nMusicBrainz, against a fake service\n";
  const realFetch = window.fetch.bind(window);
  const seen: { url: string; at: number }[] = [];
  window.fetch = (input: RequestInfo | URL, initArg?: RequestInit) => {
    const url = String(input instanceof Request ? input.url : input);
    if (!url.startsWith("https://musicbrainz.org/")) return realFetch(input, initArg);
    seen.push({ url, at: performance.now() });
    const body = url.includes("/release/rel-1")
      ? release
      : { releases: [{ ...release, score: 100, "track-count": 3, media: [{ format: "CD", "track-count": 3 }] }] };
    return Promise.resolve(new Response(JSON.stringify(body), { status: 200 }));
  };
  try {
    const found = await searchReleases("Post", "Björk");
    check(
      "a release search is asked and read",
      found[0]?.title === "Post" && found[0].format === "CD" && seen[0].url.includes("release%3A%22Post%22"),
      `${found[0]?.title} ${found[0]?.format}`,
    );
    const full = await fetchRelease("rel-1");
    const gap = seen[1].at - seen[0].at;
    check("one request a second", gap >= 990, `${Math.round(gap)}ms between them`);
    check("the release has its tracks", full.media[0].tracks.length === 3 && full.hasFrontCover, `${full.media[0].tracks.length} tracks`);
    const proposals = await proposeAlbum(
      [
        { title: "Hyperballad", trackNumber: null, discNumber: null, duration: 321 },
        { title: "Its Oh So Quiet", trackNumber: null, discNumber: null, duration: null },
        { title: "An Interview", trackNumber: null, discNumber: null, duration: 1 },
      ],
      full,
    );
    check(
      "files match their tracks, punctuation aside, and a stranger matches nothing",
      proposals[0]?.trackNumber === "2" && proposals[1]?.trackNumber === "3" && proposals[2] === null,
      JSON.stringify(proposals.map((p) => p?.title ?? null)),
    );
    check(
      "the tags carry the release and its identifiers",
      proposals[0]?.album === "Post" && proposals[0]?.mbReleaseId === "rel-1" && proposals[0]?.mbRecordingId === "r2" && proposals[0]?.trackTotal === "3" &&
        // A field left alone is absent, never null -- null is not "leave it".
        !Object.values(proposals[0]).includes(null) && !("genre" in proposals[0]),
      JSON.stringify(proposals[0]),
    );
  } finally {
    window.fetch = realFetch;
  }

  out.textContent += "\nWriting a library file through its folder\n";
  const root = await navigator.storage.getDirectory();
  const dir = await root.getDirectoryHandle("latent-tags-smoke", { create: true });
  const folderId = `tags-smoke-${Date.now()}`;
  try {
    const handle = await dir.getFileHandle("song.mp3", { create: true });
    const stream = await handle.createWritable();
    await stream.write(mp3(40) as BlobPart);
    await stream.close();
    const row: StoredTrack = {
      // The scan worker's id for this path, so the re-read lands on this row.
      id: hashHex(`${folderId}/song.mp3`),
      folderId,
      relativePath: ["song.mp3"],
      fileName: "song.mp3",
      title: null,
      artist: null,
      album: null,
      albumArtist: null,
      genre: null,
      trackNumber: null,
      discNumber: null,
      year: null,
      durationSeconds: 1,
      sampleRate: 44_100,
      channels: 2,
      coverId: null,
    };
    await replaceFolder({ id: folderId, name: "tags smoke", handle: dir }, [row], new Map());
    await recordPlay(row.id, 1_700_000_000);
    const before = (await allTracks()).find((r) => r.folderId === folderId);
    const outcomes = await writeTags([{ id: before!.id, changes: everything }], null);
    const onDisk = readBack(new Uint8Array(await (await handle.getFile()).arrayBuffer()), "mp3");
    check("the file on disk has the new tags", outcomes[0]?.error === null && onDisk.title === "Hyperballad", `${outcomes[0]?.error ?? "written"}, ${onDisk.title}`);
    const after = (await allTracks()).filter((r) => r.folderId === folderId);
    check(
      "its row is read again, history kept",
      after.length === 1 && after[0].title === "Hyperballad" && after[0].album === "Post" && after[0].plays === 1 && after[0].lastPlayed === 1_700_000_000 && after[0].added === before?.added,
      `${after[0]?.title} / ${after[0]?.album}, plays ${after[0]?.plays}`,
    );
    const missing = await writeTags([{ id: "no-such-row", changes: everything }], null);
    check("a row that has gone is reported, not thrown", missing[0]?.error !== null, String(missing[0]?.error));
  } finally {
    await deleteFolder(folderId);
    await root.removeEntry("latent-tags-smoke", { recursive: true });
  }

  out.textContent += `\n${passed}/${passed + failed} passed\n`;
}

document.getElementById("run")!.addEventListener("click", () => {
  void run().catch((e) => {
    out.textContent += `\nERROR ${e instanceof Error ? e.stack : e}\n`;
  });
});
