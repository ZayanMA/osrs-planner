import { forceX, forceY } from "d3-force";
import { lazy, Suspense, useEffect, useMemo, useRef, useState } from "react";
import ForceGraph2D, { type ForceGraphMethods, type NodeObject } from "react-force-graph-2d";
import type { EdgeKind, GraphEdge, GraphNode } from "../api";
import { EDGE_STYLES, edgeColor, groupOf, useColors, type Colors } from "./palette";

// three.js is big; only load it if someone asks for 3D.
const ForceGraph3D = lazy(() => import("react-force-graph-3d"));

type Node = NodeObject<GraphNode & { degree: number }>;
type Link = { source: string | Node; target: string | Node; kind: EdgeKind; label?: string };

export interface CanvasProps {
  nodes: GraphNode[];
  edges: GraphEdge[];
  focus: string | null;
  selected: string | null;
  onSelect: (id: string | null) => void;
  /** Fill for a node; defaults to its folder group's colour. */
  colorOf?: (node: GraphNode, colors: Colors) => string;
  /** A short mark drawn before the label, e.g. a quest's status. */
  badgeOf?: (node: GraphNode) => string;
  /** Lay the graph out left to right along its edges instead of by force: for trees. Edges must point the way the tree reads. */
  dag?: boolean;
  threeD?: boolean;
  /** Changes when the graph should be re-fitted to the view: a new focus or preset, not an expansion. */
  fitKey: string;
}

const idOf = (end: string | Node) => (typeof end === "string" ? end : (end.id as string));

const escapeHtml = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);

function tooltip(n: GraphNode): string {
  const summary = n.summary ? `<div class="graph-tip-summary">${escapeHtml(n.summary.length > 220 ? `${n.summary.slice(0, 220)}…` : n.summary)}</div>` : "";
  return `<div class="graph-tip"><strong>${escapeHtml(n.id)}</strong><div class="graph-tip-folder">${escapeHtml(n.folder)}</div>${summary}</div>`;
}

