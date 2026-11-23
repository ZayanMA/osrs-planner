// Runs the TS side of the #83 parity harness: the queries in queries.json against the real wiki.db
// copy, through the real `runInWorker` (the per-query child process) with the same validation and
// char-truncation `queryWikiDb` applies — reimplemented here only so `money_makers` queries can use
// our generated fixture instead of `loadMoneyMakers()`'s network call, everything else is the real
// backend code, unmodified. This repo's own backend/ was deleted once the Rust port replaced it
// (#95); TS_BACKEND_DIR (default sibling ../ts-backend — see parity/README.md) points at a
// separate checkout that still has it.
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const tsBackendSrc = path.join(
  process.env.TS_BACKEND_DIR ?? path.join(here, "../../../../ts-backend"),
  "backend/src",
);
const tsImport = (rel: string) => pathToFileURL(path.join(tsBackendSrc, rel)).href;
const { runInWorker } = await import(tsImport("wiki/query.js"));
type QueryJob = any;
const { dbPath } = await import(tsImport("wiki/db.js"));
const dbDir = process.argv[2] ?? path.join(here, "db-copy");
const runs = Number(process.argv[3] ?? "1");

const MAX_CHARS = 10_000;

const queries = JSON.parse(readFileSync(path.join(here, "queries.json"), "utf8"));
// queryWorker.ts expects the rich `MoneyMaker[]` (it computes url/requirements/missing itself via
// wikiUrl/requirementsText/missingFor) — the real input shape, straight from our hand-written
// fixture. The Rust side instead takes money-makers.generated.json, the same fixture already run
// through those same TS functions (see prep_fixtures.ts), since planner-wiki's MoneyMakerRow takes
// them precomputed.
const moneyMakers = JSON.parse(readFileSync(path.join(here, "sample-money-makers.json"), "utf8"));
const player = JSON.parse(readFileSync(path.join(here, "query-player.generated.json"), "utf8"));

// A plain-data QueryPlayer shape (snake_case, matching the Rust side) -> the rich shape queryWorker.ts
// expects (camelCase Player-ish fields it actually reads).
function toTsPlayer(p: typeof player) {
  return {
    username: p.username,
    combatLevel: p.combat_level,
    totalLevel: p.total_level,
    levels: Object.fromEntries(p.levels),
    quests: p.quests ? { completed: p.quests.completed, inProgress: p.quests.in_progress, notStarted: p.quests.not_started } : null,
    diaries: Object.fromEntries(p.diaries),
  };
}

// Same three checks as queryWikiDb's guard, word for word.
function validate(sql: string): { statement: string } | { error: string } {
  const statement = sql.trim().replace(/;\s*$/, "");
  if (!/^(select|with)\b/i.test(statement)) return { error: "Only a single SELECT (or WITH ... SELECT) query is allowed." };
  if (/;/.test(statement.replace(/'(?:[^']|'')*'/g, ""))) return { error: "Only one statement per query." };
  if (/\battach\b|\bpragma\b/i.test(statement.replace(/'(?:[^']|'')*'/g, ""))) return { error: "ATTACH and PRAGMA aren't allowed." };
  return { statement };
}

async function runOne(q: any, timeoutMs: number): Promise<{ result: unknown; ms: number }> {
  const validated = validate(q.sql);
  if ("error" in validated) return { result: { error: validated.error }, ms: 0 };

  const job: QueryJob = {
    file: dbPath(dbDir),
    sql: validated.statement,
    player: q.usesPlayer ? toTsPlayer(player) : undefined,
    moneyMakers: q.usesMoneyMakers ? moneyMakers : undefined,
    freeToPlay: !!q.freeToPlay,
    maxRows: 200,
  };

  const start = performance.now();
  const result = await runInWorker(job, timeoutMs);
  const ms = performance.now() - start;
  if ("error" in result) return { result, ms };

  let chars = JSON.stringify(result.columns).length;
  let keep = 0;
  for (const row of result.rows) {
    chars += JSON.stringify(row).length + 1;
    if (chars > MAX_CHARS) break;
    keep++;
  }
  return {
    result: {
      columns: result.columns,
      rows: result.rows.slice(0, keep),
      rowCount: keep,
      more: result.more || keep < result.rows.length,
      truncated: keep < result.rows.length,
    },
    ms,
  };
}

async function main() {
  const out: Record<string, unknown> = {};
  const timings: Record<string, number[]> = {};
  for (const q of queries) {
    timings[q.id] = [];
  }
  for (let r = 0; r < runs; r++) {
    for (const q of queries) {
      const timeoutMs = q.expectTimeout ? 2000 : 5000; // shorter timeout for the one query meant to time out, so the suite stays fast
      const { result, ms } = await runOne(q, timeoutMs);
      if (r === 0) out[q.id] = result;
      timings[q.id].push(ms);
    }
  }
  writeFileSync(path.join(here, "ts-results.json"), JSON.stringify(out, null, 2));
  writeFileSync(path.join(here, "ts-timings.json"), JSON.stringify(timings, null, 2));
  console.log(`Ran ${queries.length} queries x ${runs} run(s). Wrote ts-results.json and ts-timings.json.`);
}

main();
