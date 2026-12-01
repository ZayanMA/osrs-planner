import type { QuestStep } from "../api";
import { plainText } from "./model";
import type { MapPoint } from "./QuestMap";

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

/** A place's key on the quest's map: steps at the same square share a pin. */
export const placeKey = (l: { x: number; y: number; plane: number; mapId?: number }) => `${l.mapId ?? -1}:${l.plane}:${l.x}:${l.y}`;

/** The quest's map pins: one per place its steps happen at, and its start. */
export function questMapPoints(steps: QuestStep[], current: QuestStep | null, start?: { text: string; map?: { x: number; y: number; plane: number } }): MapPoint[] {
  const points = new Map<string, MapPoint>();
  for (const s of steps) {
    const loc = s.location;
    if (!loc) continue;
    const key = placeKey(loc);
    let p = points.get(key);
    if (!p) {
      p = { key, x: loc.x, y: loc.y, plane: loc.plane, mapId: loc.mapId, label: s.id, title: loc.title, state: "done", steps: [] };
      points.set(key, p);
    }
    p.steps.push({ id: s.id, text: plainText(s.text) });
    if (s === current) p.state = "current";
    else if (!s.done && p.state === "done") p.state = "todo";
  }
  for (const p of points.values()) {
    // The step to do next there, else the first.
    const next = steps.find((s) => !s.done && p.steps.some((x) => x.id === s.id));
    p.label = next?.id ?? p.steps[0].id;
    if (p.steps.length > 1) p.label += "+";
  }
  const list = [...points.values()];
  if (start?.map) list.unshift({ key: "start", ...start.map, label: "S", title: `Start: ${plainText(start.text)}`, state: "start", steps: [] });
  return list;
}
