import { useEffect, useMemo, useState } from "react";
import { api, type GraphEdge, type GraphNode, type Player, type Subgraph } from "../api";
import GraphCanvas, { SizeLegend } from "./GraphCanvas";
import MapControls from "./MapControls";
import NodeDetails from "./NodeDetails";
import { QuestLink } from "../quest/QuestLink";
import { useOptionalTracking } from "../quest/tracking";
import type { Colors } from "./palette";
import { COLUMN_GAP, layoutTree } from "./questLayout";

type Status = "completed" | "inProgress" | "startable" | "locked";
type Show = "all" | "todo" | "next";

const STATUS: Record<Status, { label: string; badge: string }> = {
  completed: { label: "Completed", badge: "✓" },
  inProgress: { label: "In progress", badge: "◐" },
  startable: { label: "Can start", badge: "▶" },
  locked: { label: "Locked", badge: "🔒" },
};

const SHOW: { id: Show; label: string; needsPlayer: boolean }[] = [
  { id: "all", label: "Every quest", needsPlayer: false },
  { id: "todo", label: "Not done yet", needsPlayer: true },
  { id: "next", label: "Ready to start next", needsPlayer: true },
];

/** Label order when there isn't room for every name: what you can do now first. */
const PRIORITY: Record<Status, number> = { startable: 3, inProgress: 2, locked: 1, completed: 0 };

function statusColor(s: Status, c: Colors): string {
  return s === "completed" ? c.ok : s === "inProgress" ? c.warn : s === "startable" ? c.accent : c.muted;
}

const RFD = "Recipe for Disaster";

/**
 * The player's quests from WikiSync, matched to the wiki's quest pages. WikiSync names a few quests
 * differently: Recipe for Disaster is ten subquests there (one quest point each), and some miniquests
 * lack the page's " (miniquest)" suffix.
 */
export interface QuestProgress {
  completed: Set<string>;
  inProgress: Set<string>;
  questPoints: number;
}

export function questProgress(player: Player, questPoints: Record<string, number>): QuestProgress | null {
  const q = player.quests;
  if (!q) return null;
  const pages = new Map<string, string>();
  for (const title of Object.keys(questPoints)) {
    pages.set(title.toLowerCase(), title);
    pages.set(title.toLowerCase().replace(/ \(miniquest\)$/, ""), title);
  }
  const page = (name: string) => pages.get(name.toLowerCase()) ?? name;
  const completed = new Set<string>();
  const inProgress = new Set<string>();
  let points = 0;
  let rfdDone = 0;
  let rfdStarted = false;
  for (const name of q.completed) {
    if (name.startsWith(`${RFD} - `)) {
      rfdDone++;
      continue;
    }
    completed.add(page(name).toLowerCase());
    points += questPoints[page(name)] ?? 0;
  }
  for (const name of q.inProgress) {
    if (name.startsWith(`${RFD} - `)) rfdStarted = true;
    else inProgress.add(page(name).toLowerCase());
  }
  // Recipe for Disaster counts as done once its last subquest is; each subquest gives a quest point.
  if (q.completed.includes(`${RFD} - Culinaromancer`)) completed.add(RFD.toLowerCase());
  else if (rfdDone || rfdStarted) inProgress.add(RFD.toLowerCase());
  points += rfdDone;
  return { completed, inProgress, questPoints: points };
}

/** What's still missing before a quest can be started: quests, levels and quest points. */
function missing(quest: GraphNode, edges: GraphEdge[], player: Player, progress: QuestProgress): string[] {
  const out: string[] = [];
  for (const e of edges) if (e.source === quest.id && !progress.completed.has(e.target.toLowerCase())) out.push(e.target);
  const level = (name: string) => Object.entries(player.levels).find(([k]) => k.toLowerCase() === name.toLowerCase())?.[1] ?? 1;
  for (const r of quest.reqs ?? []) {
    if (r.type === "skill" && level(r.name) < r.level) out.push(`${r.level} ${r.name} (you have ${level(r.name)})`);
    if (r.type === "combat" && player.combatLevel < r.level) out.push(`${r.level} Combat (you have ${player.combatLevel})`);
    if (r.type === "quest_points" && progress.questPoints < r.level) out.push(`${r.level} quest points (you have ${progress.questPoints})`);
  }
  return out;
}

