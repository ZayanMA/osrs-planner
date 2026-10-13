import type { ReactNode } from "react";
import type { EdgeKind, GraphEdge, GraphNode } from "../api";
import { EDGE_KINDS, EDGE_STYLES, groupOf } from "./palette";

interface Props {
  node: GraphNode;
  edges: GraphEdge[];
  onSelect: (id: string) => void;
  /** Buttons for what can be done with the node in this view. */
  actions?: ReactNode;
  /** Extra lines under the summary, e.g. a quest's requirements. */
  children?: ReactNode;
  /** The heading's content instead of the page title, e.g. a quest's name that opens its menu. */
  title?: ReactNode;
}

/** The selected page: its summary, a link to the wiki, and its neighbours in the graph as lists, grouped by link kind. */
export default function NodeDetails({ node, edges, onSelect, actions, children, title }: Props) {
  const groups: { kind: EdgeKind; dir: "out" | "in"; items: { id: string; label?: string }[] }[] = [];
  for (const kind of EDGE_KINDS) {
    for (const dir of ["out", "in"] as const) {
      const items = edges
        .filter((e) => e.kind === kind && (dir === "out" ? e.source === node.id : e.target === node.id))
        .map((e) => ({ id: dir === "out" ? e.target : e.source, label: e.label }))
        .sort((a, b) => a.id.localeCompare(b.id));
      if (items.length) groups.push({ kind, dir, items });
    }
  }

  return (
    <div className="node-details">
      <h3>{title ?? node.id}</h3>
      <p className="node-folder">
        <span className="swatch" data-group={groupOf(node.folder).id} aria-hidden />
        {node.folder}
        {node.members !== null && <> · {node.members ? "Members" : "Free-to-play"}</>}
      </p>
      {node.summary && <p className="node-summary">{node.summary}</p>}
      {children}
      <div className="node-actions">
        {actions}
        <a href={node.url} target="_blank" rel="noopener noreferrer">Open on the wiki ↗</a>
      </div>
      {groups.length === 0 && <p className="muted">No links shown for this page with the current filters.</p>}
      {groups.map((g) => (
        <details key={`${g.kind}-${g.dir}`} open={g.items.length <= 12}>
          <summary>{EDGE_STYLES[g.kind][g.dir]} ({g.items.length})</summary>
          <ul>
            {g.items.map((i) => (
              <li key={i.id}>
                <button className="link-button" onClick={() => onSelect(i.id)}>{i.id}</button>
                {i.label && <small> {i.label}</small>}
              </li>
            ))}
          </ul>
        </details>
      ))}
    </div>
  );
}
