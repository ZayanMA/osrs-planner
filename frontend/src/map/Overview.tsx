import { hierarchy, treemap, treemapSquarify, type HierarchyRectangularNode } from "d3-hierarchy";
import { useEffect, useMemo, useRef, useState } from "react";
import { api, type EdgeKind, type GraphEdge, type GraphNode, type WikiMap } from "../api";
import { EDGE_STYLES, groupOf } from "./palette";

interface Folder {
  name: string;
  path: string;
  pages: number;
  children: Folder[];
}

/** Folder paths ("items/equipment/head") as a tree, with each folder's own pages as a leaf beside its subfolders. */
function folderTree(folders: WikiMap["folders"]): Folder {
  const root: Folder = { name: "Wiki", path: "", pages: 0, children: [] };
  for (const { folder, pages } of folders) {
    let at = root;
    const parts = folder.split("/");
    parts.forEach((part, i) => {
      const path = parts.slice(0, i + 1).join("/");
      let child = at.children.find((c) => c.path === path);
      if (!child) {
        child = { name: part, path, pages: 0, children: [] };
        at.children.push(child);
      }
      at = child;
    });
    at.pages += pages;
  }
  return root;
}

const total = (f: Folder): number => f.pages + f.children.reduce((n, c) => n + total(c), 0);

function useWidth<T extends HTMLElement>() {
  const ref = useRef<T>(null);
  const [width, setWidth] = useState(600);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(([e]) => setWidth(Math.floor(e.contentRect.width)));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, width] as const;
}

/** Smallest tile that fits a name and a count; folders that would come out smaller share one "smaller folders" tile. */
const MIN_TILE_AREA = 72 * 40;
/** The "smaller folders" tile's path, so it can't clash with a real folder's. */
const SMALL = "\u0000small";
const labelled = (l: { x0: number; x1: number; y0: number; y1: number }) => l.x1 - l.x0 > 44 && l.y1 - l.y0 > 28;

function Treemap({ root, onOpen }: { root: Folder; onOpen: (f: Folder) => void }) {
  const [ref, width] = useWidth<HTMLDivElement>();
  const listRef = useRef<HTMLUListElement>(null);
  const height = Math.max(260, Math.min(440, width * 0.6));
  const { layout, small } = useMemo(() => {
    // One level at a time: the folder's subfolders, plus its own pages as one tile.
    let kids: Folder[] = [...root.children];
    if (root.pages && root.children.length) kids.push({ name: `${root.name} (other)`, path: root.path, pages: root.pages, children: [] });
    if (!kids.length) kids.push(root);
    // Folders too small to label are listed under the map instead, behind one tile for all of them.
    const sum = kids.reduce((n, k) => n + total(k), 0);
    const tooSmall = kids.filter((k) => (total(k) / sum) * width * height < MIN_TILE_AREA).sort((a, b) => total(b) - total(a));
    let small: Folder[] = [];
    if (tooSmall.length > 1) {
      small = tooSmall;
      kids = kids.filter((k) => !tooSmall.includes(k));
      kids.push({ name: `${small.length} smaller folders`, path: SMALL, pages: small.reduce((n, k) => n + total(k), 0), children: [] });
    }
    const h = hierarchy<Folder>({ ...root, children: kids }, (d) => (d.children === kids ? kids : undefined))
      .sum((d) => (d.children === kids ? 0 : total(d)))
      .sort((a, b) => (b.value ?? 0) - (a.value ?? 0));
    const layout = treemap<Folder>().tile(treemapSquarify).size([width, height]).paddingInner(2).round(true)(h).leaves() as HierarchyRectangularNode<Folder>[];
    // A tile can still come out too thin for its name; list those as well.
    const unlabelled = layout.filter((l) => !labelled(l) && l.data.path !== SMALL).map((l) => l.data);
    return { layout, small: [...small, ...unlabelled] };
  }, [root, width, height]);

  return (
    <>
      <div className="treemap" ref={ref} style={{ height }}>
        {layout.map((leaf) => {
          const f = leaf.data;
          const w = leaf.x1 - leaf.x0;
          const h = leaf.y1 - leaf.y0;
          const pages = total(f);
          const isSmall = f.path === SMALL;
          const drill = f.children.length > 0 && f.path !== root.path;
          return (
            <button
              key={`${f.path}|${f.name}`}
              className={`tile${isSmall ? " map-tile-small" : ""}`}
              data-group={isSmall ? undefined : groupOf(f.path || f.name).id}
              style={{ left: leaf.x0, top: leaf.y0, width: w, height: h }}
              title={isSmall ? `${f.name}: listed below the map` : `${f.path || f.name}: ${pages.toLocaleString()} pages${drill ? " (click to open)" : ""}`}
              aria-label={isSmall ? `${f.name}, listed below` : `${f.path || f.name}, ${pages.toLocaleString()} pages`}
              onClick={() => (isSmall ? listRef.current?.querySelector("button")?.focus() : onOpen(f))}
            >
              {labelled(leaf) && (
                <>
                  <span className="tile-name">{f.name}{drill ? " ›" : ""}</span>
                  {h > 40 && <span className="tile-count">{pages.toLocaleString()}</span>}
                </>
              )}
            </button>
          );
        })}
      </div>
      {small.length > 0 && (
        <div className="map-small-folders">
          <span className="muted small">Smaller folders here:</span>
          <ul ref={listRef}>
            {small.map((f) => (
              <li key={`${f.path}|${f.name}`}>
                <button className="link-button" onClick={() => onOpen(f)}>{f.name}</button>
                <small className="muted"> {total(f).toLocaleString()}</small>
              </li>
            ))}
          </ul>
        </div>
      )}
    </>
  );
}

