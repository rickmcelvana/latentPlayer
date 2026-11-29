// Scrobbling local files on the web shell (Phase 4 M4): the half of
// src-tauri/src/listens.rs a browser can have. What counts as a play, the queue
// and every request body are player-core's, through `WasmListens` and the
// `listenbrainz_*` exports; this file only owns `fetch`, a timer and IndexedDB.
import init, {
  WasmListens,
  listenbrainz_auth_header,
  listenbrainz_read_submit,
  listenbrainz_read_validate,
  listenbrainz_submit_url,
  listenbrainz_validate_url,
} from "./wasm/player_rt_wasm.js";
import type { ListenMeta, ListensState } from "./listens";

let dbName = "latentplayer-listens";
const STORE = "kv";
const TOKEN_KEY = "listenbrainzToken";
const QUEUE_KEY = "queue";
/// While plays are waiting, how often a tick tries again (decision 29).
const RETRY_EVERY_MS = 5 * 60 * 1000;

let ready: Promise<void> | null = null;
let listens: WasmListens | null = null;
let token: string | null = null;
let user: string | null = null;
let rejected: string | null = null;
let lastError: string | null = null;
let flushing = false;
let lastFlush = 0;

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

/// Points this module at another database and forgets everything loaded, so
/// /listens.html can run without touching a real token on the same origin. Not
/// used by the app.
export function selectDatabaseForChecks(name: string): void {
  dbName = name;
  ready = null;
  listens = null;
  token = null;
  user = null;
  rejected = null;
  lastError = null;
  lastFlush = 0;
}

/// Loads the queue and the token once, then checks the token and sends what the
/// last session left, in the background.
function start(): Promise<void> {
  ready ??= (async () => {
    await init();
    const queue = (await kv<string | undefined>("readonly", (s) => s.get(QUEUE_KEY)).catch(() => undefined)) ?? null;
    listens = new WasmListens(queue ?? undefined);
    token = (await kv<string | undefined>("readonly", (s) => s.get(TOKEN_KEY)).catch(() => undefined)) ?? null;
    if (token) {
      void validate(token)
        .then((name) => {
          user = name;
          void flush();
        })
        .catch((e: Error) => {
          if (e.name === "credentials") rejected = e.message;
          else lastError = e.message;
        });
    }
  })();
  return ready;
}

async function validate(candidate: string): Promise<string> {
  let response: Response;
  try {
    response = await fetch(listenbrainz_validate_url(), {
      headers: { Authorization: listenbrainz_auth_header(candidate) },
    });
  } catch (e) {
    throw transport(e);
  }
  return listenbrainz_read_validate(response.status, await response.text());
}

/// A network failure, in the shape the Rust readers throw.
function transport(e: unknown): Error {
  const error = new Error(`could not reach the service: ${String(e)}`);
  error.name = "transport";
  (error as Error & { transient: boolean }).transient = true;
  return error;
}

async function submit(body: string): Promise<void> {
  let response: Response;
  try {
    response = await fetch(listenbrainz_submit_url(), {
      method: "POST",
      headers: {
        Authorization: listenbrainz_auth_header(token ?? ""),
        "Content-Type": "application/json",
      },
      body,
    });
  } catch (e) {
    throw transport(e);
  }
  listenbrainz_read_submit(response.status, await response.text());
}

/// Sends queued plays until the queue is empty or a request fails; one at a time.
async function flush(): Promise<void> {
  if (flushing || !listens) return;
  flushing = true;
  try {
    for (;;) {
      lastFlush = Date.now();
      if (!token || rejected) return;
      const body = listens.next_batch_body();
      if (body === undefined) return;
      const count = listens.batch_len;
      try {
        await submit(body);
        listens.sent(count);
        lastError = null;
        await saveQueue();
      } catch (e) {
        const error = e as Error & { transient?: boolean };
        if (error.name === "credentials") {
          rejected = error.message;
          return;
        }
        lastError = error.message;
        if (error.transient) return;
        // A batch the service rejects for itself would block the queue for ever.
        listens.sent(count);
        await saveQueue();
      }
    }
  } finally {
    flushing = false;
  }
}

export async function listensStateWeb(): Promise<ListensState> {
  await start();
  return {
    listenbrainz: token === null ? null : (user ?? ""),
    rejected,
    lastError,
    pending: listens?.pending ?? 0,
  };
}

/// Checks a token and, if accepted, keeps it and sends what was waiting.
export async function connectListenBrainzWeb(candidate: string): Promise<string> {
  await start();
  const trimmed = candidate.trim();
  const name = await validate(trimmed);
  await kv("readwrite", (s) => s.put(trimmed, TOKEN_KEY));
  token = trimmed;
  user = name;
  rejected = null;
  lastError = null;
  void flush();
  return name;
}

/// Forgets the token; queued plays are kept for a later connection.
export async function disconnectListenBrainzWeb(): Promise<void> {
  await start();
  await kv("readwrite", (s) => s.delete(TOKEN_KEY));
  token = null;
  user = null;
  rejected = null;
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
  const actions = listens.tick(
    key ?? undefined,
    meta?.artist ?? undefined,
    meta?.title ?? undefined,
    meta?.album ?? undefined,
    positionSeconds,
    durationSeconds,
    playing,
    nowMs,
  );
  const done: string[] = [];
  let queued = false;
  for (const action of actions) {
    if (action.startsWith("nowPlaying:")) {
      // Best effort, never queued (decision 30).
      if (token && !rejected) void submit(action.slice("nowPlaying:".length)).catch(() => {});
      done.push("nowPlaying");
    } else if (action === "queued") {
      queued = true;
      done.push("queued");
    }
  }
  if (queued) await saveQueue();
  if (queued || (listens.pending > 0 && Date.now() - lastFlush >= RETRY_EVERY_MS)) void flush();
  return done;
}
