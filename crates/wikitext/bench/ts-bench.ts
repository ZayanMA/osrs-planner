/**
 * The TS half of the parser benchmark (issue #84): times the same calls golden.ts's buildRecord
 * makes, for every page of a golden dump, so it can be compared with examples/bench.rs. Reading and
 * parsing the JSONL isn't timed. Run from backend/ (for its node_modules):
 *   npx tsx ../crates/wikitext/bench/ts-bench.ts <dump dir> [runs]
 */
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { wikiUrl } from "../../../backend/src/osrs/wiki.js";
import { extractFacts } from "../../../backend/src/wiki/facts.js";
import { classify, isQuestFolder, isQuickGuide, pagePath } from "../../../backend/src/wiki/mirror.js";
import { questDetails, questSteps, walkthroughSteps } from "../../../backend/src/wiki/questGuide.js";
import { guideSkill, noticeSections, outOfDateSections, ownText, questOrder, sectionsOf, trainingMethods } from "../../../backend/src/wiki/sections.js";
import { convertWikitext, type ConvertOptions } from "../../../backend/src/wiki/wikitext.js";

interface Input { pageid?: number; wikitext?: string; categories: string[]; missing?: boolean; redirect?: boolean }

const [dir, runsArg] = process.argv.slice(2);
const records: { title: string; input: Input }[] = readdirSync(dir)
  .filter((f) => /^pages-\d+\.jsonl$/.test(f)).sort()
  .flatMap((f) => readFileSync(path.join(dir, f), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)));

/** buildRecord's calls, without building the record. */
function build(title: string, input: Input): boolean {
  if (input.missing || input.redirect || input.wikitext === undefined || input.pageid === undefined) return false;
  const categories = new Set(input.categories.map((c) => c.replace(/^Category:/, "")));
  const content = input.wikitext;
  const convertOptions: ConvertOptions = title.endsWith("/Quick guide") ? { links: true, images: true } : {};
  const converted = convertWikitext(content, title, convertOptions);
  const folder = classify(title, categories, converted.infoboxType);
  if (!folder) return false;
  const url = wikiUrl(title);
  const fields = Object.entries(converted.infobox).map(([k, v]) => `${k}: ${v.replace(/\s*\n\s*/g, "; ")}`);
  const header = ["---", `title: ${title}`, `url: ${url}`, `categories: ${[...categories].join(", ")}`,
    ...(converted.infoboxType ? [`infobox: ${converted.infoboxType}`, ...fields] : []), "---"].join("\n");
  const pageText = `${header}\n\n# ${title}\n\n${converted.markdown}\n`;
  pagePath(title, folder);
  extractFacts(content);
  const sections = sectionsOf(pageText);
  noticeSections(pageText, sections);
  outOfDateSections(pageText, sections);
  sections.map((s) => ownText(pageText, s));
  if (folder === "guides/training" && guideSkill(title)) trainingMethods(pageText);
  if (title === "Optimal quest guide") questOrder(pageText);
  if (isQuickGuide(folder)) questSteps(content, title, url);
  if (isQuestFolder(folder)) {
    questDetails(content, title);
    walkthroughSteps(content, title, url);
  }
  return true;
}

const times: number[] = [];
for (let run = 0; run < Number(runsArg ?? 5); run++) {
  const t = performance.now();
  let written = 0;
  for (const r of records) if (build(r.title, r.input)) written++;
  const ms = performance.now() - t;
  console.log(`run ${run + 1}: ${records.length} pages (${written} written) in ${ms.toFixed(0)} ms`);
  times.push(ms);
}
times.sort((a, b) => a - b);
console.log(`median ${times[Math.floor(times.length / 2)].toFixed(0)} ms, best ${times[0].toFixed(0)} ms`);
