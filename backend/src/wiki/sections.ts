/**
 * Splits a mirrored page's markdown into sections and its tables into rows, so the AI can fetch
 * the one part of a long page it needs: wiki_read's outline and section reads, and the sections,
 * training_methods and quest_order tables in wiki.db.
 */

import { OUT_OF_DATE } from "./wikitext.js";

export interface Section {
  /** 0 is the intro before the first heading; headings count from 1, as wiki_read numbers them. */
  index: number;
  heading: string;
  /** 2 for "##", 3 for "###", ...; 1 for the intro. */
  level: number;
  /** The headings above this one and its own, e.g. "Rewards > Experience"; "" for the intro. */
  path: string;
  /** Where the heading line starts. */
  start: number;
  /** Where the section ends, subsections included. */
  end: number;
  /** Where its own text ends: its first subsection, or the end. */
  ownEnd: number;
}

/** Where the page text starts: after the "---" header block and the "# Title" line. */
function bodyStart(text: string): number {
  let at = text.startsWith("---") ? Math.max(text.indexOf("\n---", 3), 0) + 4 : 0;
  const title = /^\s*# .*$/m.exec(text.slice(at));
  if (title && text.slice(at, at + title.index).trim() === "") at += title.index + title[0].length;
  return at;
}

export function sectionsOf(text: string): Section[] {
  const start = bodyStart(text);
  const sections: Section[] = [{ index: 0, heading: "Introduction", level: 1, path: "", start, end: text.length, ownEnd: text.length }];
  const re = /^(#{2,6}) (.+)$/gm;
  re.lastIndex = start;
  for (let m = re.exec(text); m; m = re.exec(text)) {
    sections.push({ index: sections.length, heading: m[2].trim(), level: m[1].length, path: "", start: m.index, end: text.length, ownEnd: text.length });
  }
  const stack: Section[] = [];
  for (let i = 1; i < sections.length; i++) {
    const s = sections[i];
    // A section runs until the next heading at the same level or above.
    const next = sections.slice(i + 1).find((o) => o.level <= s.level);
    if (next) s.end = next.start;
    s.ownEnd = sections[i + 1]?.start ?? text.length;
    while (stack.length && stack[stack.length - 1].level >= s.level) stack.pop();
    stack.push(s);
    s.path = stack.map((x) => x.heading).join(" > ");
  }
  sections[0].end = sections[0].ownEnd = sections[1]?.start ?? text.length;
  return sections;
}

/** A section's own text, without its heading line or subsections. */
export function ownText(text: string, s: Section): string {
  const from = s.index === 0 ? s.start : text.indexOf("\n", s.start) + 1 || s.ownEnd;
  return text.slice(from, s.ownEnd).trim();
}

const NOTICE = new RegExp(`^${OUT_OF_DATE}`, "m");

/** The sections holding the wiki's out-of-date notice, in their own text. */
export function noticeSections(text: string, sections = sectionsOf(text)): Section[] {
  return sections.filter((s) => NOTICE.test(ownText(text, s)));
}

/** Indexes of the sections an out-of-date notice covers: its own and its subsections, or all of them when it's in the introduction. */
export function outOfDateSections(text: string, sections = sectionsOf(text)): Set<number> {
  const covered = new Set<number>();
  for (const n of noticeSections(text, sections)) {
    if (n.index === 0) return new Set(sections.map((s) => s.index));
    for (const s of sections) if (s.start >= n.start && s.start < n.end) covered.add(s.index);
  }
  return covered;
}

export interface Table {
  /** The section the table is in. */
  section: Section;
  header: string[];
  rows: string[][];
}

/** "| a | b |" -> ["a", "b"]. */
const cellsOf = (line: string) => line.trim().slice(1, -1).split("|").map((c) => c.trim());

/** Every markdown table on the page, with the first row as its header. */
export function tablesOf(text: string, sections = sectionsOf(text)): Table[] {
  const tables: Table[] = [];
  const lines = text.split("\n");
  let at = 0;
  let current: Table | undefined;
  for (const line of lines) {
    const isRow = /^\|.*\|\s*$/.test(line);
    if (isRow) {
      if (!current) {
        const section = [...sections].reverse().find((s) => s.start <= at) ?? sections[0];
        current = { section, header: cellsOf(line), rows: [] };
        tables.push(current);
      } else {
        current.rows.push(cellsOf(line));
      }
    } else {
      current = undefined;
    }
    at += line.length + 1;
  }
  return tables.filter((t) => t.rows.length);
}

const num = (s: string) => Number(s.replace(/,/g, ""));

/**
 * The level range in "Levels 1–26/33", "50-60", "78+", "40/50+" or "52": the first level and the
 * end of the range, or null when it's open-ended or a single level. null if there's no level.
 */
export function levelRange(text: string): { min: number; max: number | null } | null {
  const m = /(\d{1,2})(?:\/\d{1,2})?(?:\s*[–—-]\s*(\d{1,2}))?/.exec(text);
  if (!m || num(m[1]) > 99) return null;
  return { min: num(m[1]), max: m[2] ? num(m[2]) : null };
}

/**
 * The highest rate in text like "45,000-50,000 experience per hour", "up to 30k xp/h" or a table
 * cell such as "50,000–56,000": [the text it came from, the number], or null.
 */
export function xpRate(text: string, cell = false): [string, number] | null {
  const amount = String.raw`(\d[\d,.]*k?)(?:\s*[–—-]\s*(\d[\d,.]*k?))?`;
  const re = cell ? new RegExp(amount, "gi") : new RegExp(String.raw`${amount}\s*(?:experience|exp|xp)\s*(?:per hour|an hour|\/\s*h(?:ou)?r?\b|p\/?h\b|\/hour)`, "gi");
  let best: [string, number] | null = null;
  for (const m of text.matchAll(re)) {
    const top = m[2] ?? m[1];
    const n = /k$/i.test(top) ? num(top.slice(0, -1)) * 1000 : num(top);
    // Cells also hold levels and lap counts; real rates are in the thousands.
    if (!Number.isFinite(n) || n < 1000) continue;
    if (!best || n > best[1]) best = [m[0].trim(), Math.round(n)];
  }
  return best;
}

export interface TrainingMethod {
  section: string;
  method: string;
  levels: string;
  minLevel: number;
  maxLevel: number | null;
  xpPerHour: string | null;
  xpRate: number | null;
  details: string;
  /** The wiki warns that the method's section may be out of date. */
  outOfDate: boolean;
}

const DETAILS_CHARS = 200;
const clip = (s: string, n = DETAILS_CHARS) => (s.length > n ? `${s.slice(0, n - 1).trimEnd()}…` : s);

/**
 * Methods from a training guide: each "Levels 50–60: Falador" style section, and each row of a
 * table with a level column (e.g. the rooftop courses by level, with their XP/h).
 */
export function trainingMethods(text: string): TrainingMethod[] {
  const sections = sectionsOf(text);
  const stale = outOfDateSections(text, sections);
  const methods: TrainingMethod[] = [];
  for (const s of sections.slice(1)) {
    const m = /^Levels?\s+([^:]+):\s*(.+)$/i.exec(s.heading);
    const range = m && levelRange(m[1]);
    if (!m || !range) continue;
    const own = ownText(text, s).replace(/^\|.*$/gm, "").replace(/\s+/g, " ").trim();
    const xp = xpRate(own);
    methods.push({
      section: s.path, method: m[2].trim(), levels: m[1].trim(), minLevel: range.min, maxLevel: range.max,
      xpPerHour: xp?.[0] ?? null, xpRate: xp?.[1] ?? null, details: clip(own), outOfDate: stale.has(s.index),
    });
  }
  for (const t of tablesOf(text, sections)) {
    const levelCol = t.header.findIndex((h) => /level/i.test(h) && !/after|boost/i.test(h));
    if (levelCol === -1) continue;
    const xpCol = t.header.findIndex((h) => /\b(xp|exp|experience)\b/i.test(h) && /h(ou)?r?\b|\/h/i.test(h));
    const nameCol = t.header.findIndex((_, i) => i !== levelCol && i !== xpCol);
    if (nameCol === -1) continue;
    for (const row of t.rows) {
      const range = levelRange(row[levelCol] ?? "");
      const name = row[nameCol]?.replace(/\*/g, "").trim();
      if (!range || !name) continue;
      const xpCell = xpCol === -1 ? "" : row[xpCol] ?? "";
      const xp = xpRate(xpCell, true);
      const rest = t.header.map((h, i) => (i === levelCol || i === nameCol || !row[i] ? "" : `${h}: ${row[i]}`)).filter(Boolean).join("; ");
      methods.push({
        section: t.section.path || t.section.heading,
        // A bare number ("1" in a Floor column) means little without its column.
        method: /^\d+$/.test(name) ? `${t.header[nameCol]} ${name}` : name,
        levels: row[levelCol], minLevel: range.min, maxLevel: range.max,
        xpPerHour: xpCell || null, xpRate: xp?.[1] ?? null, details: clip(rest), outOfDate: stale.has(t.section.index),
      });
    }
  }
  return methods;
}

export interface QuestStep {
  position: number;
  quest: string;
  questPoints: number | null;
  notes: string;
  location: string;
}

/** The rows of the optimal quest guide's table, in order. */
export function questOrder(text: string): QuestStep[] {
  // The guide's own table is by far its longest.
  const table = tablesOf(text).filter((t) => /quest/i.test(t.header[0] ?? "")).sort((a, b) => b.rows.length - a.rows.length)[0];
  if (!table) return [];
  // The wiki fills the running "Total QP" column in with a script, so the rows have no cell for it.
  const width = Math.max(...table.rows.map((r) => r.length));
  const header = table.header.length > width ? table.header.filter((h) => !/^total/i.test(h)) : table.header;
  const col = (re: RegExp) => header.findIndex((h) => re.test(h));
  const [qp, notes, location] = [col(/^quest points$/i), col(/additional info|notes/i), col(/location/i)];
  return table.rows.filter((r) => r[0]).map((r, i) => ({
    position: i + 1,
    quest: r[0].replace(/\*/g, "").trim(),
    questPoints: qp === -1 || !/^\d+$/.test(r[qp] ?? "") ? null : Number(r[qp]),
    notes: notes === -1 ? "" : clip(r[notes] ?? "", 600),
    location: location === -1 ? "" : r[location] ?? "",
  }));
}

/** The skill a training guide is for: "Pay-to-play Melee training" -> "Melee". */
export function guideSkill(title: string): string | null {
  const m = /^(?:Free-to-play |Pay-to-play )?(.+?) training$/i.exec(title);
  return m ? m[1] : null;
}
