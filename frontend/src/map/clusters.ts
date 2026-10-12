import type { EdgeKind, GraphEdge, GraphNode } from "../api";
import { groupOf } from "./palette";

/** A hub's leaves of one kind of page, drawn as one "+N" node until opened. */
export interface Cluster {
  key: string;
  hub: string;
  label: string;
  members: string[];
}

/** Leaves of one group around a hub collapse past this many; around the focus, past FOCUS_THRESHOLD. */
const THRESHOLD = 8;
const FOCUS_THRESHOLD = 30;

const SEP = "⁣";
export const clusterKey = (hub: string, group: string) => `${SEP}${hub}${SEP}${group}`;

/**
 * Folds pages linked to nothing on screen but one hub (leaves) into a single node per hub and kind of
 * page, so depth 2 around a monster or a city shows its shape instead of a hairball. Clusters whose key
 * is in `opened`, and leaves in `keep` (e.g. the selection), stay expanded.
 */
export function collapseLeaves(nodes: GraphNode[], edges: GraphEdge[], focus: string | null, opened: Set<string>, keep: Set<string>) {
  const neighbours = new Map<string, Set<string>>();
  for (const e of edges) {
    if (e.source === e.target) continue;
    (neighbours.get(e.source) ?? neighbours.set(e.source, new Set()).get(e.source)!).add(e.target);
    (neighbours.get(e.target) ?? neighbours.set(e.target, new Set()).get(e.target)!).add(e.source);
  }
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const groups = new Map<string, { hub: string; group: ReturnType<typeof groupOf>; members: string[] }>();
  for (const n of nodes) {
    const ns = neighbours.get(n.id);
    if (n.id === focus || keep.has(n.id) || !ns || ns.size !== 1) continue;
    const hub = [...ns][0];
    // Two leaves joined only to each other aren't a hub and its leaves.
    if ((neighbours.get(hub)?.size ?? 0) < 2) continue;
    const group = groupOf(n.folder);
    const key = clusterKey(hub, group.id);
    if (!groups.has(key)) groups.set(key, { hub, group, members: [] });
    groups.get(key)!.members.push(n.id);
  }

  const clusters = new Map<string, Cluster>();
  const hidden = new Map<string, string>();
  for (const [key, g] of groups) {
    if (opened.has(key) || g.members.length <= (g.hub === focus ? FOCUS_THRESHOLD : THRESHOLD)) continue;
    g.members.sort((a, b) => a.localeCompare(b));
    clusters.set(key, { key, hub: g.hub, label: `+${g.members.length} ${g.group.label.toLowerCase()}`, members: g.members });
    for (const m of g.members) hidden.set(m, key);
  }
  if (!clusters.size) return { nodes, edges, clusters, hidden };

  const outNodes: GraphNode[] = nodes.filter((n) => !hidden.has(n.id));
  const outEdges: GraphEdge[] = [];
  const kinds = new Map<string, Map<string, number>>();
  for (const e of edges) {
    const s = hidden.get(e.source);
    const t = hidden.get(e.target);
    if (!s && !t) {
      outEdges.push(e);
      continue;
    }
    // One edge per cluster, of the kind and direction most of its members' links have.
    const key = s ?? t!;
    const vote = `${s ? "in" : "out"}|${e.kind}`;
    const tally = kinds.get(key) ?? kinds.set(key, new Map()).get(key)!;
    tally.set(vote, (tally.get(vote) ?? 0) + 1);
  }
  for (const c of clusters.values()) {
    const first = byId.get(c.members[0])!;
    outNodes.push({
      id: c.key,
      folder: first.folder.split("/")[0],
      summary: `${c.members.length} pages linked only to ${c.hub} here: ${c.members.slice(0, 6).join(", ")}${c.members.length > 6 ? "…" : ""}`,
      url: first.url,
      members: null,
    });
    const [vote] = [...(kinds.get(c.key) ?? new Map([["out|mentions", 1]]))].sort((a, b) => b[1] - a[1])[0];
    const [dir, kind] = vote.split("|") as ["in" | "out", EdgeKind];
    outEdges.push(dir === "out" ? { source: c.hub, target: c.key, kind } : { source: c.key, target: c.hub, kind });
  }
  return { nodes: outNodes, edges: outEdges, clusters, hidden };
}
