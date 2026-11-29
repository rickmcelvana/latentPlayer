// Time as the transport shows it (Phase 4 M5: shared by the now-playing bar and
// the mini-player).

/// mm:ss. Negative/NaN durations collapse to 0:00 rather than rendering
/// "NaN:NaN" while nothing is loaded.
export function formatTime(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) seconds = 0;
  const total = Math.floor(seconds);
  const mins = Math.floor(total / 60);
  const secs = total % 60;
  return `${mins}:${secs.toString().padStart(2, "0")}`;
}
