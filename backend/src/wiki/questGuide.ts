import { chatOptions, convertFragment, findClose, imageName, isIcon, mapPoints, pageTitle, splitTopLevel, unwrapChecklists, type ChatOption, type MapPoint } from "./wikitext.js";

/**
 * A quest's quick guide as structured steps, written next to its guide.md as steps.json by every sync.
 * Built from the guide's wikitext: each heading is a stage, each top-level list item in it a step.
 * Links are kept as page titles; where those pages are on the map is looked up when the steps are read
 * (places.json), so a moved NPC needs no re-sync of every guide that mentions it.
 */

export interface StepImage {
  /** The wiki's file name. */
  file: string;
  /** Relative to the quest's folder, e.g. "images/Melzar's Maze map.png". */
  path: string;
  caption: string;
}

export interface QuestStep {
  /** Numbered through the whole guide from "1", so "step 7" means the same thing everywhere. */
  id: string;
  /** Markdown, with the dialogue options left out (they're in chat). */
  text: string;
  /** Pages the step links to, as titles, in order: its NPCs, items and places, then those of its sub-points. */
  links: string[];
  /** Dialogue options to pick, in order. */
  chat: ChatOption[];
  images: StepImage[];
  /** The step's sub-points (alternatives, how to get an item), indented two spaces per extra level. */
  details: string[];
}

export interface QuestStage {
  /** The stage's own heading, e.g. "Thalzar's map piece". */
  heading: string;
  /** Its headings from the top, e.g. "Walkthrough > Map pieces > Thalzar's map piece". */
  path: string;
  /** As the guide lists them under "Items required". */
  itemsRequired: string[];
  recommended: string[];
  /** Pages the items lines link to. */
  itemLinks: string[];
  /** Other text under the heading, such as warnings. */
  notes: string[];
  images: StepImage[];
  /** Points the guide's own map marks for this stage. */
  pins: MapPoint[];
  steps: QuestStep[];
}

export interface QuestSteps {
  quest: string;
  /** The quick guide's title, e.g. "Dragon Slayer I/Quick guide". */
  guide: string;
  url: string;
  stages: QuestStage[];
}

/** Top-level sections that aren't steps. */
const SKIP = /^(details|rewards|required for completing|trivia|references|notes|gallery|music( unlocked)?|transcripts?|see also|changes)$/i;

/** The [[links]] in raw wikitext with the text they show, as page titles: no files, categories or other wikis. */
function linkPairs(raw: string): { title: string; shown: string }[] {
  const out: { title: string; shown: string }[] = [];
  for (const m of raw.matchAll(/\[\[([^[\]|]+)(?:\|([^[\]]*))?\]\]/g)) {
    const target = m[1].trim();
    if (/^(file|image|category|media|[a-z]{2,3}):/i.test(target)) continue;
    const title = pageTitle(target);
    if (title) out.push({ title, shown: (m[2] ?? target).trim() });
  }
  return out;
}

const linksIn = (raw: string) => linkPairs(raw).map((l) => l.title);

const escape = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/**
 * The wiki links a page only the first time it's mentioned, so a later step that names the Guildmaster
 * again has no link. Adds the pages a step names without linking, by the text the guide's links show.
 */
function addMentions(stages: QuestStage[], pairs: { title: string; shown: string }[]) {
  const names = new Map<string, string>();
  for (const { title, shown } of pairs) {
    for (const name of [shown, title]) if (name.length >= 4 && !names.has(name.toLowerCase())) names.set(name.toLowerCase(), title);
  }
  const patterns = [...names].map(([name, title]) => ({ title, re: new RegExp(`(^|[^\\w'])${escape(name)}(?![\\w'])`, "i") }));
  for (const step of stages.flatMap((s) => s.steps)) {
    const text = [step.text, ...step.details].join(" ");
    const named = patterns.filter((p) => p.re.test(text)).map((p) => p.title);
    step.links = unique([...step.links, ...named]);
  }
}

