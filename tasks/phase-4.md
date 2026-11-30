# Phase 4 -- player completeness

Status: started 2026-11-28. PLAN.md §7 lists what this phase owes: the §6 table stakes
not yet built, plus the "Known gaps" a quality product can't carry. v0.1.0 is published
(2026-11-29) and in testers' hands, so this phase's order is set by what a daily listener
hits first rather than by what unlocks what.

## Milestones

- **M1 -- OS media integration and media keys.** The OS knows what is playing and can
  drive it: Windows' media flyout (SMTC), macOS Now Playing, Linux MPRIS, and the browser's
  Media Session. Hardware media keys ride on the same session on every platform.
- **M2 -- ReplayGain / loudness-normalised playback.** Track and album gain from tags, and
  a measured fallback from `loudness.rs` for files that carry none.
- **M3 -- Crossfade**, beside gapless rather than instead of it.
- **M4 -- Scrobbling to Last.fm and ListenBrainz**, reusing `subsonic/scrobble.rs`'s rule.
  In two halves: M4a ListenBrainz and everything the services share, M4b Last.fm.
- **M5 -- System tray and mini-player.** Done and user-confirmed (2026-11-29).
- **M6 -- Synced lyrics.** Done and user-confirmed on the desktop (2026-11-29).
- **M7 -- Smart playlists.** Done and user-confirmed (2026-11-29).
- **M8 -- Tag editing with MusicBrainz lookup.** Done and user-confirmed (2026-11-29).
- **Later in the phase, unordered:** reference-track loudness-matched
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

## M2 decisions -- ReplayGain

8. **Applied after the analysis tap, like the volume.** ReplayGain is a playback level,
   not part of what the player produces, so it joins the volume on the far side of the tap
   (M8 decision 2's rule). The meters keep measuring the file: an engineer checking a
   master's LUFS reads the master, not the master minus nine decibels.
9. **The gain changes at the seam, so the tags ride the boundary.** In a gapless hand-off
   the next track is already in the ring, so a gain changed when the decoder opened it
   would land up to two seconds early. Each track's four ReplayGain values travel in its
   `Boundary` record (natively) and its boundary slot in the shared buffer (on the web),
   and the output stage switches when the track's first sample reaches the device. It
   switches one callback block late at most (about 10ms natively, 3ms on the web), and
   the gain is ramped across a block, so neither a seam nor a setting change clicks.
10. **The output stage computes the gain from the tags and the setting.** The tags are
    per track; the setting (off, track, album; preamp; clipping protection) is the
    listener's, and changing it applies to the track already playing. The arithmetic
    lives in `player-core::replaygain`. On the web the worklet mirrors it, as
    `eqFilter.ts` mirrors the EQ, and a smoke page holds the two to each other.
11. **Tags only, in this milestone.** Symphonia already maps ID3 `TXXX`, Vorbis comments,
    APE and iTunes freeform atoms onto its `ReplayGain*` tags, which covers almost every
    tagged file. An untagged file plays at its own level. Measuring untagged files, which
    means decoding every one of them in the background, is its own milestone (M2b),
    because it is a scan rather than a playback feature. A server track carries its tags
    in the file, unless the server transcodes it.
12. **Track or album mode with the other as fallback, clipping protection on, preamp 0dB,
    and off by default.** Off by default because it changes how loud everything already
    sounds. Clipping protection limits the gain to `1 / peak` when the tags carry a peak.
    The UI offers the mode only, beside the volume; preamp and clipping protection are in
    the settings type, ready for a control later.

## M2 -- done and user-confirmed (2026-11-29)

The user's listen: "Works and sounds right." No clicks at seams or setting changes, which
is what no readback here could hear.

`player-core::replaygain` is the tags, the setting and `linear_gain`; `tags.rs` and
`StreamingDecoder` both read the tags off the probe they already made (Symphonia maps
ID3 `TXXX`, Vorbis comments, APE and iTunes atoms onto its `ReplayGain*` tags, so no
format needed code of its own). Natively the tags ride `Boundary`, `publish_track` makes
them the audible track's, and the callback multiplies by volume times gain, *after* the
tap. On the web they ride the boundary record in the shared buffer (`BOUNDARY_FIELDS` 2 to
6, read through a new float view of the control block), the worklet republishes them at
the seam and applies `replayGainMath.ts`'s mirror after its tap write. The setting is
held across tracks by the Tauri state and by the worker, as the EQ is, and remembered in
localStorage by `replayGain.ts`. One select beside the volume (Off/Track/Album) and the
applied gain beside it.

Both output stages now **ramp** their level across a block instead of stepping, so the
existing volume control lost its zipper noise as a side effect.

Verified: 8 new Rust tests (`replaygain.rs`, the `TXXX` round trip through both
`read_tags` and the decoder in `tags.rs`, the ramp in `playback.rs`); **8/8 at
`/replaygain.html`**: the TypeScript mirror against the Rust across 180 cases, worst
relative difference 1.6e-7; the tap's peak still the file's 0.500 under -3dB of gain; the
gain held at -3dB with the next track already open, and switched to -9dB 0.03s past the
seam. The same sequence was then run against the **desktop engine** through WebView2's
debug port with two tagged tones: -3dB through the whole of the first track, -9dB from the
first poll of the second, and Off applying mid-track.

What needs a person: listening. Clicks at a seam or a setting change, and whether "Level"
reads as the right name for it.

## M2b decisions -- measuring untagged files

13. **ReplayGain 2.0's reference: -18 LUFS, measured with this app's own BS.1770 meter.**
    `loudness.rs` is already the integrated, gated measurement the metering suite trusts.
    The gain is `-18 - integrated`, and the peak is the meter's true peak, which is never
    lower than the sample peak, so clipping protection errs safe.
14. **Measured in the background, per library row, once.** A file is decoded end to end
    on a thread of its own natively and in the library worker on the web, never on the
    audio path or the UI thread. The result is stored on the row, beside its tags, and kept
    across rescans while the file's size and modification time are unchanged. The stamp
    is taken when the file is *measured*, not only when it is scanned, so it describes the
    bytes that were decoded -- and rows from an index written before stamps existed get
    one, instead of the whole library being measured again on the first rescan.
15. **A file's own tags always win.** The measurer opens each file first and skips the
    decode when it carries a gain, so a tagged library costs a probe per file, not a
    decode. At playback the engine takes the file's tags when present and the measurement
    only when they are absent.
16. **The measurement reaches the engine on the source.** `PlaybackSource` gains a
    `replay_gain_fallback`, and `StreamingDecoder::open` merges it under the file's tags.
    So both shells, every engine path and every seek reopen pick it up with no new
    plumbing past "this source has a measurement". The queue entry carries the value from
    the library row to `loadTrack`/`queueTrack`.
17. **Track gain only.** A true album gain needs every track's gating blocks pooled into one
    measurement; album mode falls back to the measured track gain, as it already falls
    back to a tagged one. Server tracks and files added straight from the picker are not
    measured; they have no library row to keep the answer on.
18. **The web measures only with permission already granted.** A folder handle whose
    permission lapsed between sessions cannot be re-granted from a worker; the pass stops
    and resumes after the listener next opens a file there, which grants it.

## M2b -- done and user-confirmed (2026-11-29)

The user's listen, on both shells: "Web pass works. Desktop works. Sounds great." That
covers the web's measuring pass over a real folder and a mixed tagged/untagged queue
sitting at one level -- the two things below that needed a person.


A row with no ReplayGain tags is measured once, in the background, and Track mode levels it
like a tagged one. `replaygain::measure` is the whole measurement (probe, skip if tagged,
otherwise decode through `LoudnessMeter`); `Loudness` on `LibraryTrack` and
`StoredLoudness` on the web's row hold the answer (`tagged`, `measured`, `silent`,
`failed`), and `MeasuredSource` carries it into `StreamingDecoder`, where
`ReplayGainTags::or_measured` puts it under the file's own tags.

