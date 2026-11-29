# Phase 4 -- player completeness

Status: started 2026-11-28. PLAN.md §7 lists what this phase owes: the §6 table stakes
not yet built, plus the "Known gaps" a quality product can't carry. v0.1.0 is published
(2026-11-29) and in testers' hands, so this phase's order is set by what a daily listener
hits first rather than by what unlocks what.

## Milestones

- **M1 -- OS media integration and media keys.** The OS knows what is playing and can
  drive it: Windows' media flyout (SMTC), macOS Now Playing, Linux MPRIS, and the browser's
  Media Session. Hardware media keys ride on the same session on every platform. *This
  milestone.*
- **M2 -- ReplayGain / loudness-normalised playback.** Track and album gain from tags, and
  a measured fallback from `loudness.rs` for files that carry none.
- **M3 -- Crossfade**, beside gapless rather than instead of it.
- **M4 -- Scrobbling to Last.fm and ListenBrainz**, reusing `subsonic/scrobble.rs`'s rule.
- **Later in the phase, unordered:** system tray and mini-player, tag editing with
  MusicBrainz lookup, synced (LRC) lyrics, smart playlists, reference-track loudness-matched
  A/B, and the engineering debts (Opus, headerless-VBR durations, reopening on an
  output-device change, offline caching of server tracks, EQ coefficient smoothing).

## M1 decisions

1. **One crate for three desktop OSes: `souvlaki`** (MIT). It wraps SMTC on Windows,
   `MPRemoteCommandCenter`/`MPNowPlayingInfoCenter` on macOS and MPRIS on Linux behind one
   API, and is what most Rust players use. Built with `use_zbus` rather than the default
   `use_dbus`, so Linux needs no `libdbus` at build time -- the release workflow's runner
   and a contributor's machine both stay as they are.
2. **Media keys are the session, not a second mechanism.** Every one of those OS
   integrations is also where that OS routes the keyboard's play/pause/next/previous keys:
   Windows sends them to the current SMTC session, macOS to the Now Playing app, Linux
   desktops to MPRIS. So no global shortcut is registered for them. A global shortcut
   would also fight the OS for the key and win even when another player is the one
   playing.
3. **The frontend stays the owner of the queue.** The OS sends play, pause, next,
   previous and seek; the app turns each into the call its own button makes. Natively the
   session emits a `media-control` event the frontend listens to; on the web the Media
   Session action handlers call the same function. No queue logic is copied into Rust.
4. **What the OS shows comes from the queue entry.** `PlaylistTrack` gains optional
   metadata (title, artist, album, a cover reference), filled where a track is made from a
   library row or a server track. A file picked straight from disk shows its file name.
   Cover art reaches SMTC as a *file*: a library cover is already one, in the cover cache,
   and a server cover is written to the app's cache directory first. Handing Windows the
   server's URL would hand it the auth token too.
5. **Position is pushed once a second while playing, and on every change of state.** It
   rides the scrobble ticker's existing second rather than a new timer.
6. **Previous restarts the track past three seconds in**, the convention every OS player
   follows for a media key. The on-screen Prev button is unchanged.
7. **The web build needs a silent `<audio>` element.** Chrome exposes a media session, and
   routes media keys to it, only for a playing media element. This app's audio is an
   AudioWorklet, which Chrome does not count. So the web shell plays a looping silent
   element while the player plays, and pauses it with the player. It carries no audio; the
   worklet path is untouched.

## M1 -- done and user-confirmed (2026-11-29)

The user's live look: "Works." The physical media keys and the flyout behave on a real
machine, which no check here could press or see.

`src-tauri/src/media.rs` is the session: created in `setup` against the main window, the
OS's requests emitted as `media-control`, and two commands (`media_now_playing`,
`media_playback`) carrying what plays back in. A server cover is fetched through the
existing cover cache and written to `app_cache_dir/now-playing/`, one file at a time.
`app/src/mediaSession.ts` is the one shape both shells present to `App.tsx`, which maps a
request onto the same calls its buttons make. `PlaylistTrack.meta` is filled by
`library.toPlaylistTrack` and `trackFromServer`.

One thing souvlaki does that had to be worked around: it leaves a metadata field alone when
given `None`, so a track without an artist would have kept the previous track's. Artist and
album are therefore always sent, empty when unknown.

**Verified on the real OS session, not a mock.** With the dev app playing a library track,
`scripts/smtc-probe.ps1` read back what Windows' flyout shows: title, artist, album, a
thumbnail, `Playing`, position and end time. It then drove the session the way the flyout
and the media keys do: toggle paused and resumed, a seek to 30s landed at 30.7s, next went
to the second track, previous under three seconds in went back a track, and previous at the
top of the queue restarted it. Reaching the webview to click a library row needed WebView2's
debug port (`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333`), which is
the first time any automation here has reached the desktop UI; WORKFLOW.md has the recipe.

The web half was checked in the browser pane: metadata and playback state reach
`navigator.mediaSession`, and the same nine requests, driven through a dev-only hook
(`window.__latentMediaControl`, since no automation can press a real media key), did what
they should. 10 Rust tests in `src-tauri` (5 new in `media.rs`).

**What still needs a person:** the physical media keys on both shells; the flyout's look,
cover included; and whether Chrome accepts the silent-element trick (decision 7) for real
media-key routing on the web. The trick is the least certain piece of the milestone. If
Chrome ignores a silent element, the fallback is a very low-level signal instead of
digital silence.
