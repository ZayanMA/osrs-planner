import { hierarchy, treemap, treemapSquarify, type HierarchyRectangularNode } from "d3-hierarchy";
import { useEffect, useMemo, useRef, useState } from "react";
import { api, type EdgeKind, type GraphNode, type WikiMap } from "../api";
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

function Treemap({ root, onOpen }: { root: Folder; onOpen: (f: Folder) => void }) {
  const [ref, width] = useWidth<HTMLDivElement>();
  const height = Math.max(260, Math.min(440, width * 0.6));
  const layout = useMemo(() => {
    // One level at a time: the folder's subfolders, plus its own pages as one tile.
    const kids: Folder[] = [...root.children];
    if (root.pages && root.children.length) kids.push({ name: `${root.name} (other)`, path: root.path, pages: root.pages, children: [] });
    if (!kids.length) kids.push(root);
    const h = hierarchy<Folder>({ ...root, children: kids }, (d) => (d.children === kids ? kids : undefined))
      .sum((d) => (d.children === kids ? 0 : total(d)))
      .sort((a, b) => (b.value ?? 0) - (a.value ?? 0));
    return treemap<Folder>().tile(treemapSquarify).size([width, height]).paddingInner(2).round(true)(h).leaves() as HierarchyRectangularNode<Folder>[];
  }, [root, width, height]);

  return (
    <div className="treemap" ref={ref} style={{ height }}>
      {layout.map((leaf) => {
        const f = leaf.data;
        const w = leaf.x1 - leaf.x0;
        const h = leaf.y1 - leaf.y0;
        const pages = total(f);
        const drill = f.children.length > 0 && f.path !== root.path;
        return (
          <button
            key={`${f.path}|${f.name}`}
            className="tile"
            data-group={groupOf(f.path || f.name).id}
            style={{ left: leaf.x0, top: leaf.y0, width: w, height: h }}
            title={`${f.path || f.name}: ${pages.toLocaleString()} pages${drill ? " (click to open)" : ""}`}
            onClick={() => onOpen(f)}
          >
            {w > 56 && h > 30 && (
              <>
                <span className="tile-name">{f.name}{drill ? " ›" : ""}</span>
                {h > 46 && <span className="tile-count">{pages.toLocaleString()}</span>}
              </>
            )}
          </button>
        );
      })}
    </div>
  );
}

const MATRIX_KINDS: { id: string; label: string; kinds: EdgeKind[] }[] = [
  { id: "typed", label: "Requirements & locations", kinds: ["requires", "alternative", "location"] },
  { id: "drops", label: "Drops", kinds: ["drops"] },
  { id: "mentions", label: "Wiki links", kinds: ["mentions"] },
];

/** How often pages in one top-level folder link to pages in another: rows link to columns. */
function Matrix({ map, onPick }: { map: WikiMap; onPick: (folder: string) => void }) {
  const [mode, setMode] = useState(MATRIX_KINDS[0]);
  const [hover, setHover] = useState<string | null>(null);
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
                  const detail = m ? [...m].map(([k, v]) => `${v.toLocaleString()} ${EDGE_STYLES[k].label.toLowerCase()}`).join(", ") : "none";
                  return (
                    <td
                      key={to}
                      className={`heat heat-${step(n)}${hover === `${from}|${to}` ? " hot" : ""}`}
                      title={`${from} → ${to}: ${detail}`}
                      onMouseEnter={() => setHover(`${from}|${to}`)}
                      onMouseLeave={() => setHover(null)}
                    >
                      <span className="sr-only">{n}</span>
                    </td>
                  );
                })}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <p className="muted small matrix-caption">
        {hover ? (() => {
          const [from, to] = hover.split("|");
          const m = counts.get(hover);
          return <>{from} → {to}: {m ? [...m].map(([k, v]) => `${v.toLocaleString()} ${EDGE_STYLES[k].label.toLowerCase()}`).join(", ") : "no links"}</>;
        })() : "Rows link to columns; darker means more links (log scale). Hover a cell for the count."}
      </p>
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
  if (!map || !tree || !here) return <p className="muted map-message">Counting pages and links… (the first time after a sync takes a few seconds)</p>;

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
        <Matrix map={map} onPick={setPath} />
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
