// Smart playlists on the web shell (Phase 4 M7). Served at /smart.html; not
// part of the production bundle.
//
// The rules are evaluated by smart.ts on both shells, so this page is where
// they are held to known answers: every field, operator, order and limit over
// rows built here. It then checks the web half of listening history -- a play
// counted by player-core's rule through wasm lands on its row, and a rescan
// keeps it -- against a folder of its own in the library's IndexedDB, which it
// removes again. The native half of that is `library.rs`'s unit tests.
import { playTick, type LibraryTrack } from "./library";
import { allTracks, deleteFolder, replaceFolder, type StoredTrack } from "./libraryStore";
import type { PlaylistTrack } from "./playlist";
import { evaluate, readRules, type SmartRule, type SmartRules } from "./smart";

const out = document.getElementById("out") as HTMLPreElement;
let passed = 0;
let failed = 0;

function check(label: string, ok: boolean, detail: string) {
  if (ok) passed++;
  else failed++;
  out.textContent += `  [${ok ? "PASS" : "FAIL"}] ${label}: ${detail}\n`;
}

const NOW = 1_800_000_000;
const DAY = 86_400;

function row(id: string, over: Partial<LibraryTrack>): LibraryTrack {
  return {
    id,
    fileName: `${id}.flac`,
    title: id,
    artist: null,
    album: null,
    albumArtist: null,
    genre: null,
    trackNumber: null,
    discNumber: null,
    year: null,
    durationSeconds: 200,
    sampleRate: 44_100,
    channels: 2,
    coverId: null,
    path: null,
    loudness: null,
    added: NOW - 400 * DAY,
    plays: 0,
    lastPlayed: null,
    ...over,
  };
}

const rows: LibraryTrack[] = [
  row("a", { artist: "Björk", album: "Post", genre: "Electronic; Pop", year: 1995, trackNumber: 2, plays: 12, lastPlayed: NOW - 2 * DAY, added: NOW - 5 * DAY }),
  row("b", { artist: "Björk", album: "Post", genre: "Electronic; Pop", year: 1995, trackNumber: 1, plays: 3, lastPlayed: NOW - 100 * DAY }),
  row("c", { artist: "Miles Davis", album: "Kind of Blue", genre: "Jazz", year: 1959, durationSeconds: 545, plays: 7, lastPlayed: NOW - 10 * DAY, added: NOW - 2 * DAY }),
  row("d", { artist: "Slint", album: "Spiderland", genre: "Rock", year: 1991, durationSeconds: 120, fileName: "d.mp3" }),
  row("e", { artist: null, album: null, genre: null, year: null, durationSeconds: null, fileName: "e.wav" }),
];

const ids = (list: LibraryTrack[]) => list.map((r) => r.id).join("");
const pick = (rules: SmartRule[], match: "all" | "any" = "all", sort: SmartRules["sort"] = "title") =>
  ids(evaluate({ match, rules, sort, limit: null }, rows, NOW));

