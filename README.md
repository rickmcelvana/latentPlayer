# [Latent Player](https://app.latentbeats.com/player/)

A free, open-source music player with studio-grade meters and real-time visualizers,
including support for MilkDrop presets. It runs as a desktop app (Windows, macOS, Linux)
and in the browser from the same codebase. Part of the [Latent](https://latentbeats.com)
family, alongside [Latent Mixer](https://latentbeats.com/mixing/) and
[Latent Mastering](https://latentbeats.com/mastering/).

## What it does

- **Plays your music.** Local files (MP3, FLAC, WAV, AAC and ALAC in M4A, OGG Vorbis) with gapless
  playback, a queue, a scanned library with tags and cover art, saved playlists, and a
  ten-band EQ.
- **Plays your server.** Any Subsonic/OpenSubsonic server (Navidrome, Gonic, Airsonic,
  Ampache): browse, search, stream, playlists, stars, ratings and scrobbling.
- **Measures what you hear.** A spectrum analyser, LUFS loudness (momentary, short-term,
  integrated, BS.1770-4) with true peak, phase correlation and a goniometer, plus tempo,
  beat and onset detection. The meters sit after the EQ, so they measure what you are
  actually played.
- **Draws it.** A 3D vectorscope, spectrum bars, a spectrogram waterfall, an oscilloscope
  tunnel, a particle field, a raymarched solid and a kaleidoscope, plus six scenes the
  music plays out in: a night drive, a moonlit ocean, an aurora over a frozen lake, a
  rainy city window, a starfield at warp and the deep sea. All on the GPU (WebGPU in the
  browser, wgpu natively), all fullscreen-capable.
- **Runs MilkDrop presets.** Point it at a folder of `.milk` files and it plays them,
  including their custom waves and shapes, their HLSL shaders (translated to WGSL), and the
  texture and sprite images that sit beside them.

### About MilkDrop presets

Latent Player **ships no presets and no preset images**. Each preset belongs to its author,
and many collections declare no licence. Bring your own: in the visualizer, choose
**MilkDrop**, then **Add preset folder**, and pick a folder of `.milk` files. Images a preset
uses are loaded from that same folder (or its `textures/` and `sprites/` subfolders), the way
MilkDrop itself finds them.

## Get it

**Desktop:** download the installer for your system from
[Releases](https://github.com/rickmcelvana/latentPlayer/releases). Builds are not code-signed
yet: on Windows, SmartScreen needs "More info" then "Run anyway"; on macOS, right-click the
app and choose Open.

**Web:** an installable web app (PWA) is located at [app.latentbeats.com/player](https://app.latentbeats.com/player/). The browser
version needs a browser with WebGPU and runs entirely on your machine; your files are never
uploaded. Two limits come from the browser rather than the app: a server track is downloaded
whole before it plays, and a music server must allow cross-origin requests from the page.

The desktop app is the fuller of the two. It streams server tracks as they play, keeps your
server password in the OS credential store, and opens the visualizer in its own window.

## Build from source

You need [Rust](https://rustup.rs) (stable), [Node.js](https://nodejs.org) (LTS),
`wasm-pack`, and the Tauri CLI:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-pack tauri-cli --locked
cd app && npm ci && npm run wasm && cd ..
```

On Linux, also install Tauri's system packages (WebKitGTK and friends): see
[Tauri's prerequisites](https://v2.tauri.app/start/prerequisites/).

Then:

| Task | Command |
|---|---|
| Desktop app, development | `cargo tauri dev` |
| Desktop installers | `cargo tauri build` (output in `target/release/bundle/`) |
| Web app, development | `cd app && npm run dev` (http://localhost:5173) |
| Web app, production build | `cd app && npm run build` (output in `app/dist/`, served from `/player/`) |
| Tests | `cargo test --workspace --exclude player-rt-wasm` |
| Lint | `cargo clippy --workspace --exclude player-rt-wasm --all-targets -- -D warnings` |

Rebuild the wasm module (`npm run wasm`) whenever Rust under `crates/` changes, and reload
any page left open, or the browser keeps the old module.

### Hosting the web build

`npm run build` writes a static site to `app/dist/` with a service worker for offline start
and installation. Whatever serves it must send two headers on every response, because the
audio path uses `SharedArrayBuffer`, which needs a cross-origin-isolated page:

```
Cross-Origin-Opener-Policy: same-origin
Cross-Origin-Embedder-Policy: require-corp
```

The build assumes it is served from `/player/`. Set `LATENT_BASE=/` (or another path) when
building to serve it elsewhere.

## How it's built

A Rust workspace does all the audio and graphics work, shared by both shells:

- `crates/player-core`: decoding (Symphonia), resampling, gapless playback, the EQ, every
  meter and the musical analysis, tags and the library, and the Subsonic client.
- `crates/player-render`: the wgpu visualizer host, the built-in visuals, and the MilkDrop
  engine (preset parser, EEL interpreter, HLSL-to-WGSL translator).
- `crates/player-rt-wasm`: both of the above compiled to WebAssembly for the browser.
- `src-tauri/`: the desktop shell (Tauri 2).
- `app/`: the React + TypeScript interface, used by both shells. In the browser, audio runs
  in an AudioWorklet fed from a worker through a shared ring buffer.

[ARCHITECTURE.md](ARCHITECTURE.md) maps the modules and the known gaps,
[WORKFLOW.md](WORKFLOW.md) covers the build loop and its gotchas,
[CONVENTIONS.md](CONVENTIONS.md) the coding standards, and [PLAN.md](PLAN.md) the product plan.

## Licence

MIT; see [LICENSE](LICENSE). The MilkDrop engine follows the behaviour of Nullsoft's
MilkDrop 2 (BSD 3-clause); see [THIRD-PARTY.md](THIRD-PARTY.md).
