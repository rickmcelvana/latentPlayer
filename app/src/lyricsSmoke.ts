// Lyrics on the web shell (Phase 4 M6). Served at /lyrics.html; not part of the
// production bundle.
//
// The native half is the unit tests in `player-core`'s `lyrics/` and
// `subsonic/lyrics.rs` plus `src-tauri`'s sidecar test. This page holds the wasm
// bindings to the same answers those tests expect -- so a `.lrc` file syncs the
// same in a browser as on the desktop -- and drives the real lyrics.ts against a
// fake LRCLIB that replaces `fetch` while it runs: the order sources are asked
// in, the opt-in, the client header, and the cache. Nothing leaves the page.
import init, {
  WasmTags,
  decodeLyricsText,
  lrclibResult,
  lrclibUrl,
  parseLrc,
  subsonicLyricsResult,
} from "./wasm/player_rt_wasm.js";
import { activeLine, findLyrics, type Lyrics } from "./lyrics";
import { trackFromFile, type PlaylistTrack } from "./playlist";

const out = document.getElementById("out") as HTMLPreElement;
let passed = 0;
let failed = 0;

function check(label: string, ok: boolean, detail: string) {
  if (ok) passed++;
  else failed++;
  out.textContent += `  [${ok ? "PASS" : "FAIL"}] ${label}: ${detail}\n`;
}

const parse = (text: string) => JSON.parse(parseLrc(text)) as Lyrics | null;
const starts = (l: Lyrics | null) => JSON.stringify(l?.lines.map((x) => x.start));
const texts = (l: Lyrics | null) => JSON.stringify(l?.lines.map((x) => x.text));
const enc = new TextEncoder();

function cat(...parts: Uint8Array[]): Uint8Array {
  const all = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    all.set(p, at);
    at += p.length;
  }
  return all;
}

/// A second of silent 16-bit stereo WAV, optionally behind an ID3v2.3 tag.
function wavFile(name: string, frames: Uint8Array[] = []): File {
  const n = 44_100;
  const wav = new Uint8Array(44 + n * 4);
  const v = new DataView(wav.buffer);
  const ascii = (at: number, s: string) => wav.set(enc.encode(s), at);
  ascii(0, "RIFF");
  v.setUint32(4, 36 + n * 4, true);
  ascii(8, "WAVEfmt ");
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, 2, true);
  v.setUint32(24, 44_100, true);
  v.setUint32(28, 44_100 * 4, true);
  v.setUint16(32, 4, true);
  v.setUint16(34, 16, true);
  ascii(36, "data");
  v.setUint32(40, n * 4, true);
  let bytes: Uint8Array = wav;
  if (frames.length > 0) {
    const body = cat(...frames);
    const size = body.length;
    const header = new Uint8Array([73, 68, 51, 3, 0, 0, (size >> 21) & 127, (size >> 14) & 127, (size >> 7) & 127, size & 127]);
    bytes = cat(header, body, wav);
  }
  return new File([bytes as BlobPart], name, { type: "audio/wav" });
}

function frame(id: string, body: Uint8Array): Uint8Array {
  const f = new Uint8Array(10 + body.length);
  f.set(enc.encode(id));
  new DataView(f.buffer).setUint32(4, body.length);
  f.set(body, 10);
  return f;
}
const textFrame = (id: string, value: string) => frame(id, cat(new Uint8Array([0]), enc.encode(value)));
const usltFrame = (lyrics: string) =>
  frame("USLT", cat(new Uint8Array([0]), enc.encode("eng"), new Uint8Array([0]), enc.encode(lyrics)));

// The fake LRCLIB: what it answers, and what it was asked.
const fake = {
  status: 200,
  body: {} as unknown,
  seen: [] as { url: string; client: string | null }[],
};
const realFetch = window.fetch.bind(window);
function installFake() {
  window.fetch = (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input instanceof Request ? input.url : input);
    if (!url.startsWith("https://lrclib.net/")) return realFetch(input, init);
    const headers = new Headers(init?.headers);
    fake.seen.push({ url, client: headers.get("Lrclib-Client") });
    return Promise.resolve(new Response(JSON.stringify(fake.body), { status: fake.status }));
  };
}