async function run() {
  out.textContent = "";
  passed = 0;
  failed = 0;

  out.textContent += "Text rules\n";
  check("contains, without accents", pick([{ field: "artist", op: "contains", value: "bjork" }]) === "ab", pick([{ field: "artist", op: "contains", value: "bjork" }]));
  check("a genre list matches one of its genres", pick([{ field: "genre", op: "is", value: "pop" }]) === "ab", pick([{ field: "genre", op: "is", value: "pop" }]));
  check("is not keeps rows without the tag", pick([{ field: "genre", op: "isNot", value: "jazz" }]) === "abde", pick([{ field: "genre", op: "isNot", value: "jazz" }]));
  check("starts with", pick([{ field: "album", op: "startsWith", value: "kind" }]) === "c", pick([{ field: "album", op: "startsWith", value: "kind" }]));
  check("format is the file's extension", pick([{ field: "format", op: "is", value: "FLAC" }]) === "abc", pick([{ field: "format", op: "is", value: "FLAC" }]));

  out.textContent += "\nNumber rules\n";
  check("year between, either way round", pick([{ field: "year", op: "between", value: 1996, value2: 1990 }]) === "abd", pick([{ field: "year", op: "between", value: 1996, value2: 1990 }]));
  check("a missing year matches no number rule", !pick([{ field: "year", op: "lt", value: 3000 }]).includes("e"), pick([{ field: "year", op: "lt", value: 3000 }]));
  check("length is in whole minutes", pick([{ field: "duration", op: "is", value: 9 }]) === "c", pick([{ field: "duration", op: "is", value: 9 }]));
  check("plays more than", pick([{ field: "plays", op: "gt", value: 5 }]) === "ac", pick([{ field: "plays", op: "gt", value: 5 }]));

  out.textContent += "\nDate rules\n";
  check("played in the last week", pick([{ field: "lastPlayed", op: "inLast", value: 7 }]) === "a", pick([{ field: "lastPlayed", op: "inLast", value: 7 }]));
  check("not played in 30 days includes never", pick([{ field: "lastPlayed", op: "notInLast", value: 30 }]) === "bde", pick([{ field: "lastPlayed", op: "notInLast", value: 30 }]));
  check("never played", pick([{ field: "lastPlayed", op: "never", value: 0 }]) === "de", pick([{ field: "lastPlayed", op: "never", value: 0 }]));
  check("added in the last week", pick([{ field: "added", op: "inLast", value: 7 }]) === "ac", pick([{ field: "added", op: "inLast", value: 7 }]));

  out.textContent += "\nCombining, ordering, limiting\n";
  const both: SmartRule[] = [
    { field: "genre", op: "is", value: "jazz" },
    { field: "artist", op: "is", value: "slint" },
  ];
  check("all needs every rule, any needs one", pick(both, "all") === "" && pick(both, "any") === "cd", `${pick(both, "all") || "none"} / ${pick(both, "any")}`);
  check("no rules is the whole library", pick([]) === "abcde", pick([]));
  check("artist order is album then track", pick([], "all", "artist") === "bacde", pick([], "all", "artist"));
  check("most played", pick([], "all", "mostPlayed").startsWith("acb"), pick([], "all", "mostPlayed"));
  check("recently added", pick([], "all", "recentlyAdded").startsWith("ca"), pick([], "all", "recentlyAdded"));
  check("recently played puts never last", pick([], "all", "recentlyPlayed") === "acbde", pick([], "all", "recentlyPlayed"));
  const limited = ids(evaluate({ match: "all", rules: [], sort: "mostPlayed", limit: { count: 2, unit: "tracks" } }, rows, NOW));
  check("a track limit", limited === "ac", limited);
  const timed = ids(evaluate({ match: "all", rules: [], sort: "mostPlayed", limit: { count: 9, unit: "minutes" } }, rows, NOW));
  check("a time limit fills without going over, skipping what would", timed === "abd", `${timed} (200+200+120s of 540s; c is 545s)`);
  let seed = 1;
  const seeded = () => ((seed = (seed * 16807) % 2147483647) - 1) / 2147483646;
  const shuffled = evaluate({ match: "all", rules: [], sort: "random", limit: null }, rows, NOW, seeded);
  check("random keeps every track once", ids([...shuffled].sort((x, y) => x.id.localeCompare(y.id))) === "abcde" && ids(shuffled) !== "abcde", ids(shuffled));

  const rules = readRules({ match: "sometimes", rules: [{ field: "mood", op: "is", value: "x" }, { field: "year", op: "gt", value: 1990 }], sort: "loudest", limit: { count: -1, unit: "tracks" } });
  check(
    "stored rules are read only as far as they make sense",
    rules?.match === "all" && rules.rules.length === 1 && rules.sort === "random" && rules.limit === null && readRules(undefined) === null,
    JSON.stringify(rules),
  );

  out.textContent += "\nListening history, in this browser's library\n";
  const folderId = `smart-smoke-${Date.now()}`;
  const stored = (id: string, modified: number | null): StoredTrack => ({
    id: `${folderId}/${id}`,
    folderId,
    relativePath: [`${id}.wav`],
    fileName: `${id}.wav`,
    title: id,
    artist: null,
    album: null,
    albumArtist: null,
    genre: null,
    trackNumber: null,
    discNumber: null,
    year: null,
    durationSeconds: 300,
    sampleRate: 44_100,
    channels: 2,
    coverId: null,
    fileSize: 10,
    modified,
  });
  try {
    await replaceFolder({ id: folderId, name: "smart smoke", handle: null }, [stored("x", 1_600_000_000_000)], new Map());
    const mine = async () => (await allTracks()).filter((r) => r.folderId === folderId);
    const first = (await mine())[0];
    check("a new row is added now", Math.abs((first?.added ?? 0) - Date.now() / 1000) < 60 && first?.plays === 0, String(first?.added));

    // Six minutes of a five-minute track, in fake seconds: half of it heard is a play.
    const track: PlaylistTrack = { id: 999, name: "x", path: null, file: null, libraryId: `${folderId}/x`, server: null };
    const start = Date.now();
    const counted: string[] = [];
    for (let s = 0; s <= 200; s++) {
      counted.push(...(await playTick(track, s, 300, true, start + s * 1000)));
    }
    counted.push(...(await playTick(null, 0, 0, false, start + 201_000)));
    const played = (await mine())[0];
    check(
      "half the track heard is one play, on its row",
      counted.length === 1 && played?.plays === 1 && Math.abs((played?.lastPlayed ?? 0) - start / 1000) < 2,
      `${counted.length} counted, plays ${played?.plays}, last played ${played?.lastPlayed}`,
    );

    // Rescanned with the file changed, and a second file appearing.
    await replaceFolder(
      { id: folderId, name: "smart smoke", handle: null },
      [{ ...stored("x", 1_700_000_000_000), fileSize: 20 }, stored("y", 1_700_000_000_000)],
      new Map(),
    );
    const after = await mine();
    const x = after.find((r) => r.id.endsWith("/x"));
    const y = after.find((r) => r.id.endsWith("/y"));
    check(
      "a rescan keeps plays and the date added",
      x?.plays === 1 && x.added === first?.added && y?.plays === 0 && y.added != null,
      `x plays ${x?.plays}, added ${x?.added}; y plays ${y?.plays}`,
    );
  } finally {
    await deleteFolder(folderId);
  }

  out.textContent += `\n${passed}/${passed + failed} passed\n`;
}

document.getElementById("run")!.addEventListener("click", () => {
  void run().catch((e) => {
    out.textContent += `\nERROR ${e instanceof Error ? e.stack : e}\n`;
  });
});
