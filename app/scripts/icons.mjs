// Writes the favicon, the installable-app (PWA) icons, the web app manifest and the
// desktop icon source into the repo from the mark defined below. Run it after changing
// the mark, the colours or the app's name:
//
//   npm i --no-save sharp && node scripts/icons.mjs
//   cargo tauri icon src-tauri/icons/app-icon.png      (from the repo root)
//
// (or point SHARP_PATH at any installed copy of sharp's package directory). The outputs are
// committed, so neither the build nor CI needs sharp.
//
// The mark follows the Latent app family (latentCreate, latent-mixing, latent-mastering):
// a dark tile, one thin ring, a flat glyph in the app's accent colour. Latent Player's
// glyph is a play triangle over a faint orbit -- the vectorscope figure the player draws,
// distinct from latentCreate's level bars, Latent Mixer's faders and Latent Mastering's
// dial. The shared half below is copied from latent-mixing/app/scripts/icons.mjs; only
// the manifest's `id` and the desktop icon source differ.

import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const APP = {
  name: "Latent Player",
  shortName: "Player",
  description: "A music player with studio meters and visualizers, MilkDrop presets included.",
  // The app's own ground (index.css --bg), for the title bar and the splash screen.
  themeColor: "#0d1117",
};

const TILE = "#0a0e1a"; // the family's tile colour
const RING = "#3a4a5c";
const ACCENT = "#58a6ff"; // index.css --accent

const GLYPH = `
  <ellipse cx="128" cy="128" rx="84" ry="34" transform="rotate(-35 128 128)" fill="none" stroke="${ACCENT}" stroke-width="8" opacity="0.4"/>
  <path d="M108 90L108 166L172 128Z" fill="${ACCENT}" stroke="${ACCENT}" stroke-width="14" stroke-linejoin="round"/>`;

// ---- shared from here down (identical in latent-mixing/app/scripts/icons.mjs) ----

const here = dirname(fileURLToPath(import.meta.url));
const out = (file) => join(here, "..", "public", file);

/// variant: "tile" (rounded, transparent corners: favicon and "any" icons), "square"
/// (full-bleed: Apple touch icon, which iOS masks itself), "maskable" (full-bleed, no ring,
/// glyph inside Android's 80 % safe circle).
function iconSvg(variant, size) {
  const dims = size ? ` width="${size}" height="${size}"` : "";
  const open = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256"${dims} role="img" aria-label="${APP.name}">`;
  const ring = `<circle cx="128" cy="128" r="104" fill="none" stroke="${RING}" stroke-width="5"/>`;
  if (variant === "maskable") {
    return `${open}<rect width="256" height="256" fill="${TILE}"/><g transform="translate(128 128) scale(0.9) translate(-128 -128)">${GLYPH}</g></svg>\n`;
  }
  const tile = variant === "square" ? `<rect width="256" height="256" fill="${TILE}"/>` : `<rect width="256" height="256" rx="56" fill="${TILE}"/>`;
  return `${open}${tile}${ring}${GLYPH}</svg>\n`;
}

/// An .ico holding PNG images (supported by every browser since IE Vista-era).
function icoFromPngs(pngs) {
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(pngs.length, 4);
  const entries = [];
  let offset = 6 + 16 * pngs.length;
  for (const { size, data } of pngs) {
    const e = Buffer.alloc(16);
    e.writeUInt8(size >= 256 ? 0 : size, 0);
    e.writeUInt8(size >= 256 ? 0 : size, 1);
    e.writeUInt16LE(1, 4); // planes
    e.writeUInt16LE(32, 6); // bits per pixel
    e.writeUInt32LE(data.length, 8);
    e.writeUInt32LE(offset, 12);
    offset += data.length;
    entries.push(e);
  }
  return Buffer.concat([header, ...entries, ...pngs.map((p) => p.data)]);
}

async function loadSharp() {
  try {
    return (await import("sharp")).default;
  } catch {
    if (!process.env.SHARP_PATH) {
      throw new Error("sharp not found: run `npm i --no-save sharp` first, or set SHARP_PATH.");
    }
    return createRequire(import.meta.url)(process.env.SHARP_PATH);
  }
}

const sharp = await loadSharp();
const png = (variant, size) => sharp(Buffer.from(iconSvg(variant, size))).png().toBuffer();

writeFileSync(out("favicon.svg"), iconSvg("tile"));
writeFileSync(out("icon-192.png"), await png("tile", 192));
writeFileSync(out("icon-512.png"), await png("tile", 512));
writeFileSync(out("icon-maskable-512.png"), await png("maskable", 512));
writeFileSync(out("apple-touch-icon.png"), await png("square", 180));
writeFileSync(
  out("favicon.ico"),
  icoFromPngs(await Promise.all([16, 32, 48].map(async (size) => ({ size, data: await png("tile", size) })))),
);

const manifest = {
  // The app's identity. NOT relative like the URLs below: browsers resolve `id` against the
  // origin, not the manifest's URL, so "./" made both apps "/" on app.latentbeats.com and
  // the browser treated them as one installable app (installing one marked both
  // installed, then "updated" one into the other). Must match vite.config.ts's base.
  id: "/player/",
  name: APP.name,
  short_name: APP.shortName,
  description: APP.description,
  // Relative, so they follow wherever the app is served; they resolve against the
  // manifest's own URL.
  start_url: "./",
  scope: "./",
  display: "standalone",
  background_color: APP.themeColor,
  theme_color: APP.themeColor,
  categories: ["music", "utilities"],
  launch_handler: { client_mode: "focus-existing" },
  icons: [
    { src: "icon-192.png", sizes: "192x192", type: "image/png", purpose: "any" },
    { src: "icon-512.png", sizes: "512x512", type: "image/png", purpose: "any" },
    { src: "icon-maskable-512.png", sizes: "512x512", type: "image/png", purpose: "maskable" },
    { src: "favicon.svg", sizes: "any", type: "image/svg+xml", purpose: "any" },
  ],
};
writeFileSync(out("manifest.webmanifest"), JSON.stringify(manifest, null, 2) + "\n");

// The desktop icon source: `cargo tauri icon` renders every size and format the bundles
// need (src-tauri/icons/) from this one image.
writeFileSync(join(here, "..", "..", "src-tauri", "icons", "app-icon.png"), await png("tile", 1024));

console.log(
  "wrote favicon.svg, favicon.ico, apple-touch-icon.png, icon-192/512, icon-maskable-512, manifest.webmanifest, src-tauri/icons/app-icon.png",
);