Natively the measurer is `src-tauri/src/measure.rs`: one thread, started at launch and
after a scan, holding the library lock only to pick a row and to record one, saving every
five seconds. On the web it is the library worker, given batches of eight files resolved
from folder handles whose permission is already granted (decision 18). The library panel
says "Measuring loudness: n of m" while it runs. `load_file`/`set_next` and the web
worker's `load`/`queue` messages take the row's measurement beside the path or bytes.

Verified: player-core's tests (an EBU Tech 3341 tone at -20dBFS measures +2.0dB with peak
0.1; silence is `silent`; a measurement reaches the decoder and never replaces a tag; a
row is picked once, kept across a rescan and reopening, stamped when measured even if its
row had no stamp, and measured again once the file changes); **12/12 at
`/replaygain.html`** (the four new: the reference tone at +1.99dB through wasm, a tagged
file not decoded, a measurement applied by the worklet at -6.00dB, and a file's own -3dB
tag winning over a -6dB measurement) and **13/13 at `/library.html`** (a measurement kept
across a rescan in IndexedDB). On the **desktop**, the measurer covered the user's real
library (10 rows, MP3 and FLAC, -2.6 to -5.6dB -- mastered material around -14 to
-12 LUFS), and the engine, driven through WebView2's debug port at zero volume, applied
0.00dB to an untagged file with no measurement, +2.00 and -6.00dB with one, -3.00dB to a
tagged file sent a -10dB measurement, and a real row's -3.69dB.

What needed a person: listening across a mixed library -- tagged and untagged tracks in one
queue should sit at one level -- and the web shell's measuring pass over a real folder,
which the automation cannot reach (`showDirectoryPicker` needs a gesture).

## M3 decisions -- crossfade

