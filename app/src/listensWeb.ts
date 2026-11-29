// Scrobbling local files on the web shell (Phase 4 M4): the half of
// src-tauri/src/listens.rs a browser can have. What counts as a play, the queues,
// every request body and every signature are player-core's, through `WasmListens`
// and the `listenbrainz_*`/`lastfm_*` exports; this file only owns `fetch`, the
// timers and IndexedDB.
import init, {
  WasmListens,
  lastfm_api_root,
  lastfm_auth_url,
  lastfm_read_session,
  lastfm_read_token,
  lastfm_read_write,
  lastfm_session_query,
  lastfm_token_query,
  listenbrainz_auth_header,
  listenbrainz_read_submit,
  listenbrainz_read_validate,
  listenbrainz_submit_url,
  listenbrainz_validate_url,
} from "./wasm/player_rt_wasm.js";
import type { ListenMeta, ServiceId, ServiceState } from "./listens";

let dbName = "latentplayer-listens";
const STORE = "kv";
const QUEUE_KEY = "queue";
/// Where each service's credentials live: ListenBrainz's token, Last.fm's
/// `{ key, user }` session.
const SECRET_KEY: Record<ServiceId, string> = {
  listenbrainz: "listenbrainzToken",
  lastfm: "lastfmSession",
};
/// While plays are waiting, how often a tick tries again (decision 29).
const RETRY_EVERY_MS = 5 * 60 * 1000;
const SERVICES: ServiceId[] = ["listenbrainz", "lastfm"];

/// This build's Last.fm key (decision 33), or null when it was built without one.
let lastfmKey: { apiKey: string; secret: string } | null =
  __LASTFM_API_KEY__ && __LASTFM_SECRET__ ? { apiKey: __LASTFM_API_KEY__, secret: __LASTFM_SECRET__ } : null;

interface Account {
  secret: string | null;
  user: string | null;
  rejected: string | null;
  lastError: string | null;
  flushing: boolean;
  lastFlush: number;
}

function emptyAccount(): Account {
  return { secret: null, user: null, rejected: null, lastError: null, flushing: false, lastFlush: 0 };
}

let ready: Promise<void> | null = null;
let listens: WasmListens | null = null;
let accounts: Record<ServiceId, Account> = { listenbrainz: emptyAccount(), lastfm: emptyAccount() };

function openDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open(dbName, 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

async function kv<T>(mode: IDBTransactionMode, act: (store: IDBObjectStore) => IDBRequest<T>): Promise<T> {
  const db = await openDb();
  try {
    return await new Promise<T>((resolve, reject) => {
      const request = act(db.transaction(STORE, mode).objectStore(STORE));
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
  } finally {
    db.close();
  }
}

async function saveQueue(): Promise<void> {
  if (listens) await kv("readwrite", (s) => s.put(listens!.queue_json(), QUEUE_KEY));
}

/// Points this module at another database (and, optionally, a Last.fm key) and
/// forgets everything loaded, so /listens.html can run without touching a real
/// account on the same origin. Not used by the app.
export function selectDatabaseForChecks(name: string, key?: { apiKey: string; secret: string }): void {
  dbName = name;
  if (key) lastfmKey = key;
  ready = null;
  listens = null;
  accounts = { listenbrainz: emptyAccount(), lastfm: emptyAccount() };
}

/// Loads the queues and the credentials once, then checks ListenBrainz's token
/// and sends what the last session left, in the background.
function start(): Promise<void> {
  ready ??= (async () => {
    await init();
    const read = <T>(key: string) => kv<T | undefined>("readonly", (s) => s.get(key)).catch(() => undefined);
    listens = new WasmListens((await read<string>(QUEUE_KEY)) ?? undefined);
    accounts.listenbrainz.secret = (await read<string>(SECRET_KEY.listenbrainz)) ?? null;
    const session = await read<{ key: string; user: string }>(SECRET_KEY.lastfm);
    if (session && lastfmKey) {
      accounts.lastfm.secret = session.key;
      accounts.lastfm.user = session.user;
    }
    const token = accounts.listenbrainz.secret;
    if (token) {
      void validate(token)
        .then((name) => {
          accounts.listenbrainz.user = name;
        })
        .catch((e: Error) => recordFailure("listenbrainz", e));
    }
    for (const service of SERVICES) void flush(service);
  })();
  return ready;
}

function recordFailure(service: ServiceId, error: Error): void {
  if (error.name === "credentials") accounts[service].rejected = error.message;
  else accounts[service].lastError = error.message;
}

/// A network failure, in the shape the Rust readers throw.
function transport(e: unknown): Error {
  const error = new Error(`could not reach the service: ${String(e)}`);
  error.name = "transport";
  (error as Error & { transient: boolean }).transient = true;
  return error;
}

async function request(url: string, init?: RequestInit): Promise<Response> {
  try {
    return await fetch(url, init);
  } catch (e) {
    throw transport(e);
  }
}

async function validate(candidate: string): Promise<string> {
  const response = await request(listenbrainz_validate_url(), {
    headers: { Authorization: listenbrainz_auth_header(candidate) },
  });
  return listenbrainz_read_validate(response.status, await response.text());
}

/// Sends a body to a service: ListenBrainz's JSON, or Last.fm's signed form.
async function post(service: ServiceId, body: string): Promise<void> {
  if (service === "listenbrainz") {
    const response = await request(listenbrainz_submit_url(), {
      method: "POST",
      headers: {
        Authorization: listenbrainz_auth_header(accounts.listenbrainz.secret ?? ""),
        "Content-Type": "application/json",
      },
      body,
    });
    listenbrainz_read_submit(response.status, await response.text());
  } else {
    const response = await request(lastfm_api_root(), {
      method: "POST",
      headers: { "Content-Type": "application/x-www-form-urlencoded" },
      body,
    });
    lastfm_read_write(response.status, await response.text());
  }
}

/// The next batch's body for a service, or undefined when nothing waits.
function nextBatch(service: ServiceId): string | undefined {
  if (!listens) return undefined;
  if (service === "listenbrainz") return listens.listenbrainz_batch();
  const session = accounts.lastfm.secret;
  return lastfmKey && session ? listens.lastfm_batch(lastfmKey.apiKey, lastfmKey.secret, session) : undefined;
}

/// Sends a service's queued plays until its queue is empty or a request fails;
/// one flush per service at a time.
async function flush(service: ServiceId): Promise<void> {
  const account = accounts[service];
  if (account.flushing || !listens) return;
  account.flushing = true;
  try {
    for (;;) {
      account.lastFlush = Date.now();
      if (!account.secret || account.rejected) return;
      const body = nextBatch(service);
      if (body === undefined) return;
      const count = listens.batch_len(service);
      try {
        await post(service, body);
        listens.sent(service, count);
        account.lastError = null;
        await saveQueue();
      } catch (e) {
        const error = e as Error & { refuses?: boolean };
        recordFailure(service, error);
        // Only a refusal in the service's own words drops a batch -- one it
        // would refuse again, and that would block the queue for ever. Anything
        // else (offline, a bot check, an answer that could not be read) keeps it.
        if (!error.refuses) return;
        listens.sent(service, count);
        await saveQueue();
      }
    }
  } finally {
    account.flushing = false;
  }
}

export async function listensStateWeb(): Promise<ServiceState[]> {
  await start();
  return SERVICES.map((id) => {
    const account = accounts[id];
    return {
      id,
      available: id !== "lastfm" || lastfmKey !== null,
      user: account.secret === null ? null : (account.user ?? ""),
      rejected: account.rejected,
      lastError: account.lastError,
      pending: listens?.pending(id) ?? 0,
    };
  });
}

/// Keeps accepted credentials and sends what was waiting.
function signedIn(service: ServiceId, secret: string, user: string): void {
  Object.assign(accounts[service], { secret, user, rejected: null, lastError: null });
  void flush(service);
}

/// Checks a ListenBrainz token and, if accepted, keeps it.
export async function connectListenBrainzWeb(candidate: string): Promise<string> {
  await start();
  const trimmed = candidate.trim();
  const name = await validate(trimmed);
  await kv("readwrite", (s) => s.put(trimmed, SECRET_KEY.listenbrainz));
  signedIn("listenbrainz", trimmed, name);
  return name;
}

/// The Last.fm sign-in's first step: a token, and the page that approves it.
export async function lastfmBeginWeb(): Promise<{ token: string; url: string }> {
  await start();
  if (!lastfmKey) throw new Error("this build was made without a Last.fm key");
  const response = await request(`${lastfm_api_root()}?${lastfm_token_query(lastfmKey.apiKey, lastfmKey.secret)}`);
  const token = lastfm_read_token(response.status, await response.text());
  return { token, url: lastfm_auth_url(lastfmKey.apiKey, token) };
}

/// The second step, polled: the user's name once `token` is approved, else null.
export async function lastfmFinishWeb(token: string): Promise<string | null> {
  await start();
  if (!lastfmKey) throw new Error("this build was made without a Last.fm key");
  const query = lastfm_session_query(lastfmKey.apiKey, lastfmKey.secret, token);
  const response = await request(`${lastfm_api_root()}?${query}`);
  const session = lastfm_read_session(response.status, await response.text());
  if (!session) return null;
  const [user, key] = session;
  await kv("readwrite", (s) => s.put({ key, user }, SECRET_KEY.lastfm));
  signedIn("lastfm", key, user);
  return user;
}

/// Forgets a service's credentials; its queued plays are kept.
export async function disconnectWeb(service: ServiceId): Promise<void> {
  await start();
  await kv("readwrite", (s) => s.delete(SECRET_KEY[service]));
  Object.assign(accounts[service], { secret: null, user: null, rejected: null });
}

/// One second of playback of a local file; returns what it did. `nowMs` is the
/// clock, a parameter so /listens.html can play a minute in a moment.
export async function listenTickWeb(
  key: string | null,
  meta: ListenMeta | null,
  positionSeconds: number,
  durationSeconds: number,
  playing: boolean,
  nowMs = Date.now(),
): Promise<string[]> {
  await start();
  if (!listens) return [];
  // Every service with an account, refused or not: a refused one keeps its
  // plays until the listener signs in again.
  const withAccount = SERVICES.filter((s) => accounts[s].secret !== null);
  const actions = listens.tick(
    key ?? undefined,
    meta?.artist ?? undefined,
    meta?.title ?? undefined,
    meta?.album ?? undefined,
    positionSeconds,
    durationSeconds,
    playing,
    nowMs,
    withAccount.join(","),
  );
  let queued = false;
  for (const action of actions) {
    if (action === "nowPlaying") {
      // Best effort, never queued (decision 30).
      for (const service of withAccount) {
        if (accounts[service].rejected) continue;
        const body =
          service === "listenbrainz"
            ? listens.now_playing_listenbrainz()
            : lastfmKey && accounts.lastfm.secret
              ? listens.now_playing_lastfm(lastfmKey.apiKey, lastfmKey.secret, accounts.lastfm.secret)
              : undefined;
        if (body !== undefined) void post(service, body).catch(() => {});
      }
    } else if (action === "queued") {
      queued = true;
    }
  }
  if (queued) await saveQueue();
  for (const service of SERVICES) {
    const due = queued || Date.now() - accounts[service].lastFlush >= RETRY_EVERY_MS;
    if (listens.pending(service) > 0 && due) void flush(service);
  }
  return actions;
}
