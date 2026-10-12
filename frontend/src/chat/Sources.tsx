import { useState } from "react";
import type { Source, ToolStep } from "../api";
import { Icon } from "../ui";

function host(url: string): string {
  try {
    const h = new URL(url).hostname.replace(/^www\./, "");
    return h === "oldschool.runescape.wiki" ? "OSRS Wiki" : h === "prices.runescape.wiki" ? "GE prices" : h;
  } catch {
    return "";
  }
}

/** The pages the reply links to, as numbered chips, then a fold with everything else the tools looked at. */
export function Sources({ steps, reply }: { steps: ToolStep[]; reply: string }) {
  const [showOther, setShowOther] = useState(false);
  const unique = new Map<string, Source>();
  for (const s of steps.flatMap((step) => step.sources)) unique.set(s.url, s);
  const all = [...unique.values()];
  if (!all.length) return null;
  const cited = all.filter((s) => reply.includes(s.url));
  const other = all.filter((s) => !reply.includes(s.url));

  return (
    <div className="sources">
      {cited.length > 0 && (
        <>
          <span className="sources-label">Sources</span>
          <ol className="sources-list">
            {cited.map((s, i) => (
              <li key={s.url}>
                <a className="source-chip" href={s.url} target="_blank" rel="noopener noreferrer" title={s.url}>
                  <span className="source-n">{i + 1}</span>
                  <span className="source-title">{s.title.replace(/^OSRS Wiki:\s*/, "")}</span>
                  <span className="source-host">{host(s.url)}</span>
                </a>
              </li>
            ))}
          </ol>
        </>
      )}
      {other.length > 0 && (
        <div className="sources-other">
          <button type="button" className="sources-more" aria-expanded={showOther} onClick={() => setShowOther(!showOther)}>
            <Icon name={showOther ? "chevronDown" : "chevronRight"} size={13} />
            {cited.length ? "Also looked at" : "Data used"} ({other.length})
          </button>
          {showOther && (
            <ul className="sources-other-list">
              {other.map((s) => (
                <li key={s.url}>
                  <a href={s.url} target="_blank" rel="noopener noreferrer">{s.title}</a> <span className="source-host">{host(s.url)}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </div>
  );
}