function imagesIn(raw: string): StepImage[] {
  const out: StepImage[] = [];
  for (const m of raw.matchAll(/\[\[\s*(?:file|image)\s*:/gi)) {
    const end = findClose(raw, m.index, "[[", "]]");
    if (end === -1) continue;
    const [target, ...rest] = splitTopLevel(raw.slice(m.index + 2, end - 2));
    if (isIcon(rest)) continue;
    const file = pageTitle(target.replace(/^\s*(?:file|image)\s*:/i, ""));
    const option = /^\s*(thumb|thumbnail|frame|framed|frameless|border|left|right|center|centre|none|upright.*|\d*x?\d+px|(link|alt|class)\s*=.*)\s*$/i;
    const caption = convertFragment(rest.filter((p) => !option.test(p)).pop() ?? "").replace(/\*/g, "");
    out.push({ file, path: `images/${imageName(file)}`, caption });
  }
  return out;
}

/** Each {{Chat option}} in raw wikitext, and the text without them. */
function takeChat(raw: string): { rest: string; chat: ChatOption[] } {
  const chat: ChatOption[] = [];
  let rest = "";
  let i = 0;
  for (let m: RegExpExecArray | null; (m = /\{\{\s*chat[ _]options?\s*\|/i.exec(raw.slice(i))); ) {
    const start = i + m.index;
    const end = findClose(raw, start, "{{", "}}");
    if (end === -1) break;
    chat.push(...chatOptions(splitTopLevel(raw.slice(start + 2, end - 2)).slice(1).map(convertFragment)));
    rest += raw.slice(i, start);
    i = end;
  }
  return { rest: rest + raw.slice(i), chat };
}

/** Joins the lines of templates that span several, so the rest can be read a line at a time. */
function joinTemplateLines(text: string): string {
  let out = "";
  let i = 0;
  for (let start = text.indexOf("{{"); start !== -1; start = text.indexOf("{{", i)) {
    const end = findClose(text, start, "{{", "}}");
    if (end === -1) break;
    out += text.slice(i, start) + text.slice(start, end).replace(/\s*\n\s*/g, " ");
    i = end;
  }
  return out + text.slice(i);
}

/** Takes out every {{Map}}, returning its points. */
function takeMaps(text: string): { rest: string; pins: MapPoint[] } {
  const pins: MapPoint[] = [];
  let rest = "";
  let i = 0;
  for (let m: RegExpExecArray | null; (m = /\{\{\s*map\s*[|}]/i.exec(text.slice(i))); ) {
    const start = i + m.index;
    const end = findClose(text, start, "{{", "}}");
    if (end === -1) break;
    pins.push(...mapPoints(text.slice(start, end)));
    rest += text.slice(i, start);
    i = end;
  }
  return { rest: rest + text.slice(i), pins };
}

/** "''Silk, lobster pot, and Wizard's mind bomb''" -> ["Silk", "lobster pot", "Wizard's mind bomb"]. Commas inside numbers ("2,000") stay. */
function itemList(raw: string): string[] {
  return convertFragment(raw)
    .replace(/\*+/g, "")
    .split(/,\s+(?:and\s+)?|;\s*|\s+and\s+(?=[^,]*$)/)
    .map((s) => s.trim().replace(/^(and|or)\s+/i, "").replace(/[.:,]+$/, "").trim())
    .filter(Boolean);
}

const unique = (xs: string[]) => [...new Set(xs)];

/** Builds the structured steps from a quick guide's wikitext; a guide without list items comes back with no stages. */
export function questSteps(wikitext: string, guide: string, url: string): QuestSteps {
  const text = joinTemplateLines(unwrapChecklists(wikitext)
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/<ref[^>/]*\/>/gi, "")
    .replace(/<ref[^>]*>[\s\S]*?<\/ref>/gi, ""));

  // Split at headings: [level, heading, body].
  const sections: { level: number; heading: string; body: string }[] = [];
  let current = { level: 1, heading: "", body: "" };
  for (const line of text.split("\n")) {
    const h = /^(={2,6})\s*(.+?)\s*\1\s*$/.exec(line);
    if (h) {
      sections.push(current);
      current = { level: h[1].length, heading: convertFragment(h[2]).replace(/\*/g, ""), body: "" };
    } else current.body += `${line}\n`;
  }
  sections.push(current);

  const stages: QuestStage[] = [];
  const path: string[] = [];
  let skipping = false;
  let n = 0;
  for (const s of sections) {
    if (s.level > 1) {
      path.length = s.level - 2;
      path.push(s.heading);
      if (s.level === 2) skipping = SKIP.test(s.heading);
    }
    if (skipping) continue;

    const { rest, pins } = takeMaps(s.body);
    const stage: QuestStage = {
      heading: s.heading, path: path.join(" > "), itemsRequired: [], recommended: [], itemLinks: [], notes: [], images: [], pins, steps: [],
    };
    for (const raw of rest.split("\n")) {
      const line = raw.trim();
      if (!line) continue;
      const bullet = /^([*#]+)\s*(.*)$/.exec(line);
      if (bullet) {
        const depth = bullet[1].length;
        const body = bullet[2];
        const last = stage.steps[stage.steps.length - 1];
        if (depth > 1 && last) {
          // A sub-point: its dialogue options stay in its text, since they may be an alternative's.
          const detail = convertFragment(body);
          if (detail) last.details.push(`${"  ".repeat(depth - 2)}${detail}`);
          last.links = unique([...last.links, ...linksIn(body)]);
          last.images.push(...imagesIn(body));
          continue;
        }
        const { rest: words, chat } = takeChat(body);
        const textOf = convertFragment(words);
        if (!textOf && !chat.length) continue;
        stage.steps.push({ id: String(++n), text: textOf, links: unique(linksIn(body)), chat, images: imagesIn(body), details: [] });
        continue;
      }
      // "'''Items required:''' ''...'' '''Recommended:''' ''...''"
      const labels = [...line.matchAll(/'''\s*(items required|items needed|required items|recommended)\s*:?\s*'''\s*:?/gi)];
      if (labels.length) {
        labels.forEach((m, i) => {
          const part = line.slice(m.index + m[0].length, labels[i + 1]?.index ?? line.length);
          const list = /^recommended/i.test(m[1]) ? stage.recommended : stage.itemsRequired;
          list.push(...itemList(part));
          stage.itemLinks = unique([...stage.itemLinks, ...linksIn(part)]);
        });
        continue;
      }
      stage.images.push(...imagesIn(line));
      const note = convertFragment(line);
      if (note) stage.notes.push(note);
    }
    if (stage.steps.length || stage.itemsRequired.length || stage.images.length) stages.push(stage);
  }
  addMentions(stages, linkPairs(text));
  return { quest: guide.replace(/\/Quick guide$/, ""), guide, url, stages };
}

/** Every step in order. */
export const allSteps = (steps: QuestSteps) => steps.stages.flatMap((s) => s.steps);
