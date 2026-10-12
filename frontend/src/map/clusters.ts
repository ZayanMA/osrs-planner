import type { GraphEdge, GraphNode } from "../api";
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
const RING_THRESHOLD = 40;

const SEP = "⁣";
export const clusterKey = (hub: string, group: string) => `${SEP}${hub}${SEP}${group}`;

/**
 * Folds pages linked to nothing on screen but one hub (leaves) into a single node per hub and kind of
 * page, and a big outer ring into one node per kind of page, so depth 2 around a monster or a city
 * shows its shape instead of a hairball. Clusters whose key is in `opened` stay open; pages in `keep`
 * (those whose neighbours the user added) count as centres like the focus, so what they added shows.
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
    if (opened.has(key) || g.members.length <= (g.hub === focus || keep.has(g.hub) ? FOCUS_THRESHOLD : THRESHOLD)) continue;
    g.members.sort((a, b) => a.localeCompare(b));
    clusters.set(key, { key, hub: g.hub, label: `+${g.members.length} ${g.group.label.toLowerCase()}`, members: g.members });
    for (const m of g.members) hidden.set(m, key);
  }

  // The outer ring: pages two or more steps from the focus and from anything the user expanded. Past
  // RING_THRESHOLD of one kind (a monster's drops are each dropped by hundreds of other monsters), they
  // become one node per kind, linked to each page they touch.
  const centres = [...keep].filter((id) => byId.has(id));
  if (focus && byId.has(focus)) centres.push(focus);
  const near = new Set(centres);
  for (const c of centres) for (const n of neighbours.get(c) ?? []) near.add(n);
  const ring = new Map<string, { group: ReturnType<typeof groupOf>; members: string[] }>();
  for (const n of nodes) {
    if (near.has(n.id) || hidden.has(n.id)) continue;
    const group = groupOf(n.folder);
    const key = clusterKey("", group.id);
    if (!ring.has(key)) ring.set(key, { group, members: [] });
    ring.get(key)!.members.push(n.id);
  }
  for (const [key, g] of ring) {
    if (opened.has(key) || g.members.length <= RING_THRESHOLD) continue;
    g.members.sort((a, b) => a.localeCompare(b));
    clusters.set(key, { key, hub: "", label: `+${g.members.length} more ${g.group.label.toLowerCase()}`, members: g.members });
    for (const m of g.members) hidden.set(m, key);
  }
  if (!clusters.size) return { nodes, edges, clusters, hidden };

  const outNodes: GraphNode[] = nodes.filter((n) => !hidden.has(n.id));
  const outEdges: GraphEdge[] = [];
  // Links into a cluster merge into one per page, kind and direction, labelled with how many they stand for.
  const merged = new Map<string, GraphEdge & { count: number }>();
  for (const e of edges) {
    const s = hidden.get(e.source);
    const t = hidden.get(e.target);
    if (!s && !t) {
      outEdges.push(e);
      continue;
    }
    const source = s ?? e.source;
    const target = t ?? e.target;
    if (source === target) continue;
    const key = `${source}\u0000${target}\u0000${e.kind}`;
    const m = merged.get(key);
    if (m) m.count++;
    else merged.set(key, { source, target, kind: e.kind, count: 1 });
  }
  for (const { count, ...e } of merged.values()) outEdges.push(count > 1 ? { ...e, label: `${count} links` } : e);
  for (const c of clusters.values()) {
    const first = byId.get(c.members[0])!;
    const list = `${c.members.slice(0, 6).join(", ")}${c.members.length > 6 ? "…" : ""}`;
    outNodes.push({
      id: c.key,
      folder: first.folder.split("/")[0],
      summary: c.hub ? `${c.members.length} pages linked only to ${c.hub} here: ${list}` : `${c.members.length} pages two or more steps out: ${list}`,
      url: first.url,
      members: null,
    });
  }
  return { nodes: outNodes, edges: outEdges, clusters, hidden };
}
