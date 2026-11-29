# WORKFLOW.md

How to actually build/run/verify this repo. Mirrors `../latent-mastering` and
`../latent-mixing`'s WORKFLOW.md in spirit -- feed this to Aider/Claude at
the start of a session alongside `CONVENTIONS.md`.

## Commands

```
cargo check --workspace --exclude player-rt-wasm   # fast compile check, native crates
cargo test --workspace --exclude player-rt-wasm    # unit tests
cargo clippy --workspace --exclude player-rt-wasm --all-targets -- -D warnings
cargo fmt --check                                  # or drop --check to apply

cd app && npm run wasm                             # rebuild player-rt-wasm for wasm32
cargo check -p player-rt-wasm --target wasm32-unknown-unknown
cargo clippy -p player-rt-wasm --target wasm32-unknown-unknown --all-targets -- -D warnings

cd app && npx tsc -b && npm run build              # frontend typecheck + build
cd app && npm run dev                              # web dev server (localhost:5173)

cargo tauri dev                                    # desktop dev build (see gotcha below)
```

## Shipping: desktop installers, the web build, the icons

- **Desktop installers:** `cargo tauri build` from the repo root, after `cd app && npm run
  wasm` (the wasm module is generated and not committed, and the frontend imports it in
  both shells). Installers land in `target/release/bundle/` (NSIS `.exe` and `.msi` on
  Windows). The installed program is `latentPlayer` (`mainBinaryName`, pinned by a test
  in `src-tauri/src/lib.rs`), the identifier `com.latentbeats.player`. Pushing a `v*` tag
  runs `.github/workflows/release.yml`, which builds all four platforms into a draft
  release; keep `version` in `Cargo.toml`, `tauri.conf.json` and `app/package.json` equal.
- **Web build:** `cd app && npm run build` writes `app/dist/`, based at `/player/` (for
  `app.latentbeats.com/player/`, beside `/mixing/` and `/mastering/`). `LATENT_BASE=/`
  overrides it; a Tauri build always uses `/`, and `npm run dev` serves from `/` so the
  smoke pages keep their addresses. Every runtime URL must go through
  `import.meta.env.BASE_URL` or `%BASE_URL%`, never a bare `/...`. The server must send
  COOP `same-origin` and COEP `require-corp`. `npm run preview` serves the build with both.
- **Service worker / PWA:** `sw-plugin.ts` writes `dist/sw.js` from `sw.template.js` at the
  end of a build; both files are identical in latent-mixing and latent-mastering, so change
  them in all three. Only production web builds register it (`src/main.tsx`).
- **Last.fm key (Phase 4 M4b):** Last.fm is offered only by a build that has an application
  key, read from `LATENT_LASTFM_API_KEY` and `LATENT_LASTFM_SECRET` at build time --
  `option_env!` in `src-tauri/src/listens.rs`, vite's `define` for the frontend. For a
  release they come from the repository secrets of the same names (`release.yml`); for a
  local build, set them in your own environment before `cargo tauri dev`/`npm run dev`
  (Cargo rebuilds when they change; restart vite). Never commit them. Without them the
  Listening history panel says Last.fm is not available in this build. The key comes from
  an API account at last.fm/api/account/create; the callback URL can be left empty, since
  sign-in polls `auth.getSession` instead of using one.
- **Icons:** `app/scripts/icons.mjs` is the one source -- favicon, PWA icons, manifest and
  `src-tauri/icons/app-icon.png`. After changing the mark: `cd app && npm i --no-save sharp
  && node scripts/icons.mjs`, then `cargo tauri icon src-tauri/icons/app-icon.png` from the
  root, and delete the `android/` and `ios/` folders it also writes.

## Reaching the desktop app's UI from automation

The desktop webview is out of reach of the browser pane and of UI Automation, but not of
the Chrome DevTools Protocol. WebView2 opens a debug port when launched with:

```
WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333 cargo tauri dev
```

`http://127.0.0.1:9333/json` then lists the page, and a `Runtime.evaluate` over its
WebSocket runs JavaScript in the real app -- clicking a library row, reading the DOM,
calling `window.__TAURI_INTERNALS__.invoke`. Phase 4 M1 used it to start playback before
reading Windows' media session with `scripts/smtc-probe.ps1`. Never ship with that variable
set; it is a dev-machine tool.

## Reload the page after `npm run wasm`

The dev server hot-reloads TypeScript; it does **not** reload the wasm module a
running page already instantiated. A page left open across a rebuild therefore
runs the old module against the new TypeScript -- and when the two disagree
about the shared buffer's layout, the symptom is not an error. It is audio that
*skips a little at transitions*, which reads as a performance problem and sent
one Phase 3 M5 session looking for one (2026-08-20).

Reload the page after every `npm run wasm`. The smoke harnesses
(`/musical.html`, `/visualizer.html`, and the rest) are the usual victims,
because they are the pages most likely to be sitting open while the Rust under
them is being changed.

## A browser page has a GPU device budget

Every `WasmRenderer` in `/visualizer.html` holds a real GPU device, and a page
can hold only so many. The number is not documented anywhere and the failure is
not gradual: Dawn answers `E_OUTOFMEMORY` creating the D3D12 command queue, the
renderer that asked for it throws, and the run stops part-way through with the
checks after it never attempted.

