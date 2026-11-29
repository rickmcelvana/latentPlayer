// The lyrics card (Phase 4 M6): the playing track's words, the current line lit
// and kept in view when they are synced, and a click on a line seeking to it.
import { useEffect, useRef, useState } from "react";
import {
  activeLine,
  findLyrics,
  onlineLookups,
  setOnlineLookups,
  type LyricsResult,
  type LyricsSource,
} from "./lyrics";
import type { PlaylistTrack } from "./playlist";

interface Props {
  track: PlaylistTrack | null;
  position: number;
  duration: number;
  onSeek: (seconds: number) => void;
}

const SOURCE_LABEL: Record<LyricsSource, string> = {
  file: "from the .lrc file",
  tags: "from the file's tags",
  server: "from the server",
  lrclib: "from LRCLIB",
};

/// How long after the listener scrolls the lyrics themselves before following
/// the song again.
const MANUAL_SCROLL_MS = 4000;

export function LyricsPanel({ track, position, duration, onSeek }: Props) {
  const [online, setOnline] = useState(onlineLookups);
  const [result, setResult] = useState<LyricsResult | null>(null);
  const [loading, setLoading] = useState(false);
  const durationRef = useRef(duration);
  durationRef.current = duration;

  useEffect(() => {
    setResult(null);
    if (!track) return;
    let live = true;
    setLoading(true);
    findLyrics(track, durationRef.current, online)
      .then((next) => live && setResult(next))
      .catch((e) => live && setResult({ found: null, error: String(e) }))
      .finally(() => live && setLoading(false));
    return () => {
      live = false;
    };
  }, [track, online]);

  const lyrics = result?.found?.lyrics ?? null;
  const active = lyrics ? activeLine(lyrics, position) : -1;

  // Keep the active line centred, unless the listener is reading elsewhere.
  const listRef = useRef<HTMLOListElement>(null);
  const manualAt = useRef(0);
  useEffect(() => {
    const list = listRef.current;
    if (!list || active < 0 || Date.now() - manualAt.current < MANUAL_SCROLL_MS) return;
    const line = list.children[active] as HTMLElement | undefined;
    if (!line) return;
    list.scrollTo({
      top: line.offsetTop - list.clientHeight / 2 + line.clientHeight / 2,
      behavior: "smooth",
    });
  }, [active, lyrics]);
  const noteManual = () => {
    manualAt.current = Date.now();
  };

  const toggleOnline = (on: boolean) => {
    setOnlineLookups(on);
    setOnline(on);
  };

  return (
    <>
      <div className="card-head">
        <h2>Lyrics</h2>
        <label className="lyrics-online" title="Ask LRCLIB (lrclib.net) when the track has no synced lyrics of its own. Sends the artist, title, album and length.">
          <input type="checkbox" checked={online} onChange={(e) => toggleOnline(e.target.checked)} />
          Look up online
        </label>
      </div>
      {!track ? (
        <p className="hint">Lyrics for the playing track appear here.</p>
      ) : loading && !result ? (
        <p className="hint">Looking for lyrics&hellip;</p>
      ) : lyrics?.instrumental ? (
        <p className="hint">Instrumental &mdash; no lyrics.</p>
      ) : lyrics ? (
        <>
          <ol
            ref={listRef}
            className={lyrics.synced ? "lyrics synced" : "lyrics"}
            onWheel={noteManual}
            onTouchMove={noteManual}
            onKeyDown={noteManual}
          >
            {lyrics.lines.map((line, index) => (
              <li
                key={index}
                className={index === active ? "active" : index < active ? "past" : undefined}
              >
                {lyrics.synced && line.start !== null && line.text ? (
                  <button type="button" onClick={() => onSeek(line.start ?? 0)}>
                    {line.text}
                  </button>
                ) : (
                  line.text || " "
                )}
              </li>
            ))}
          </ol>
          <p className="hint">
            {result?.found && SOURCE_LABEL[result.found.source]}
            {lyrics.synced ? "" : " · not synced"}
          </p>
        </>
      ) : (
        <p className="hint">
          {result?.error
            ? `No lyrics found. ${result.error}.`
            : online
              ? "No lyrics found for this track."
              : "No lyrics in this track. Put a .lrc file beside it, or turn on online lookup."}
        </p>
      )}
    </>
  );
}
