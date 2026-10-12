import { forceX, forceY } from "d3-force";
import { lazy, Suspense, useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import ForceGraph2D, { type ForceGraphMethods, type NodeObject } from "react-force-graph-2d";
import type { EdgeKind, GraphEdge, GraphNode } from "../api";
import { EDGE_STYLES, edgeColor, groupOf, useColors, withAlpha, type Colors } from "./palette";

// three.js is big; only load it if someone asks for 3D.
const ForceGraph3D = lazy(() => import("react-force-graph-3d"));

type Node = NodeObject<GraphNode & { degree: number }>;
type Link = { source: string | Node; target: string | Node; kind: EdgeKind; label?: string };
type Point = { x: number; y: number };
/** Whether every label on screen fits: some hidden to avoid overlaps, some cut short, or all whole. */
type LabelState = "hidden" | "shortened" | "all";

export interface CanvasProps {
  nodes: GraphNode[];
  edges: GraphEdge[];
  focus: string | null;
  selected: string | null;
  onSelect: (id: string | null) => void;
  /** Double-click, or Enter on the keyboard: e.g. add a node's neighbours. Click only selects. */
  onActivate?: (id: string) => void;
  /** What onActivate does, for the keyboard hint, e.g. "add its neighbours". */
  activateLabel?: string;
  /** Fill for a node; defaults to its folder group's colour. */
  colorOf?: (node: GraphNode, colors: Colors) => string;
  /** A short mark drawn before the label, e.g. a quest's status. */
  badgeOf?: (node: GraphNode) => string;
  /** Faded nodes stay on screen but recede, e.g. quests already done. */
  fadedOf?: (node: GraphNode) => boolean;
  /** Higher numbers get their labels drawn first when there isn't room for every label. */
  priorityOf?: (node: GraphNode) => number;
  /** A collapsed group of pages ("+N items") rather than a page: drawn as a ring with its count. */
  clusterOf?: (node: GraphNode) => { count: number; label: string } | undefined;
  /** Fixed positions, e.g. a laid-out tree; otherwise the graph is laid out by force. */
  positions?: Map<string, Point>;
  /** Widest a label may be, in graph units (e.g. a tree's column gap); longer names are cut with an ellipsis. */
  labelWidth?: number;
  /** Edges point the way a tree reads (left to right), so labels go to the right of each node. */
  dag?: boolean;
  threeD?: boolean;
  /** Changes when the graph should be re-fitted to the view: a new focus or preset, not an expansion. */
  fitKey: string;
}

const idOf = (end: string | Node) => (typeof end === "string" ? end : (end.id as string));

const escapeHtml = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);

function tooltip(n: GraphNode, name: string): string {
  const summary = n.summary ? `<div class="graph-tip-summary">${escapeHtml(n.summary.length > 220 ? `${n.summary.slice(0, 220)}…` : n.summary)}</div>` : "";
  return `<div class="graph-tip"><strong>${escapeHtml(name)}</strong><div class="graph-tip-folder">${escapeHtml(n.folder)}</div>${summary}</div>`;
}

const DIRECTIONS: Record<string, Point> = { ArrowRight: { x: 1, y: 0 }, ArrowLeft: { x: -1, y: 0 }, ArrowDown: { x: 0, y: 1 }, ArrowUp: { x: 0, y: -1 } };

/** The node nearest from `from` in a direction, within a 45° cone either side; null if there's none that way. */
function nearestToward(from: Node, dir: Point, candidates: Node[]): Node | null {
  let best: Node | null = null;
  let bestScore = Infinity;
  for (const n of candidates) {
    if (n === from || n.x === undefined || n.y === undefined) continue;
    const dx = n.x - from.x!;
    const dy = n.y - from.y!;
    const along = dx * dir.x + dy * dir.y;
    const across = Math.abs(dx * dir.y - dy * dir.x);
    if (along <= 0 || across > along) continue;
    // Straight ahead beats off to the side.
    const score = along + across * 2;
    if (score < bestScore) {
      bestScore = score;
      best = n;
    }
  }
  return best;
}

