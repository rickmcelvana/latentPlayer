import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import { readFileSync } from 'node:fs'
import { execSync } from 'node:child_process'
import { serviceWorker } from './sw-plugin.ts'

const pkg = JSON.parse(readFileSync(new URL('./package.json', import.meta.url), 'utf-8')) as {
  version: string
}

// The commit the build was made from, for the header's version stamp. `-dirty` marks a
// build from a working tree with uncommitted changes, which would otherwise be stamped
// with the commit *before* the code it contains (latent-mixing's vite.config.ts has the
// history). Untracked files are not dirt: a stray file is not part of what ships.
function getCommitSha(): string {
  try {
    const sha = execSync('git rev-parse --short HEAD').toString().trim()
    const dirty =
      execSync('git status --porcelain --untracked-files=no -- ":/"').toString().trim() !== ''
    return dirty ? `${sha}-dirty` : sha
  } catch {
    return 'dev'
  }
}

// Served at app.latentbeats.com/player/, beside latent-mixing at /mixing/ and
// latent-mastering at /mastering/. The desktop app loads its files from its own root: the
// Tauri CLI sets TAURI_ENV_PLATFORM for its beforeDevCommand and beforeBuildCommand. Every
// runtime URL goes through import.meta.env.BASE_URL (or %BASE_URL% in index.html), never
// a bare "/...". `npm run dev` stays at "/" so the smoke pages keep their addresses.
const BASE = process.env.TAURI_ENV_PLATFORM ? '/' : process.env.LATENT_BASE ?? '/player/'

// Required for the AudioWorklet/SharedArrayBuffer path (PLAN.md §5's "Web audio I/O"
// note): SharedArrayBuffer needs a cross-origin-isolated page. Whatever serves the
// production build must send these two headers too.
const ISOLATION = {
  'Cross-Origin-Opener-Policy': 'same-origin',
  'Cross-Origin-Embedder-Policy': 'require-corp',
}

// https://vite.dev/config/
export default defineConfig(({ command, isPreview }) => ({
  // `vite preview` also runs as 'serve'; it serves the built app, so it takes BASE.
  base: command === 'serve' && !isPreview ? '/' : BASE,
  plugins: [react(), serviceWorker('latent-player-shell-')],
  define: {
    __APP_VERSION__: JSON.stringify(pkg.version),
    __COMMIT_SHA__: JSON.stringify(process.env.VITE_COMMIT_SHA ?? getCommitSha()),
    // Last.fm's application key (Phase 4 M4b decision 33): the same two
    // variables the desktop build reads, set from GitHub Actions secrets for a
    // release and never committed. Empty means this build does not offer
    // Last.fm. A web page cannot keep a secret from its own visitors, so this
    // is a secret from the repository, not from someone reading the bundle --
    // exactly as it is in the desktop binary.
    __LASTFM_API_KEY__: JSON.stringify(process.env.LATENT_LASTFM_API_KEY ?? ''),
    __LASTFM_SECRET__: JSON.stringify(process.env.LATENT_LASTFM_SECRET ?? ''),
  },
  server: {
    // 5173 unless something already has it (`cargo tauri dev` expects that
    // port -- see WORKFLOW.md). PORT lets a second dev server run alongside.
    port: Number(process.env.PORT) || 5173,
    headers: ISOLATION,
  },
  preview: { headers: ISOLATION },
}))
