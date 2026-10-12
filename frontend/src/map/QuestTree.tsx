import { useEffect, useMemo, useState } from "react";
import { api, type GraphEdge, type GraphNode, type Player } from "../api";
import GraphCanvas from "./GraphCanvas";
import NodeDetails from "./NodeDetails";
import type { Colors } from "./palette";

type Status = "completed" | "inProgress" | "startable" | "locked";

const STATUS: Record<Status, { label: string; badge: string }> = {
  completed: { label: "Completed", badge: "✓" },
  inProgress: { label: "In progress", badge: "◐" },
  startable: { label: "Can start", badge: "▶" },
  locked: { label: "Locked", badge: "🔒" },
};

function statusColor(s: Status, c: Colors): string {
  return s === "completed" ? c.ok : s === "inProgress" ? c.warn : s === "startable" ? c.accent : c.muted;
}

/** What's still missing before a quest can be started, from the player's levels and finished quests. */
function missing(quest: GraphNode, edges: GraphEdge[], player: Player, completed: Set<string>): string[] {
  const out: string[] = [];
  for (const e of edges) if (e.source === quest.id && !completed.has(e.target.toLowerCase())) out.push(e.target);
  const level = (name: string) => Object.entries(player.levels).find(([k]) => k.toLowerCase() === name.toLowerCase())?.[1] ?? 1;
  for (const r of quest.reqs ?? []) {
    if (r.type === "skill" && level(r.name) < r.level) out.push(`${r.level} ${r.name} (you have ${level(r.name)})`);
    if (r.type === "combat" && player.combatLevel < r.level) out.push(`${r.level} Combat (you have ${player.combatLevel})`);
  }
  return out;
}

interface Props {
  focus: string | null;
  player: Player | null;
  onFocus: (quest: string | null) => void;
  onExplore: (title: string) => void;
}

