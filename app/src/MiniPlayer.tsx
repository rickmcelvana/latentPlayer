// The mini-player (Phase 4 M5): cover, title and artist, the transport and a seek
// bar, and a way back (tasks/phase-4.md decision 38). Drawn from App's own state
// either way it appears -- in the main window shrunk to a strip on the desktop
// (decision 36), or in the browser's Picture-in-Picture window on the web
// (decision 37) -- so it holds no state of its own beyond a seek being dragged.
import { useEffect, useState } from "react";
import { coverUrl } from "./library";
import { serverCoverUrl } from "./server";
import type { CoverRef } from "./playlist";
import { TransportIcon } from "./controls";
import { formatTime } from "./time";

interface Props {
  title: string | null;
  artist: string | null;
  cover: CoverRef | null;
  loaded: boolean;
  playing: boolean;
  position: number;
  duration: number;
  canPrevious: boolean;
  canNext: boolean;
  onToggle: () => void;
  onPrevious: () => void;
  onNext: () => void;
  onSeek: (seconds: number) => void;
  /// Back to the full player.
  onExpand: () => void;
}

/// A URL for a track's cover from either store, or null.
function useCover(cover: CoverRef | null): string | null {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    const pending = !cover
      ? Promise.resolve(null)
      : cover.kind === "library"
        ? coverUrl(cover.id)
        : serverCoverUrl(cover.id);
    pending
      .then((next) => live && setUrl(next))
      .catch(() => live && setUrl(null));
    return () => {
      live = false;
    };
  }, [cover?.kind, cover?.id]); // eslint-disable-line react-hooks/exhaustive-deps
  return url;
}

export function MiniPlayer(props: Props) {
  const cover = useCover(props.cover);
  const [scrubbing, setScrubbing] = useState<number | null>(null);
  const shown = scrubbing ?? props.position;
  const commit = (seconds: number) => {
    setScrubbing(null);
    props.onSeek(seconds);
  };

  return (
    <div className="mini-player">
      {cover ? (
        <img className="mini-cover" src={cover} alt="" />
      ) : (
        <span className="mini-cover mini-cover-empty" aria-hidden="true" />
      )}
      <div className="mini-body">
        <div className="mini-text">
          <span className="mini-title">{props.title ?? "Nothing playing"}</span>
          {props.artist && <span className="mini-artist">{props.artist}</span>}
        </div>
        <div className="mini-controls">
          <button
            type="button"
            className="icon-btn"
            aria-label="Previous track"
            onClick={props.onPrevious}
            disabled={!props.loaded || !props.canPrevious}
          >
            <TransportIcon kind="prev" />
          </button>
          <button
            type="button"
            className="icon-btn play"
            aria-label={props.playing ? "Pause" : "Play"}
            onClick={props.onToggle}
            disabled={!props.loaded}
          >
            <TransportIcon kind={props.playing ? "pause" : "play"} />
          </button>
          <button
            type="button"
            className="icon-btn"
            aria-label="Next track"
            onClick={props.onNext}
            disabled={!props.loaded || !props.canNext}
          >
            <TransportIcon kind="next" />
          </button>
          <input
            className="seek mini-seek"
            type="range"
            aria-label="Seek"
            min={0}
            max={Math.max(props.duration, 0.001)}
            step={0.01}
            value={Math.min(shown, props.duration)}
            disabled={!props.loaded}
            onChange={(e) => setScrubbing(Number(e.target.value))}
            onPointerUp={(e) => commit(Number(e.currentTarget.value))}
            onKeyUp={(e) => commit(Number(e.currentTarget.value))}
          />
          <span className="time">{formatTime(shown)}</span>
          <button type="button" className="icon-btn" aria-label="Back to the full player" title="Back to the full player" onClick={props.onExpand}>
            <TransportIcon kind="expand" />
          </button>
        </div>
      </div>
    </div>
  );
}
