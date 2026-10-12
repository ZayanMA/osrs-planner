import { useEffect, useMemo, useRef, useState } from "react";
import { api, type EdgeKind, type GraphEdge, type GraphNode, type GraphQuery } from "../api";
import { collapseLeaves, type Cluster } from "./clusters";
import GraphCanvas, { SizeLegend } from "./GraphCanvas";
import MapControls from "./MapControls";
import NodeDetails from "./NodeDetails";
import { EDGE_KINDS, EDGE_STYLES, GROUPS, type GroupId } from "./palette";

/** Most nodes on screen at once, expansions included; past this the canvas starts to drag. */
const VIEW_MAX = 3_000;
/** Most new neighbours one expansion adds. */
const EXPAND_LIMIT = 150;
const LIMITS = [100, 250, 500, 1000, 2000];

export interface ExploreState {
  focus: string;
  depth: number;
  kinds: EdgeKind[];
  groups: GroupId[];
  limit: number;
}

export const DEFAULT_EXPLORE: Omit<ExploreState, "focus"> = {
  depth: 1,
  kinds: ["requires", "alternative", "location", "drops"],
  groups: GROUPS.map((g) => g.id),
  limit: 500,
};

const PRESETS: { label: string; title: string; set: Partial<ExploreState> }[] = [
  { label: "Connections", title: "Requirements, locations and drops", set: { kinds: DEFAULT_EXPLORE.kinds, depth: 1 } },
  { label: "Where is it?", title: "Where NPCs and monsters are found", set: { kinds: ["location"], depth: 1 } },
  { label: "What drops it?", title: "Monsters and their drops", set: { kinds: ["drops"], depth: 1 } },
  { label: "Prerequisites", title: "Quest requirements, two steps out", set: { kinds: ["requires", "alternative"], depth: 2 } },
  { label: "Wiki links", title: "Plain links between pages", set: { kinds: ["mentions"], depth: 1, limit: 250 } },
];

function toQuery(s: ExploreState): GraphQuery {
  const all = s.groups.length === GROUPS.length;
  return {
    focus: s.focus,
    depth: s.depth,
    kinds: s.kinds,
    folders: all ? [] : GROUPS.filter((g) => s.groups.includes(g.id)).flatMap((g) => [...g.folders]),
    limit: s.limit,
  };
}

const edgeKey = (e: GraphEdge) => `${e.kind}\u0000${e.source}\u0000${e.target}`;

interface Props {
  state: ExploreState;
  onChange: (s: ExploreState) => void;
  onOpenQuestTree: (quest: string) => void;
}