export default function GraphCanvas({ nodes, edges, focus, selected, onSelect, colorOf, badgeOf, dag, threeD, fitKey }: CanvasProps) {
  const colors = useColors();
  const box = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ width: 600, height: 500 });
  const fg = useRef<ForceGraphMethods<Node, Link> | undefined>(undefined);
  const [hover, setHover] = useState<string | null>(null);
  const fitPending = useRef(true);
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
  }, [fitKey]);

  const data = useMemo(() => {
    const degree = new Map<string, number>();
    for (const e of edges) for (const end of [e.source, e.target]) degree.set(end, (degree.get(end) ?? 0) + 1);
    const keep = new Set(nodes.map((n) => n.id));
    for (const id of store.current.keys()) if (!keep.has(id)) store.current.delete(id);
    const graphNodes = nodes.map((n) => {
      const existing = store.current.get(n.id);
      const node = Object.assign(existing ?? {}, n, { degree: degree.get(n.id) ?? 0 }) as Node;
      store.current.set(n.id, node);
      return node;
    });
    const links: Link[] = edges.map((e) => ({ source: e.source, target: e.target, kind: e.kind, label: e.label }));
    return { nodes: graphNodes, links };
  }, [nodes, edges]);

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
    if (!data.nodes.length || threeD || !fitPending.current) return;
    const timer = setTimeout(() => fitPending.current && fit(0), 0);
    return () => clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [data, fitKey, threeD]);

  // Layout forces, tuned to the graph's size and whether it's a tree.
  useEffect(() => {
    const g = fg.current;
    if (!g || threeD) return;
    // Trees spread each column out vertically, so their labels don't sit on top of each other.
    // Big trees get less, or their long first columns stretch far taller than they are wide.
    g.d3Force("charge")?.strength?.(dag ? (nodes.length > 80 ? -70 : -160) : nodes.length > 300 ? -45 : -90);
    // A gentle pull to the middle, or pages with no links on screen (a quest needing nothing) drift off and the fit zooms out to nothing.
    g.d3Force("y", forceY(0).strength(dag ? 0.1 : 0.03) as never);
    g.d3Force("x", dag ? null : (forceX(0).strength(0.03) as never));
    g.d3ReheatSimulation();
    (g.d3Force("link") as unknown as { distance?: (d: number) => void } | undefined)?.distance?.(dag ? 30 : nodes.length > 300 ? 30 : 45);
  }, [nodes.length, dag, threeD]);

  // The focus starts selected; only dim the rest once something else is picked or hovered.
  const active = hover ?? (selected !== focus ? selected : null);
  const lit = active ? new Set([active, ...(neighbours.get(active) ?? [])]) : null;
  const radius = (n: Node) => (n.id === focus ? 9 : Math.min(3 + Math.sqrt(n.degree) * 1.2, 12));
  const fill = (n: Node) => (colorOf ? colorOf(n, colors) : colors.series[groupOf(n.folder).id]);
  // Otherwise labels appear as you zoom in, or for whatever is hovered or selected and its neighbours.
  const showAllLabels = nodes.length <= (dag ? 80 : 40);

  function drawNode(n: Node, ctx: CanvasRenderingContext2D, scale: number) {
    const r = radius(n);
    const dim = lit && !lit.has(n.id as string);
    ctx.globalAlpha = dim ? 0.15 : 1;
    ctx.beginPath();
    ctx.arc(n.x!, n.y!, r, 0, 2 * Math.PI);
    ctx.fillStyle = fill(n);
    ctx.fill();
    // A surface ring keeps overlapping nodes apart; the focus and selection get a heavier one in text colour.
    ctx.lineWidth = (n.id === selected || n.id === focus ? 2.5 : 1) / scale;
    ctx.strokeStyle = n.id === selected || n.id === focus ? colors.text : colors.surface;
    ctx.stroke();

    const labelled = n.id === focus || n.id === selected || (lit?.has(n.id as string) ?? false) || showAllLabels || scale * r > 9;
    if (labelled && !dim) {
      const size = Math.max(11 / scale, 2);
      ctx.font = `${n.id === focus || n.id === selected ? 600 : 400} ${size}px system-ui, sans-serif`;
      ctx.textAlign = dag ? "left" : "center";
      ctx.textBaseline = dag ? "middle" : "top";
      const text = `${badgeOf ? `${badgeOf(n)} ` : ""}${n.id}`;
      const x = dag ? n.x! + r + 3 / scale : n.x!;
      const y = dag ? n.y! : n.y! + r + 2 / scale;
      ctx.lineWidth = 3 / scale;
      ctx.strokeStyle = colors.bg;
      ctx.lineJoin = "round";
      ctx.strokeText(text, x, y);
      ctx.fillStyle = colors.text;
      ctx.fillText(text, x, y);
    }
    ctx.globalAlpha = 1;
  }

  const linkLit = (l: Link) => !active || idOf(l.source) === active || idOf(l.target) === active;
  const common = {
    graphData: data,
    width: size.width,
    height: size.height,
    nodeId: "id",
    // Shared by the 2D and (lazy, so untyped) 3D graphs, hence objects rather than Node and Link.
    nodeLabel: (n: object) => tooltip(n as Node),
    onNodeClick: (n: object) => onSelect((n as Node).id as string),
    onNodeHover: (n: object | null) => setHover(((n as Node | null)?.id as string) ?? null),
    onBackgroundClick: () => onSelect(null),
    linkDirectionalArrowLength: (l: object) => ((l as Link).kind === "mentions" ? 0 : 4),
    linkDirectionalArrowRelPos: 1,
    warmupTicks: nodes.length > 1000 ? 40 : 80,
    cooldownTicks: 150,
    onEngineStop: () => {
      if (fitPending.current && data.nodes.length) fit();
    },
  };

  function fit(ms = 400) {
    // Trees are labelled to the right of each node, so leave room for the last column's labels.
    fg.current?.zoomToFit(ms, dag ? 90 : 40);
  }

  // Dense graphs read better with their links pushed back until something is picked.
  const quiet = (color: string) => (edges.length > 120 && !active && /^#[0-9a-f]{6}$/i.test(color) ? `${color}55` : color);

  return (
    <div className="graph-canvas" ref={box} onPointerDown={() => (fitPending.current = false)} onWheel={() => (fitPending.current = false)}>
      {!threeD && nodes.length > 0 && (
        <button className="graph-fit chip" onClick={() => fit()} title="Zoom to fit the whole graph">Fit</button>
      )}
      {threeD ? (
        <Suspense fallback={<p className="graph-loading">Loading 3D view…</p>}>
          <ForceGraph3D
            {...common}
            // The 3D graph has its own ref type; fitting is handled by its default camera.
            onEngineStop={undefined}
            backgroundColor={colors.bg}
            // React.lazy drops the component's generics, so the accessors take untyped objects.
            nodeColor={(n: object) => fill(n as Node)}
            nodeVal={(n: object) => radius(n as Node)}
            nodeOpacity={0.95}
            linkColor={(l: object) => edgeColor((l as Link).kind, colors)}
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
          dagMode={dag ? "lr" : undefined}
          dagLevelDistance={dag ? 140 : undefined}
          onDagError={() => {}}
          minZoom={0.05}
          maxZoom={12}
        />
      )}
    </div>
  );
}
