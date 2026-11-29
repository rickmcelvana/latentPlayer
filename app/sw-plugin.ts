// Writes dist/sw.js from sw.template.js once the build output is complete.
//
// The cache name carries a hash of every output file, so each deploy that changes anything
// installs a new worker, and the previous version's cache is replaced. Files up to 1 MB are
// precached at install, so the app can start offline right after its first visit. Larger
// ones (latent-mixing's separation wasm) are cached when the app first asks for them,
// which keeps installation light.
//
// This file and sw.template.js are identical in latent-mixing, latent-mastering and
// latentPlayer; each app passes its own cache prefix from vite.config.ts.

import { createHash } from 'node:crypto'
import { readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { join, relative, resolve, sep } from 'node:path'
import type { Plugin } from 'vite'

const PRECACHE_MAX_BYTES = 1024 * 1024
// What the app actually loads. Leaves out what wasm-pack puts beside its output
// (.gitignore, package.json, .d.ts), which the server may refuse -- one failed precache
// request fails the whole install.
const PRECACHE_TYPES = /\.(html|js|css|wasm|png|ico|svg|webmanifest)$/
const TEMPLATE = new URL('./sw.template.js', import.meta.url)

function listFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name)
    return entry.isDirectory() ? listFiles(path) : [path]
  })
}

/// `prefix` names this app's shell caches. It must differ from every other cache the app
/// keeps, because a new version deletes the caches under its prefix that aren't its own.
export function serviceWorker(prefix: string): Plugin {
  let outDir = ''
  let base = '/'
  return {
    name: 'latent-service-worker',
    apply: 'build',
    configResolved(config) {
      outDir = resolve(config.root, config.build.outDir)
      base = config.base
    },
    closeBundle() {
      const files = listFiles(outDir)
        .map((path) => ({ path, url: base + relative(outDir, path).split(sep).join('/') }))
        .filter(({ url }) => url !== base + 'sw.js')
        .sort((a, b) => (a.url < b.url ? -1 : 1))

      const hash = createHash('sha256')
      const precache: string[] = []
      const assets: string[] = []
      for (const { path, url } of files) {
        const data = readFileSync(path)
        hash.update(url).update('\0').update(createHash('sha256').update(data).digest())
        if (url.startsWith(base + 'assets/')) assets.push(url)
        if (data.byteLength <= PRECACHE_MAX_BYTES && PRECACHE_TYPES.test(url)) {
          precache.push(url)
        }
      }

      const source = readFileSync(TEMPLATE, 'utf-8')
        .replace('__CACHE__', () => prefix + hash.digest('hex').slice(0, 12))
        .replace('__PREFIX__', () => prefix)
        .replace('__BASE__', () => base)
        .replace('__PRECACHE__', () => JSON.stringify(precache))
        .replace('__ASSETS__', () => JSON.stringify(assets))
      writeFileSync(join(outDir, 'sw.js'), source)
    },
  }
}
