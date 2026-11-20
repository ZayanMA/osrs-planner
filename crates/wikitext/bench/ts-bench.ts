/**
 * The TS half of the parser benchmark (issue #84): times the same calls golden.ts's buildRecord
 * made, for every page of a golden dump, so it can be compared with examples/bench.rs. Reading and
 * parsing the JSONL isn't timed.
 *
 * This repo's own backend/ was deleted once the Rust port replaced it (#95), so this now needs a
 * separate checkout of a commit that still has it (e.g. `git worktree add ../ts-backend main`,
 * run from the repo root) — set TS_BACKEND_DIR if that checkout isn't at the default sibling
 * path. Run with that checkout's own tsx, from its backend/ (for its node_modules):
 *   <ts-backend>/backend/node_modules/.bin/tsx ts-bench.ts <dump dir> [runs]
 */
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../../..");
const tsBackendSrc = path.join(
  process.env.TS_BACKEND_DIR ?? path.join(repoRoot, "../ts-backend"),
  "backend/src",
);
const tsImport = (rel: string) => pathToFileURL(path.join(tsBackendSrc, rel)).href;

const { wikiUrl } = await import(tsImport("osrs/wiki.js"));
const { extractFacts } = await import(tsImport("wiki/facts.js"));
const { classify, isQuestFolder, isQuickGuide, pagePath } = await import(tsImport("wiki/mirror.js"));
const { questDetails, questSteps, walkthroughSteps } = await import(tsImport("wiki/questGuide.js"));
const { guideSkill, noticeSections, outOfDateSections, ownText, questOrder, sectionsOf, trainingMethods } =
  await import(tsImport("wiki/sections.js"));
const { convertWikitext } = await import(tsImport("wiki/wikitext.js"));
type ConvertOptions = { links?: boolean; images?: boolean };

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