const synced = { instrumental: false, plainLyrics: "a\nb", syncedLyrics: "[00:01.00]online a\n[00:02.00]online b" };
const withMeta = (track: PlaylistTrack): PlaylistTrack => ({
  ...track,
  meta: { title: "Song", artist: "Someone", album: "Record", cover: null },
});

async function run() {
  out.textContent = "";
  passed = 0;
  failed = 0;
  await init();

  out.textContent += "LRC, through the same Rust the desktop runs\n";
  const precise = parse("[00:01]one\n[00:02.5]two\n[00:03.25]three\n[00:04.125]four\n[01:05:50]five");
  check("every timestamp precision", starts(precise) === "[1,2.5,3.25,4.125,65.5]", starts(precise));
  const repeated = parse("[00:10.00][00:30.00]chorus\n[00:20.00]verse");
  check("repeated timestamps sort into place", texts(repeated) === '["chorus","verse","chorus"]', texts(repeated));
  const offset = parse("[offset:+500]\n[00:10.00]a\n[00:00.20]b");
  check("a positive offset is sooner, clamped at zero", starts(offset) === "[0,9.5]", starts(offset));
  const enhanced = parse("[00:01.00]<00:01.00>Hello <00:01.50>there <00:02.00>");
  check("word timings are stripped", texts(enhanced) === '["Hello there"]', texts(enhanced));
  const plain = parse("\n[Chorus]\nLine one\n\nLine two\n");
  check(
    "plain text keeps brackets and stanza breaks",
    plain?.synced === false && texts(plain) === '["[Chorus]","Line one","","Line two"]',
    texts(plain),
  );
  check("metadata alone is no lyrics", parse("[ar:Someone]\n[ti:Song]") === null, "null");
  const utf16 = decodeLyricsText(new Uint8Array([0xff, 0xfe, 0x63, 0, 0x61, 0, 0x66, 0, 0xe9, 0]));
  check("a UTF-16 .lrc decodes", utf16 === "café", utf16);

  const lines = parse("[00:01.00]a\n[00:02.00]b\n[00:03.00]c")!;
  const picks = [0.5, 1, 2.99, 300].map((p) => activeLine(lines, p));
  check("the active line is the last one begun", JSON.stringify(picks) === "[-1,0,1,2]", JSON.stringify(picks));

  out.textContent += "\nThe lyrics tag\n";
  const tagged = wavFile("tagged.wav", [usltFrame("[00:00.50]tag one\n[00:00.90]tag two")]);
  const tags = WasmTags.read(new Uint8Array(await tagged.arrayBuffer()), "wav");
  const tagLyrics = tags.lyrics ? parse(tags.lyrics) : null;
  tags.free();
  check("USLT reads through WasmTags", starts(tagLyrics) === "[0.5,0.9]", starts(tagLyrics));

  out.textContent += "\nThe server's answers\n";
  const byId = JSON.stringify({ kind: "bySongId", id: "s1" });
  const structured = enc.encode(
    JSON.stringify({
      "subsonic-response": {
        status: "ok",
        version: "1.16.1",
        lyricsList: {
          structuredLyrics: [
            { lang: "fra", synced: true, kind: "translation", line: [{ start: 0, value: "un" }] },
            { lang: "eng", synced: true, offset: 500, line: [{ start: 1000, value: "one" }, { start: 2500, value: "two" }] },
          ],
        },
      },
    }),
  );
  const server = JSON.parse(subsonicLyricsResult(byId, structured)) as { ok: boolean; lyrics: Lyrics | null };
  check("structured lyrics: main words, offset applied", starts(server.lyrics) === "[0.5,2]" && texts(server.lyrics) === '["one","two"]', starts(server.lyrics));
  const refusal = (code: number) =>
    JSON.parse(subsonicLyricsResult(byId, enc.encode(JSON.stringify({ "subsonic-response": { status: "failed", version: "1.16.1", error: { code, message: "x" } } })))) as { fallsBack: boolean };
  check("an unknown endpoint falls back, a bad login does not", refusal(0).fallsBack && !refusal(40).fallsBack, `${refusal(0).fallsBack}/${refusal(40).fallsBack}`);

  out.textContent += "\nLRCLIB's protocol\n";
  const url = lrclibUrl(JSON.stringify({ artist: "Björk & Co", title: "It's Oh So Quiet", album: "Post", duration: 218.6 }));
  check(
    "the URL matches the native one",
    url === "https://lrclib.net/api/get?artist_name=Bj%C3%B6rk%20%26%20Co&track_name=It%27s%20Oh%20So%20Quiet&album_name=Post&duration=219",
    url,
  );
  check("no names, no request", lrclibUrl(JSON.stringify({ artist: "", title: "x", album: null, duration: null })) === "", "empty");
  const answer = (status: number, body: unknown) => JSON.parse(lrclibResult(status, enc.encode(JSON.stringify(body))));
  check("synced wins over plain", answer(200, synced).lyrics?.synced === true, "synced");
  check("an instrumental says so", answer(200, { instrumental: true, plainLyrics: null, syncedLyrics: null }).lyrics?.instrumental === true, "instrumental");
  check("404 is nothing, 429 is busy", answer(404, {}).ok && answer(404, {}).lyrics === null && !answer(429, {}).ok, answer(429, {}).error);

  out.textContent += "\nThe lookup order, against a fake LRCLIB\n";
  installFake();
  try {
    fake.seen = [];
    const own = await findLyrics(withMeta(trackFromFile(tagged)), 1, true);
    check("the track's own synced lyrics need no lookup", own.found?.source === "tags" && fake.seen.length === 0, `${own.found?.source}, ${fake.seen.length} requests`);

    const bare = wavFile("bare.wav");
    const offline = await findLyrics(withMeta(trackFromFile(bare)), 200, false);
    check("off by default: nothing leaves the page", offline.found === null && fake.seen.length === 0, `${fake.seen.length} requests`);

    fake.status = 200;
    fake.body = synced;
    const online = await findLyrics(withMeta(trackFromFile(bare)), 200.4, true);
    const asked = fake.seen[0];
    check("turned on, LRCLIB answers", online.found?.source === "lrclib" && online.found.lyrics.synced, String(online.found?.source));
    check(
      "the request names the client and the length",
      !!asked && asked.client?.startsWith("LatentPlayer v") === true && asked.url.includes("duration=200") && asked.url.includes("album_name=Record"),
      `${asked?.client} ${asked?.url}`,
    );
    await findLyrics(withMeta(trackFromFile(bare)), 200.4, true);
    check("asked once per track per session", fake.seen.length === 1, `${fake.seen.length} requests`);

    const plainOwn = wavFile("plain.wav", [usltFrame("just words\nmore words")]);
    const upgraded = await findLyrics(withMeta(trackFromFile(plainOwn)), 1, true);
    check("LRCLIB's synced beat the track's plain", upgraded.found?.source === "lrclib", String(upgraded.found?.source));

    fake.status = 404;
    const plainOther = wavFile("plain2.wav", [usltFrame("only words")]);
    const kept = await findLyrics(withMeta(trackFromFile(plainOther)), 1, true);
    check("with no record, the track's plain lyrics stay", kept.found?.source === "tags" && kept.found.lyrics.synced === false, String(kept.found?.source));

    fake.status = 429;
    const busy = await findLyrics(withMeta(trackFromFile(wavFile("busy.wav"))), 1, true);
    check("a busy LRCLIB is said, not swallowed", busy.found === null && /busy/.test(busy.error ?? ""), String(busy.error));

    const names = wavFile("named.wav", [textFrame("TIT2", "From Tags"), textFrame("TPE1", "Tag Artist")]);
    fake.status = 404;
    fake.seen = [];
    await findLyrics(trackFromFile(names), 1, true);
    check("a picked file is looked up by its tags' names", fake.seen[0]?.url.includes("track_name=From%20Tags") === true, String(fake.seen[0]?.url));
  } finally {
    window.fetch = realFetch;
  }

  out.textContent += `\n${passed}/${passed + failed} passed\n`;
}

document.getElementById("run")!.addEventListener("click", () => {
  void run().catch((e) => {
    out.textContent += `\nERROR ${e instanceof Error ? e.stack : e}\n`;
  });
});
