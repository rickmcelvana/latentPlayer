import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { TransportIcon } from "./controls";
import { formatTime } from "./time";
import { MiniPlayer } from "./MiniPlayer";
import { LyricsPanel } from "./LyricsPanel";
import { playTick } from "./library";
import "./App.css";
import { isTauri } from "./isTauri";
import { pickAudioFiles } from "./nativePlayer";
import {
  loadTrack,
  queueTrack,
  continuous,
  readTransport,
  seek,
  setPlaying,
  setVolume,
  trackFromFile,
  trackFromPath,
  type PlaylistTrack,
  type TransportState,
} from "./playlist";
import { Equalizer } from "./Equalizer";
import { Goniometer } from "./Goniometer";
import { LibraryPanel } from "./LibraryPanel";
import { setReplayGain, stored as storedReplayGain, type ReplayGainMode } from "./replayGain";
import { CROSSFADE_CHOICES, setCrossfade, stored as storedCrossfade } from "./crossfade";
import { onMediaControl, setMediaPlayback, setNowPlaying, type MediaControl } from "./mediaSession";
import { Loudness } from "./Loudness";
import { Musical } from "./Musical";
import { VisualizerControls } from "./VisualizerControls";
import { ServerPanel } from "./ServerPanel";
import { ListensPanel } from "./ListensPanel";
import { listenTick } from "./listens";
import { resetScrobbler, serverScrobbleTick, type ServerState } from "./server";
import { Spectrum } from "./Spectrum";
import { DEFAULT_VISUALIZER_SIZE, attachWebCanvas, storedVisual, visualCatalog } from "./visualizer";
import { startVisualizer } from "./webVisualizer";

const EMPTY: TransportState = {
  position: 0,
  duration: 0,
  playing: false,
  volume: 1,
  finished: false,
  trackIndex: 0,
  buffering: false,
  replayGainDb: 0,
};

/// How often the scrobble tracker is told where playback is (M4).
///
/// Slower than the transport poll on purpose. The rule it applies is measured in
/// tens of seconds, so a second's resolution is far more than it needs, and each
/// tick natively is a command across the Tauri boundary.
const SCROBBLE_TICK_MS = 1000;

/// How far into a track a media key's "previous" restarts it rather than going
/// back a track -- the convention every OS player follows (tasks/phase-4.md
/// decision 6). The on-screen Prev button is unchanged.
const RESTART_AFTER_SECONDS = 3;

/// localStorage key for the Studio section's open state.
const STUDIO_OPEN_KEY = "latentPlayer.studioOpen";

/// A gain for display: "-7.3 dB", "+1.0 dB", "0.0 dB".
function formatDb(db: number): string {
  if (!Number.isFinite(db) || Math.abs(db) < 0.05) return "0.0 dB";
  return `${db > 0 ? "+" : "−"}${Math.abs(db).toFixed(1)} dB`;
}