export default function Explore({ state, onChange, onOpenQuestTree }: Props) {
  const [nodes, setNodes] = useState<GraphNode[]>([]);
  const [edges, setEdges] = useState<GraphEdge[]>([]);
  const [truncated, setTruncated] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);
  const [threeD, setThreeD] = useState(false);
  const [grouping, setGrouping] = useState(true);
  // Clusters the user has opened, and pages they've added the neighbours of.
  const [opened, setOpened] = useState(new Set<string>());
  const [expanded, setExpanded] = useState(new Set<string>());
  const request = useRef(0);

  const queryKey = JSON.stringify(toQuery(state));

  useEffect(() => {
    const id = ++request.current;
    setLoading(true);
    setError(null);
    setNotice(null);
    api.graph(toQuery(state)).then((g) => {
      if (id !== request.current) return;
      setNodes(g.nodes);
      setEdges(g.edges);
      setTruncated(g.truncated);
      setSelected(g.focus);
      setOpened(new Set());
      setExpanded(new Set(g.focus ? [g.focus] : []));
    }).catch((err) => {
      if (id === request.current) setError(err instanceof Error ? err.message : String(err));
    }).finally(() => id === request.current && setLoading(false));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [queryKey]);

  // Selecting doesn't regroup anything, so a click never moves the graph; only adding neighbours or opening a group does.
  const view = useMemo(
    () => (grouping ? collapseLeaves(nodes, edges, state.focus, opened, expanded) : { nodes, edges, clusters: new Map<string, Cluster>(), hidden: new Map<string, string>() }),
    [grouping, nodes, edges, state.focus, opened, expanded],
  );

  /** Adds a node's neighbours to what's on screen, keeping everything already there where it is. */
  async function expand(id: string) {
    if (expanded.has(id)) return;
    setExpanded((s) => new Set(s).add(id));
    const room = VIEW_MAX - nodes.length;
    if (room <= 0) {
      setNotice(`Showing the most this view can draw (${VIEW_MAX.toLocaleString()} pages). Centre on a page to start a smaller graph around it.`);
      return;
    }
    try {
      const g = await api.graph({ ...toQuery(state), focus: id, depth: 1, limit: Math.min(EXPAND_LIMIT, room + 1) });
      const have = new Set(nodes.map((n) => n.id));
      const added = g.nodes.filter((n) => !have.has(n.id));
      const all = new Set([...have, ...added.map((n) => n.id)]);
      const seen = new Set(edges.map(edgeKey));
      const newEdges = g.edges.filter((e) => !seen.has(edgeKey(e)) && all.has(e.source) && all.has(e.target));
      setNodes((ns) => [...ns, ...added]);
      setEdges((es) => [...es, ...newEdges]);
      setNotice(
        g.truncated ? `${id} has more neighbours than shown: the ${EXPAND_LIMIT} most connected were added. Centre on it to see more.`
          : added.length ? null : `${id} has no other neighbours with these filters.`,
      );
    } catch (err) {
      setNotice(err instanceof Error ? err.message : String(err));
    }
  }

  /** Double-click or Enter: open a cluster, or add a page's neighbours. */
  function activate(id: string) {
    const cluster = view.clusters.get(id);
    if (cluster) {
      setOpened((s) => new Set(s).add(cluster.key));
      setSelected(cluster.hub || null);
    } else {
      setSelected(id);
      expand(id);
    }
  }

  /** Picking a page tucked inside a cluster (from a list) opens the cluster so it can be seen. */
  function select(id: string | null) {
    setSelected(id);
    const key = id ? view.hidden.get(id) : undefined;
    if (key) setOpened((s) => new Set(s).add(key));
  }

  const set = (patch: Partial<ExploreState>) => onChange({ ...state, ...patch });
  const toggle = <T,>(list: T[], item: T) => (list.includes(item) ? list.filter((x) => x !== item) : [...list, item]);
  const cluster = selected ? view.clusters.get(selected) : undefined;
  const node = cluster ? undefined : nodes.find((n) => n.id === selected);

  return (
    <div className="map-body">
      <MapControls label="Graph filters">
        <div className="presets" role="group" aria-label="Presets">
          {PRESETS.map((p) => {
            const on = JSON.stringify([...(p.set.kinds ?? [])].sort()) === JSON.stringify([...state.kinds].sort()) && p.set.depth === state.depth;
            return (
              <button key={p.label} className={`chip${on ? " on" : ""}`} title={p.title} aria-pressed={on} onClick={() => set(p.set)}>{p.label}</button>
            );
          })}
        </div>
        <label className="control-row">
          <span>Steps out</span>
          <input type="range" min={1} max={3} value={state.depth} onChange={(e) => set({ depth: Number(e.target.value) })} />
          <output>{state.depth}</output>
        </label>
        <label className="control-row">
          <span>At most</span>
          <select value={state.limit} onChange={(e) => set({ limit: Number(e.target.value) })}>
            {LIMITS.map((l) => <option key={l} value={l}>{l.toLocaleString()} pages</option>)}
          </select>
        </label>
        <label className="check" title="A hub's pages that link to nothing else on screen, and big sets of pages two or more steps out, fold into one node per kind of page">
          <input type="checkbox" checked={grouping} onChange={(e) => setGrouping(e.target.checked)} />
          Fold big sets of pages into "+N" groups
        </label>
        <fieldset>
          <legend>Links</legend>
          {EDGE_KINDS.map((k) => (
            <label key={k} className="check">
              <input type="checkbox" checked={state.kinds.includes(k)} onChange={() => set({ kinds: toggle(state.kinds, k) })} />
              <span className={`edge-sample edge-${k}`} aria-hidden />
              {EDGE_STYLES[k].label}
            </label>
          ))}
        </fieldset>
        <fieldset>
          <legend>Pages</legend>
          {GROUPS.map((g) => (
            <label key={g.id} className="check">
              <input type="checkbox" checked={state.groups.includes(g.id)} onChange={() => set({ groups: toggle(state.groups, g.id) })} />
              <span className="swatch" data-group={g.id} aria-hidden />
              {g.label}
            </label>
          ))}
        </fieldset>
        <fieldset>
          <legend>Key</legend>
          <SizeLegend />
          {grouping && (
            <div className="map-size-legend">
              <span className="map-cluster-sample" aria-hidden />
              <span>Dashed ring: a group of pages, e.g. those linked only to one hub. Double-click it to show them.</span>
            </div>
          )}
        </fieldset>
        <label className="check">
          <input type="checkbox" checked={threeD} onChange={(e) => setThreeD(e.target.checked)} />
          3D view
        </label>
      </MapControls>

      <section className="map-stage" aria-label={`Graph around ${state.focus}`}>
        <div className="map-status" aria-live="polite">
          {loading ? "Loading…" : error ? <span className="error">{error}</span> : (
            <>
              {nodes.length.toLocaleString()} pages, {edges.length.toLocaleString()} links
              {view.clusters.size > 0 && <> ({view.hidden.size.toLocaleString()} of them in {view.clusters.size} groups)</>}.
              {truncated && <strong> Cut short: there were more than {state.limit.toLocaleString()} pages, so the most connected are shown.</strong>}
              {state.kinds.length === 0 && <strong> Pick at least one kind of link.</strong>}
              {" "}Click to select; double-click to add a page's neighbours or open a group.
            </>
          )}
          {notice && <div className="map-notice">{notice}</div>}
        </div>
        <GraphCanvas
          nodes={view.nodes}
          edges={view.edges}
          focus={state.focus}
          selected={selected}
          onSelect={select}
          onActivate={activate}
          activateLabel="add its neighbours"
          clusterOf={(n) => {
            const c = view.clusters.get(n.id);
            return c && { count: c.members.length, label: c.label };
          }}
          threeD={threeD}
          fitKey={queryKey}
        />
      </section>

      <aside className="map-details" aria-label="Selected page">
        {cluster ? (
          <div className="node-details">
            <h3>{cluster.label}</h3>
            <p className="node-folder">
              {cluster.hub
                ? <>Linked only to <button className="link-button" onClick={() => select(cluster.hub)}>{cluster.hub}</button> on screen.</>
                : <>Pages two or more steps from {state.focus}, grouped so the pages nearer to it stand out.</>}
            </p>
            <div className="node-actions">
              <button onClick={() => activate(cluster.key)}>Show all {cluster.members.length} on the graph</button>
            </div>
            <ul className="map-cluster-list">
              {cluster.members.map((m) => (
                <li key={m}><button className="link-button" onClick={() => select(m)}>{m}</button></li>
              ))}
            </ul>
          </div>
        ) : node ? (
          <NodeDetails
            node={node}
            edges={edges}
            onSelect={select}
            actions={(
              <>
                <button onClick={() => expand(node.id)} disabled={expanded.has(node.id)} title="Same as double-clicking it">
                  {expanded.has(node.id) ? "Neighbours added" : "Add its neighbours"}
                </button>
                {node.id !== state.focus && <button className="secondary" onClick={() => set({ focus: node.id })}>Centre on this</button>}
                {node.folder.startsWith("quests") && <button className="secondary" onClick={() => onOpenQuestTree(node.id)}>Quest tree</button>}
              </>
            )}
          />
        ) : (
          <p className="muted">Click a page in the graph to see its details and links, or focus the graph and use the arrow keys. The lists here are the keyboard-friendly view of the graph.</p>
        )}
      </aside>
    </div>
  );
}