Found in Phase 3 M6 (2026-08-20), when the gallery reached five visuals: the
host-contract loop had been asking for four devices per visual, which worked at
four visuals and did not at five. Freeing them as it went did not help.

So when adding checks to that harness: **create one renderer per section and
reset it between claims** with `setVisual` (the scene is rebuilt, the surface is
untouched -- decision 5's swap), and resize the canvas in place where a claim is
about the window's shape. The native half still builds a fresh `OffscreenRenderer`
per claim, because nothing there is scarce; the two halves reaching the same
figures by different routes is worth more than the two being written the same
way.

## A feedback visual has history from its first frame

The `/visualizer.html` host-contract check used to take its "freshly built"
baseline from a renderer that had already drawn one empty frame, on the argument
that an empty feed measures nothing, pushes no history and steps no simulation.
That was true of the first six visuals and is **false of MilkDrop** (Phase 3
M7a): a feedback loop advances on every frame it is given, and its default
preset draws a waveform from silence, so the empty frame leaves a picture
behind.

Both halves now rebuild the scene (`setVisual` / `set_visual`) before taking a
baseline, which costs no GPU device and states the same thing on both shells. If
you add a visual that *keeps* anything -- history, a simulation, a feedback
buffer -- assume every frame handed to it counts, including the ones a check
only meant as setup.

## `milk_smoke` needs a folder of your own presets

`cargo run --release -p player-render --example milk_smoke -- <folder>` runs
every `.milk` file in a folder: parsed, compiled, drawn, and the worst frame
cost reported. **No preset ships with this app** (Phase 3 decision 57) and none
is committed to the repository, so there is no default corpus -- point it at
your own. Release rather than debug: the EEL interpreter is a tree walk, and a
debug build of it is slow enough to be misleading about cost.

The figure that matters is not that every preset works -- against a thousand
strangers' files they will not -- but that the count of those that do never
falls between milestones.

## Why `--exclude player-rt-wasm`

`player-rt-wasm` calls `wgpu::SurfaceTarget::Canvas`, which only exists
under wgpu's internal `cfg(web)` (active for `wasm32` targets). Plain
`cargo check --workspace` builds every member for the *host* target by
default, where that variant doesn't exist -- so it fails to compile there
by design, not by bug. It's a real workspace member (for `version.workspace
= true` etc. and so `wasm-pack`/`cargo build -p player-rt-wasm --target
wasm32-unknown-unknown` both just work), just never part of a native
`--workspace` command.

## Windows (the current dev machine)

Everything above runs as written -- no env-var workaround, no flag change.
Toolchain: rustc 1.97.1 (MSVC host), cargo-tauri 2.11.4, node 22, wasm-pack
0.15, `wasm32-unknown-unknown` installed. A fresh clone needs `npm install`
in `app/` and nothing else.

Two Windows-specific things worth knowing:

- **Only run one dev server at a time.** `tauri.conf.json`'s `devUrl` is
  hardcoded to `http://localhost:5173`, and its `beforeDevCommand` starts
  its own `npm run dev`. If something else already holds 5173, Vite quietly
  moves to 5174 while the Tauri webview still loads 5173 -- so the desktop
  app ends up rendering *the other* server's page. It looks like it works
  (same app, after all), which is exactly what makes it confusing. Stop a
  standalone `npm run dev` before `cargo tauri dev`.
- **`output stream error: Default audio device changed`** in the console is
  cpal telling you Windows moved the default output device; it does not
  kill the stream, and the app doesn't act on it yet. See ARCHITECTURE.md's
  "Known gaps".

## Known environment gotcha: `cargo tauri dev` on the Linux box

**On that Linux/NVIDIA/Wayland (KWin) setup, `cargo tauri dev` crashes
instantly with `Gdk-Message: Error 71 (Protocol error) dispatching to
Wayland display`** -- confirmed (2026-08-15) to happen even with zero wgpu
code involved, i.e. a plain single-webview-window Tauri app crashes the same
way. This is a WebKitGTK-on-native-Wayland compatibility issue, not a bug in
this app.

**Fix: force XWayland**, and disable WebKit's hardware compositing (avoids a
separate `Failed to create GBM buffer` spam from the NVIDIA/Mesa GBM path):

```
GDK_BACKEND=x11 WEBKIT_DISABLE_COMPOSITING_MODE=1 cargo tauri dev
```

Not needed on Windows -- this section applies only when working on that
Linux machine. Verified (2026-08-15): with these two env vars, both windows (webview UI +
the wgpu-rendered scope window) launch and stay up cleanly -- no crash over
a sustained run, confirmed both via process liveness and a screenshot
showing the scope window's cleared wgpu surface rendering correctly.
Without them, the same code crashes in under a second. If a real
Wayland-native run ever becomes necessary (e.g. testing without XWayland
available), that's new investigation, not assumed to "just work" by then.

## Verifying a change touching `src-tauri/` or `crates/player-render`

`cargo check`/`clippy` catch compile errors but not "does a window actually
render." For anything touching windowing or the render pipeline, run it for
real with the env vars above and screenshot or eyeball both windows --
compiling clean is not sufficient evidence, per the live-verification habit
both sibling repos already follow.