19. **Only the automatic hand-off fades.** A deliberate jump -- clicking a row, next,
    previous -- starts the chosen track at once, as it does now. A crossfade is how one
    track gives way to the next when nobody asked it to.
20. **Never across a continuous album.** Two consecutive tracks with the same non-empty
    album name hand off gapless whatever the setting, because a live album or a DJ mix
    that is crossfaded is a broken album. The artist is not compared: a DJ mix is a
    compilation with a different artist on every track, and is the album gapless
    matters to most. That is what "beside gapless rather than
    instead of it" means. The caller decides, since it has the metadata, and says so
    with the queued track (`set_next` against `set_next_gapless`).
21. **Mixed in the producer, in Rust, on both shells.** `player-core::crossfade` is the
    whole of it, and both producers call it: `decoder_loop` natively, `WasmDecoder` on the
    web. Nothing downstream changes -- the ring, the boundary records, the EQ, the tap and
    the output stage cannot tell a crossfade from music that happens to contain two songs.
    The meters measure the mix, which is what is being played.
22. **The tail grows; it is never collected.** The native ring is about 170ms, so a
    producer that stopped pushing to gather the outgoing track's last seconds would
    underrun. Instead each decoded block is split: at most half of it is held back, the
    rest goes to the ring, until the held tail reaches the fade length. The decoder then
    needs to run at twice real time for twice the fade length, which it does easily, and
    nothing depends on the container's stated duration -- a headerless VBR file fades like
    any other. A fade after a late seek, or out of a track shorter than twice the fade,
    is shorter: it is whatever was held. A tail that is not faded (nothing queued, a
    continuous album, the setting turned off) is pushed as it is, so it is still gapless,
    sample for sample.
23. **Equal power.** The outgoing track falls on a cosine and the incoming one rises on a
    sine. Two unrelated pieces of music add in power rather than amplitude, so this curve
    is the one whose level does not dip in the middle.
24. **The track changes when the fade begins.** The boundary sits at the tail's first
    sample, so the title, the position, the scrobble clock and the ReplayGain switch
    together. From there the output applies the incoming track's gain, and the producer
    scales the tail by the outgoing gain over the incoming one, so each track still fades
    at its own level. The ratio uses the setting in force at the hand-off.
25. **Off by default; 2 to 10 seconds.** Held by each engine like the EQ and ReplayGain,
    remembered in localStorage, one select beside "Level". An install that has always
    been gapless stays gapless until someone asks otherwise.

## M3 -- done and user-confirmed (2026-11-29)

The user's listen, on real music: "Works as it should."


`player-core::crossfade` is `Tail` (holds back at most half of each block until it
holds the fade's length), `Overlap` (mixes a taken tail into the next track's first
blocks on the equal-power curve, scaled by `tail_ratio`), and `frames_for`. Both
producers run it the same way -- adapted block, then the overlap, then the tail, then
the ring: `decoder_loop` natively, `WasmDecoder::refill` on the web. At the seam the
decoder fades when a track is queued, it may be faded into, and a length is set;
otherwise the tail is pushed as it is, then the seam proceeds as it always has. Natively
the decision and the take share one lock on the next-track slot; on the web the worker
makes the same decision and calls `crossfade_from` or `release_tail`. A seek clears
both. `Playback::set_next_gapless` and a `crossfade` flag on `set_next`,
`set_next_server_track` and the worker's `queue` carry decision 20; `playlist.ts`'s
`continuous` decides it from the album name. "Fade" (Off/2-10s) sits beside "Level".

Verified: 9 unit tests in `crossfade.rs` (a tail flushed unfaded is the input sample for
sample, half a block at most is held, the curve's power is constant, an overlap spans
blocks without restarting, an incoming track shorter than the fade still finishes it,
the ReplayGain ratio), **8/8 `cargo run -p player-core --example crossfade_smoke`** and
**8/8 at `/crossfade.html`**, agreeing figure for figure: the track changes at 3.99s of
a 6s track with a 2s fade, both tones at 0.362/0.337 halfway (equal power predicts
0.354), the level within 0.10-0.11dB from a second before the fade to past its end, a
seek inside the fade landing in the new track alone, a track queued gapless following at
5.99s with no trace of a fade, and off meaning off. `gapless_smoke` 11/11 and
`/gapless.html` all pass unchanged. The desktop commands, driven through WebView2's
debug port: 3.990s with a 2s fade, 5.990s queued gapless, 5.980s off.

What needed a person: listening to real music across a fade, and to an album's own tracks
staying gapless with a fade set.

## M4 decisions -- scrobbling to Last.fm and ListenBrainz

26. **Local files scrobble directly; server tracks stay with the server** (user decision,
    2026-11-29). Navidrome forwards its own plays to Last.fm and ListenBrainz when it is
    set up to, so a client that also sent them would count every server track twice.
    Phase 2's path for server tracks is untouched.
