// Smart playlists (Phase 4 M7): rules over the library, evaluated each time
// the playlist is loaded, so it is always what the rules match *now*.
//
// One function for both shells, beside `search` in library.ts and for the same
// reason: the rows are the same array on both, so "which tracks does this rule
// match" has one answer (tasks/phase-4.md decision 45). The rules are stored
// with the playlist -- the desktop's index keeps them as written, the web's
// IndexedDB likewise -- and only this file reads them.
import type { LibraryTrack } from "./library";

export type TextField = "title" | "artist" | "album" | "albumArtist" | "genre" | "format";
export type NumberField = "year" | "duration" | "plays";
export type DateField = "lastPlayed" | "added";
export type SmartField = TextField | NumberField | DateField;

export type TextOp = "contains" | "notContains" | "is" | "isNot" | "startsWith";
export type NumberOp = "is" | "gt" | "lt" | "between";
export type DateOp = "inLast" | "notInLast" | "never";
export type SmartOp = TextOp | NumberOp | DateOp;

export interface SmartRule {
  field: SmartField;
  op: SmartOp;
  /// Text for a text field; a number otherwise -- minutes for `duration`, days
  /// for a date field.
  value: string | number;
  /// The upper bound of `between`.
  value2?: number;
}

export type SmartSort =
  | "random"
  | "artist"
  | "album"
  | "title"
  | "year"
  | "mostPlayed"
  | "leastPlayed"
  | "recentlyPlayed"
  | "recentlyAdded";

export interface SmartLimit {
  count: number;
  unit: "tracks" | "minutes" | "hours";
}

export interface SmartRules {
  match: "all" | "any";
  rules: SmartRule[];
  sort: SmartSort;
  limit: SmartLimit | null;
}

export const FIELDS: { field: SmartField; label: string; kind: "text" | "number" | "date" }[] = [
  { field: "artist", label: "Artist", kind: "text" },
  { field: "album", label: "Album", kind: "text" },
  { field: "albumArtist", label: "Album artist", kind: "text" },
  { field: "title", label: "Title", kind: "text" },
  { field: "genre", label: "Genre", kind: "text" },
  { field: "format", label: "Format", kind: "text" },
  { field: "year", label: "Year", kind: "number" },
  { field: "duration", label: "Length (minutes)", kind: "number" },
  { field: "plays", label: "Plays", kind: "number" },
  { field: "lastPlayed", label: "Last played", kind: "date" },
  { field: "added", label: "Added", kind: "date" },
];

export const OPS: Record<"text" | "number" | "date", { op: SmartOp; label: string }[]> = {
  text: [
    { op: "contains", label: "contains" },
    { op: "notContains", label: "does not contain" },
    { op: "is", label: "is" },
    { op: "isNot", label: "is not" },
    { op: "startsWith", label: "starts with" },
  ],
  number: [
    { op: "is", label: "is" },
    { op: "gt", label: "is more than" },
    { op: "lt", label: "is less than" },
    { op: "between", label: "is between" },
  ],
  date: [
    { op: "inLast", label: "in the last (days)" },
    { op: "notInLast", label: "not in the last (days)" },
    { op: "never", label: "never" },
  ],
};

export const SORTS: { sort: SmartSort; label: string }[] = [
  { sort: "random", label: "Random" },
  { sort: "artist", label: "Artist, album, track" },
  { sort: "album", label: "Album, track" },
  { sort: "title", label: "Title" },
  { sort: "year", label: "Year" },
  { sort: "mostPlayed", label: "Most played" },
  { sort: "leastPlayed", label: "Least played" },
  { sort: "recentlyPlayed", label: "Recently played" },
  { sort: "recentlyAdded", label: "Recently added" },
];

export function kindOf(field: SmartField): "text" | "number" | "date" {
  return FIELDS.find((f) => f.field === field)?.kind ?? "text";
}

/// A fresh rule for `field`, with the first operator that suits it.
export function ruleFor(field: SmartField): SmartRule {
  const kind = kindOf(field);
  return { field, op: OPS[kind][0].op, value: kind === "text" ? "" : kind === "date" ? 30 : 0 };
}

export function emptyRules(): SmartRules {
  return { match: "all", rules: [ruleFor("genre")], sort: "random", limit: { count: 50, unit: "tracks" } };
}

/// Rules as stored, checked: a playlist saved by a later version, or a hand-
/// edited index, is read as far as it makes sense rather than trusted. Null
/// when it is not a smart playlist at all.
export function readRules(stored: unknown): SmartRules | null {
  if (!stored || typeof stored !== "object") return null;
  const raw = stored as Partial<SmartRules>;
  const rules = (Array.isArray(raw.rules) ? raw.rules : []).filter(
    (r): r is SmartRule =>
      !!r &&
      FIELDS.some((f) => f.field === r.field) &&
      OPS[kindOf(r.field)].some((o) => o.op === r.op),
  );
  const limit =
    raw.limit && Number.isFinite(raw.limit.count) && raw.limit.count > 0 && ["tracks", "minutes", "hours"].includes(raw.limit.unit)
      ? { count: raw.limit.count, unit: raw.limit.unit }
      : null;
  return {
    match: raw.match === "any" ? "any" : "all",
    rules,
    sort: SORTS.some((s) => s.sort === raw.sort) ? (raw.sort as SmartSort) : "random",
    limit,
  };
}

/// Lower case without accents, so "Bjork" finds "Björk".
function fold(text: string): string {
  return text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase().trim();
}

function textOf(row: LibraryTrack, field: TextField): string {
  if (field === "format") {
    const dot = row.fileName.lastIndexOf(".");
    return dot < 0 ? "" : row.fileName.slice(dot + 1);
  }
  return row[field] ?? "";
}

