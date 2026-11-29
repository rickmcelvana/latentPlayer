// The transport's icons, shared by the now-playing bar and the mini-player
// (Phase 4 M5). `formatTime` is in time.ts.

/// The transport's glyphs, drawn rather than typed: the Unicode media symbols
/// render as colour emoji on some systems whatever variation selector follows.
export function TransportIcon({ kind }: { kind: "prev" | "play" | "pause" | "next" | "expand" }) {
  const shapes = {
    prev: <path d="M6 5h2v14H6zM20 5v14L9 12z" />,
    play: <path d="M8 5v14l11-7z" />,
    pause: <path d="M7 5h4v14H7zM13 5h4v14h-4z" />,
    next: <path d="M16 5h2v14h-2zM4 5v14l11-7z" />,
    expand: <path d="M4 4h7v2H7.4l4.3 4.3-1.4 1.4L6 7.4V11H4zM20 20h-7v-2h3.6l-4.3-4.3 1.4-1.4 4.3 4.3V13h2z" />,
  };
  return (
    <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor" aria-hidden="true">
      {shapes[kind]}
    </svg>
  );
}
