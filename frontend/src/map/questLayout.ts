import type { GraphEdge, GraphNode } from "../api";

/** Space between columns and the least between rows, in graph units (pixels at zoom 1). */
export const COLUMN_GAP = 230;
export const ROW_GAP = 18;

export interface TreeLayout {
  positions: Map<string, { x: number; y: number }>;
  columns: number;
}

/**
 * A layered layout for the quest tree, read left to right along edges (prerequisite → what it unlocks).
 * Each quest sits one column right of its latest prerequisite; quests needing nothing sit just left of the
 * first quest they unlock, so the first column isn't every starter quest at once. Within a column, quests
 * in the same series stay together, and columns are ordered to follow their neighbours (a few barycentre
 * sweeps), which keeps links short and mostly uncrossed.
 */
export function layoutTree(nodes: GraphNode[], edges: GraphEdge[]): TreeLayout {
  const ids = new Set(nodes.map((n) => n.id));
  const preds = new Map<string, string[]>();
  const succs = new Map<string, string[]>();
  for (const id of ids) {
    preds.set(id, []);
    succs.set(id, []);
  }
  for (const e of edges) {
    if (!ids.has(e.source) || !ids.has(e.target)) continue;
    succs.get(e.source)!.push(e.target);
    preds.get(e.target)!.push(e.source);
  }

  // Longest path from the quests needing nothing; cycles (bad data) are cut where they're met.
  const layer = new Map<string, number>();
  const visiting = new Set<string>();
  const depth = (id: string): number => {
    const known = layer.get(id);
    if (known !== undefined) return known;
    if (visiting.has(id)) return 0;
    visiting.add(id);
    const ps = preds.get(id)!;
    const l = ps.length ? 1 + Math.max(...ps.map(depth)) : 0;
    visiting.delete(id);
    layer.set(id, l);
    return l;
  };
  for (const id of ids) depth(id);
  // Pull quests that need nothing right, next to what they lead to.
  for (const id of ids) {
    const ss = succs.get(id)!;
    if (!preds.get(id)!.length && ss.length) layer.set(id, Math.max(0, Math.min(...ss.map((s) => layer.get(s)!)) - 1));
  }

  const columns: string[][] = [];
  for (const [id, l] of layer) (columns[l] ??= []).push(id);
  for (let i = 0; i < columns.length; i++) columns[i] ??= [];

  const byId = new Map(nodes.map((n) => [n.id, n]));
  const seriesOf = (id: string) => byId.get(id)?.series?.name ?? null;
  const orderInSeries = (id: string) => byId.get(id)?.series?.order ?? 0;
  for (const col of columns) col.sort((a, b) => (seriesOf(a) ?? a).localeCompare(seriesOf(b) ?? b) || orderInSeries(a) - orderInSeries(b));

  const index = new Map<string, number>();
  const reindex = () => columns.forEach((col) => col.forEach((id, i) => index.set(id, i - (col.length - 1) / 2)));
  reindex();

  /** Orders a column by where its neighbours in the adjacent column sit, keeping each series in one block. */
  const sweep = (col: string[], neighboursOf: (id: string) => string[]) => {
    const bary = new Map<string, number>();
    for (const id of col) {
      const ns = neighboursOf(id);
      bary.set(id, ns.length ? ns.reduce((s, n) => s + index.get(n)!, 0) / ns.length : index.get(id)!);
    }
    const groupKey = (id: string) => seriesOf(id) ?? `\u0000${id}`;
    const groupBary = new Map<string, number[]>();
    for (const id of col) (groupBary.get(groupKey(id)) ?? groupBary.set(groupKey(id), []).get(groupKey(id))!).push(bary.get(id)!);
    const mean = (k: string) => groupBary.get(k)!.reduce((a, b) => a + b, 0) / groupBary.get(k)!.length;
    col.sort((a, b) => mean(groupKey(a)) - mean(groupKey(b)) || groupKey(a).localeCompare(groupKey(b)) || orderInSeries(a) - orderInSeries(b) || bary.get(a)! - bary.get(b)!);
  };
  for (let round = 0; round < 4; round++) {
    for (let i = 1; i < columns.length; i++) {
      sweep(columns[i], (id) => preds.get(id)!);
      reindex();
    }
    for (let i = columns.length - 2; i >= 0; i--) {
      sweep(columns[i], (id) => succs.get(id)!);
      reindex();
    }
  }

  // Rows spread out until the tree is about as tall as it is wide, which suits the map's roughly square
  // canvas: at its default fit, the tallest column then has room for a line of text per quest.
  const tallest = Math.max(1, ...columns.map((c) => c.length));
  const rowGap = Math.min(Math.max((COLUMN_GAP * columns.length) / tallest, ROW_GAP), 60);
  const positions = new Map<string, { x: number; y: number }>();
  columns.forEach((col, x) => col.forEach((id) => positions.set(id, { x: x * COLUMN_GAP, y: index.get(id)! * rowGap })));
  return { positions, columns: columns.length };
}
