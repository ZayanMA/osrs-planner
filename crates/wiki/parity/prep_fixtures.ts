// Builds the money_makers / player fixtures the parity harness feeds to both the TS and Rust
// sides, so both get exactly the same data instead of two hand-written copies that could drift.
//
// planner-wiki (this crate) takes MoneyMakerRow with `requirements`/`missing` already computed
// (see crates/wiki/src/types.rs's doc comment) because that computation needs the real
// MoneyMaker/Player types that used to live in backend/src/osrs/moneyMakers.ts (now planner-osrs,
// #85). This repo's own backend/ was deleted once the Rust port replaced it (#95); this script
// now reads those TS functions from a separate checkout (TS_BACKEND_DIR, default sibling
// ../ts-backend — see parity/README.md) and calls the real `requirementsText`/`missingFor`
// against our hand-written sample-money-makers.json and sample-player.json, writing out the
// finished rows both harnesses load verbatim.
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const tsBackendSrc = path.join(
  process.env.TS_BACKEND_DIR ?? path.join(here, "../../../../ts-backend"),
  "backend/src",
);
const tsImport = (rel: string) => pathToFileURL(path.join(tsBackendSrc, rel)).href;
const { missingFor, requirementsText } = await import(tsImport("osrs/moneyMakers.js"));
type MoneyMaker = any;
const { wikiUrl } = await import(tsImport("osrs/wiki.js"));
type Player = any;

const moneyMakers = JSON.parse(readFileSync(path.join(here, "sample-money-makers.json"), "utf8")) as MoneyMaker[];
const player = JSON.parse(readFileSync(path.join(here, "sample-player.json"), "utf8")) as Player;

const rows = moneyMakers.map((m) => ({
  page: m.page,
  url: wikiUrl(m.page),
  activity: m.activity,
  category: m.category,
  members: m.members,
  intensity: m.intensity,
  profit_per_hour: m.profitPerHour,
  recurring: m.recurring,
  profit_per_run: m.profitPerRun,
  run_minutes: m.runMinutes,
  recurrence: m.recurrence,
  requirements: requirementsText(m),
  other_requirements: m.otherRequirements,
  missing: missingFor(m, player),
  obsolete: m.obsolete,
  skills: m.skills.map((s) => ({ name: s.name, level: s.level ?? null, optional: s.optional })),
  quests: m.quests.map((q) => ({ name: q.name, level: null, optional: q.optional })),
}));

writeFileSync(path.join(here, "money-makers.generated.json"), JSON.stringify(rows, null, 2));

const queryPlayer = {
  username: player.username,
  combat_level: player.combatLevel,
  total_level: player.totalLevel,
  levels: Object.entries(player.levels),
  quests: player.quests
    ? { completed: player.quests.completed, in_progress: player.quests.inProgress, not_started: player.quests.notStarted }
    : null,
  diaries: Object.entries(player.diaries ?? {}),
};
writeFileSync(path.join(here, "query-player.generated.json"), JSON.stringify(queryPlayer, null, 2));

console.log("Wrote money-makers.generated.json and query-player.generated.json");