27. **The same rule and the same tracker.** `ScrobbleTracker` already decides "half the
    track or four minutes, never under thirty seconds, in time actually heard" for both
    shells; a second instance drives the services, keyed per playlist entry. A crossfade
    ends a play when its fade begins, which is when the track changes (decision 24).
28. **The protocols live in `player-core::listens`, IO-free; the transport does not** --
    ureq natively, `fetch` on the web, exactly as Subsonic is split (Phase 2 decision 2).
    No endpoint, JSON shape or signature is written in TypeScript.
29. **Every play is queued before it is sent.** The queue is persisted (the app data
    directory natively, IndexedDB on the web), flushed after each new play, at launch, on
    connecting, and every five minutes while anything is waiting, in batches of 100, and
    capped at 2,000 with the oldest dropped. A play made offline, or while a service is
    down, arrives later with its own start time rather than being lost. Only a refusal of
    the credentials stops the flushing, and says so.
30. **"Now playing" is best effort.** Sent once per play, never queued and never retried:
    a stale now-playing is worse than none.
31. **A play needs an artist and a title.** Both services require them. They come from the
    library row's tags (`PlaylistTrack.meta`); a file with neither, or picked straight
    from disk with no row, scrobbles nowhere.
32. **Credentials are stored only once accepted**, in the OS credential store natively and
    IndexedDB on the web, as Subsonic's are. ListenBrainz's is the listener's own user
    token, checked with `validate-token` before it is kept.
33. **Last.fm's application key is a build-time secret** (user decision, 2026-11-29): read
    from the build environment, set from GitHub Actions secrets for releases, never in
    the repository. A build without it simply does not offer Last.fm. Sign-in is the
    desktop flow on both shells -- `auth.getToken`, the listener approves in a browser,
    `auth.getSession` -- so neither shell needs a callback URL.

## M4a -- ListenBrainz, done and user-confirmed (2026-11-29)

The user's run against their own ListenBrainz account: it "works. Shows the 2 tracks I
listened to."