export default function QuestTree({ focus, player, onFocus, onExplore }: Props) {
  const [graph, setGraph] = useState<{ nodes: GraphNode[]; edges: GraphEdge[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(focus);
  const [hideDone, setHideDone] = useState(false);
  const [threeD, setThreeD] = useState(false);

  useEffect(() => {
    let stale = false;
    setError(null);
    api.questTree(focus ?? undefined).then((g) => {
      if (stale) return;
      setGraph(g);
      setSelected(g.focus);
    }).catch((err) => !stale && setError(err instanceof Error ? err.message : String(err)));
    return () => {
      stale = true;
    };
  }, [focus]);

  const quests = player?.quests ?? null;
  const status = useMemo(() => {
    const out = new Map<string, Status>();
    if (!graph || !quests) return out;
    const completed = new Set(quests.completed.map((q) => q.toLowerCase()));
    const inProgress = new Set(quests.inProgress.map((q) => q.toLowerCase()));
    for (const n of graph.nodes) {
      const key = n.id.toLowerCase();
      out.set(n.id, completed.has(key) ? "completed" : inProgress.has(key) ? "inProgress" : missing(n, graph.edges, player!, completed).length ? "locked" : "startable");
    }
    return out;
  }, [graph, quests, player]);

  // The tree reads from prerequisites on the left to what they unlock on the right, so edges point that way.
  const shown = useMemo(() => {
    if (!graph) return { nodes: [], edges: [], alone: 0 };
    let nodes = hideDone ? graph.nodes.filter((n) => status.get(n.id) !== "completed" || n.id === focus) : graph.nodes;
    const keep = new Set(nodes.map((n) => n.id));
    const edges = graph.edges.filter((e) => keep.has(e.source) && keep.has(e.target)).map((e) => ({ ...e, source: e.target, target: e.source }));
    // Quests that neither need nor lead to another would only make a long first column.
    const linked = new Set(edges.flatMap((e) => [e.source, e.target]));
    const before = nodes.length;
    nodes = nodes.filter((n) => linked.has(n.id) || n.id === focus);
    return { nodes, edges, alone: before - nodes.length };
  }, [graph, hideDone, status, focus]);

  const node = graph?.nodes.find((n) => n.id === selected);
  const counts = useMemo(() => {
    const c: Record<Status, number> = { completed: 0, inProgress: 0, startable: 0, locked: 0 };
    for (const s of status.values()) c[s]++;
    return c;
  }, [status]);

  return (
    <div className="map-body">
      <aside className="map-controls" aria-label="Quest tree options">
        <p className="muted small">
          Each quest's own prerequisites, with ones already implied by another prerequisite left out, so the tree reads left to right from
          the quests needing nothing to the ones needing everything.
        </p>
        {focus && <button className="secondary" onClick={() => onFocus(null)}>Show every quest</button>}
        {quests ? (
          <fieldset>
            <legend>{player!.username}'s quests</legend>
            <ul className="status-legend">
              {(Object.keys(STATUS) as Status[]).map((s) => (
                <li key={s}><span className={`status-dot status-${s}`} aria-hidden>{STATUS[s].badge}</span>{STATUS[s].label} ({counts[s]})</li>
              ))}
            </ul>
            <label className="check">
              <input type="checkbox" checked={hideDone} onChange={(e) => setHideDone(e.target.checked)} />
              Hide completed quests
            </label>
          </fieldset>
        ) : (
          <p className="muted small">
            {player ? `${player.username} hasn't synced quests with WikiSync, so the tree can't show what's done.` : "Load your name in the account panel to colour quests by what you've done and can start."}
          </p>
        )}
        <label className="check">
          <input type="checkbox" checked={threeD} onChange={(e) => setThreeD(e.target.checked)} />
          3D view
        </label>
      </aside>

      <section className="map-stage" aria-label={focus ? `Quest tree for ${focus}` : "Quest tree"}>
        <div className="map-status" aria-live="polite">
          {error ? <span className="error">{error}</span> : !graph ? "Loading…" : (
            <>
              {focus ? `${focus}: ${shown.nodes.length - 1} quests in its tree.` : `${shown.nodes.length} quests.`} Prerequisites on the left, what they lead to on the right.
              {shown.alone > 0 && ` ${shown.alone} quests that don't need or lead to another quest aren't shown; search for one to see it.`}
            </>
          )}
        </div>
        <GraphCanvas
          nodes={shown.nodes}
          edges={shown.edges}
          focus={focus}
          selected={selected}
          onSelect={setSelected}
          dag
          threeD={threeD}
          fitKey={`${focus}|${hideDone}`}
          colorOf={quests ? (n, c) => statusColor(status.get(n.id) ?? "locked", c) : undefined}
          badgeOf={quests ? (n) => STATUS[status.get(n.id) ?? "locked"].badge : undefined}
        />
      </section>

      <aside className="map-details" aria-label="Selected quest">
        {node && graph ? (
          <NodeDetails
            node={node}
            edges={graph.edges}
            onSelect={setSelected}
            actions={(
              <>
                {node.id !== focus && <button onClick={() => onFocus(node.id)}>Show its tree</button>}
                <button className="secondary" onClick={() => onExplore(node.id)}>Explore links</button>
              </>
            )}
          >
            {!!node.reqs?.length && (
              <p className="node-reqs">
                Needs {node.reqs.map((r) => `${r.level} ${r.type === "quest_points" ? "quest points" : r.name}`).join(", ")}
              </p>
            )}
            {quests && status.get(node.id) === "locked" && (
              <p className="node-reqs">Still missing: {missing(node, graph.edges, player!, new Set(quests.completed.map((q) => q.toLowerCase()))).join(", ")}</p>
            )}
            {quests && status.get(node.id) && <p className="node-reqs"><strong>{STATUS[status.get(node.id)!].label}</strong></p>}
          </NodeDetails>
        ) : (
          <p className="muted">Click a quest to see what it needs.</p>
        )}
      </aside>
    </div>
  );
}
