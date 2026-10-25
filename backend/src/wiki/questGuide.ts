import { chatOptions, convertFragment, findClose, imageName, isIcon, mapPoints, pageTitle, rawTemplateParams, splitTopLevel, unwrapChecklists, type ChatOption, type MapPoint } from "./wikitext.js";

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

/** Splits at commas and semicolons outside brackets. Commas inside numbers ("2,000") stay. */
function splitList(text: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === "(") depth++;
    else if (c === ")") depth = Math.max(0, depth - 1);
    else if (depth === 0 && (c === ";" || (c === "," && !/\d/.test(text[i - 1] ?? "") || c === "," && !/\d/.test(text[i + 1] ?? "")))) {
      out.push(text.slice(start, i));
      start = i + 1;
    }
  }
  out.push(text.slice(start));
  return out.map((s) => s.trim().replace(/^(and|or)\s+/i, "").replace(/[.:,]+$/, "").trim()).filter(Boolean);
}

/**
 * "''Silk, lobster pot, and Wizard's mind bomb''" -> ["Silk", "lobster pot", "Wizard's mind bomb"].
 * A choice stays one item ("ranged weapon and ammo OR runes for magic"), and so does a run of words
 * sharing a noun ("crush, slash and stab weapon"); otherwise a last "and" separates two items.
 */
function itemList(raw: string): string[] {
  const parts = splitList(convertFragment(raw).replace(/\*+/g, ""));
  const out: string[] = [];
  for (let i = 0; i < parts.length; i++) {
    // Single words followed by "x and y noun": one item naming a kind of thing several ways.
    let j = i;
    while (j < parts.length - 1 && /^[a-z]+$/.test(parts[j])) j++;
    if (j > i && /^\w+ and \w+ \w+/.test(parts[j])) {
      out.push(parts.slice(i, j + 1).join(", "));
      i = j;
      continue;
    }
    const part = parts[i].replace(/\bOR\b/g, "or");
    const and = /^(.+?)\s+and\s+(.+)$/.exec(part);
    if (and && !/\bor\b/i.test(part) && !/\(/.test(part)) out.push(and[1], and[2]);
    else out.push(part);
  }
  return out;
}

const unique = (xs: string[]) => [...new Set(xs)];

/** "** Note:** text" -> "**Note:** text": the wiki's bold sometimes has a space inside it. */
const tidy = (md: string) => md.replace(/\*\*\s*([^*]+?)\s*\*\*/g, "**$1**").trim();

/** A step that only says to bring the items listed elsewhere ("Take all required items with you."). */
const FILLER = /^(take|bring|get|gather|grab|collect|have)\b[^.]{0,30}\b(required|needed|listed|necessary)\s+items?\b[^.]{0,30}\.?$/i;

/** A bullet that's only an aside in brackets ("''(You can find bronze arrows south of the cave)''"). */
const ASIDE = /^('{2,5})?\s*\(([\s\S]*)\)\s*('{2,5})?\.?$/;

/** A bullet that's a note rather than something to do: indented with ":" or starting "Note:". */
const NOTE = /^(:+|('{2,5})?\s*(note|warning|important)\b)/i;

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
          const detail = tidy(convertFragment(body.replace(/^:+\s*/, "")));
          if (detail) last.details.push(`${"  ".repeat(depth - 2)}${detail}`);
          last.links = unique([...last.links, ...linksIn(body)]);
          last.images.push(...imagesIn(body));
          continue;
        }
        // Asides and notes aren't steps: they go with the step before, or the stage when there's none.
        const aside = ASIDE.exec(body.trim());
        if (aside || NOTE.test(body)) {
          // An aside's own italics or bold wrap the brackets; a note keeps its bold "Note:".
          const text = aside ? tidy(convertFragment(aside[2]).replace(/^\*+|\*+$/g, "")) : tidy(convertFragment(body.replace(/^:+\s*/, "")));
          if (!text) continue;
          if (last) {
            last.details.push(text);
            last.links = unique([...last.links, ...linksIn(body)]);
          } else stage.notes.push(text);
          continue;
        }
        const { rest: words, chat } = takeChat(body);
        const textOf = tidy(convertFragment(words));
        if (!textOf && !chat.length) continue;
        if (!chat.length && FILLER.test(textOf.replace(/\*+/g, "").trim())) continue;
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
      const note = tidy(convertFragment(line));
      if (note) stage.notes.push(note);
    }
    if (stage.steps.length || stage.itemsRequired.length || stage.images.length) stages.push(stage);
  }
  addMentions(stages, linkPairs(text));
  return { quest: guide.replace(/\/Quick guide$/, ""), guide, url, stages };
}