const MATRIX_KINDS: { id: string; label: string; kinds: EdgeKind[] }[] = [
  { id: "typed", label: "Requirements & locations", kinds: ["requires", "alternative", "location"] },
  { id: "drops", label: "Drops", kinds: ["drops"] },
  { id: "mentions", label: "Wiki links", kinds: ["mentions"] },
];

/** How often pages in one top-level folder link to pages in another: rows link to columns. */
function Matrix({ map, onPick, onExplore }: { map: WikiMap; onPick: (folder: string) => void; onExplore: (title: string) => void }) {
  const [mode, setMode] = useState(MATRIX_KINDS[0]);
  const [hover, setHover] = useState<string | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  const [examples, setExamples] = useState<GraphEdge[] | "loading" | { error: string } | null>(null);

  // A clicked cell lists a sample of its links, each end a way into Explore.
  useEffect(() => {
    if (!picked) return setExamples(null);
    let stale = false;
    const [from, to] = picked.split("|");
    setExamples("loading");
    api.linksBetween(from, to, mode.kinds, 12)
      .then((links) => !stale && setExamples(links))
      .catch((err) => !stale && setExamples({ error: err instanceof Error ? err.message : String(err) }));
    return () => {
      stale = true;
    };
  }, [picked, mode]);
  const folders = useMemo(() => {
    const totals = new Map<string, number>();
    for (const f of map.folders) {
      const top = f.folder.split("/")[0];
      totals.set(top, (totals.get(top) ?? 0) + f.pages);
    }
    return [...totals].sort((a, b) => b[1] - a[1]).map(([f]) => f);
  }, [map]);
  const counts = useMemo(() => {
    const out = new Map<string, Map<EdgeKind, number>>();
    for (const c of map.connections) {
      if (!mode.kinds.includes(c.kind)) continue;
      const key = `${c.source}|${c.target}`;
      if (!out.has(key)) out.set(key, new Map());
      out.get(key)!.set(c.kind, (out.get(key)!.get(c.kind) ?? 0) + c.count);
    }
    return out;
  }, [map, mode]);
  const sum = (m?: Map<EdgeKind, number>) => [...(m?.values() ?? [])].reduce((a, b) => a + b, 0);
  const max = Math.max(1, ...[...counts.values()].map(sum));
  // Log scale: a few pairs (items → items) dwarf the rest. Nine steps of the sequential ramp, 0 left blank.
  const step = (n: number) => (n ? 1 + Math.min(8, Math.floor((Math.log10(n) / Math.log10(max)) * 8)) : 0);

  return (
    <div className="matrix-block">
      <div className="matrix-head">
        <h3>How topics link to each other</h3>
        <div className="presets" role="group" aria-label="Kind of link">
          {MATRIX_KINDS.map((k) => (
            <button key={k.id} className={`chip${k.id === mode.id ? " on" : ""}`} aria-pressed={k.id === mode.id} onClick={() => setMode(k)}>{k.label}</button>
          ))}
        </div>
      </div>
      <div className="matrix-scroll">
        <table className="matrix">
          <thead>
            <tr>
              <th scope="col"><span className="sr-only">From \ to</span></th>
              {folders.map((f) => <th key={f} scope="col"><span className="col-label">{f}</span></th>)}
            </tr>
          </thead>
          <tbody>
            {folders.map((from) => (
              <tr key={from}>
                <th scope="row"><button className="link-button" onClick={() => onPick(from)}>{from}</button></th>
                {folders.map((to) => {
                  const m = counts.get(`${from}|${to}`);
                  const n = sum(m);
                  const detail = m ? [...m].map(([k, v]) => countText(k, v)).join(", ") : "none";
                  const key = `${from}|${to}`;
                  return (
                    <td
                      key={to}
                      className={`heat heat-${step(n)}${hover === key || picked === key ? " hot" : ""}${step(n) >= 6 ? " map-heat-strong" : ""}`}
                      title={`${from} → ${to}: ${detail}`}
                      onMouseEnter={() => setHover(key)}
                      onMouseLeave={() => setHover(null)}
                    >
                      {n > 0 ? (
                        <button className="map-heat-button" aria-pressed={picked === key} aria-label={`${from} to ${to}: ${detail}. Show examples`} onClick={() => setPicked(picked === key ? null : key)}>
                          {short(n)}
                        </button>
                      ) : <span className="sr-only">none</span>}
                    </td>
                  );
                })}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <p className="muted small matrix-caption">
        {hover ? describe(hover) : "Rows link to columns, with the number of links in each cell; darker means more (log scale). Click a cell for examples."}
      </p>
      {picked && (
        <div className="map-pair" aria-live="polite">
          <div className="map-pair-head">
            <strong>{describe(picked)}</strong>
            <button className="chip" onClick={() => setPicked(null)} aria-label="Close examples">Close</button>
          </div>
          {examples === "loading" || examples === null ? <p className="muted small">Finding examples…</p>
            : "error" in examples ? <p className="error small">{examples.error}</p>
            : examples.length === 0 ? <p className="muted small">No examples found.</p> : (
              <>
                <p className="muted small">A random sample. Click a page to explore it.</p>
                <ul>
                  {examples.map((e) => (
                    <li key={`${e.kind}|${e.source}|${e.target}`}>
                      <button className="link-button" onClick={() => onExplore(e.source)}>{e.source}</button>
                      <span className="muted"> {EDGE_STYLES[e.kind].out.toLowerCase()} </span>
                      <button className="link-button" onClick={() => onExplore(e.target)}>{e.target}</button>
                    </li>
                  ))}
                </ul>
              </>
            )}
        </div>
      )}
    </div>
  );

  function describe(key: string) {
    const [from, to] = key.split("|");
    const m = counts.get(key);
    return `${from} → ${to}: ${m ? [...m].map(([k, v]) => countText(k, v)).join(", ") : "no links"}`;
  }
}

/** "3,494 location links", "12 wiki links". */
const countText = (k: EdgeKind, v: number) => `${v.toLocaleString()} ${k === "mentions" ? "wiki" : EDGE_STYLES[k].label.toLowerCase()} link${v === 1 ? "" : "s"}`;

/** A count short enough for a 26px cell: 7, 120, 4.3k, 12k. */
function short(n: number): string {
  if (n < 1000) return String(n);
  if (n < 10_000) return `${(n / 1000).toFixed(1).replace(/\.0$/, "")}k`;
  return `${Math.round(n / 1000)}k`;
}

/**
 * The counts are normally built when the app starts or a sync finishes, so this is rarely seen; when it
 * is (straight after a restart on a new copy), say what's happening and how long it's been.
 */
function LoadingOverview() {
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => setSeconds((s) => s + 1), 1000);
    return () => clearInterval(timer);
  }, []);
  return (
    <div className="map-message" role="status">
      <p className="muted">Counting the pages and links in your wiki copy{seconds ? ` (${seconds}s)` : ""}…</p>
      {seconds >= 1 && <progress className="map-progress" aria-label="Counting pages and links" />}
      {seconds >= 2 && <p className="muted small">This runs once per sync and is saved, usually before you open the map. It takes about five seconds.</p>}
    </div>
  );
}

