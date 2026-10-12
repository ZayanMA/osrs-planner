import { useId, useState } from "react";
import type { ToolStep } from "../api";
import { Icon, type IconName } from "../ui";

/** What a tool does, for its icon and the one-line summary on the collapsed trace. */
const KINDS: Record<string, { icon: IconName; noun: [string, string] }> = {
  get_player: { icon: "user", noun: ["account", "accounts"] },
  find_money_makers: { icon: "coins", noun: ["money-making list", "money-making lists"] },
  wiki_query: { icon: "search", noun: ["wiki query", "wiki queries"] },
  wiki_search: { icon: "search", noun: ["wiki search", "wiki searches"] },
  wiki_find: { icon: "search", noun: ["wiki search", "wiki searches"] },
  wiki_grep: { icon: "search", noun: ["wiki search", "wiki searches"] },
  wiki_list: { icon: "search", noun: ["wiki search", "wiki searches"] },
  wiki_read: { icon: "book", noun: ["wiki page", "wiki pages"] },
  wiki_page: { icon: "book", noun: ["wiki page", "wiki pages"] },
  ge_price: { icon: "coins", noun: ["GE price", "GE prices"] },
  create_plan: { icon: "listChecks", noun: ["plan", "plans"] },
  list_plans: { icon: "listChecks", noun: ["plan", "plans"] },
  get_plan: { icon: "listChecks", noun: ["plan", "plans"] },
  update_plan: { icon: "listChecks", noun: ["plan", "plans"] },
};

const kindOf = (name: string) => KINDS[name] ?? { icon: "info" as IconName, noun: ["check", "checks"] as [string, string] };

/** "account · 3 wiki pages · 2 GE prices", in the order they first came up. */
function summarise(steps: ToolStep[]): string {
  const counts = new Map<string, { n: number; noun: [string, string] }>();
  for (const s of steps) {
    const { noun } = kindOf(s.name);
    const entry = counts.get(noun[0]) ?? { n: 0, noun };
    entry.n++;
    counts.set(noun[0], entry);
  }
  return [...counts.values()].map(({ n, noun }) => (n === 1 ? noun[0] : `${n} ${noun[1]}`)).join(" · ");
}

function StepLabel({ step }: { step: ToolStep }) {
  if (step.plan) return <a href={`#plan/${step.plan.id}`}>{step.label}</a>;
  if (step.sources[0]) return <a href={step.sources[0].url} target="_blank" rel="noopener noreferrer">{step.label}</a>;
  return <>{step.label}</>;
}

/**
 * What the AI checked before answering: one collapsed line ("Checked 6 things: account · 3 wiki pages"),
 * which opens into the full list. While a reply is being written it shows the latest step instead.
 */
export function ToolTrace({ steps, live }: { steps: ToolStep[]; live?: boolean }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const failed = steps.filter((s) => !s.ok).length;
  const count = `${steps.length} thing${steps.length === 1 ? "" : "s"}`;
  const latest = steps[steps.length - 1];

  return (
    <div className={`trace${open ? " is-open" : ""}`}>
      <button type="button" className="trace-toggle" aria-expanded={open} aria-controls={id} onClick={() => setOpen(!open)}>
        {live ? <span className="spinner" aria-hidden /> : <Icon name="chevronRight" size={14} className="icon trace-chevron" />}
        <span className="trace-title">{live ? `Checking… ${count} so far` : `Checked ${count}`}</span>
        <span className="trace-summary">{live && latest ? latest.label : summarise(steps)}</span>
        {failed > 0 && <span className="trace-failed">{failed} failed</span>}
      </button>
      <ol id={id} className="trace-list" hidden={!open}>
        {steps.map((s, i) => (
          <li key={i} className={s.ok ? undefined : "failed"}>
            <span className="trace-icon"><Icon name={s.ok ? kindOf(s.name).icon : "alert"} size={14} /></span>
            <div>
              <div className="trace-label"><StepLabel step={s} /></div>
              {s.detail && <div className="trace-detail">{s.detail}</div>}
            </div>
          </li>
        ))}
      </ol>
    </div>
  );
}
