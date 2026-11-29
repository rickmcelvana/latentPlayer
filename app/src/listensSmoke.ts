// Scrobbling on the web shell (Phase 4 M4a). Served at /listens.html; not part of
// the production bundle.
//
// The native half is `cargo test -p player-core --test listenbrainz_http` (a fake
// ListenBrainz over real TCP) plus the unit tests in `listens/`. A page cannot
// run a server, so this replaces `fetch` with a fake ListenBrainz in the page and
// drives the real listensWeb.ts against it -- the shell's half of the milestone:
// the token in the header, plays queued before they are sent, the queue kept
// through being offline and through a reload, and a refused token stopping the
// flush instead of losing plays. It uses its own IndexedDB database, so a real
// token on this origin is never touched.
import init, { WasmListens } from "./wasm/player_rt_wasm.js";
import {
  connectListenBrainzWeb,
  listenTickWeb,
  listensStateWeb,
  selectDatabaseForChecks,
} from "./listensWeb";

const out = document.getElementById("out") as HTMLPreElement;
let passed = 0;
let failed = 0;

function check(label: string, ok: boolean, detail: string) {
  if (ok) passed++;
  else failed++;
  out.textContent += `  [${ok ? "PASS" : "FAIL"}] ${label}: ${detail}\n`;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const DB = "latentplayer-listens-smoke";

interface Seen {
  url: string;
  method: string;
  authorization: string | null;
  body: string | null;
}

/// The fake service: what it answers, and everything it was sent.
const service = {
  mode: "ok" as "ok" | "offline" | "refuse",
  seen: [] as Seen[],
};

const realFetch = window.fetch.bind(window);

function fakeFetch(input: RequestInfo | URL, request?: RequestInit): Promise<Response> {
  const url = String(input);
  if (!url.startsWith("https://api.listenbrainz.org/")) return realFetch(input, request);
  const headers = new Headers(request?.headers);
  service.seen.push({
    url,
    method: request?.method ?? "GET",
    authorization: headers.get("Authorization"),
    body: typeof request?.body === "string" ? request.body : null,
  });
  if (service.mode === "offline") return Promise.reject(new TypeError("Failed to fetch"));
  if (service.mode === "refuse") {
    return Promise.resolve(
      new Response(JSON.stringify({ code: 401, error: "Invalid authorization token." }), { status: 401 }),
    );
  }
  const body = url.endsWith("/1/validate-token")
    ? { code: 200, message: "Token valid.", valid: true, user_name: "smoke" }
    : { status: "ok" };
  return Promise.resolve(new Response(JSON.stringify(body), { status: 200 }));
}

function deleteDb(): Promise<void> {
  return new Promise((resolve) => {
    const request = indexedDB.deleteDatabase(DB);
    request.onsuccess = request.onerror = request.onblocked = () => resolve();
  });
}

/// Plays `seconds` of a local track through the real tick, one simulated second
/// at a time, starting at `startMs` -- returning everything the ticks did.
function playThrough(
  listens: WasmListens,
  key: string,
  meta: { artist: string | null; title: string | null },
  duration: number,
  seconds: number,
  startMs: number,
): string[] {
  const done: string[] = [];
  for (let s = 0; s <= seconds; s++) {
    for (const action of listens.tick(key, meta.artist ?? undefined, meta.title ?? undefined, undefined, s, duration, true, startMs + s * 1000)) {
      done.push(action.startsWith("nowPlaying:") ? "nowPlaying" : action);
    }
  }
  return done;
}

async function run() {
  out.textContent = "";
  passed = 0;
  failed = 0;
  await init();

  // --- the rule, through the same tracker the desktop uses -----------------------
  const rule = new WasmListens(undefined);
  const start = Date.UTC(2026, 10, 29, 12, 0, 0);
  let did = playThrough(rule, "local:1", { artist: "A", title: "T" }, 60, 29, start);
  check("a 60s track has not earned a play at 29s", did.join(",") === "nowPlaying", did.join(",") || "nothing");
  did = playThrough(rule, "local:1", { artist: "A", title: "T" }, 60, 31, start);
  check("and has at 30s, queued rather than sent", did.includes("queued") && rule.pending === 1, `${did.join(",")}; ${rule.pending} pending`);
  const body = JSON.parse(rule.next_batch_body() ?? "{}");
  check(
    "the play starts when the track did",
    body.listen_type === "single" && body.payload?.[0]?.listened_at === start / 1000 && body.payload[0].track_metadata.artist_name === "A",
    `${body.listen_type}, listened_at ${body.payload?.[0]?.listened_at} (want ${start / 1000})`,
  );

  const seeker = new WasmListens(undefined);
  seeker.tick("local:2", "A", "T", undefined, 0, 300, true, start);
  const jumped = seeker.tick("local:2", "A", "T", undefined, 290, 300, true, start + 1000);
  check("seeking to the end earns nothing", seeker.pending === 0 && !jumped.includes("queued"), `${seeker.pending} pending`);

  const untagged = new WasmListens(undefined);
  did = playThrough(untagged, "local:3", { artist: null, title: "T" }, 60, 40, start);
  check("a track with no artist scrobbles nowhere", did.length === 0 && untagged.pending === 0, did.join(",") || "nothing");

  const reloaded = new WasmListens(rule.queue_json());
  check("the queue survives a reload", reloaded.pending === 1 && reloaded.next_batch_body() === rule.next_batch_body(), `${reloaded.pending} pending`);

  // --- the shell, against a fake ListenBrainz -------------------------------------
  await deleteDb();
  selectDatabaseForChecks(DB);
  window.fetch = fakeFetch;
  try {
    service.mode = "ok";
    service.seen = [];
    const user = await connectListenBrainzWeb("  smoke-token \n");
    const validate = service.seen[0];
    check(
      "connecting checks the token, in the header",
      user === "smoke" && validate?.url.endsWith("/1/validate-token") && validate.authorization === "Token smoke-token",
      `user ${user}, ${validate?.method} ${validate?.url}, Authorization "${validate?.authorization}"`,
    );

    // A play while offline: queued, kept, and the failure said.
    service.mode = "offline";
    for (let s = 0; s <= 31; s++) {
      await listenTickWeb("local:10", { artist: "A", title: "Offline", album: null }, s, 60, true, start + s * 1000);
    }
    await sleep(100);
    let state = await listensStateWeb();
    check("a play made offline waits", state.pending === 1 && state.lastError !== null, `${state.pending} pending, "${state.lastError}"`);

    // Back online: connecting again flushes, and the play arrives with its own time.
    service.mode = "ok";
    service.seen = [];
    await connectListenBrainzWeb("smoke-token");
    await sleep(200);
    state = await listensStateWeb();
    const submit = service.seen.find((s) => s.url.endsWith("/1/submit-listens"));
    const sent = submit?.body ? JSON.parse(submit.body) : null;
    check(
      "and is sent once the service is back, with its own start time",
      state.pending === 0 &&
        submit?.method === "POST" &&
        sent?.payload?.[0]?.track_metadata?.track_name === "Offline" &&
        sent.payload[0].listened_at === start / 1000,
      `${state.pending} pending, ${submit?.method} ${sent?.listen_type} "${sent?.payload?.[0]?.track_metadata?.track_name}"`,
    );

    // A refused token stops the flush and keeps the play.
    service.mode = "refuse";
    for (let s = 0; s <= 31; s++) {
      await listenTickWeb("local:11", { artist: "A", title: "Refused", album: null }, s, 60, true, start + 100_000 + s * 1000);
    }
    await sleep(200);
    state = await listensStateWeb();
    check(
      "a refused token stops sending and keeps the play",
      state.rejected !== null && state.pending === 1,
      `rejected "${state.rejected}", ${state.pending} pending`,
    );

    // A server track is the server's: nothing here hears about it.
    service.seen = [];
    service.mode = "ok";
    const serverDid = await listenTickWeb(null, null, 100, 200, true);
    check("nothing playing locally sends nothing", serverDid.length === 0 && service.seen.length === 0, `${service.seen.length} requests`);
  } finally {
    window.fetch = realFetch;
    await deleteDb();
  }

  out.textContent += `\n${passed}/${passed + failed} passed\n`;
}

document.getElementById("run")!.addEventListener("click", () => {
  void run().catch((e) => {
    out.textContent += `\nERROR: ${String(e)}\n`;
  });
});
