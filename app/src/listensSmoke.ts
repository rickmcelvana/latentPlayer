// Scrobbling on the web shell (Phase 4 M4). Served at /listens.html; not part of
// the production bundle.
//
// The native half is `cargo test -p player-core --test listenbrainz_http` and
// `--test lastfm_http` (fake services over real TCP) plus the unit tests in
// `listens/`. A page cannot run a server, so this replaces `fetch` with fake
// ListenBrainz and Last.fm endpoints in the page and drives the real
// listensWeb.ts against them -- the shell's half of the milestone: credentials
// where each service reads them, plays queued before they are sent, each
// service's queue kept through its own outage and through a reload, and a
// refused account stopping its flush instead of losing plays. It uses its own
// IndexedDB database and a stand-in Last.fm key, so no real account on this
// origin is touched and nothing leaves the page.
import init, { WasmListens } from "./wasm/player_rt_wasm.js";
import {
  connectListenBrainzWeb,
  lastfmBeginWeb,
  lastfmFinishWeb,
  listenTickWeb,
  listensStateWeb,
  selectDatabaseForChecks,
} from "./listensWeb";
import type { ServiceId, ServiceState } from "./listens";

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
const KEY = { apiKey: "smoke-key", secret: "smoke-secret" };

interface Seen {
  url: string;
  method: string;
  authorization: string | null;
  body: string | null;
}

type Mode = "ok" | "offline" | "refuse" | "unapproved" | "challenge";

/// The fake services: what each answers, and everything they were sent.
const fake = {
  listenbrainz: "ok" as Mode,
  lastfm: "ok" as Mode,
  seen: [] as Seen[],
};

const realFetch = window.fetch.bind(window);

function json(body: unknown, status = 200): Promise<Response> {
  return Promise.resolve(new Response(JSON.stringify(body), { status }));
}

function fakeFetch(input: RequestInfo | URL, request?: RequestInit): Promise<Response> {
  const url = String(input);
  const service: ServiceId | null = url.startsWith("https://api.listenbrainz.org/")
    ? "listenbrainz"
    : url.startsWith("https://ws.audioscrobbler.com/")
      ? "lastfm"
      : null;
  if (!service) return realFetch(input, request);
  const headers = new Headers(request?.headers);
  const body = typeof request?.body === "string" ? request.body : null;
  fake.seen.push({ url, method: request?.method ?? "GET", authorization: headers.get("Authorization"), body });
  const mode = fake[service];
  if (mode === "offline") return Promise.reject(new TypeError("Failed to fetch"));
  // What ListenBrainz was seen serving the desktop client: a proof-of-work page
  // with a 200, in place of the API.
  if (mode === "challenge") {
    return Promise.resolve(
      new Response("<!DOCTYPE html><html><title>Verifying your browser</title></html>", { status: 200 }),
    );
  }
  if (service === "listenbrainz") {
    if (mode === "refuse") return json({ code: 401, error: "Invalid authorization token." }, 401);
    return url.endsWith("/1/validate-token")
      ? json({ code: 200, message: "Token valid.", valid: true, user_name: "smoke" })
      : json({ status: "ok" });
  }
  // Last.fm: the method is in the query for a GET, in the form for a POST.
  const params = new URLSearchParams(body ?? url.split("?")[1] ?? "");
  if (mode === "refuse") return json({ message: "Invalid session key - Please re-authenticate", error: 9 }, 403);
  switch (params.get("method")) {
    case "auth.getToken":
      return json({ token: "smoke-lastfm-token" });
    case "auth.getSession":
      return mode === "unapproved"
        ? json({ message: "This token has not been authorized", error: 14 }, 403)
        : json({ session: { subscriber: 0, name: "smoke-fm", key: "smoke-sk" } });
    default:
      return json({ scrobbles: { "@attr": { accepted: 1, ignored: 0 } } });
  }
}

function deleteDb(): Promise<void> {
  return new Promise((resolve) => {
    const request = indexedDB.deleteDatabase(DB);
    request.onsuccess = request.onerror = request.onblocked = () => resolve();
  });
}

