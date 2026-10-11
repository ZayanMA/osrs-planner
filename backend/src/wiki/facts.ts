import { parseQuest } from "./quests.js";
import { rawTemplateParams } from "./wikitext.js";

/**
 * The relationships on a page, read from its raw wikitext at sync time for the wiki database:
 * which pages it links to and why, what it drops, and what it requires.
 */

export type LinkKind = "requires" | "required_for" | "alternative" | "location" | "mentions";

export interface PageFacts {
  /** depth: for links from a quest's requirements, 1 for its own and 2 or more for inherited ones. */
  links: { target: string; kind: LinkKind; depth?: number }[];
  drops: { version?: string; item: string; quantity?: string; rarity?: string; rate?: number }[];
  requirements: { type: "skill" | "quest_points" | "combat"; name: string; level: number; boostable?: boolean }[];
  /** Fields that aren't in the infobox, e.g. a quest's quest point reward, difficulty and length. */
  fields: { field: string; value: string }[];
}

/** Link targets in raw wikitext, as page titles: no anchors, files or categories. */
export function linkTargets(text: string): string[] {
  const out: string[] = [];
  for (const m of text.matchAll(/\[\[([^\]|#]+)(?:#[^\]|]*)?(?:\|[^\]]*)?\]\]/g)) {
    const target = m[1].trim().replace(/_/g, " ").replace(/^:/, "");
    if (target && !/^(file|image|category|media|[a-z]{2,3}):/i.test(target)) out.push(target.charAt(0).toUpperCase() + target.slice(1));
  }
  return out;
}

/** "1/512" -> 0.00195, "Always" -> 1, "2/150" -> 0.0133; undefined when it isn't a plain rate. */
function rateOf(rarity: string): number | undefined {
  if (/^always$/i.test(rarity.trim())) return 1;
  const m = /([\d,.]+)\s*\/\s*([\d,.]+)/.exec(rarity);
  if (!m) return undefined;
  const rate = Number(m[1].replace(/,/g, "")) / Number(m[2].replace(/,/g, ""));
  return Number.isFinite(rate) ? rate : undefined;
}

export function extractFacts(wikitext: string): PageFacts {
  const text = wikitext.replace(/<!--[\s\S]*?-->/g, "");
  const links: PageFacts["links"] = [];
  const typed = new Set<string>();
  const add = (targets: (string | { target: string; depth?: number })[], kind: LinkKind) => {
    for (const t of targets) {
      const { target, depth } = typeof t === "string" ? { target: t, depth: undefined } : t;
      if (typed.has(target)) continue;
      typed.add(target);
      links.push({ target, kind, ...(depth !== undefined ? { depth } : {}) });
    }
  };

  const requirements: PageFacts["requirements"] = [];
  const fields: PageFacts["fields"] = [];
  const quest = parseQuest(text);
  if (quest) {
    add(quest.requires, "requires");
    add(quest.requiredFor, "required_for");
    add(quest.alternatives, "alternative");
    for (const s of quest.skills) requirements.push({ type: "skill", name: s.skill, level: s.level, ...(s.boostable !== undefined ? { boostable: s.boostable } : {}) });
    if (quest.questPoints) requirements.push({ type: "quest_points", name: "Quest points", level: quest.questPoints });
    if (quest.combat) requirements.push({ type: "combat", name: "Combat", level: quest.combat });
    if (quest.qp !== undefined) fields.push({ field: "quest points reward", value: String(quest.qp) });
    if (quest.difficulty) fields.push({ field: "difficulty", value: quest.difficulty });
    if (quest.length) fields.push({ field: "length", value: quest.length });
  }

  // Where an NPC, monster or shop is, from its infobox.
  const box = /\{\{\s*infobox\s+([^|\n}]+)/i.exec(text);
  const location = box ? rawTemplateParams(text, `infobox ${box[1].trim()}`)?.location : undefined;
  if (location) add(linkTargets(location), "location");

  // Drop tables: {{DropsLine}} rows, labelled with the version (section heading or dropversion) they're under.
  const drops: PageFacts["drops"] = [];
  let heading: string | undefined;
  let version: string | undefined;
  for (const line of text.split("\n")) {
    const h = /^(={2,6})\s*(.+?)\s*\1\s*$/.exec(line);
    if (h) {
      heading = h[2].replace(/\[\[(?:[^\]|]*\|)?([^\]]*)\]\]/g, "$1");
      version = undefined;
      continue;
    }
    const head = rawTemplateParams(line, "DropsTableHead");
    if (head?.dropversion) version = head.dropversion;
    if (!/\{\{\s*dropsline\b/i.test(line)) continue;
    const p = rawTemplateParams(line, "DropsLine");
    if (!p?.name) continue;
    const rarity = p.rarity?.replace(/\{\{[^}]*\}\}/g, "").trim();
    drops.push({
      version: version ?? heading,
      item: p.name,
      ...(p.quantity ? { quantity: p.quantity } : {}),
      ...(rarity ? { rarity, rate: rateOf(rarity) } : {}),
    });
  }

  add(linkTargets(text), "mentions");
  return { links, drops, requirements, fields };
}
