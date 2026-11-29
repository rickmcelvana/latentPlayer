// The shape of `player_core::lyrics::Lyrics` as it crosses into TypeScript on
// either shell (Phase 4 M6). Kept apart from lyrics.ts so the transports can
// name it without importing the lookup logic.

export interface LyricLine {
  /// Seconds from the start of the track, offset applied; null when unsynced.
  start: number | null;
  /// Empty for a deliberate gap.
  text: string;
}

export interface Lyrics {
  synced: boolean;
  instrumental: boolean;
  lines: LyricLine[];
}
