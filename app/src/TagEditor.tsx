// The tag editor (Phase 4 M8): one track, or a whole album, edited by hand or
// filled from MusicBrainz -- and nothing written until the listener has seen
// every change and pressed Save.
import { useEffect, useMemo, useState } from "react";
import type { LibraryTrack } from "./library";
import {
  coverPreview,
  fetchRelease,
  proposeAlbum,
  proposeTrack,
  searchRecordings,
  searchReleases,
  writeTags,
  type RecordingMatch,
  type Release,
  type ReleaseSummary,
  type TagChanges,
} from "./tagging";

/// The fields the form shows, as text.
const TEXT_FIELDS = ["title", "artist", "album", "albumArtist", "genre", "year"] as const;
const NUMBER_FIELDS = ["trackNumber", "trackTotal", "discNumber", "discTotal"] as const;
type Field = (typeof TEXT_FIELDS)[number] | (typeof NUMBER_FIELDS)[number];

const LABELS: Record<Field, string> = {
  title: "Title",
  artist: "Artist",
  album: "Album",
  albumArtist: "Album artist",
  genre: "Genre",
  year: "Year / date",
  trackNumber: "Track",
  trackTotal: "of",
  discNumber: "Disc",
  discTotal: "of",
};

/// Shared across an album: edited once, written to every track.
const ALBUM_FIELDS: Field[] = ["album", "albumArtist", "artist", "genre", "year", "discTotal"];

type Draft = Record<Field, string> & { mb: Partial<TagChanges> };

function draftOf(row: LibraryTrack): Draft {
  return {
    title: row.title ?? "",
    artist: row.artist ?? "",
    album: row.album ?? "",
    albumArtist: row.albumArtist ?? "",
    genre: row.genre ?? "",
    year: row.year?.toString() ?? "",
    trackNumber: row.trackNumber?.toString() ?? "",
    // The library does not read totals; empty means "leave as it is".
    trackTotal: "",
    discNumber: row.discNumber?.toString() ?? "",
    discTotal: "",
    mb: {},
  };
}

/// What has changed between a row's original and its draft, as tag changes.
function diff(original: Draft, draft: Draft): TagChanges {
  const changes: TagChanges = { ...draft.mb };
  for (const field of [...TEXT_FIELDS, ...NUMBER_FIELDS]) {
    if (draft[field].trim() !== original[field].trim()) changes[field] = draft[field].trim();
  }
  return changes;
}

/// A MusicBrainz proposal folded into a draft: its text fields shown in the
/// form, its identifiers carried alongside.
function applyProposal(draft: Draft, proposal: TagChanges): Draft {
  const next: Draft = { ...draft, mb: {} };
  for (const field of [...TEXT_FIELDS, ...NUMBER_FIELDS]) {
    const value = proposal[field];
    if (value !== undefined) next[field] = value;
  }
  for (const key of ["mbRecordingId", "mbTrackId", "mbReleaseId", "mbReleaseGroupId", "mbArtistId", "mbAlbumArtistId"] as const) {
    if (proposal[key]) next.mb[key] = proposal[key];
  }
  return next;
}

function describeRelease(r: ReleaseSummary): string {
  return [r.date?.slice(0, 4), r.country, r.format, r.trackCount ? `${r.trackCount} tracks` : null, r.kind, r.status]
    .filter(Boolean)
    .join(" · ");
}

interface Props {
  /// The row the editor was opened on.
  row: LibraryTrack;
  /// Every row, so the editor can find the rest of its album.
  library: LibraryTrack[];
  onClose: () => void;
  /// Called after a save, with a line saying what happened.
  onSaved: (message: string) => void;
}