`player-core::listens` is the protocol: `Listen` (artist and title required, the play's
start time), `ListenQueue` (ordered, deduplicated, capped, serialised whole),
`ListenError` (`transport`/`credentials`/`http`/`malformed`, with `is_transient`), and
`listenbrainz.rs` (the `playing_now`/`single`/`import` bodies, the `Token` header, and
reading both endpoints' answers by status first). `listens/http.rs` is the native
transport. The desktop's `src-tauri/src/listens.rs` holds a second `ScrobbleTracker`, the
queue in `listens.json` beside the library and the token in the OS credential store,
and flushes one batch at a time on a background thread. The web's `WasmListens` holds
the same two pieces, and `listensWeb.ts` owns `fetch`, IndexedDB and the retry timer.
`App.tsx` sends each second of a *local* track to `listenTick`, beside the server tick it
already sent; "Listening history" sits under the server panel.

Verified: 13 unit tests in `listens/`, **5/5 `cargo test -p player-core --test
listenbrainz_http`** (the fake server now records the method, the `Authorization`
header and the body, which is what M4b's form posts need too), and **11/11 at
`/listens.html`** -- the 30-second threshold of a 60s track, the play's start time, a
seek earning nothing, an untagged file earning nothing, the queue surviving a reload,
and listensWeb.ts against a fake ListenBrainz in the page: the token in the header, a
play made offline kept and sent later with its own start time, a refused token stopping
the flush with the play kept. Against the **real** service, with a deliberately invalid
token and nothing of the user's: the browser passes ListenBrainz's CORS preflight on both
endpoints, both answers have exactly the shapes the parser reads, and the desktop's
`listenbrainz_connect` comes back "Token invalid." with nothing stored or queued.

What needed a person: a real ListenBrainz account -- connecting with its token, and a
local track appearing in its history at the right time.

## M4b -- Last.fm, done and user-confirmed (2026-11-29)

With the application key in place (`LASTFM_API_KEY` and `LASTFM_SHARED_SECRET`, the user's
names, in their environment and the repository secrets), the user signed in on the desktop
and: "Tracks played show up in last.fm."


The user's Last.fm API account is held up by Last.fm's email, so this was built and checked
without one; it switches on when `LASTFM_API_KEY` and `LASTFM_SHARED_SECRET` are set
(WORKFLOW.md, "Last.fm key"; `release.yml` passes the repository secrets of those names).

`listens/lastfm.rs` is the protocol: the signature (every parameter but `format`, sorted,
name then value, the secret, MD5), `auth.getToken` / the approval page / `auth.getSession`
(error 14 read as "not approved yet", not a failure), `track.updateNowPlaying` and
`track.scrobble` (indexed fields, 50 a batch), percent-encoding, and errors read by Last.fm's
code rather than the HTTP status (it answers 403 for most of them). `LastFmClient` in
`listens/http.rs` sends them. The services now have **one queue each** (`Queues`, which
reads M4a's single-queue file as ListenBrainz's), so one being down never holds the other
up, and a play is queued only for services with an account. The desktop opens the approval
page with `tauri-plugin-opener` (Rust side only; `open_service_page` allows only the two
services' hosts), which also fixed the ListenBrainz settings link, dead in a webview until
now. The web opens it in a tab claimed during the click.

**A finding from the desktop run that changed M4a too:** ListenBrainz intermittently
served the desktop client a "Verifying your browser" proof-of-work page in place of the
API. M4a read that as "malformed", which its flush treated as permanent -- so a submit
meeting one would have **dropped the plays**. Now any answer that is not the API's JSON is
transient whatever its status, and a batch is dropped only on a refusal in the service's
own words (`ListenError::refuses_the_plays`: a JSON 4xx or a non-retryable Last.fm code).
The desktop client also identifies itself as `LatentPlayer/<version>`, as MetaBrainz asks.

Verified without a key: 9 Last.fm unit tests (both signatures against MD5s computed
independently with Python's hashlib, one over UTF-8 artist names), **3/3 `cargo test -p
player-core --test lastfm_http`** (signed GETs for the auth calls, a signed form POST for
the writes with nothing in the query string, a revoked session and an outage), **17/17 at
`/listens.html`** (a stand-in key against fake ListenBrainz and Last.fm endpoints in the
page: sign-in waiting for approval, a play reaching both with Last.fm's as a signed form,
Last.fm down without holding up ListenBrainz, a refused session keeping its plays, a bot
check keeping the play), and against the real Last.fm with no key: CORS allows the GET and
the form POST from a browser, and the error shape is exactly what the parser reads. On the
desktop, the user's ListenBrainz account validated through the refactor, and Last.fm says
"Not available in this build".

What needed a person: an application key, then signing in on both shells and a local track
reaching their Last.fm profile.

## M5 decisions -- system tray and mini-player

34. **The tray is the media controls again.** Play/pause, next and previous send the same
    `media-control` event the media keys and the OS flyout send (M1 decision 3), so the
    frontend's one handler serves all three and no new playback path exists. The tooltip
    names the track, and the play/pause item's label follows the playing state, both fed
    by the now-playing calls M1 already makes every second. A left click shows or hides
    the window; the menu adds the mini-player, show/hide and Quit.
35. **Closing the window hides it to the tray** (user decision, 2026-11-29); the music keeps
    playing. Quit is in the tray menu and keeps the established order -- stop the
    visualizer's redraw thread, then exit. The visualizer window is left as the listener
    set it.
36. **The mini-player is a mode of the main window, not a second window.** The window
    drops its minimum size, shrinks to a strip and stays on top; expanding puts back the
    size and position it had. A second webview would be a second JavaScript context
    holding a copy of the queue and the now-playing state, kept in step by messages --
    the main window *is* the state, so it shrinks instead. Everything else stays mounted,
    hidden, so nothing restarts.
37. **The web's mini-player is Document Picture-in-Picture**: the same component rendered
    into an always-on-top window the browser provides, from the page's own state. Chromium
    only, so the button appears only where the API exists. There is no web tray; that limit
    is stated rather than imitated.
38. **What the strip holds:** cover, title and artist, previous / play-pause / next, a seek
    bar with the time, and a way back. No visualizer and no library: it is for
    listening while doing something else.

## M5 -- done and user-confirmed (2026-11-29)

- `src-tauri/src/tray.rs`: the tray (`tray-icon` feature), its menu, the tooltip and the
  play/pause label (decision 34), fed from `media.rs`'s `now_playing`/`media_playback`.
  Quit runs the same stop-then-exit closure the close button used to; if the OS offers no
  tray the close button still quits, since a hidden window with no way back is worse.
- `set_mini_player` in `lib.rs` (decision 36): saves position, size and maximised state,
  drops the 720x560 minimum, shrinks to 440x112 logical and pins on top; off restores all
  of it. `app/src/MiniPlayer.tsx` is the strip; `.app-mini` hides everything else while
  keeping it mounted. `controls.tsx`/`time.ts` hold the transport icons and `formatTime`
  both bars share.
- Web (decision 37): `openPictureInPicture` in `App.tsx` copies the page's stylesheets into
  the PiP window and portals the same component there; `pagehide` clears it.

Verified over the desktop webview's debug port: the header button shrinks the window to
440x112 with only the strip visible and nothing overflowing, and "Back to the full player"
restores 1280x820 exactly. The web button appears where `documentPictureInPicture` exists;
the automation browser blocks the window itself, as it does any popup. What needs a person:
the tray (menu, tooltip, left click), close-to-tray, the mini-player under real music, and
PiP in a real Chrome.

User-confirmed live (2026-11-29): "Tested desktop, tray, web. all works as it should."

## M6 decisions -- synced lyrics

39. **One `Lyrics` from every source, defined in `player-core::lyrics`.** Lines with a start
    time in seconds (offset applied) or none, plus `synced` and `instrumental`. LRC parsing,
    the server's structured lyrics and LRCLIB's answer all end there, on both shells, so a
    `.lrc` file cannot sync differently on the desktop than in a browser. The parser takes
    what files and tags actually hold: every timestamp precision, `[mm:ss:xx]`, several
    stamps per line, `[offset:]` (positive is sooner, as LRC and OpenSubsonic both define
    it), metadata tags skipped, enhanced word timings stripped, and plain text as the same
    function's untimed case -- a lyrics tag carries LRC as often as prose.
40. **The order sources are asked in is `app/src/lyrics.ts`, shared by both shells**,
    because it is a run of asynchronous lookups beside the UI that waits on them. The
    track's own first (a server track: its server; a local file: a `.lrc` beside it, then
    its lyrics tag); synced lyrics there are the answer; otherwise LRCLIB if turned on,
    whose synced lyrics beat the track's own plain ones; otherwise whatever plain lyrics
    turned up, the track's own first. One answer per track per session; failures are not
    kept.
41. **LRCLIB is opt-in** (user decision, 2026-11-29): a lookup sends the artist, title,
    album and length to lrclib.net, so nothing is sent until the listener ticks "Look up
    online" in the lyrics card. The client names itself as LRCLIB asks -- `User-Agent`
    natively, `Lrclib-Client` from a browser (which cannot set `User-Agent`; LRCLIB's CORS
    allows the header) -- and the homepage it gives is latentbeats.com.
42. **Server lyrics ask by id, then by name only when the server could not.**
    `getLyricsBySongId` (OpenSubsonic `songLyrics`) answers for the exact track with synced
    lines; a server without it answers in its own envelope, and only that -- never a
    transport failure or a refused login -- earns a `getLyrics` by artist and title
    (`subsonic::lyrics::falls_back`, the one rule both shells ask). The main words beat a
    translation, synced beats unsynced.
43. **A `.lrc` sidecar is matched on the file's stem whatever the case of its extension**,
    because `Song.LRC` is as common as `Song.lrc`. On the web it is read through the library
    folder's handle when its permission is still granted (never asked for: the lookup is not
    a click); a file picked on its own has no folder to look in. Files are decoded as UTF-8,
    UTF-16 with a byte-order mark, or Latin-1 rather than dropped.
44. **The card shows, it does not edit.** The playing track's lyrics in the side column, the
    sung line lit and kept centred in its own scroller (never the page's), the past dimmed,
    a click on a synced line seeking to it, and four seconds of the listener's own scrolling
    before it follows the song again. Where they came from is always said.

## M6 -- done and user-confirmed on the desktop (2026-11-29)

- `player-core`: `lyrics/mod.rs` (`Lyrics`, `parse_lrc`, `decode_text`), `lyrics/lrclib.rs`
  (URL and answer), `lyrics/http.rs` (the native transport), `subsonic/lyrics.rs` (both
  endpoints, the choice among structured lyrics, `falls_back`) and `HttpClient::lyrics`;
  `TrackTags::lyrics` from symphonia's `StandardTag::Lyrics` (USLT, Vorbis
  `LYRICS`/`UNSYNCEDLYRICS`, APE, MP4 `©lyr`).
- Desktop: `src-tauri/src/lyrics.rs` (`local_lyrics`, `lrclib_lyrics`) and
  `servers::server_lyrics`. Web: `parseLrc`/`decodeLyricsText`/`subsonicLyrics*`/`lrclib*`
  and `WasmTags.lyrics` in the wasm binding, `subsonicWeb.lyrics`, `library.sidecarBytes`.
- `lyrics.ts` (the order), `LyricsPanel.tsx` (the card).

Verified: 22 unit tests in `player-core` (USLT through the real tag reader among them),
**4/4** `cargo test -p player-core --test lyrics_http` (by id once; an old server asked again
by name; a refused login not asked twice; LRCLIB sent the signature and its 404/429 read),
the sidecar test in `src-tauri`, and **25/25** at `/lyrics.html` in a real browser, agreeing
with the native answers and driving the real lookup order against a fake LRCLIB. Live: the
desktop commands over the debug port (an uppercase `.LRC` sidecar, a USLT tag with its
names, and real LRCLIB returning 114 synced lines), real LRCLIB from the browser (the
`Lrclib-Client` preflight accepted), the card on the web following a tagged file and seeking
on a click, and the real Navidrome answering `getLyricsBySongId` without error -- though
none of the tracks tried has lyrics on that server, so a server track *with* lyrics is still
to see.

User-confirmed live on the desktop (2026-11-29): "the lyrics lookup work perfectly. The
tracks followed when clicking ahead in lyrics."

**A Phase 2 bug found on the way, and fixed.** That live look began with the app freezing
on the server panel's **Check** and having to be force-closed. Not lyrics: a deadlock in
`servers::reconnect_blocking` since Phase 2 M1 (`d56ecd2`). `if let Some(existing) =
shared.lock().unwrap().take() { .. }` keeps the guard alive for the whole block under
edition 2021, so a successful ping of the open connection reached `shared.lock()` again and
waited on itself -- and every later command that needs the server queued behind it,
`server_state` among them, which runs on the main thread. It only bites when Check finds the
connection *alive*, which is why connecting, reconnecting after a failure and every other
server call never showed it. The guard is now taken in a statement of its own;
`checking_a_live_connection_returns_rather_than_deadlocking` reproduces the hang (it times
out on the old line) and passes on the new one, and two Checks of the live Navidrome in a
row now return in 6ms.

## M7 decisions -- smart playlists

45. **Rules are evaluated by `app/src/smart.ts`, on both shells, beside `search`.** The rows
    are the same array on both shells already, so "which tracks does this rule match" has
    one implementation; the desktop's index stores a smart playlist's rules as written
    (`Playlist::rules`, opaque to Rust) and the web's IndexedDB likewise. A smart playlist
    is evaluated every time it is played, against freshly read rows, so it is always what
    the rules match *now*.
46. **The library records listening history, locally** (user decision, 2026-11-29): per
    row, the date it first appeared, a play count and the last play's start. A play is
    counted by a third `ScrobbleTracker` -- the same half-or-four-minutes rule, never under
    thirty seconds, in time actually heard -- held apart from the server's (server tracks
    only) and the listening services' (which need an account). Desktop:
    `plays::library_play_tick`, recording off the main thread because a scan holds the
    library's lock. Web: a second `WasmScrobbler` and `libraryStore.recordPlay`. History
    survives a rescan whatever happened to the file; a row from before M7 takes its file's
    modification time as the day it was added rather than reading as added today.
47. **Local library only** (user decision): Navidrome's own smart playlists already arrive
    as ordinary server playlists in the Playlists tab, and matching the whole server
    catalogue client-side would mean mirroring it.
48. **The rule set:** match all or any; text rules (artist, album, album artist, title,
    genre, format) that ignore case and accents, with "genre is" matching one genre of a
    list like `Rock; Pop`; number rules (year, length in minutes, plays) where a missing
    value matches nothing; date rules (last played, added) in or not in the last N days,
    "not in" including never, plus "never". Nine orders (random by Fisher-Yates, artist /
    album / track, album / track, title, year, most and least played, recently played and
    added) and a limit in tracks, minutes or hours -- a time limit fills without going over,
    skipping a track that would, and leaves out tracks of unknown length, which would
    otherwise all fit. Stored rules are read only as far as they make sense (`readRules`).
49. **The editor sits with the saved playlists** in the library panel: "New smart playlist"
    beside "Save queue as", a rule per line, and the number of tracks the rules match now
    (and their length) updated as they are edited. A smart playlist's row says "smart" and
    its live count, and has an Edit button.

## M7 -- done and user-confirmed (2026-11-29)

- `player-core::library`: `LibraryTrack::{added, plays, last_played}`, `Playlist::rules`,
  history carried through `scan`, `record_play`, and the pre-M7 backfill on open.
- Desktop: `src-tauri/src/plays.rs`. Web: `libraryStore` (the fields, the rescan merge,
  `recordPlay`), `library.playTick` (both shells' entry, called from App's one-second tick).
- `smart.ts` (the rules), `SmartPlaylistEditor.tsx`, `LibraryPanel.tsx` (create, edit,
  play).

Verified: two new unit tests in `library.rs` (history through a rescan of a changed file and
a reopen; a pre-M7 index backfilled), **26/26** at `/smart.html` in a real browser (every
field, operator, order and limit against known answers, then a play counted by the rule
through wasm landing on a row in this browser's IndexedDB and surviving a rescan), and on
the desktop over the debug port: a 20-second fixture correctly earning no play, a play
counted at the halfway point landing on its row, kept across a rescan, and a smart
playlist's rules round-tripping through the index. The editor drawn in the web build.

User-confirmed live (2026-11-29): "It's working. The play count went up for the tracks I
played."

## M8 decisions -- tag editing with MusicBrainz lookup

50. **Writing is lofty's, reading stays symphonia's.** `player-core::tagwrite` (lofty 0.25,
    MIT OR Apache-2.0) writes the format's main tag -- ID3v2 for MP3/AAC/WAV/AIFF, Vorbis
    comments for FLAC/Ogg, `ilst` for MP4 -- and its tests read every write back through
    `tags::read_tags`, the reader the whole app trusts. In memory (`apply` takes bytes and
    returns bytes), so the web shell runs the same writer in wasm. A change is three-way per
    field: absent leaves it, empty removes it, anything else sets it -- and absent is left
    *out* of the JSON, never `null`, which `/tags.html` caught being read as a value.
51. **Files are replaced whole, never half-written.** Natively: the new bytes go to a
    temporary file beside the original, synced, then renamed over it. On the web:
    `createWritable` writes a swap file that replaces the original only on `close`. Write
    permission is asked for on the web when Save is pressed (a folder added for reading was
    only granted that), as the first thing that click does.
52. **MusicBrainz is asked only when the listener presses the lookup button** -- it sends
    the artist, title and album to musicbrainz.org -- at most once a second (its limit, kept
    by both transports), named as it asks (`LatentPlayer/<version> ( https://latentbeats.com
    )` natively; a browser cannot set `User-Agent`). The requests, the three answer shapes,
    the matching and the tags it makes are `player-core::musicbrainz`, IO-free; the fixtures
    are trimmed real answers (MusicBrainz core data is CC0).
53. **Track and album** (user decision): one track is matched to a *recording* and one of
    its releases (no second request -- the search already says where it sits); a whole album
    -- the rows sharing the album and album artist -- to a *release*. Files are matched to a
    release's tracks by score: the same track and disc number (1.0), title likeness up to 1.0
    with punctuation ignored (a release spells it "Hyper‐Ballad" with U+2010), a length
    within three seconds (0.6); greedily, no track given twice, nothing under 0.6 trusted. A
    wrong number with the right title and length goes to the right track.
54. **Every change is seen before it is written.** The form shows the proposal with changed
    fields marked, a per-track table for an album, and how many files will be rewritten;
    nothing touches a file until Save. Genre is never proposed -- it is the listener's.
    MusicBrainz identifiers are written under Picard's names.
55. **Cover art is offered, off by default** (user decision): the release's front cover from
    the Cover Art Archive, shown in the review step and embedded as the front cover only when
    ticked. Natively the URL must be a Cover Art Archive address (`fetch_cover`), so the
    command cannot fetch arbitrary URLs; on the web the preview is fetched in CORS mode and
    shown as a blob, as server covers are, because of this app's COEP header.
56. **A WAV's own tags are now read, and written where they will be read.** symphonia 0.6.1's
    WAV reader collects a RIFF `INFO` list and then drops it, so a WAV tagged by *any* tool
    read as untagged; `tags.rs` now fills what symphonia left empty from lofty's reading of
    the `id3 ` chunk and `INFO` (cover included). Writing a WAV sets both, and moves metadata
    chunks ahead of `data` (byte for byte, audio untouched) because lofty appends after the
    audio and a reader that stops at `data` would never see it.

## M8 -- done and user-confirmed (2026-11-29)

- `player-core`: `tagwrite.rs` (the writer, `write_file`, the RIFF reordering),
  `musicbrainz/` (requests, answers, `match_files`, `changes_for_track`,
  `changes_for_recording`; `http.rs` the throttled native transport), `tags.rs` (WAV tags
  through lofty), `library.rs` (`path_of`, `reread` keeping history and loudness).
- Desktop: `src-tauri/src/tagging.rs` (`write_tags`, the library lock never held across a
  file write) and `musicbrainz.rs` (searches, release, proposals, `fetch_cover`). Web: the
  wasm bindings, `tagging.ts` (both shells' adapter; the web throttle and handle writes),
  `libraryStore.updateRows`.
- `TagEditor.tsx`, an edit button on local rows (`Rows.tsx`), wired in `LibraryPanel.tsx`.

Verified: 23 new unit tests (lofty writes of MP3, FLAC -- a hand-built one-frame stream with
real CRCs, since symphonia will not probe a FLAC with no audio -- and WAV read back through
symphonia; untouched fields kept, empty removing, covers replacing, a file on disk replaced
whole with nothing left beside it, a WAV's audio byte-identical; MusicBrainz URLs, all three
answer shapes, matching and tags against real answers), 641 tests in all, and **13/13** at
`/tags.html` in a real browser (the wasm writer, MusicBrainz through a fake service a second
apart, and the real `writeTags` rewriting a file in the origin's private file system and
re-reading its row with its history). Live: on the desktop over the debug port, a real
release search, release and proposal written to three scratch files with the cover embedded
and their rows re-read; in the web build, the editor matched a scratch album to the real
*Post*, previewed its cover, and wrote both files and their covers.

User-confirmed live (2026-11-29): tags saved and the MusicBrainz lookup matched the album,
on both shells. One bug, desktop only: **the cover preview stayed blank**. The desktop
webview serves the page with the same `Cross-Origin-Embedder-Policy: require-corp` as the
web build, and the Archive's redirect target (archive.org) sends no
`Cross-Origin-Resource-Policy`, so a plain `<img>` of the Archive's address is blocked
there too -- only the web path had wrapped it. `coverPreview` now fetches in CORS mode and
shows a blob URL on both shells (revoked when the release changes). Checked in the desktop
webview over the debug port: the plain `<img>` errors, the blob preview loads at 500x495.
Embedding was never affected (it is fetched in Rust).
