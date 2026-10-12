import { useEffect, useState, type ReactNode } from "react";

const NARROW = "(max-width: 800px)";

function useNarrow(): boolean {
  const [narrow, setNarrow] = useState(() => matchMedia(NARROW).matches);
  useEffect(() => {
    const media = matchMedia(NARROW);
    const update = () => setNarrow(media.matches);
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);
  return narrow;
}

/**
 * A view's filters and options. On wide screens they're a column beside the graph; on narrow ones they
 * fold into a "Filters" disclosure above it, closed to start with, so the graph isn't pushed off screen.
 */
export default function MapControls({ label, summary = "Filters and options", children }: { label: string; summary?: string; children: ReactNode }) {
  const narrow = useNarrow();
  const [open, setOpen] = useState(false);
  if (!narrow) return <aside className="map-controls" aria-label={label}>{children}</aside>;
  return (
    <aside className="map-controls map-controls-narrow" aria-label={label}>
      <details open={open} onToggle={(e) => setOpen((e.target as HTMLDetailsElement).open)}>
        <summary>{summary}</summary>
        <div className="map-controls-body">{children}</div>
      </details>
    </aside>
  );
}
