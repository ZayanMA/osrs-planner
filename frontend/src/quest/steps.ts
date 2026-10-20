import type { QuestStep } from "../api";

/** Fairy ring codes a step names, in order: "air, dlr, djq, ajs" -> ["AIR", "DLR", "DJQ", "AJS"]. Only in a step about fairy rings, since "air" is also a word. */
export function fairyCodes(text: string): string[] {
  if (!/fairy|\bcode\b/i.test(text)) return [];
  return [...text.matchAll(/\b([a-d][i-l][p-s])\b/gi)].map((m) => m[1].toUpperCase());
}

/** Minutes a step says to wait, the longer end of a range ("2-5 mins" -> 5); null when it doesn't say. */
export function waitMinutes(text: string): number | null {
  const m = /\bwait\b[^.]*?\(?(\d+)(?:\s*[-–]\s*(\d+))?\s*(?:minutes?|mins?)\b/i.exec(text);
  return m ? Number(m[2] ?? m[1]) : null;
}

/** A step's sub-points split into warnings (notes, "do not") and tips (everything else, such as alternatives). */
export function splitDetails(details: string[]): { warnings: string[]; tips: string[] } {
  const warnings: string[] = [];
  const tips: string[] = [];
  for (const d of details) {
    const text = d.trim();
    (/^\**\s*(note|warning|important)\b|\b(do not|don't|must not|cannot|can't)\b/i.test(text) ? warnings : tips).push(text.replace(/^\**\s*note\s*:?\s*\**\s*:?\s*/i, ""));
  }
  return { warnings, tips };
}

/** Where a step happens, in a few words, for one-line lists. */
export const stepWhere = (step: QuestStep & { location?: { title: string } }) => {
  const codes = fairyCodes(step.text);
  return codes.length ? `Fairy ring ${codes[codes.length - 1]}` : step.location?.title ?? "";
};

/**
 * The Items, Recommended and Kills parts of a quest page's Details, as markdown; null when it has none.
 * Each starts a line ("Items:") and runs to the next such label.
 */
export function detailsItems(details: string): string | null {
  const keep = /^(items|recommended|kills)\s*:/i;
  const out: string[] = [];
  let on = false;
  for (const line of details.split("\n")) {
    const label = /^([A-Z][\w ]*):\s*(.*)$/.exec(line);
    if (label) {
      on = keep.test(line);
      // A blank line first, so the label doesn't run on from the list above; the wiki leaves a stray "*" before some values.
      if (on) out.push("", `**${label[1]}**${label[2] ? ` ${label[2].replace(/^\*(?!\*)/, "")}` : ""}`, "");
      continue;
    }
    if (on && line.trim()) out.push(line);
  }
  return out.length ? out.join("\n").trim() : null;
}
