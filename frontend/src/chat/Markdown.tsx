import { Children, isValidElement, type ComponentProps, type ReactNode } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { formatGp } from "../ui";

interface MdNode {
  type: string;
  value?: string;
  children?: MdNode[];
  data?: { hName?: string; hProperties?: Record<string, unknown> };
}

/** "95,200,000 coins", "2.9K gp", "1.2m gp/hr", "94,213 XP", "13,034,431 experience". */
const AMOUNT = /(\d{1,3}(?:,\d{3})+(?:\.\d+)?|\d+(?:\.\d+)?\s?[kmb]?)\s?(gp|coins|xp|experience)\b(\s?(?:\/|per\s)\s?(?:hr|hour|h)\b)?/gi;

const toNumber = (s: string) => {
  const m = /^([\d,.]+)\s?([kmb])?$/i.exec(s.trim());
  if (!m) return NaN;
  const n = Number(m[1].replace(/,/g, ""));
  return n * ({ k: 1e3, m: 1e6, b: 1e9 }[(m[2] ?? "").toLowerCase() as "k" | "m" | "b"] ?? 1);
};

/**
 * Wraps GP and XP amounts in <span class="amount"> so they read as numbers (tabular, never split
 * across lines). Long GP amounts get their short form as a tooltip: 95,200,000 coins → "95.2M".
 */
function remarkAmounts() {
  const split = (node: MdNode): MdNode[] => {
    const text = node.value ?? "";
    const out: MdNode[] = [];
    let last = 0;
    for (const m of text.matchAll(AMOUNT)) {
      const at = m.index ?? 0;
      if (at > last) out.push({ type: "text", value: text.slice(last, at) });
      const xp = /^(xp|experience)$/i.test(m[2]);
      const n = toNumber(m[1]);
      const title = !xp && n >= 10_000 && m[1].includes(",") ? `${formatGp(n)} GP` : undefined;
      out.push({
        type: "amount",
        data: { hName: "span", hProperties: { className: ["amount", xp ? "amount-xp" : "amount-gp"], title } },
        children: [{ type: "text", value: m[0] }],
      });
      last = at + m[0].length;
    }
    if (!out.length) return [node];
    if (last < text.length) out.push({ type: "text", value: text.slice(last) });
    return out;
  };
  const walk = (node: MdNode) => {
    if (!node.children || node.type === "link" || node.type === "inlineCode" || node.type === "code") return;
    node.children = node.children.flatMap((c) => (c.type === "text" ? split(c) : (walk(c), [c])));
  };
  return (tree: MdNode) => walk(tree);
}

/** react-markdown hands each component its syntax-tree `node`; it must not reach the DOM. */
type WithNode<T extends "a" | "td" | "table"> = ComponentProps<T> & { node?: unknown };

function ExternalLink({ node: _node, ...props }: WithNode<"a">) {
  // In-app links (a plan) open here; everything else in a new tab.
  if (props.href?.startsWith("#")) return <a {...props} />;
  return <a {...props} target="_blank" rel="noopener noreferrer" />;
}

const textOf = (node: ReactNode): string =>
  Children.toArray(node).map((c) => (typeof c === "string" || typeof c === "number" ? String(c) : isValidElement<{ children?: ReactNode }>(c) ? textOf(c.props.children) : "")).join("");

/** Numbers, GP and percentages line up on the right, like a spreadsheet. */
const NUMERIC = /^[~≈+\-–]?\s?[\d.,]+\s?([kmb%]|gp|xp|coins|gp\/hr|\/hr|m\/hr|k\/hr)?\s?$/i;

function Cell({ as: As, children, node: _node, ...rest }: WithNode<"td"> & { as: "td" | "th" }) {
  const numeric = NUMERIC.test(textOf(children).trim());
  return <As {...rest} className={numeric ? "is-num" : undefined}>{children}</As>;
}

function Table({ node: _node, ...props }: WithNode<"table">) {
  return (
    <div className="md-table" tabIndex={0} role="region" aria-label="Table">
      <table {...props} />
    </div>
  );
}

/** A chat reply's Markdown: GFM tables, links that open in a new tab, and GP/XP amounts marked up. */
export function Markdown({ children }: { children: string }) {
  return (
    <ReactMarkdown
      remarkPlugins={[remarkGfm, remarkAmounts]}
      components={{
        a: ExternalLink,
        table: Table,
        td: (p) => <Cell as="td" {...(p as WithNode<"td">)} />,
        th: (p) => <Cell as="th" {...(p as WithNode<"td">)} />,
      }}
    >
      {children}
    </ReactMarkdown>
  );
}