const reqText = (r: { type: string; name: string; level: number }) => `${r.level} ${r.type === "quest_points" ? "quest points" : r.type === "combat" ? "Combat" : r.name}`;

interface Props {
  focus: string | null;
  player: Player | null;
  onFocus: (quest: string | null) => void;
  onExplore: (title: string) => void;
}

export default function QuestTree({ focus, player, onFocus, onExplore }: Props) {
  const [graph, setGraph] = useState<Subgraph | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(focus);
  const tracking = useOptionalTracking();
  const [show, setShow] = useState<Show>("all");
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

  const progress = useMemo(() => (player && graph?.questPoints ? questProgress(player, graph.questPoints) : null), [player, graph]);
  const status = useMemo(() => {
    const out = new Map<string, Status>();
    if (!graph || !progress) return out;
    for (const n of graph.nodes) {
      const key = n.id.toLowerCase();
      out.set(n.id, progress.completed.has(key) ? "completed" : progress.inProgress.has(key) ? "inProgress" : missing(n, graph.edges, player!, progress).length ? "locked" : "startable");
    }
    return out;
  }, [graph, progress, player]);
  const mode: Show = progress ? show : "all";

  // The tree reads from prerequisites on the left to what they unlock on the right, so edges point that way.
  const shown = useMemo(() => {
    if (!graph) return { nodes: [], edges: [], alone: 0 };
    const flipped = graph.edges.map((e) => ({ ...e, source: e.target, target: e.source }));
    let nodes = graph.nodes;
    if (mode === "todo") nodes = nodes.filter((n) => status.get(n.id) !== "completed" || n.id === focus);
    if (mode === "next") {
      // What can be started now, and what each of those leads to straight after.
      const now = new Set(nodes.filter((n) => status.get(n.id) === "startable" || status.get(n.id) === "inProgress").map((n) => n.id));
      const after = new Set(flipped.filter((e) => now.has(e.source)).map((e) => e.target));
      nodes = nodes.filter((n) => now.has(n.id) || after.has(n.id) || n.id === focus);
    }
    const keep = new Set(nodes.map((n) => n.id));
    const edges = flipped.filter((e) => keep.has(e.source) && keep.has(e.target));
    if (mode === "next") return { nodes, edges, alone: 0 };
    // Quests that neither need nor lead to another would only make a long first column.
    const linked = new Set(edges.flatMap((e) => [e.source, e.target]));
    const before = nodes.length;
    nodes = nodes.filter((n) => linked.has(n.id) || n.id === focus);
    return { nodes, edges, alone: before - nodes.length };
  }, [graph, mode, status, focus]);

  const layout = useMemo(() => layoutTree(shown.nodes, shown.edges), [shown]);

  const node = graph?.nodes.find((n) => n.id === selected);
  const counts = useMemo(() => {
    const c: Record<Status, number> = { completed: 0, inProgress: 0, startable: 0, locked: 0 };
    for (const s of status.values()) c[s]++;
    return c;
  }, [status]);
  const totalPoints = useMemo(() => Object.values(graph?.questPoints ?? {}).reduce((a, b) => a + b, 0), [graph]);

  return (
    <div className="map-body">
      <MapControls label="Quest tree options">
        <p className="muted small">
          Each quest's own prerequisites, with ones already implied by another prerequisite left out, so the tree reads left to right from
          the quests needing nothing to the ones needing everything. Quests in the same series sit together.
        </p>
        {focus && <button className="secondary" onClick={() => onFocus(null)}>Show every quest</button>}
        <fieldset>
          <legend>Show</legend>
          {SHOW.map((s) => (
            <label key={s.id} className="check">
              <input type="radio" name="quest-show" checked={mode === s.id} disabled={s.needsPlayer && !progress} onChange={() => setShow(s.id)} />
              {s.label}
            </label>
          ))}
          {!progress && <p className="muted small">The other two need your quests from WikiSync.</p>}
        </fieldset>
        {progress ? (
          <fieldset>
            <legend>{player!.username}'s quests</legend>
            <p className="small map-qp"><strong>{progress.questPoints}</strong> of {totalPoints} quest points</p>
            <ul className="status-legend">
              {(Object.keys(STATUS) as Status[]).map((s) => (
                <li key={s}><span className={`status-dot status-${s}`} aria-hidden>{STATUS[s].badge}</span>{STATUS[s].label} ({counts[s]})</li>
              ))}
            </ul>
            <p className="muted small">"Can start" checks quests, skill levels, combat level and quest points; boosts and items aren't counted.</p>
          </fieldset>
        ) : (
          <p className="muted small">
            {player ? `${player.username} hasn't synced quests with WikiSync, so the tree can't show what's done.` : "Load your name in the account panel to colour quests by what you've done and can start."}
          </p>
        )}
        <SizeLegend what="quest" />
        <label className="check">
          <input type="checkbox" checked={threeD} onChange={(e) => setThreeD(e.target.checked)} />
          3D view
        </label>
      </MapControls>

      <section className="map-stage" aria-label={focus ? `Quest tree for ${focus}` : "Quest tree"}>
        <div className="map-status" aria-live="polite">
          {error ? <span className="error">{error}</span> : !graph ? "Loading…" : (
            <>
              {focus ? `${focus}: ${shown.nodes.length - 1} quests in its tree.` : mode === "next" ? `${shown.nodes.length} quests: what you can start now and what each leads to.` : `${shown.nodes.length} quests.`}{" "}
              Prerequisites on the left, what they lead to on the right.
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
          positions={layout.positions}
          labelWidth={COLUMN_GAP}
          threeD={threeD}
          fitKey={`${focus}|${mode}`}
          colorOf={progress ? (n, c) => statusColor(status.get(n.id) ?? "locked", c) : undefined}
          badgeOf={progress ? (n) => STATUS[status.get(n.id) ?? "locked"].badge : undefined}
          fadedOf={progress ? (n) => status.get(n.id) === "completed" && n.id !== focus : undefined}
          priorityOf={progress ? (n) => PRIORITY[status.get(n.id) ?? "locked"] : undefined}
        />
      </section>

      <aside className="map-details" aria-label="Selected quest">
        {node && graph ? (
          <NodeDetails
            node={node}
            edges={graph.edges}
            onSelect={setSelected}
            title={<QuestLink quest={node.id} href={node.url} />}
            actions={(
              <>
                {tracking?.hasGuide(node.id) && <button onClick={() => tracking.openGuide(node.id)}>Open guide</button>}
                {node.id !== focus && <button onClick={() => onFocus(node.id)}>Show its tree</button>}
                <button className="secondary" onClick={() => onExplore(node.id)}>Explore links</button>
              </>
            )}
          >
            {node.series && <p className="node-reqs">{node.series.name} series{node.series.order ? `, #${node.series.order}` : ""}</p>}
            {!!node.questPoints && <p className="node-reqs">Rewards {node.questPoints} quest point{node.questPoints === 1 ? "" : "s"}</p>}
            {!!node.reqs?.length && <p className="node-reqs">Needs {node.reqs.map(reqText).join(", ")}</p>}
            {progress && status.get(node.id) === "locked" && (
              <p className="node-reqs">Still missing: {missing(node, graph.edges, player!, progress).join(", ")}</p>
            )}
            {progress && status.get(node.id) && <p className="node-reqs"><strong>{STATUS[status.get(node.id)!].label}</strong></p>}
          </NodeDetails>
        ) : (
          <p className="muted">Click a quest to see what it needs, or focus the graph and use the arrow keys. The list here is the keyboard-friendly view of its links.</p>
        )}
      </aside>
    </div>
  );
}