export function TagEditor({ row, library, onClose, onSaved }: Props) {
  // The album: rows sharing this one's album and album artist (or artist).
  const album = useMemo(() => {
    if (!row.album) return [row];
    const who = row.albumArtist ?? row.artist;
    return library
      .filter((r) => r.album === row.album && (r.albumArtist ?? r.artist) === who)
      .sort((a, b) => (a.discNumber ?? 1) - (b.discNumber ?? 1) || (a.trackNumber ?? 0) - (b.trackNumber ?? 0));
  }, [row, library]);
  const [wholeAlbum, setWholeAlbum] = useState(false);
  const rows = wholeAlbum ? album : [row];

  const originals = useMemo(() => new Map(album.map((r) => [r.id, draftOf(r)])), [album]);
  const [drafts, setDrafts] = useState<Map<string, Draft>>(() => new Map(album.map((r) => [r.id, draftOf(r)])));

  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [recordings, setRecordings] = useState<{ recording: RecordingMatch; release: ReleaseSummary }[] | null>(null);
  const [releases, setReleases] = useState<ReleaseSummary[] | null>(null);
  const [chosen, setChosen] = useState<Release | ReleaseSummary | null>(null);
  const [unmatched, setUnmatched] = useState(0);
  const [coverUrl, setCoverUrl] = useState<string | null>(null);
  const [embedCover, setEmbedCover] = useState(false);

  // The chosen release's cover, shown so embedding it is an informed choice.
  useEffect(() => {
    setCoverUrl(null);
    setEmbedCover(false);
    if (!chosen) return;
    let live = true;
    let shown: string | null = null;
    coverPreview(chosen.id)
      .then((url) => {
        if (live) setCoverUrl((shown = url));
        else URL.revokeObjectURL(url);
      })
      .catch(() => live && setCoverUrl(null));
    return () => {
      live = false;
      if (shown) URL.revokeObjectURL(shown);
    };
  }, [chosen]);

  const first = drafts.get(row.id)!;
  const setField = (field: Field, value: string, ids: string[]) =>
    setDrafts((current) => {
      const next = new Map(current);
      for (const id of ids) next.set(id, { ...next.get(id)!, [field]: value });
      return next;
    });

  const changes = rows
    .map((r) => ({ id: r.id, changes: diff(originals.get(r.id)!, drafts.get(r.id)!) }))
    .filter((e) => Object.keys(e.changes).length > 0);

  async function lookUp() {
    setError(null);
    setRecordings(null);
    setReleases(null);
    try {
      if (wholeAlbum) {
        setBusy("Searching MusicBrainz for the album…");
        const found = await searchReleases(first.album || row.album || "", first.albumArtist || first.artist || null);
        setReleases(found);
        if (found.length === 0) setError("MusicBrainz has no album by that name and artist.");
      } else {
        setBusy("Searching MusicBrainz for the track…");
        const found = await searchRecordings(first.title || row.fileName, first.artist || null, first.album || null);
        const options = found.flatMap((recording) =>
          (recording.releases.length > 0 ? recording.releases : [{ id: "", title: "", artist: "", track: null } as unknown as ReleaseSummary])
            .slice(0, 4)
            .map((release) => ({ recording, release })),
        );
        setRecordings(options);
        if (options.length === 0) setError("MusicBrainz has no recording by that title and artist.");
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  }

  async function chooseRecording(recording: RecordingMatch, release: ReleaseSummary) {
    const proposal = await proposeTrack(recording, release);
    setDrafts((current) => new Map(current).set(row.id, applyProposal(current.get(row.id)!, proposal)));
    setChosen(release.id ? release : null);
    setRecordings(null);
  }

  async function chooseRelease(summary: ReleaseSummary) {
    setError(null);
    setBusy("Reading the release's tracks…");
    try {
      const release = await fetchRelease(summary.id);
      const facts = album.map((r) => ({
        title: r.title,
        trackNumber: r.trackNumber,
        discNumber: r.discNumber,
        duration: r.durationSeconds,
      }));
      const proposals = await proposeAlbum(facts, release);
      setDrafts((current) => {
        const next = new Map(current);
        album.forEach((r, i) => {
          const proposal = proposals[i];
          if (proposal) next.set(r.id, applyProposal(next.get(r.id)!, proposal));
        });
        return next;
      });
      setUnmatched(proposals.filter((p) => !p).length);
      setChosen(release);
      setReleases(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  }

  async function save() {
    setError(null);
    setBusy(`Writing ${changes.length} ${changes.length === 1 ? "file" : "files"}…`);
    try {
      const cover = embedCover && chosen ? chosen.id : null;
      const edits = cover ? rows.map((r) => ({ id: r.id, changes: diff(originals.get(r.id)!, drafts.get(r.id)!) })) : changes;
      const outcomes = await writeTags(edits, cover);
      const failed = outcomes.filter((o) => o.error);
      if (failed.length > 0) {
        setError(failed.map((o) => `${album.find((r) => r.id === o.id)?.fileName ?? o.id}: ${o.error}`).join("\n"));
      }
      const written = outcomes.length - failed.length;
      if (written > 0) onSaved(`Tags written to ${written} ${written === 1 ? "file" : "files"}`);
      if (failed.length === 0) onClose();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  }

  const changed = (field: Field, id: string) =>
    drafts.get(id)![field].trim() !== originals.get(id)![field].trim() ? "changed" : undefined;

  return (
    <div className="tag-editor" role="dialog" aria-label="Edit tags">
      <div className="card-head">
        <h3>Edit tags</h3>
        {album.length > 1 && (
          <label className="tag-scope">
            <input type="checkbox" checked={wholeAlbum} onChange={(e) => setWholeAlbum(e.target.checked)} />
            Whole album ({album.length} tracks)
          </label>
        )}
      </div>

      <div className="tag-fields">
        {(wholeAlbum ? ALBUM_FIELDS : [...TEXT_FIELDS]).map((field) => {
          const values = new Set(rows.map((r) => drafts.get(r.id)![field]));
          const mixed = values.size > 1;
          return (
            <label key={field} className={changed(field, row.id)}>
              <span>{LABELS[field]}</span>
              <input
                type="text"
                value={mixed ? "" : first[field]}
                placeholder={mixed ? "(various)" : ""}
                onChange={(e) => setField(field, e.target.value, rows.map((r) => r.id))}
              />
            </label>
          );
        })}
        {!wholeAlbum && (
          <div className="tag-numbers">
            {NUMBER_FIELDS.map((field) => (
              <label key={field} className={changed(field, row.id)}>
                <span>{LABELS[field]}</span>
                <input
                  type="text"
                  inputMode="numeric"
                  value={first[field]}
                  onChange={(e) => setField(field, e.target.value, [row.id])}
                />
              </label>
            ))}
          </div>
        )}
      </div>

      {wholeAlbum && (
        <table className="tag-tracks">
          <thead>
            <tr>
              <th>Disc</th>
              <th>#</th>
              <th>Title</th>
              <th>File</th>
            </tr>
          </thead>
          <tbody>
            {album.map((r) => {
              const d = drafts.get(r.id)!;
              return (
                <tr key={r.id}>
                  <td className={changed("discNumber", r.id)}>
                    <input value={d.discNumber} inputMode="numeric" onChange={(e) => setField("discNumber", e.target.value, [r.id])} aria-label={`Disc of ${r.fileName}`} />
                  </td>
                  <td className={changed("trackNumber", r.id)}>
                    <input value={d.trackNumber} inputMode="numeric" onChange={(e) => setField("trackNumber", e.target.value, [r.id])} aria-label={`Track number of ${r.fileName}`} />
                  </td>
                  <td className={changed("title", r.id)}>
                    <input value={d.title} onChange={(e) => setField("title", e.target.value, [r.id])} aria-label={`Title of ${r.fileName}`} />
                  </td>
                  <td className="tag-file" title={r.fileName}>
                    {r.fileName}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}

      <div className="tag-lookup">
        <button
          type="button"
          onClick={() => void lookUp()}
          disabled={busy !== null}
          title="Sends the artist, title and album to musicbrainz.org"
        >
          {wholeAlbum ? "Find the album on MusicBrainz" : "Find on MusicBrainz"}
        </button>
        {chosen && (
          <span className="hint">
            From MusicBrainz: {chosen.title}
            {"date" in chosen && chosen.date ? ` (${chosen.date.slice(0, 4)})` : ""}
            {wholeAlbum && unmatched > 0 ? ` · ${unmatched} ${unmatched === 1 ? "file" : "files"} matched no track` : ""}
          </span>
        )}
      </div>

      {recordings && recordings.length > 0 && (
        <ul className="tag-results">
          {recordings.map(({ recording, release }, i) => (
            <li key={`${recording.id}-${release.id}-${i}`}>
              <button type="button" onClick={() => void chooseRecording(recording, release)}>
                <span className="name">
                  {recording.title} — {recording.artist}
                </span>
                <span className="meta">
                  {release.title ? `${release.title} · ${describeRelease(release)}` : "no release"}
                  {release.track ? ` · track ${release.track.position}` : ""} · {recording.score}%
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
      {releases && releases.length > 0 && (
        <ul className="tag-results">
          {releases.map((release) => (
            <li key={release.id}>
              <button type="button" onClick={() => void chooseRelease(release)}>
                <span className="name">
                  {release.title} — {release.artist}
                </span>
                <span className="meta">
                  {describeRelease(release)}
                  {release.score !== null ? ` · ${release.score}%` : ""}
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}

      {chosen && coverUrl && (
        <label className="tag-cover">
          <img src={coverUrl} alt="" />
          <span>
            <input type="checkbox" checked={embedCover} onChange={(e) => setEmbedCover(e.target.checked)} />
            Embed this cover
            {wholeAlbum ? ` in all ${rows.length} files` : ""}
          </span>
        </label>
      )}
      {Object.keys(first.mb).length > 0 && !wholeAlbum && (
        <p className="hint">MusicBrainz identifiers will be written too, as Picard writes them.</p>
      )}

      {busy && <p className="hint">{busy}</p>}
      {error && <p className="error tag-error">{error}</p>}

      <div className="tag-actions">
        <span className="hint">
          {changes.length === 0 && !embedCover
            ? "Nothing changed yet."
            : `${embedCover ? rows.length : changes.length} ${(embedCover ? rows.length : changes.length) === 1 ? "file" : "files"} will be rewritten.`}
        </span>
        <button type="button" onClick={() => void save()} disabled={busy !== null || (changes.length === 0 && !embedCover)}>
          Save
        </button>
        <button type="button" onClick={onClose} disabled={busy !== null}>
          Cancel
        </button>
      </div>
    </div>
  );
}