function App() {
  const [tracks, setTracks] = useState<PlaylistTrack[]>([]);
  const [current, setCurrent] = useState<number | null>(null);
  // The queue scrolls inside its card, so the playing row is kept in view as
  // the queue advances -- by moving the list alone, never the page.
  const queueList = useRef<HTMLOListElement>(null);
  useEffect(() => {
    const list = queueList.current;
    if (!list || current === null) return;
    const row = list.children[current] as HTMLElement | undefined;
    if (!row) return;
    const top = row.offsetTop;
    if (top < list.scrollTop) {
      list.scrollTop = top;
    } else if (top + row.offsetHeight > list.scrollTop + list.clientHeight) {
      list.scrollTop = top + row.offsetHeight - list.clientHeight;
    }
  }, [current, tracks.length]);
  const [state, setState] = useState<TransportState>(EMPTY);
  // Whether a load has finished. The row highlights the moment it's clicked,
  // which is well before the engine has the track open, and queuing the
  // *next* one into a load that hasn't landed yet loses it: both shells clear
  // the next slot as part of opening a track (`Playback::open` builds a fresh
  // engine, worker.ts's `load` sets `queued = null`), so a queue message that
  // overtakes the load is discarded. Found live: the second track never
  // played.
  const [ready, setReady] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // While the user drags the seek bar, the slider follows the pointer rather
  // than the poll -- otherwise every poll yanks the thumb back to the real
  // play position mid-drag.
  const [scrubbing, setScrubbing] = useState<number | null>(null);
  const [serverConnected, setServerConnected] = useState(false);
  // ReplayGain's mode (Phase 4 M2). The engine is told once at startup -- a fresh
  // desktop process and a fresh web worker both start Off -- and on every change.
  const [replayGainMode, setReplayGainMode] = useState<ReplayGainMode>(
    () => storedReplayGain().mode,
  );
  useEffect(() => {
    void setReplayGain(storedReplayGain()).catch((e) => setError(String(e)));
  }, []);
  // The mini-player (Phase 4 M5): the main window shrunk to a strip on the
  // desktop (decision 36), a Picture-in-Picture window on the web (decision 37).
  const [mini, setMini] = useState(false);
  const [pip, setPip] = useState<Window | null>(null);
  const miniAvailable = isTauri() || "documentPictureInPicture" in window;
  const toggleMini = useRef<() => void>(() => {});
  useEffect(() => {
    if (!isTauri()) return;
    // The tray's "Mini player" item (decision 34).
    const pending = listen("mini-player", () => toggleMini.current());
    return () => void pending.then((unlisten) => unlisten());
  }, []);
  // Crossfade's length (Phase 4 M3), told to the engine the same way.
  const [crossfadeSeconds, setCrossfadeSeconds] = useState<number>(() => storedCrossfade());
  useEffect(() => {
    void setCrossfade(storedCrossfade()).catch((e) => setError(String(e)));
  }, []);
  // Whether the Studio section is open, remembered across sessions: an engineer
  // who opened it once should not have to open it every time.
  const [studioOpen, setStudioOpen] = useState(
    () => localStorage.getItem(STUDIO_OPEN_KEY) === "1",
  );
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const visualizerStarted = useRef(false);
  // The playlist index that was last handed to `loadTrack`. The engine's
  // `trackIndex` counts hand-offs since then, so the track actually coming
  // out of the speakers is the sum of the two.
  const loadedIndex = useRef(0);
  // What the scrobble ticker below should report (M4). A ref rather than a
  // dependency: the ticker runs on its own second, and making it depend on the
  // position would tear its interval down and rebuild it every 100ms poll --
  // which is an interval that never fires.
  const scrobbleInput = useRef({
    track: null as PlaylistTrack | null,
    id: null as string | null,
    position: 0,
    duration: 0,
    playing: false,
  });
  // The id of the track currently sitting in the engine's next slot, so the
  // queue is only rewritten when it should actually change. Null after a load,
  // which clears that slot on both shells.
  const queuedId = useRef<number | null>(null);

  const tauri = isTauri();
  const loaded = current !== null;
  // A finished track is not a playing one, whatever the engine's flag says.
  // `playing` deliberately stays true at the end of the queue so that a track
  // queued afterwards starts on its own (see `Playback::play`), which left the
  // button reading "Pause" with nothing playing -- so pressing it stopped the
  // transport instead of replaying the track, and it took a second press to get
  // any sound. The button has to say what pressing it will do, and at the end
  // of a track that is "play again": both engines rewind to zero rather than
  // resuming at the end.
  const playing = state.playing && !state.finished;

  // Web build only: the visualizer canvas lives inline in this window (no
  // second native window to put it in -- see PLAN.md §3/§8.3, web is the
  // player; a second always-on wgpu window isn't a thing a browser tab has).
  useEffect(() => {
    if (tauri || !canvasRef.current || visualizerStarted.current) return;
    visualizerStarted.current = true;
    const canvas = canvasRef.current;
    // Handed to the visualizer adapter as well as to the renderer: the size
    // controls resize this canvas, and visualizer.ts is what owns that on the
    // web side without reaching into the DOM itself.
    attachWebCanvas(canvas);
    // Started on the visual chosen last session rather than on the default and
    // switched a moment later: the first frames of a session should be what the
    // user picked, not a flash of something else (Phase 3 M1).
    visualCatalog()
      .then((entries) => startVisualizer(canvas, storedVisual(entries) ?? undefined))
      .catch((e) => setError(String(e)));
  }, [tauri]);

  const play = useCallback(async (index: number, list: PlaylistTrack[]) => {
    const track = list[index];
    if (!track) return;
    setError(null);
    setCurrent(index);
    setReady(false);
    loadedIndex.current = index;
    queuedId.current = null;
    // A track chosen by hand is a new play, whatever the tracker had
    // accumulated for the last one (M4). A gapless hand-off does not come
    // through here, and does not need to: the tracker starts over the moment it
    // is told a different track id.
    resetScrobbler();
    try {
      setState(await loadTrack(track));
      setReady(true);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  // One poll drives the seek bar, the clock, the play/pause button *and*
  // which row is highlighted. The last of those is why `trackIndex` travels
  // in the transport snapshot: a hand-off is only real once the audio reaches
  // the output, and this is where the UI learns it did.
  useEffect(() => {
    if (!loaded) return;
    const id = setInterval(() => {
      readTransport()
        .then((next) => {
          setState(next);
          const playing = loadedIndex.current + next.trackIndex;
          setCurrent((shown) => (playing !== shown && playing < tracks.length ? playing : shown));
        })
        .catch((e) => setError(String(e)));
    }, 100);
    return () => clearInterval(id);
  }, [loaded, tracks.length]);

  // Scrobbling (Phase 2 M4), on its own second rather than off the poll above:
  // the rule is measured in tens of seconds, and each tick natively crosses the
  // Tauri boundary. What it reports comes from the poll all the same -- this is
  // the one place in the app that knows both how much of a track has gone by and
  // which track it is.
  useEffect(() => {
    const track = current === null ? null : tracks[current];
    scrobbleInput.current = {
      track: track ?? null,
      id: track?.server?.id ?? null,
      position: state.position,
      duration: state.duration,
      playing: state.playing && !state.finished,
    };
  }, [current, tracks, state.position, state.duration, state.playing, state.finished]);

  useEffect(() => {
    if (!loaded) return;
    const id = setInterval(() => {
      const { track, id: trackId, position, duration, playing } = scrobbleInput.current;
      // Deliberately not awaited into anything the UI draws: a slow server must
      // not hold up the seek bar, and a scrobble that failed is not something to
      // put in front of someone mid-track. A local file passes a null id and
      // scrobbles nowhere -- direct Last.fm is Phase 4 (PLAN.md §7).
      void serverScrobbleTick(trackId, position, duration, playing).catch(() => {});
      // A local file goes to the listening services instead (Phase 4 M4
      // decision 26); a server track is passed as nothing playing there.
      void listenTick(track, position, duration, playing).catch(() => {});
      // Play counts for smart playlists (Phase 4 M7), on the same rule.
      void playTick(track, position, duration, playing).catch(() => {});
      // The OS's idea of the position, on the same second (Phase 4 M1 decision 5).
      setMediaPlayback(playing, position, duration);
    }, SCROBBLE_TICK_MS);
    return () => clearInterval(id);
  }, [loaded]);

  // The OS media session (Phase 4 M1): which track, and whether it is playing.
  // Keyed on the queue entry rather than the index, so a gapless hand-off -- which
  // moves `current` with no click -- updates the flyout too. The duration rides
  // along because it is only known once the engine has opened the track.
  const nowTrack = current === null ? null : (tracks[current] ?? null);
  useEffect(() => {
    if (!nowTrack) {
      setNowPlaying(null);
      return;
    }
    const meta = nowTrack.meta;
    setNowPlaying({
      title: meta?.title ?? nowTrack.name,
      artist: meta?.artist ?? null,
      album: meta?.album ?? null,
      duration: state.duration,
      cover: meta?.cover ?? null,
    });
  }, [nowTrack, state.duration]);

  useEffect(() => {
    if (!loaded) return;
    const { position, duration } = scrobbleInput.current;
    setMediaPlayback(playing, position, duration);
  }, [loaded, playing, current]);

  // What the OS asks for, turned into what the app's own controls do. A ref, so
  // the one subscription below always calls this render's version.
  const mediaControl = useRef<(control: MediaControl) => void>(() => {});
  useEffect(() => onMediaControl((control) => mediaControl.current(control)), []);

  // Keep the engine's one-deep lookahead pointed at whatever follows the
  // track being heard. Queuing early is the point -- the decoder picks the
  // next track up when it runs out of this one, so the seam is filled well
  // before the device reaches it.
  useEffect(() => {
    if (current === null || !ready) return;
    const next = tracks[current + 1] ?? null;
    const id = next?.id ?? null;
    if (queuedId.current === id) return;
    queuedId.current = id;
    // The next track of a continuous album is queued gapless, never faded into
    // (Phase 4 M3 decision 20).
    queueTrack(next, !continuous(tracks[current] ?? null, next)).catch((e) => setError(String(e)));
  }, [current, ready, tracks]);

  const add = useCallback(
    (added: PlaylistTrack[]) => {
      if (added.length === 0) return;
      const list = [...tracks, ...added];
      setTracks(list);
      // An empty playlist starts playing; adding to a live one just extends
      // it, and the queue effect picks up the new tail if it's next.
      if (current === null) void play(list.length - added.length, list);
    },
    [current, play, tracks],
  );

  /// Replaces the queue with a list -- from the library, or from the server --
  /// and starts at `index`. Deliberately a replacement rather than an append:
  /// clicking a row in the library means "play this now", the same as clicking
  /// a row in the queue.
  const playTracks = useCallback(
    (list: PlaylistTrack[], index: number) => {
      if (list.length === 0) return;
      setTracks(list);
      void play(index, list);
    },
    [play],
  );

  /// Whether the library panel should offer its server tab (M3). The server
  /// panel owns the connection and tells the app when it changes, which is one
  /// piece of state rather than two components polling the same question.
  const handleServerState = useCallback((state: ServerState) => {
    setServerConnected(state.connected);
  }, []);

  /// Appends to the queue without disturbing what is playing. The queue effect
  /// picks the new tail up if it is what comes next.
  const queueFromLibrary = useCallback(
    (added: PlaylistTrack[]) => {
      add(added);
    },
    [add],
  );

  async function handleOpenNative() {
    setError(null);
    try {
      add((await pickAudioFiles()).map(trackFromPath));
    } catch (e) {
      setError(String(e));
    }
  }

  function handleOpenWeb(e: React.ChangeEvent<HTMLInputElement>) {
    setError(null);
    add(Array.from(e.target.files ?? []).map(trackFromFile));
    // Let the same file be picked again after it's been removed from the list.
    e.target.value = "";
  }

  async function togglePlaying() {
    try {
      setState(await setPlaying(!playing));
    } catch (e) {
      setError(String(e));
    }
  }

  /// Jump to another track by hand. Deliberately not gapless: the listener
  /// asked for it now, so it replaces what's playing rather than waiting for
  /// the seam.
  function skip(delta: number) {
    if (current === null) return;
    const index = current + delta;
    if (index < 0 || index >= tracks.length) return;
    void play(index, tracks);
  }

  function remove(index: number) {
    const list = tracks.filter((_, i) => i !== index);
    setTracks(list);
    if (current === null) return;
    if (index === current) {
      // Removing what's playing plays what fell into its place, or stops if
      // that was the end of the list.
      if (index < list.length) void play(index, list);
      else {
        setCurrent(null);
        setReady(false);
        setState(EMPTY);
        void setPlaying(false);
      }
    } else if (index < current) {
      // Everything after the hole shifted down, including the loaded index
      // the hand-off counter is measured from.
      setCurrent(current - 1);
      loadedIndex.current -= 1;
    }
  }

  async function commitSeek(seconds: number) {
    setScrubbing(null);
    try {
      setState(await seek(seconds));
    } catch (e) {
      setError(String(e));
    }
  }

  async function changeVolume(volume: number) {
    setState((s) => ({ ...s, volume }));
    try {
      await setVolume(volume);
    } catch (e) {
      setError(String(e));
    }
  }

  mediaControl.current = (control: MediaControl) => {
    const clamp = (seconds: number) => Math.min(Math.max(seconds, 0), state.duration);
    switch (control.action) {
      case "play":
        // A queue with nothing loaded yet starts at its top, as a media key should.
        if (!loaded && tracks.length > 0) void play(0, tracks);
        else if (loaded && !playing) void togglePlaying();
        break;
      case "pause":
      case "stop":
        if (playing) void togglePlaying();
        break;
      case "toggle":
        if (!loaded && tracks.length > 0) void play(0, tracks);
        else if (loaded) void togglePlaying();
        break;
      case "next":
        skip(1);
        break;
      case "previous":
        if (!loaded) break;
        if (state.position > RESTART_AFTER_SECONDS || current === 0) void commitSeek(0);
        else skip(-1);
        break;
      case "seekBy":
        if (loaded) void commitSeek(clamp(state.position + control.seconds));
        break;
      case "seekTo":
        if (loaded) void commitSeek(clamp(control.seconds));
        break;
    }
  };

  toggleMini.current = () => {
    if (isTauri()) {
      const next = !mini;
      invoke("set_mini_player", { on: next })
        .then(() => setMini(next))
        .catch((e) => setError(String(e)));
      return;
    }
    if (pip) {
      pip.close();
      return;
    }
    void openPictureInPicture()
      .then((win) => {
        // Closed by its own button, by "Back to the full player", or with the
        // tab: either way the portal must stop drawing into it.
        win.addEventListener("pagehide", () => setPip(null), { once: true });
        setPip(win);
      })
      .catch((e) => setError(String(e)));
  };

  // What the mini-player draws, wherever it is drawn.
  const miniPlayer = (
    <MiniPlayer
      title={nowTrack ? (nowTrack.meta?.title ?? nowTrack.name) : null}
      artist={nowTrack?.meta?.artist ?? null}
      cover={nowTrack?.meta?.cover ?? null}
      loaded={loaded}
      playing={playing}
      position={state.position}
      duration={state.duration}
      canPrevious={current !== null && current > 0}
      canNext={current !== null && current < tracks.length - 1}
      onToggle={() => void togglePlaying()}
      onPrevious={() => skip(-1)}
      onNext={() => skip(1)}
      onSeek={(seconds) => void commitSeek(seconds)}
      onExpand={() => toggleMini.current()}
    />
  );

  function toggleStudio(open: boolean) {
    setStudioOpen(open);
    localStorage.setItem(STUDIO_OPEN_KEY, open ? "1" : "0");
  }

  const shown = scrubbing ?? state.position;

  return (
    <div className={mini ? "app app-mini" : "app"}>
      {/* Everything below stays mounted while the mini-player shows, hidden by
          `.app-mini`, so nothing restarts when the window grows back. */}
      {mini && miniPlayer}
      {pip && createPortal(miniPlayer, pip.document.body)}
      <header className="app-header">
        <img className="app-mark" src={`${import.meta.env.BASE_URL}favicon.svg`} alt="" />
        <h1>Latent Player</h1>
        <span className="version-stamp">
          v{__APP_VERSION__} &middot; {__COMMIT_SHA__}
        </span>
        {miniAvailable && (
          <button
            type="button"
            className="header-button"
            onClick={() => toggleMini.current()}
            title={isTauri() ? "Shrink to a small always-on-top player" : "Open a small always-on-top player"}
          >
            Mini player
          </button>
        )}
        <a
          className="header-link"
          href="https://github.com/rickmcelvana/latentPlayer"
          target="_blank"
          rel="noreferrer"
        >
          Source &amp; issues
        </a>
      </header>

      {/* What is playing and the hands on it, always in reach: a persistent bar
          under the header rather than one more panel in a scrolling column
          (tasks/design.md D2). */}
      <section className="now-bar">
        <div className="now-playing">
          {current !== null ? (
            <>
              <span className="now-title">{tracks[current]?.name}</span>
              {/* The state both engines always had and neither could say (M5).
                  Beside the title rather than over the transport: the controls
                  still work while it waits -- pausing, seeking and skipping are
                  all reasonable things to do to a track that is taking its time
                  -- so covering them would be a lie about what is available. */}
              {state.buffering && <span className="buffering">buffering…</span>}
            </>
          ) : (
            <span className="now-empty">Nothing playing</span>
          )}
        </div>

        <div className="transport">
          <button
            type="button"
            className="icon-btn"
            aria-label="Previous track"
            onClick={() => skip(-1)}
            disabled={!loaded || current === 0}
          >
            <TransportIcon kind="prev" />
          </button>
          <button
            type="button"
            className="icon-btn play"
            aria-label={playing ? "Pause" : "Play"}
            onClick={togglePlaying}
            disabled={!loaded}
          >
            <TransportIcon kind={playing ? "pause" : "play"} />
          </button>
          <button
            type="button"
            className="icon-btn"
            aria-label="Next track"
            onClick={() => skip(1)}
            disabled={!loaded || current === tracks.length - 1}
          >
            <TransportIcon kind="next" />
          </button>
          <span className="time">{formatTime(shown)}</span>
          <input
            className="seek"
            type="range"
            aria-label="Seek"
            min={0}
            max={Math.max(state.duration, 0.001)}
            step={0.01}
            value={Math.min(shown, state.duration)}
            disabled={!loaded}
            onChange={(e) => setScrubbing(Number(e.target.value))}
            onPointerUp={(e) => void commitSeek(Number(e.currentTarget.value))}
            onKeyUp={(e) => void commitSeek(Number(e.currentTarget.value))}
          />
          <span className="time">{formatTime(state.duration)}</span>
        </div>

        <div className="volume">
          <label htmlFor="replay-gain" title="ReplayGain: level tracks or albums by their tags">
            Level
          </label>
          <select
            id="replay-gain"
            value={replayGainMode}
            title="ReplayGain: level tracks or albums by their tags. Applied after the meters."
            onChange={(e) => {
              const mode = e.target.value as ReplayGainMode;
              setReplayGainMode(mode);
              void setReplayGain({ ...storedReplayGain(), mode }).catch((err) => setError(String(err)));
            }}
          >
            <option value="off">Off</option>
            <option value="track">Track</option>
            <option value="album">Album</option>
          </select>
          {replayGainMode !== "off" && loaded && (
            <span className="replay-gain-db" title="Gain ReplayGain is applying to this track">
              {formatDb(state.replayGainDb)}
            </span>
          )}
          <label htmlFor="crossfade" title="Crossfade between tracks; an album's own tracks stay gapless">
            Fade
          </label>
          <select
            id="crossfade"
            value={crossfadeSeconds}
            title="Crossfade into the next track. Tracks from the same album always play gapless."
            onChange={(e) => {
              const seconds = Number(e.target.value);
              setCrossfadeSeconds(seconds);
              void setCrossfade(seconds).catch((err) => setError(String(err)));
            }}
          >
            {CROSSFADE_CHOICES.map((seconds) => (
              <option key={seconds} value={seconds}>
                {seconds === 0 ? "Off" : `${seconds}s`}
              </option>
            ))}
          </select>
          <label htmlFor="volume">Volume</label>
          <input
            id="volume"
            type="range"
            min={0}
            max={1}
            step={0.01}
            value={state.volume}
            onChange={(e) => void changeVolume(Number(e.target.value))}
          />
        </div>
      </section>

      {error && <p className="error app-error">{error}</p>}

      <div className="app-main">
        <div className="main-column">
        {/* Visual forward (PLAN.md §4): the visualizer is the primary surface. */}
        <section className="card visual-column">
          <h2>Visualizer</h2>
          <VisualizerControls />
          {tauri ? (
            <p className="hint">The visualizer draws in its own window, opened alongside this one.</p>
          ) : (
            // The wrapper is what goes fullscreen, not the canvas: a fullscreen
            // canvas is stretched by the browser to fill the screen at whatever
            // backing size it had, where a wrapper lets webVisualizer.ts resize
            // the canvas to the screen and centre it (Phase 3 M1).
            <div className="visualizer-surface">
              <canvas
                ref={canvasRef}
                width={DEFAULT_VISUALIZER_SIZE}
                height={DEFAULT_VISUALIZER_SIZE}
                className="scope"
              />
            </div>
          )}
        </section>

        {/* The studio instruments (tasks/design.md D3): one disclosure, closed for a
            listener and open for an engineer, under the visualizer it measures for.
            Kept mounted while closed, so the EQ and the meters keep their state
            rather than restarting on every toggle. */}
        <details
          className="card studio"
          open={studioOpen}
          onToggle={(e) => toggleStudio(e.currentTarget.open)}
        >
          <summary>
            <h2>Studio</h2>
            <span className="hint">Spectrum, equaliser, stereo field, loudness, tempo</span>
          </summary>
          <div className="studio-grid">
            <Spectrum active={loaded} />
            {/* Mounted whether or not a track is loaded: the EQ is a setting, not
                a reading, and the listener may well set it before pressing play. */}
            <Equalizer onError={setError} />
            <div className="meters">
              <Goniometer active={loaded} />
              <Loudness active={loaded} />
            </div>
            {/* Its own panel rather than another row of the loudness readout: a
                tempo is a different kind of statement about the audio than a level
                is, and this is the one the listener-facing visuals draw. */}
            <Musical active={loaded} />
          </div>
        </details>
        </div>

        <div className="side-column">
          <section className="card queue">
            <div className="card-head">
              <h2>Queue</h2>
              {tracks.length > 0 && (
                <span className="library-count">
                  {tracks.length} track{tracks.length === 1 ? "" : "s"}
                </span>
              )}
              {tauri ? (
                <button type="button" className="btn-sm" onClick={handleOpenNative}>
                  Add files&hellip;
                </button>
              ) : (
                <label className="file-input btn-sm">
                  Add files&hellip;
                  <input type="file" accept="audio/*" multiple onChange={handleOpenWeb} />
                </label>
              )}
            </div>
            {tracks.length > 0 ? (
              <ol className="playlist" ref={queueList}>
                {tracks.map((track, index) => (
                  <li key={track.id} className={index === current ? "playing" : undefined}>
                    <button type="button" className="row" onClick={() => void play(index, tracks)}>
                      <span className="num">{index + 1}</span>
                      <span className="name">{track.name}</span>
                    </button>
                    <button
                      type="button"
                      className="remove"
                      aria-label={`Remove ${track.name}`}
                      onClick={() => remove(index)}
                    >
                      &times;
                    </button>
                  </li>
                ))}
              </ol>
            ) : (
              <p className="hint">Add files, or play something from the library.</p>
            )}
          </section>

          <section className="card">
            <LyricsPanel
              track={nowTrack}
              position={state.position}
              duration={state.duration}
              onSeek={(seconds) => void commitSeek(seconds)}
            />
          </section>

          <section className="card">
            <LibraryPanel
              onPlay={playTracks}
              onQueue={queueFromLibrary}
              queue={tracks}
              serverConnected={serverConnected}
            />
          </section>

          {/* Server tracks land in the same queue as local ones -- the playlist
              is one list, whatever a row plays. */}
          <section className="card">
            <ServerPanel onPlay={playTracks} onState={handleServerState} />
          </section>

          <section className="card">
            <ListensPanel />
          </section>
        </div>
      </div>
    </div>
  );
}


export default App;

/// Opens the browser's Picture-in-Picture window for the mini-player (decision
/// 37), with this page's styles copied in so the component looks the same there.
async function openPictureInPicture(): Promise<Window> {
  const api = (window as unknown as {
    documentPictureInPicture: { requestWindow(options: { width: number; height: number }): Promise<Window> };
  }).documentPictureInPicture;
  const win = await api.requestWindow({ width: 460, height: 120 });
  for (const sheet of Array.from(document.styleSheets)) {
    try {
      const style = win.document.createElement("style");
      style.textContent = Array.from(sheet.cssRules, (rule) => rule.cssText).join("\n");
      win.document.head.appendChild(style);
    } catch {
      // A sheet whose rules cannot be read is linked instead.
      if (sheet.href) {
        const link = win.document.createElement("link");
        link.rel = "stylesheet";
        link.href = sheet.href;
        win.document.head.appendChild(link);
      }
    }
  }
  win.document.body.classList.add("pip-body");
  return win;
}