interface Props {
  onExplore: (title: string) => void;
}

export default function Overview({ onExplore }: Props) {
  const [map, setMap] = useState<WikiMap | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [path, setPath] = useState("");
  const [hubs, setHubs] = useState<(GraphNode & { inbound: number })[] | null>(null);

  useEffect(() => {
    api.wikiMap().then(setMap).catch((err) => setError(err instanceof Error ? err.message : String(err)));
  }, []);

  useEffect(() => {
    let stale = false;
    setHubs(null);
    api.hubs(path, 40).then((h) => !stale && setHubs(h)).catch(() => !stale && setHubs([]));
    return () => {
      stale = true;
    };
  }, [path]);

  const tree = useMemo(() => (map ? folderTree(map.folders) : null), [map]);
  const here = useMemo(() => {
    if (!tree) return null;
    let at = tree;
    for (const part of path ? path.split("/") : []) at = at.children.find((c) => c.name === part) ?? at;
    return at;
  }, [tree, path]);

  if (error) return <p className="error map-message">{error}</p>;
  if (!map || !tree || !here) return <LoadingOverview />;

  const crumbs = path ? path.split("/") : [];
  const pageCount = total(tree);
  const linkCount = map.connections.reduce((n, c) => n + c.count, 0);

  return (
    <div className="overview">
      <section className="overview-main">
        <p className="overview-lede">
          Your local copy has <strong>{pageCount.toLocaleString()} pages</strong> in {map.folders.length} folders, joined by{" "}
          <strong>{linkCount.toLocaleString()} links</strong>. Too many to draw at once, so start from a topic or a page.
        </p>
        <nav className="crumbs" aria-label="Folder">
          <button className="link-button" onClick={() => setPath("")}>All pages</button>
          {crumbs.map((c, i) => (
            <span key={i}> › <button className="link-button" onClick={() => setPath(crumbs.slice(0, i + 1).join("/"))}>{c}</button></span>
          ))}
          <span className="muted"> · {total(here).toLocaleString()} pages</span>
        </nav>
        <Treemap root={here} onOpen={(f) => setPath(f.path)} />
        <Matrix map={map} onPick={setPath} onExplore={onExplore} />
      </section>
      <aside className="overview-hubs" aria-label="Most linked pages">
        <h3>Most linked-to {path ? `in ${path}` : "pages"}</h3>
        {!hubs ? <p className="muted">Loading…</p> : (
          <ol>
            {hubs.map((h) => (
              <li key={h.id}>
                <button className="link-button" onClick={() => onExplore(h.id)} title={h.summary ?? undefined}>{h.id}</button>
                <small> {h.inbound.toLocaleString()}</small>
              </li>
            ))}
          </ol>
        )}
        <p className="muted small">Click one to explore its connections.</p>
      </aside>
    </div>
  );
}