/** Every step in order. */
export const allSteps = (steps: QuestSteps) => steps.stages.flatMap((s) => s.steps);

/**
 * Steps from a quest page's own walkthrough, for a quest with no quick guide: each paragraph becomes a step,
 * under the walkthrough's headings, without images. Null when the page has no walkthrough with anything to do.
 */
export function walkthroughSteps(wikitext: string, quest: string, url: string): QuestSteps | null {
  const start = /^==\s*Walkthrough\s*==\s*$/im.exec(wikitext);
  if (!start) return null;
  const after = wikitext.slice(start.index + start[0].length);
  const end = /^==[^=].*==\s*$/m.exec(after);
  const body = (end ? after.slice(0, end.index) : after)
    .split("\n")
    .map((line) => (/^\s*$|^\s*([=*#:;|!<]|\{\{|\{\||\[\[\s*(file|image)\s*:)/i.test(line) ? line : `* ${line.trim()}`))
    .join("\n");
  const steps = questSteps(`==Walkthrough==\n${body}`, quest, url);
  // Only a quick guide's images are downloaded; a walkthrough's are mostly chatheads anyway.
  for (const stage of steps.stages) {
    stage.images = [];
    for (const step of stage.steps) step.images = [];
  }
  return allSteps(steps).length ? steps : null;
}

/** One line of a quest page's items, recommended or kills. */
export interface DetailItem {
  /** As the page lists it, e.g. "Dramen or Lunar staff". */
  text: string;
  /** Pages it links to, in order: the item first, then alternatives and where to get it. */
  links: string[];
  /** Picked up during the quest rather than brought ("(obtained during quest)"). */
  obtained?: boolean;
}

/** What a quest page's {{Quest details}} says to bring and where to start, written next to its overview as details.json. */
export interface QuestDetails {
  quest: string;
  start?: { text: string; links: string[]; map?: { x: number; y: number; plane: number } };
  items: DetailItem[];
  recommended: DetailItem[];
  kills: DetailItem[];
}

const OBTAINED = /\(\s*(obtained|obtainable|given|received|provided|acquired|found)\b[^)]*\)/i;

/** A list parameter's items, one per top-level bullet; deeper bullets and plain lines join the item above. */
function detailItems(raw: string | undefined): DetailItem[] {
  if (!raw) return [];
  const lines = raw.replace(/<!--[\s\S]*?-->/g, "").replace(/<ref[^>/]*\/>/gi, "").replace(/<ref[^>]*>[\s\S]*?<\/ref>/gi, "").split("\n");
  const raws: string[] = [];
  for (const line of lines) {
    const m = /^\s*(\*+)\s*(.*)$/.exec(line);
    // Deeper bullets belong to the item above; a line without a bullet is a note of its own.
    if (m && m[1].length > 1 && raws.length) raws[raws.length - 1] += ` ${m[2].trim()}`;
    else if (m) raws.push(m[2]);
    else if (line.trim()) raws.push(line.trim());
  }
  return raws.flatMap((r): DetailItem[] => {
    // "{{SCP|Crafting|8}} [[Crafting]]" reads "8 Crafting Crafting": the skill once is enough.
    const text = convertFragment(r).replace(/^\*+\s*/, "").replace(/\*/g, "").replace(/\s+/g, " ").replace(/\b(\d+ ([A-Z][a-z]+)) \2\b/g, "$1").trim();
    if (!text || /^(none|n\/a|-)\.?$/i.test(text)) return [];
    return [{ text, links: unique(linksIn(r)), ...(OBTAINED.test(text) ? { obtained: true } : {}) }];
  });
}

/** Reads a quest page's {{Quest details}}: where to start and what to bring. Undefined when it has none. */
export function questDetails(wikitext: string, quest: string): QuestDetails | undefined {
  const d = rawTemplateParams(wikitext, "Quest details");
  if (!d) return undefined;
  const startText = d.start ? convertFragment(d.start).replace(/\*/g, "").replace(/\s+/g, " ").trim() : "";
  const map = /^\s*(\d+)\s*,\s*(\d+)(?:\s*,\s*(\d+))?/.exec(d.startmap ?? "");
  return {
    quest,
    ...(startText ? { start: { text: startText, links: unique(linksIn(d.start)), ...(map ? { map: { x: Number(map[1]), y: Number(map[2]), plane: Number(map[3] ?? 0) } } : {}) } } : {}),
    items: detailItems(d.items),
    recommended: detailItems(d.recommended),
    kills: detailItems(d.kills),
  };
}