/** Explains what a node's size means; size is drawn from links in the graph on screen, not on the wiki as a whole. */
export function SizeLegend({ what = "page" }: { what?: string }) {
  return (
    <div className="map-size-legend">
      <span className="map-size-dots" aria-hidden>
        <i style={{ width: 6, height: 6 }} />
        <i style={{ width: 10, height: 10 }} />
        <i style={{ width: 16, height: 16 }} />
      </span>
      <span>Bigger dot: more links to the other {what}s on screen.</span>
    </div>
  );
}

export default function GraphCanvas(props: CanvasProps) {
  const { nodes, edges, focus, selected, onSelect, onActivate, activateLabel, colorOf, badgeOf, fadedOf, priorityOf, clusterOf: clusterInfo, positions, labelWidth, dag, threeD, fitKey } = props;
  const colors = useColors();
  const box = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ width: 600, height: 500 });
  const fg = useRef<ForceGraphMethods<Node, Link> | undefined>(undefined);
  const fg3 = useRef<{ zoomToFit: (ms?: number, padding?: number) => void } | undefined>(undefined);
  const [hover, setHover] = useState<string | null>(null);
  const [labelState, setLabelState] = useState<LabelState>("all");
  const labelStateRef = useRef<LabelState>("all");
  const [focused, setFocused] = useState(false);
  const fitPending = useRef(true);
  const lastClick = useRef<{ id: string; at: number } | null>(null);
  // Node objects are kept between updates so expanding a node doesn't move everything else.
  const store = useRef(new Map<string, Node>());

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const ro = new ResizeObserver(([entry]) => setSize({ width: Math.floor(entry.contentRect.width), height: Math.floor(entry.contentRect.height) }));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    fitPending.current = true;
  }, [fitKey, threeD]);

  const data = useMemo(() => {
    const degree = new Map<string, number>();
    for (const e of edges) for (const end of [e.source, e.target]) degree.set(end, (degree.get(end) ?? 0) + 1);
    const keep = new Set(nodes.map((n) => n.id));
    for (const id of store.current.keys()) if (!keep.has(id)) store.current.delete(id);
    const graphNodes = nodes.map((n) => {
      const existing = store.current.get(n.id);
      const node = Object.assign(existing ?? {}, n, { degree: degree.get(n.id) ?? 0 }) as Node;
      // A laid-out tree is pinned in place in 2D; in 3D it's left to the library's own tree layout.
      const at = !threeD ? positions?.get(n.id) : undefined;
      if (at) {
        node.x = node.fx = at.x;
        node.y = node.fy = at.y;
      } else {
        delete node.fx;
        delete node.fy;
      }
      store.current.set(n.id, node);
      return node;
    });
    const links: Link[] = edges.map((e) => ({ source: e.source, target: e.target, kind: e.kind, label: e.label }));
    return { nodes: graphNodes, links };
  }, [nodes, edges, positions, threeD]);

  const neighbours = useMemo(() => {
    const out = new Map<string, Set<string>>();
    for (const e of edges) {
      if (!out.has(e.source)) out.set(e.source, new Set());
      if (!out.has(e.target)) out.set(e.target, new Set());
      out.get(e.source)!.add(e.target);
      out.get(e.target)!.add(e.source);
    }
    return out;
  }, [edges]);

  // The layout is mostly worked out before the first frame (warmupTicks), so it can be fitted straight away;
  // onEngineStop fits it again once it has settled, unless someone has zoomed, panned or clicked it by then.
  useEffect(() => {
    if (!data.nodes.length || !fitPending.current) return;
    // A moment's wait, so the canvas has taken its measured size before fitting to it.
    const timer = setTimeout(() => fitPending.current && fit(0), threeD ? 300 : 30);
    return () => clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [data, fitKey, threeD, size.width, size.height]);

  // Layout forces, tuned to the graph's size and whether it's a tree.
  useEffect(() => {
    const g = fg.current;
    if (!g || threeD) return;
    const base = dag ? (nodes.length > 80 ? -70 : -160) : nodes.length > 300 ? -45 : -90;
    // Groups and the focus push harder, so a group linked to the same pages as the focus doesn't sit on top of it.
    g.d3Force("charge")?.strength?.(((n: Node) => (n.id === focus || clusterInfo?.(n) ? base * 8 : base)) as never);
    // A gentle pull to the middle, or pages with no links on screen (a quest needing nothing) drift off and the fit zooms out to nothing.
    g.d3Force("y", positions ? null : (forceY(0).strength(dag ? 0.1 : 0.03) as never));
    g.d3Force("x", dag || positions ? null : (forceX(0).strength(0.03) as never));
    g.d3ReheatSimulation();
    (g.d3Force("link") as unknown as { distance?: (d: number) => void } | undefined)?.distance?.(dag ? 30 : nodes.length > 300 ? 30 : 45);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [nodes, dag, threeD, positions, focus]);

  // The focus starts selected; only dim the rest once something else is picked or hovered.
  const active = hover ?? (selected !== focus ? selected : null);
  const lit = active ? new Set([active, ...(neighbours.get(active) ?? [])]) : null;
  const clusterOf = (n: GraphNode) => clusterInfo?.(n);
  const radius = (n: Node) => {
    const c = clusterOf(n);
    if (c !== undefined) return Math.min(6 + Math.sqrt(c.count) * 0.9, 16);
    return n.id === focus ? 9 : Math.min(3 + Math.sqrt(n.degree) * 1.2, 12);
  };
  const fill = (n: Node) => (colorOf ? colorOf(n, colors) : colors.series[groupOf(n.folder).id]);
  const labelOf = (n: Node) => {
    const c = clusterOf(n);
    return c !== undefined ? c.label : `${badgeOf ? `${badgeOf(n)} ` : ""}${n.id}`;
  };
  const nameOf = (n: GraphNode) => clusterOf(n)?.label ?? n.id;
  const isDim = (n: Node) => (lit ? !lit.has(n.id as string) : !!fadedOf?.(n));

  function drawNode(n: Node, ctx: CanvasRenderingContext2D, scale: number) {
    const r = radius(n);
    ctx.globalAlpha = lit && !lit.has(n.id as string) ? 0.15 : fadedOf?.(n) ? 0.35 : 1;
    ctx.beginPath();
    ctx.arc(n.x!, n.y!, r, 0, 2 * Math.PI);
    if (clusterOf(n) !== undefined) {
      // A collapsed group: a hollow ring in its group's colour, with room for its name beside it.
      ctx.fillStyle = colors.bg;
      ctx.fill();
      ctx.lineWidth = 2.5 / scale + 1;
      ctx.strokeStyle = fill(n);
      ctx.setLineDash([3, 2]);
      ctx.stroke();
      ctx.setLineDash([]);
    } else {
      ctx.fillStyle = fill(n);
      ctx.fill();
    }
    // A surface ring keeps overlapping nodes apart; the focus and selection get a heavier one in text colour.
    ctx.lineWidth = (n.id === selected || n.id === focus ? 2.5 : 1) / scale;
    ctx.strokeStyle = n.id === selected || n.id === focus ? colors.text : colors.surface;
    ctx.stroke();
    ctx.globalAlpha = 1;
  }

  /**
   * Labels go on after every node, most important first, and only where they don't overlap a label
   * already placed; anything left out shows on hover, selection or zooming in.
   */
  function drawLabels(ctx: CanvasRenderingContext2D, scale: number) {
    const t = ctx.getTransform();
    const left = -t.e / t.a;
    const top = -t.f / t.d;
    // The canvas is drawn at the device's pixel ratio, which the transform includes.
    const right = left + ctx.canvas.width / t.a;
    const bottom = top + ctx.canvas.height / t.d;
    const fontSize = 11 / scale;
    const lineH = 14 / scale;
    const pad = 2 / scale;
    const visible = data.nodes.filter((n) => n.x! >= left - 200 / scale && n.x! <= right && n.y! >= top && n.y! <= bottom);
    const rank = (n: Node) =>
      (n.id === focus || n.id === selected ? 1e9 : 0) + (n.id === hover ? 1e9 : 0) + (lit?.has(n.id as string) ? 1e8 : 0) +
      (clusterOf(n) !== undefined ? 1e6 : 0) + (priorityOf ? priorityOf(n) * 1e4 : 0) + (isDim(n) ? -1e7 : 0) + n.degree;
    const ranks = new Map(visible.map((n) => [n, rank(n)]));
    visible.sort((a, b) => ranks.get(b)! - ranks.get(a)!);
    // Each label as a box in graph units, kept in a coarse grid so checking for overlaps stays quick.
    const cell = 60 / scale;
    const grid = new Map<string, [number, number, number, number][]>();
    const keys = (x0: number, y0: number, x1: number, y1: number) => {
      const out: string[] = [];
      for (let i = Math.floor(x0 / cell); i <= Math.floor(x1 / cell); i++) for (let j = Math.floor(y0 / cell); j <= Math.floor(y1 / cell); j++) out.push(`${i},${j}`);
      return out;
    };
    // Nodes themselves are obstacles too, so a label doesn't cover a dot.
    for (const n of visible) {
      const r = radius(n);
      const b: [number, number, number, number] = [n.x! - r, n.y! - r, n.x! + r, n.y! + r];
      for (const k of keys(...b)) (grid.get(k) ?? grid.set(k, []).get(k)!).push(b);
    }
    ctx.font = `400 ${fontSize}px system-ui, sans-serif`;
    let hidden = 0;
    let shortened = 0;
    let placed = 0;
    for (const n of visible) {
      if (lit && !lit.has(n.id as string)) continue;
      const r = radius(n);
      let text = labelOf(n);
      const bold = n.id === focus || n.id === selected;
      // Groups are few and only make sense with their count, so they're always named.
      const must = n.id === focus || n.id === selected || n.id === hover || clusterOf(n) !== undefined;
      ctx.font = `${bold ? 600 : 400} ${fontSize}px system-ui, sans-serif`;
      let w = ctx.measureText(text).width;
      // Labels to the right of their dot (trees) run until something's in the way, then are cut with an
      // ellipsis; the full name shows on hover or selection.
      let room = labelWidth !== undefined ? labelWidth * 2 : Infinity;
      if (dag && !must) {
        const x0 = n.x! + r + 3 / scale;
        room = Math.min(room, right - x0 - 6 / scale);
        const row: [number, number, number, number] = [x0 - pad, n.y! - lineH / 2, x0 + Math.min(w, room) + pad, n.y! + lineH / 2];
        const self: [number, number, number, number] = [n.x! - r, n.y! - r, n.x! + r, n.y! + r];
        for (const k of keys(...row)) {
          for (const o of grid.get(k) ?? []) {
            if (o[0] === self[0] && o[1] === self[1]) continue;
            if (o[1] < row[3] && o[3] > row[1] && o[2] > row[0]) room = Math.min(room, o[0] - x0 - 4 / scale);
          }
        }
      }
      if (!must && w > room) {
        let lo = 0;
        let hi = text.length;
        while (lo < hi) {
          const mid = Math.ceil((lo + hi) / 2);
          if (ctx.measureText(`${text.slice(0, mid).trimEnd()}…`).width <= room) lo = mid;
          else hi = mid - 1;
        }
        if (lo < 6) {
          hidden++;
          continue;
        }
        text = `${text.slice(0, lo).trimEnd()}…`;
        w = ctx.measureText(text).width;
        shortened++;
      }
      const x = dag ? n.x! + r + 3 / scale : n.x! - w / 2;
      const y = dag ? n.y! - lineH / 2 : n.y! + r + 2 / scale;
      const b: [number, number, number, number] = [x - pad, y, x + w + pad, y + lineH];
      const near = keys(...b).flatMap((k) => grid.get(k) ?? []);
      const self: [number, number, number, number] = [n.x! - r, n.y! - r, n.x! + r, n.y! + r];
      if (!must && near.some((o) => !(o[0] === self[0] && o[1] === self[1]) && o[0] < b[2] && o[2] > b[0] && o[1] < b[3] && o[3] > b[1])) {
        hidden++;
        continue;
      }
      for (const k of keys(...b)) (grid.get(k) ?? grid.set(k, []).get(k)!).push(b);
      placed++;
      ctx.globalAlpha = isDim(n) ? 0.6 : 1;
      ctx.textAlign = "left";
      ctx.textBaseline = "middle";
      ctx.lineWidth = 3 / scale;
      ctx.strokeStyle = colors.bg;
      ctx.lineJoin = "round";
      ctx.strokeText(text, x, y + lineH / 2);
      ctx.fillStyle = colors.text;
      ctx.fillText(text, x, y + lineH / 2);
      ctx.globalAlpha = 1;
    }
    const state: LabelState = hidden > 0 && placed < visible.length ? "hidden" : shortened > 0 ? "shortened" : "all";
    if (state !== labelStateRef.current) {
      labelStateRef.current = state;
      // Not during the draw itself.
      queueMicrotask(() => setLabelState(state));
    }
  }

  function click(n: Node) {
    const id = n.id as string;
    const now = performance.now();
    if (onActivate && lastClick.current?.id === id && now - lastClick.current.at < 400) {
      lastClick.current = null;
      onActivate(id);
      return;
    }
    lastClick.current = { id, at: now };
    onSelect(id);
  }

  function centreOn(n: Node) {
    const g = fg.current;
    if (!g || threeD || n.x === undefined) return;
    // Only move if it's near the edge or off screen.
    const p = g.graph2ScreenCoords(n.x, n.y!);
    if (p.x < 40 || p.y < 40 || p.x > size.width - 40 || p.y > size.height - 40) g.centerAt(n.x, n.y, 300);
  }

  function onKey(e: KeyboardEvent<HTMLDivElement>) {
    if (e.target !== box.current) return;
    const current = data.nodes.find((n) => n.id === (selected ?? focus)) ?? data.nodes[0];
    if (!current) return;
    if (DIRECTIONS[e.key]) {
      e.preventDefault();
      fitPending.current = false;
      // Prefer pages linked to the current one; fall back to any page that way.
      const linked = data.nodes.filter((n) => neighbours.get(current.id as string)?.has(n.id as string));
      const next = nearestToward(current, DIRECTIONS[e.key], linked) ?? nearestToward(current, DIRECTIONS[e.key], data.nodes);
      if (next) {
        onSelect(next.id as string);
        centreOn(next);
      }
    } else if (e.key === "Enter" && onActivate) {
      e.preventDefault();
      onActivate(current.id as string);
    } else if (e.key === "Escape") {
      onSelect(null);
    } else if (e.key === "Home" && focus) {
      e.preventDefault();
      onSelect(focus);
    }
  }

  const linkLit = (l: Link) => !active || idOf(l.source) === active || idOf(l.target) === active;
  const common = {
    graphData: data,
    width: size.width,
    height: size.height,
    nodeId: "id",
    // Shared by the 2D and (lazy, so untyped) 3D graphs, hence objects rather than Node and Link.
    nodeLabel: (n: object) => tooltip(n as Node, nameOf(n as Node)),
    onNodeClick: (n: object) => click(n as Node),
    onNodeHover: (n: object | null) => setHover(((n as Node | null)?.id as string) ?? null),
    onBackgroundClick: () => onSelect(null),
    linkDirectionalArrowLength: (l: object) => ((l as Link).kind === "mentions" ? 0 : 4),
    linkDirectionalArrowRelPos: 1,
    warmupTicks: positions ? 0 : nodes.length > 1000 ? 40 : 80,
    cooldownTicks: positions ? 1 : 150,
    onEngineStop: () => {
      if (fitPending.current && data.nodes.length) fit();
    },
  };

  function fit(ms = 400) {
    if (threeD) {
      fg3.current?.zoomToFit(ms, 20);
      return;
    }
    const g = fg.current;
    if (!g) return;
    if (positions?.size) {
      // A laid-out tree is fitted by hand, so its last column's labels (to the right of each dot) get their room too.
      let [x0, y0, x1, y1] = [Infinity, Infinity, -Infinity, -Infinity];
      for (const n of data.nodes) {
        x0 = Math.min(x0, n.x!);
        x1 = Math.max(x1, n.x!);
        y0 = Math.min(y0, n.y!);
        y1 = Math.max(y1, n.y!);
      }
      x1 += labelWidth ?? 120;
      const pad = 20;
      const k = Math.min((size.width - 2 * pad) / Math.max(x1 - x0, 1), (size.height - 2 * pad) / Math.max(y1 - y0 + 20, 1), 2);
      g.centerAt((x0 + x1) / 2, (y0 + y1) / 2, ms);
      g.zoom(k, ms);
      return;
    }
    // Trees are labelled to the right of each node, so leave room for the last column's labels.
    g.zoomToFit(ms, dag ? 60 : 40);
  }

  // Dense graphs read better with their links pushed back until something is picked.
  const quiet = (color: string) => (edges.length > 120 && !active ? withAlpha(color, 0.33) : color);
  const selectedNode = data.nodes.find((n) => n.id === selected);

  return (
    <div
      className="graph-canvas"
      ref={box}
      tabIndex={0}
      role="application"
      aria-roledescription="graph"
      aria-label={`Graph of ${nodes.length} pages. Arrow keys move between linked pages${onActivate ? `, Enter to ${activateLabel ?? "open"}` : ""}, Escape clears the selection. The panel beside it lists the same links.`}
      onKeyDown={onKey}
      onFocus={(e) => e.target === box.current && setFocused(true)}
      onBlur={() => setFocused(false)}
      onPointerDown={() => (fitPending.current = false)}
      onWheel={() => (fitPending.current = false)}
    >
      <span className="sr-only" aria-live="polite">{focused && selectedNode ? `${nameOf(selectedNode)}, ${selectedNode.folder}, ${neighbours.get(selectedNode.id as string)?.size ?? 0} links on screen` : ""}</span>
      {nodes.length > 0 && (
        <button className="graph-fit chip" onClick={() => fit()} title="Zoom to fit the whole graph">Fit</button>
      )}
      {!threeD && (labelState !== "all" || focused) && nodes.length > 0 && (
        <p className="map-graph-hint" aria-hidden>
          {focused
            ? `Arrow keys: move between linked pages${onActivate ? ` · Enter: ${activateLabel ?? "open"}` : ""} · Esc: clear`
            : labelState === "hidden"
              ? "Some names are hidden so they don't overlap. Zoom in, hover a dot or pick one to see them."
              : "Long names are shortened to fit. Zoom in, hover or pick one for the full name."}
        </p>
      )}
      {threeD && nodes.length > 0 && <p className="map-graph-hint" aria-hidden>3D: drag to turn, scroll to zoom, hover a dot for its name.</p>}
      {threeD ? (
        <Suspense fallback={<p className="graph-loading">Loading 3D view…</p>}>
          <ForceGraph3D
            {...common}
            ref={fg3 as never}
            backgroundColor={colors.bg}
            // React.lazy drops the component's generics, so the accessors take untyped objects.
            nodeColor={(n: object) => (isDim(n as Node) ? withAlpha(fill(n as Node), lit ? 0.12 : 0.3) : fill(n as Node))}
            nodeVal={(n: object) => radius(n as Node)}
            nodeOpacity={0.95}
            linkColor={(l: object) => (linkLit(l as Link) ? edgeColor((l as Link).kind, colors) : withAlpha(colors.faint, 0.3))}
            linkOpacity={0.45}
            linkWidth={(l: object) => ((l as Link).kind === "mentions" ? 0 : 0.6)}
            dagMode={dag ? "lr" : undefined}
            onDagError={() => {}}
          />
        </Suspense>
      ) : (
        <ForceGraph2D
          {...common}
          ref={fg}
          backgroundColor={colors.bg}
          nodeCanvasObject={drawNode}
          onRenderFramePost={drawLabels}
          nodePointerAreaPaint={(n: Node, color, ctx) => {
            ctx.fillStyle = color;
            ctx.beginPath();
            // A bigger hit area than the dot, so small nodes are easy to grab.
            ctx.arc(n.x!, n.y!, radius(n) + 3, 0, 2 * Math.PI);
            ctx.fill();
          }}
          linkColor={(l: Link) => (linkLit(l) ? quiet(edgeColor(l.kind, colors)) : colors.faint)}
          linkWidth={(l: Link) => (lit && linkLit(l) ? EDGE_STYLES[l.kind].width + 0.8 : EDGE_STYLES[l.kind].width)}
          linkLineDash={(l: Link) => EDGE_STYLES[l.kind].dash}
          linkLabel={(l: Link) => `${EDGE_STYLES[l.kind].label}${l.label ? ` (${escapeHtml(l.label)})` : ""}`}
          dagMode={dag && !positions ? "lr" : undefined}
          dagLevelDistance={dag && !positions ? 140 : undefined}
          onDagError={() => {}}
          minZoom={0.05}
          maxZoom={12}
        />
      )}
    </div>
  );
}
