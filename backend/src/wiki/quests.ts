import { linkTargets } from "./facts.js";
import { rawTemplateParams } from "./wikitext.js";

/** Structured requirements and rewards for one quest, parsed from its wiki page at sync time. */
export interface QuestInfo {
  /**
   * Pages linked from the requirements, which include every prerequisite quest. The wiki nests
   * prerequisites of prerequisites under the quest needing them, so depth is 1 for the quest's own
   * requirements and 2 or more for inherited ones. Also holds non-quest links such as monsters or
   * places, so filter against known quest titles before use.
   */
  requires: { target: string; depth: number }[];
  /**
   * Pages offered as an either/or rather than needed: in the requirements, the links after "or"
   * ("[[Melee]] or [[Magic]]"), with depth as for requires; under "Required for completing", what
   * can be done instead of this quest ("completion of [[Horror from the Deep]] may be used instead").
   */
  alternatives: { target: string; depth?: number }[];
  skills: { skill: string; level: number; boostable?: boolean }[];
  /** Quest points needed to start. */
  questPoints?: number;
  /** Combat level listed as a requirement. */
  combat?: number;
  /** Pages listed under "Required for completing": quests, diaries and other content needing this quest. */
  requiredFor: string[];
  /** Quest points rewarded. */
  qp?: number;
  difficulty?: string;
  length?: string;
}

const plain = (s: string | undefined) => s?.replace(/\[\[(?:[^\]|]*\|)?([^\]]*)\]\]/g, "$1").replace(/\{\{[^}]*\}\}/g, "").trim() || undefined;

const withoutRefs = (s: string) => s.replace(/<ref[^>/]*\/>/gi, "").replace(/<ref[^>]*>[\s\S]*?<\/ref>/gi, "");

/** Blanks out links and bracketed asides, keeping offsets, so the words in them aren't read as the line's own. */
const mask = (s: string) => s.replace(/\[\[[^\]]*\]\]|\([^()]*\)/g, (m) => " ".repeat(m.length));

/**
 * Splits one list line's links into the ones it needs and the ones it offers as alternatives: links
 * in a bracketed aside saying they can be used instead, and links after an "or" outside brackets.
 */
function splitAlternatives(line: string): { needed: string[]; alternatives: string[] } {
  const alternatives: string[] = [];
  const rest = line.replace(/\(([^()]*)\)/g, (all, inner: string) => {
    if (!/\b(?:instead|alternatively)\b/i.test(mask(inner))) return all;
    alternatives.push(...linkTargets(inner));
    return " ".repeat(all.length);
  });
  const or = mask(rest).search(/\b(?:or|alternatively)\b/i);
  if (or < 0) return { needed: linkTargets(rest), alternatives };
  return { needed: linkTargets(rest.slice(0, or)), alternatives: [...linkTargets(rest.slice(or)), ...alternatives] };
}

/** Reads a quest page's {{Quest details}}, rewards and "Required for completing" section; undefined if it has no details. */
export function parseQuest(wikitext: string): QuestInfo | undefined {
  const details = rawTemplateParams(wikitext, "Quest details");
  if (!details) return undefined;

  const skills: QuestInfo["skills"] = [];
  let questPoints: number | undefined;
  let combat: number | undefined;
  const requires = new Map<string, number>();
  const alternatives = new Map<string, number | undefined>();
  // The list items above the current line: links nested under a linked item are its prerequisites, not this quest's own.
  const parents: { level: number; linked: boolean }[] = [];
  const requirements = withoutRefs(details.requirements ?? "");
  for (const line of requirements.split("\n")) {
    for (const m of line.matchAll(/\{\{\s*scp\s*\|\s*([^|}]+?)\s*\|\s*([\d,]+)/gi)) {
      const skill = m[1].charAt(0).toUpperCase() + m[1].slice(1).toLowerCase();
      const level = Number(m[2].replace(/,/g, ""));
      if (/^quests?$/i.test(skill)) questPoints = level;
      else if (skill === "Combat") combat = level;
      else {
        const boost = /\{\{\s*boostable\s*\|\s*(yes|no)/i.exec(line)?.[1] ?? (/\[\[boostable\]\]/i.test(line) ? "yes" : undefined);
        skills.push({ skill, level, ...(boost ? { boostable: boost.toLowerCase() === "yes" } : {}) });
      }
    }
    // "250 [[quest points]]" without the SCP template.
    const qp = /([\d,]+)\s*\[\[quest points?(?:\|[^\]]*)?\]\]/i.exec(line);
    if (qp && questPoints === undefined) questPoints = Number(qp[1].replace(/,/g, ""));

    const indent = /^\s*([*#:]*)/.exec(line)![1].length;
    while (parents.length && parents[parents.length - 1].level >= indent) parents.pop();
    const depth = 1 + parents.filter((p) => p.linked).length;
    const { needed, alternatives: or } = splitAlternatives(line);
    // A quest listed both directly and under another one is a direct requirement.
    for (const t of needed) requires.set(t, Math.min(requires.get(t) ?? depth, depth));
    for (const t of or) alternatives.set(t, Math.min(alternatives.get(t) ?? depth, depth));
    parents.push({ level: indent, linked: needed.length > 0 });
  }

  const section = withoutRefs(/==\s*Required for completing\s*==([\s\S]*?)(?=\n==[^=]|$)/i.exec(wikitext)?.[1] ?? "");
  const requiredFor = new Set<string>();
  for (const line of section.split("\n")) {
    const { needed, alternatives: or } = splitAlternatives(line);
    for (const t of needed) requiredFor.add(t);
    for (const t of or) if (!alternatives.has(t)) alternatives.set(t, undefined);
  }
  const rewards = rawTemplateParams(wikitext, "Quest rewards");
  const qp = rewards?.qp ? Number(rewards.qp) : undefined;

  return {
    requires: [...requires].map(([target, depth]) => ({ target, depth })),
    // Something both needed and offered as an alternative elsewhere on the page is needed.
    alternatives: [...alternatives].filter(([t]) => !requires.has(t) && !requiredFor.has(t))
      .map(([target, depth]) => ({ target, ...(depth !== undefined ? { depth } : {}) })),
    skills,
    ...(questPoints !== undefined ? { questPoints } : {}),
    ...(combat !== undefined ? { combat } : {}),
    requiredFor: [...requiredFor],
    ...(qp !== undefined && !Number.isNaN(qp) ? { qp } : {}),
    difficulty: plain(details.difficulty),
    length: plain(details.length),
  };
}