function numberOf(row: LibraryTrack, field: NumberField): number | null {
  switch (field) {
    case "year":
      return row.year;
    case "duration":
      return row.durationSeconds === null ? null : row.durationSeconds / 60;
    case "plays":
      return row.plays ?? 0;
  }
}

function matchText(row: LibraryTrack, rule: SmartRule): boolean {
  const field = rule.field as TextField;
  const want = fold(String(rule.value));
  const have = fold(textOf(row, field));
  // A genre tag often names several ("Rock; Pop"), and "genre is Pop" means
  // one of them is.
  const parts = field === "genre" ? have.split(/\s*[;/,]\s*/) : [have];
  switch (rule.op as TextOp) {
    case "contains":
      return have.includes(want);
    case "notContains":
      return !have.includes(want);
    case "is":
      return parts.includes(want);
    case "isNot":
      return !parts.includes(want);
    case "startsWith":
      return have.startsWith(want);
  }
}

function matchNumber(row: LibraryTrack, rule: SmartRule): boolean {
  const have = numberOf(row, rule.field as NumberField);
  const want = Number(rule.value);
  if (have === null || !Number.isFinite(want)) return false;
  switch (rule.op as NumberOp) {
    case "is":
      // Whole units: "length is 3 minutes" means three-something.
      return rule.field === "duration" ? Math.floor(have) === want : have === want;
    case "gt":
      return have > want;
    case "lt":
      return have < want;
    case "between": {
      const high = Number(rule.value2);
      return Number.isFinite(high) && have >= Math.min(want, high) && have <= Math.max(want, high);
    }
  }
}

function matchDate(row: LibraryTrack, rule: SmartRule, now: number): boolean {
  const when = rule.field === "lastPlayed" ? row.lastPlayed : row.added;
  const since = now - Number(rule.value) * 86_400;
  switch (rule.op as DateOp) {
    case "inLast":
      return when != null && when >= since;
    case "notInLast":
      // Never played is also not played lately.
      return when == null || when < since;
    case "never":
      return when == null;
  }
}

export function matches(row: LibraryTrack, rule: SmartRule, now: number): boolean {
  switch (kindOf(rule.field)) {
    case "text":
      return matchText(row, rule);
    case "number":
      return matchNumber(row, rule);
    case "date":
      return matchDate(row, rule, now);
  }
}

const byText = (a: string | null, b: string | null) =>
  (a ?? "￿").localeCompare(b ?? "￿", undefined, { sensitivity: "base", numeric: true });
const byNumber = (a: number | null | undefined, b: number | null | undefined) => (a ?? Infinity) - (b ?? Infinity);
const albumOrder = (a: LibraryTrack, b: LibraryTrack) =>
  byText(a.album, b.album) || byNumber(a.discNumber, b.discNumber) || byNumber(a.trackNumber, b.trackNumber);

function sortRows(rows: LibraryTrack[], sort: SmartSort, random: () => number): LibraryTrack[] {
  const sorted = [...rows];
  switch (sort) {
    case "random":
      // Fisher-Yates: every order equally likely.
      for (let i = sorted.length - 1; i > 0; i--) {
        const j = Math.floor(random() * (i + 1));
        [sorted[i], sorted[j]] = [sorted[j], sorted[i]];
      }
      return sorted;
    case "artist":
      return sorted.sort((a, b) => byText(a.albumArtist ?? a.artist, b.albumArtist ?? b.artist) || albumOrder(a, b));
    case "album":
      return sorted.sort(albumOrder);
    case "title":
      return sorted.sort((a, b) => byText(a.title ?? a.fileName, b.title ?? b.fileName));
    case "year":
      return sorted.sort((a, b) => byNumber(a.year, b.year) || albumOrder(a, b));
    case "mostPlayed":
      return sorted.sort((a, b) => (b.plays ?? 0) - (a.plays ?? 0) || (b.lastPlayed ?? 0) - (a.lastPlayed ?? 0));
    case "leastPlayed":
      return sorted.sort((a, b) => (a.plays ?? 0) - (b.plays ?? 0) || (a.lastPlayed ?? 0) - (b.lastPlayed ?? 0));
    case "recentlyPlayed":
      return sorted.sort((a, b) => (b.lastPlayed ?? -1) - (a.lastPlayed ?? -1));
    case "recentlyAdded":
      return sorted.sort((a, b) => (b.added ?? -1) - (a.added ?? -1));
  }
}

/// The tracks `rules` choose from `rows`, in order. `now` is seconds since the
/// epoch; `random` is there so a check can make "random" repeatable.
export function evaluate(
  rules: SmartRules,
  rows: LibraryTrack[],
  now = Date.now() / 1000,
  random: () => number = Math.random,
): LibraryTrack[] {
  const matched =
    rules.rules.length === 0
      ? rows
      : rows.filter((row) =>
          rules.match === "all"
            ? rules.rules.every((rule) => matches(row, rule, now))
            : rules.rules.some((rule) => matches(row, rule, now)),
        );
  const sorted = sortRows(matched, rules.sort, random);
  const limit = rules.limit;
  if (!limit) return sorted;
  if (limit.unit === "tracks") return sorted.slice(0, Math.floor(limit.count));
  // A time limit fills up to the length without going over, skipping a track
  // that would rather than stopping at it. A track of unknown length is left
  // out: counted as nothing, any number of them would fit.
  let budget = limit.count * (limit.unit === "hours" ? 3600 : 60);
  return sorted.filter((row) => {
    const length = row.durationSeconds;
    if (length === null || length > budget) return false;
    budget -= length;
    return true;
  });
}