/// Plays `seconds` of a local track through `WasmListens` directly, one simulated
/// second at a time from `startMs`, returning everything the ticks did.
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
    done.push(
      ...listens.tick(key, meta.artist ?? undefined, meta.title ?? undefined, undefined, s, duration, true, startMs + s * 1000, "listenbrainz"),
    );
  }
  return done;
}

/// Plays 31 seconds of a 60-second local track through the real shell.
async function listenTo(key: string, title: string, startMs: number): Promise<void> {
  for (let s = 0; s <= 31; s++) {
    await listenTickWeb(key, { artist: "A", title, album: null }, s, 60, true, startMs + s * 1000);
  }
  await sleep(150);
}

function of(states: ServiceState[], id: ServiceId): ServiceState {
  return states.find((s) => s.id === id)!;
}

async function run() {
  out.textContent = "";
  passed = 0;
  failed = 0;
  await init();
  const start = Date.UTC(2026, 10, 29, 12, 0, 0);

  // --- the rule, through the same tracker the desktop uses -----------------------
  const rule = new WasmListens(undefined);
  let did = playThrough(rule, "local:1", { artist: "A", title: "T" }, 60, 29, start);
  check("a 60s track has not earned a play at 29s", did.join(",") === "nowPlaying", did.join(",") || "nothing");
  did = playThrough(rule, "local:1", { artist: "A", title: "T" }, 60, 31, start);
  check("and has at 30s, queued rather than sent", did.includes("queued") && rule.pending("listenbrainz") === 1, `${did.join(",")}; ${rule.pending("listenbrainz")} pending`);
  const body = JSON.parse(rule.listenbrainz_batch() ?? "{}");
  check(
    "the play starts when the track did",
    body.listen_type === "single" && body.payload?.[0]?.listened_at === start / 1000,
    `${body.listen_type}, listened_at ${body.payload?.[0]?.listened_at} (want ${start / 1000})`,
  );

  const seeker = new WasmListens(undefined);
  seeker.tick("local:2", "A", "T", undefined, 0, 300, true, start, "listenbrainz");
  seeker.tick("local:2", "A", "T", undefined, 290, 300, true, start + 1000, "listenbrainz");
  check("seeking to the end earns nothing", seeker.pending("listenbrainz") === 0, `${seeker.pending("listenbrainz")} pending`);

  const untagged = new WasmListens(undefined);
  did = playThrough(untagged, "local:3", { artist: null, title: "T" }, 60, 40, start);
  check("a track with no artist scrobbles nowhere", did.length === 0, did.join(",") || "nothing");

  const reloaded = new WasmListens(rule.queue_json());
  check("the queue survives a reload", reloaded.pending("listenbrainz") === 1 && reloaded.listenbrainz_batch() === rule.listenbrainz_batch(), `${reloaded.pending("listenbrainz")} pending`);
  const legacy = new WasmListens(JSON.stringify({ pending: [{ artist: "A", track: "T", listenedAt: 5 }] }));
  check("M4a's single queue is read as ListenBrainz's", legacy.pending("listenbrainz") === 1 && legacy.pending("lastfm") === 0, `${legacy.pending("listenbrainz")} / ${legacy.pending("lastfm")}`);

  // --- the shell, against fake services -------------------------------------------
  await deleteDb();
  selectDatabaseForChecks(DB, KEY);
  window.fetch = fakeFetch;
  try {
    fake.seen = [];
    const user = await connectListenBrainzWeb("  smoke-token \n");
    const validate = fake.seen[0];
    check(
      "connecting ListenBrainz checks the token, in the header",
      user === "smoke" && validate?.url.endsWith("/1/validate-token") && validate.authorization === "Token smoke-token",
      `user ${user}, Authorization "${validate?.authorization}"`,
    );

    fake.listenbrainz = "offline";
    await listenTo("local:10", "Offline", start);
    let states = await listensStateWeb();
    check("a play made offline waits", of(states, "listenbrainz").pending === 1 && of(states, "listenbrainz").lastError !== null, `${of(states, "listenbrainz").pending} pending`);

    fake.listenbrainz = "ok";
    fake.seen = [];
    await connectListenBrainzWeb("smoke-token");
    await sleep(200);
    states = await listensStateWeb();
    const submit = fake.seen.find((s) => s.url.endsWith("/1/submit-listens"));
    const sent = submit?.body ? JSON.parse(submit.body) : null;
    check(
      "and is sent once the service is back, with its own start time",
      of(states, "listenbrainz").pending === 0 && sent?.payload?.[0]?.track_metadata?.track_name === "Offline" && sent.payload[0].listened_at === start / 1000,
      `${of(states, "listenbrainz").pending} pending, "${sent?.payload?.[0]?.track_metadata?.track_name}"`,
    );

    // A bot check in place of the API keeps the play rather than dropping it.
    fake.listenbrainz = "challenge";
    await listenTo("local:12", "Challenged", start + 50_000);
    states = await listensStateWeb();
    check(
      "a browser check in place of the API keeps the play",
      of(states, "listenbrainz").pending === 1,
      `${of(states, "listenbrainz").pending} pending, "${of(states, "listenbrainz").lastError?.slice(0, 60)}..."`,
    );
    fake.listenbrainz = "ok";

    // Last.fm: a sign-in that waits for approval, then a session.
    fake.lastfm = "unapproved";
    fake.seen = [];
    const begun = await lastfmBeginWeb();
    const tokenRequest = fake.seen[0];
    check(
      "signing in to Last.fm asks for a signed token and points at the approval page",
      begun.token === "smoke-lastfm-token" &&
        begun.url === "https://www.last.fm/api/auth/?api_key=smoke-key&token=smoke-lastfm-token" &&
        tokenRequest?.method === "GET" &&
        /[?&]api_sig=[0-9a-f]{32}(&|$)/.test(tokenRequest.url),
      `${tokenRequest?.method} ${tokenRequest?.url.replace(/api_sig=[0-9a-f]+/, "api_sig=...")}`,
    );
    const early = await lastfmFinishWeb(begun.token);
    fake.lastfm = "ok";
    const approved = await lastfmFinishWeb(begun.token);
    states = await listensStateWeb();
    check(
      "and holds off until the listener approves",
      early === null && approved === "smoke-fm" && of(states, "lastfm").user === "smoke-fm",
      `before approval ${early}, after ${approved}`,
    );

    fake.seen = [];
    await listenTo("local:20", "Both", start + 100_000);
    const lastfmPost = fake.seen.find((s) => s.url.startsWith("https://ws.audioscrobbler.com/") && s.body?.includes("track.scrobble"));
    const form = new URLSearchParams(lastfmPost?.body ?? "");
    const lbPost = fake.seen.find((s) => s.url.endsWith("/1/submit-listens") && s.body?.includes('"Both"'));
    check(
      "a play goes to both, Last.fm's as a signed form",
      lastfmPost?.method === "POST" &&
        form.get("sk") === "smoke-sk" &&
        form.get("track[0]") === "Both" &&
        form.get("timestamp[0]") === String((start + 100_000) / 1000) &&
        /^[0-9a-f]{32}$/.test(form.get("api_sig") ?? "") &&
        lbPost !== undefined,
      `Last.fm ${form.get("method")} track[0]=${form.get("track[0]")} timestamp[0]=${form.get("timestamp[0]")}; ListenBrainz ${lbPost ? "sent" : "not sent"}`,
    );

    // One service down does not hold up the other.
    fake.lastfm = "offline";
    await listenTo("local:21", "Split", start + 200_000);
    states = await listensStateWeb();
    check(
      "Last.fm being down keeps its play and does not hold up ListenBrainz",
      of(states, "lastfm").pending === 1 && of(states, "listenbrainz").pending === 0,
      `Last.fm ${of(states, "lastfm").pending} pending, ListenBrainz ${of(states, "listenbrainz").pending}`,
    );

    // A refused session stops Last.fm's flush and keeps the plays.
    fake.lastfm = "refuse";
    await listenTo("local:22", "Refused", start + 300_000);
    states = await listensStateWeb();
    check(
      "a refused Last.fm session stops sending and keeps the plays",
      of(states, "lastfm").rejected !== null && of(states, "lastfm").pending === 2,
      `rejected "${of(states, "lastfm").rejected}", ${of(states, "lastfm").pending} pending`,
    );

    fake.seen = [];
    const serverDid = await listenTickWeb(null, null, 100, 200, true);
    check("nothing playing locally sends nothing", serverDid.length === 0 && fake.seen.length === 0, `${fake.seen.length} requests`);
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
