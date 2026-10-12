import { useEffect, useRef, useState } from "react";
import { api, type EdgeKind, type GraphEdge, type GraphNode, type GraphQuery } from "../api";
import GraphCanvas from "./GraphCanvas";
import NodeDetails from "./NodeDetails";
import { EDGE_KINDS, EDGE_STYLES, GROUPS, type GroupId } from "./palette";

/** Most nodes on screen at once, expansions included; past this the canvas starts to drag. */
const VIEW_MAX = 3_000;
/** Most new neighbours one click on a node adds. */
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
  const expanded = useRef(new Set<string>());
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
      expanded.current = new Set(g.focus ? [g.focus] : []);
    }).catch((err) => {
      if (id === request.current) setError(err instanceof Error ? err.message : String(err));
    }).finally(() => id === request.current && setLoading(false));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [queryKey]);

  /** Adds a node's neighbours to what's on screen, keeping everything already there where it is. */
  async function expand(id: string) {
    if (expanded.current.has(id)) return;
    expanded.current.add(id);
    const room = VIEW_MAX - nodes.length;
    if (room <= 0) {
      setNotice(`Showing the most this view can draw (${VIEW_MAX.toLocaleString()} pages). Focus on a page to start a smaller graph around it.`);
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
      setNotice(g.truncated ? `${id} has more neighbours than shown: the ${EXPAND_LIMIT} most connected were added. Focus on it to see more.` : null);
    } catch (err) {
      setNotice(err instanceof Error ? err.message : String(err));
    }
  }

  function select(id: string | null) {
    setSelected(id);
    if (id) expand(id);
  }

  const set = (patch: Partial<ExploreState>) => onChange({ ...state, ...patch });
  const toggle = <T,>(list: T[], item: T) => (list.includes(item) ? list.filter((x) => x !== item) : [...list, item]);
  const node = nodes.find((n) => n.id === selected);

  return (
    <div className="map-body">
      <aside className="map-controls" aria-label="Graph filters">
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
        <label className="check">
          <input type="checkbox" checked={threeD} onChange={(e) => setThreeD(e.target.checked)} />
          3D view
        </label>
      </aside>

      <section className="map-stage" aria-label={`Graph around ${state.focus}`}>
        <div className="map-status" aria-live="polite">
          {loading ? "Loading…" : error ? <span className="error">{error}</span> : (
            <>
              {nodes.length.toLocaleString()} pages, {edges.length.toLocaleString()} links.
              {truncated && <strong> Cut short: there were more than {state.limit.toLocaleString()} pages, so the most connected are shown.</strong>}
              {state.kinds.length === 0 && <strong> Pick at least one kind of link.</strong>}
              {" "}Click a page to add its neighbours.
            </>
          )}
          {notice && <div className="map-notice">{notice}</div>}
        </div>
        <GraphCanvas nodes={nodes} edges={edges} focus={state.focus} selected={selected} onSelect={select} threeD={threeD} fitKey={queryKey} />
      </section>

      <aside className="map-details" aria-label="Selected page">
        {node ? (
          <NodeDetails
            node={node}
            edges={edges}
            onSelect={select}
            actions={(
              <>
                {node.id !== state.focus && <button onClick={() => set({ focus: node.id })}>Centre on this</button>}
                {node.folder.startsWith("quests") && <button className="secondary" onClick={() => onOpenQuestTree(node.id)}>Quest tree</button>}
              </>
            )}
          />
        ) : (
          <p className="muted">Click a page in the graph to see its details and links.</p>
        )}
      </aside>
    </div>
  );
}
