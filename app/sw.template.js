// Service worker: lets the installed app start and run offline. `npm run build` writes
// dist/sw.js from this template (sw-plugin.ts fills in the placeholders); edit this
// file, never dist/sw.js. Only production web builds register it (src/main.tsx).
//
// - Page loads are network-first: a deploy is visible on the next reload. The last good
//   index.html is kept for when the network is down.
// - Hashed build files (assets/*) never change once built, so they're served from the
//   cache. A new version copies the ones it still uses from the old cache, so an update
//   doesn't download the large wasm modules again.
// - Other same-origin files (worklet, wasm runtime, icons) keep fixed names across deploys,
//   so they're network-first, with the cache as the offline fallback.
// - Cross-origin requests (latent-mixing's model download, feedback reports) are never
//   touched. The model has its own cache, under a different name prefix.

const CACHE = "__CACHE__";
const PREFIX = "__PREFIX__";
// The app's path ("/mixing/", "/mastering/"; "/" on desktop). The worker's scope is the
// same, so it never answers for the other app on the shared origin.
const BASE = "__BASE__";
const SHELL = BASE + "index.html";
const PRECACHE = __PRECACHE__;
const BUILD_ASSETS = new Set(__ASSETS__);
// Servers add `Vary` (Vite's preview server: Origin; Caddy: Accept-Encoding), and a module
// script's request carries an Origin the precache request didn't, so honouring Vary would
// miss every precached script. This app's files don't vary by request headers.
const MATCH = { ignoreVary: true };

self.addEventListener("install", (event) => {
  event.waitUntil(
    (async () => {
      const cache = await caches.open(CACHE);
      for (const name of await caches.keys()) {
        if (name === CACHE || !name.startsWith(PREFIX)) continue;
        const old = await caches.open(name);
        for (const request of await old.keys()) {
          if (!BUILD_ASSETS.has(new URL(request.url).pathname)) continue;
          const response = await old.match(request, MATCH);
          if (response) await cache.put(request, response);
        }
      }
      const missing = [];
      for (const url of PRECACHE) {
        if (!(await cache.match(url, MATCH))) missing.push(new Request(url, { cache: "reload" }));
      }
      await cache.addAll(missing);
      await self.skipWaiting();
    })(),
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    (async () => {
      for (const name of await caches.keys()) {
        if (name !== CACHE && name.startsWith(PREFIX)) await caches.delete(name);
      }
      if (self.registration.navigationPreload) await self.registration.navigationPreload.enable();
      await self.clients.claim();
    })(),
  );
});

self.addEventListener("fetch", (event) => {
  const { request } = event;
  if (request.method !== "GET" || request.headers.has("range")) return;
  const url = new URL(request.url);
  if (url.origin !== self.location.origin) return;
  if (request.mode === "navigate") {
    event.respondWith(page(event, url));
  } else if (BUILD_ASSETS.has(url.pathname)) {
    event.respondWith(cacheFirst(event, request));
  } else {
    event.respondWith(networkFirst(event, request));
  }
});

async function page(event, url) {
  try {
    const response = (await event.preloadResponse) || (await fetch(event.request));
    const isShell = url.pathname === BASE || url.pathname === SHELL;
    const isHtml = (response.headers.get("content-type") || "").includes("text/html");
    if (isShell && isHtml && response.ok && !response.redirected) {
      const copy = response.clone();
      event.waitUntil(caches.open(CACHE).then((cache) => cache.put(SHELL, copy)));
    }
    return response;
  } catch {
    const cached = await (await caches.open(CACHE)).match(SHELL, MATCH);
    return cached || Response.error();
  }
}

async function cacheFirst(event, request) {
  const cache = await caches.open(CACHE);
  const cached = await cache.match(request, MATCH);
  if (cached) return cached;
  const response = await fetch(request);
  if (response.ok && response.type === "basic") {
    const copy = response.clone();
    event.waitUntil(cache.put(request, copy));
  }
  return response;
}

async function networkFirst(event, request) {
  const cache = await caches.open(CACHE);
  try {
    const response = await fetch(request);
    if (response.ok && response.type === "basic") {
      const copy = response.clone();
      event.waitUntil(cache.put(request, copy));
    }
    return response;
  } catch (error) {
    const cached = await cache.match(request, MATCH);
    if (cached) return cached;
    throw error;
  }
}
