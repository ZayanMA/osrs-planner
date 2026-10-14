import { fork } from "node:child_process";
import { existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { loadMoneyMakers, type MoneyMaker } from "../osrs/moneyMakers.js";
import type { Player } from "../osrs/player.js";
import { dbPath } from "./db.js";

/** Running read-only SQL against the wiki database for wiki_query. */

const TIMEOUT_MS = 5_000;
const MAX_ROWS = 200;
/** Roughly what the model gets back at most; longer results are cut to whole rows. */
const MAX_CHARS = 10_000;

export interface QueryJob {
  file: string;
  sql: string;
  player?: Player;
  /** Only loaded when the query uses the money_maker tables. */
  moneyMakers?: MoneyMaker[];
  /** Free-to-play mode: hide members pages and money makers (see f2p.ts). */
  freeToPlay?: boolean;
  maxRows: number;
}

export type QueryResult =
  | { columns: string[]; rows: unknown[][]; rowCount: number; more: boolean; truncated: boolean }
  | { error: string };

export function databaseAvailable(): boolean {
  return existsSync(dbPath());
}

// The worker is a .ts file under tsx (dev) and .js once built.
const here = fileURLToPath(import.meta.url);
const workerFile = path.join(path.dirname(here), `queryWorker${path.extname(here)}`);

/**
 * Runs one query in a child process, so it can't block the server and is killed if it takes too long.
 * Trusts the SQL: queryWikiDb checks the model's queries before they get here.
 */
export function runInWorker(job: QueryJob, timeoutMs = TIMEOUT_MS): Promise<{ columns: string[]; rows: unknown[][]; more: boolean } | { error: string }> {
  return new Promise((resolve) => {
    const child = fork(workerFile, { stdio: ["ignore", "ignore", "inherit", "ipc"] });
    child.send(job);
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      resolve({ error: `The query took longer than ${timeoutMs / 1000}s and was stopped. Narrow it, add LIMIT, or bound recursive queries.` });
    }, timeoutMs);
    child.once("message", (m: { columns: string[]; rows: unknown[][]; more: boolean } | { error: string }) => {
      clearTimeout(timer);
      resolve(m);
    });
    child.once("error", (err) => {
      clearTimeout(timer);
      resolve({ error: err.message });
    });
    child.once("exit", (code) => {
      clearTimeout(timer);
      // Only matters if it died before answering; a promise resolves once.
      resolve({ error: `The query process exited unexpectedly (code ${code}).` });
    });
  });
}

export async function queryWikiDb(sql: string, player?: Player, { freeToPlay = false }: { freeToPlay?: boolean } = {}): Promise<QueryResult> {
  const statement = sql.trim().replace(/;\s*$/, "");
  if (!/^(select|with)\b/i.test(statement)) return { error: "Only a single SELECT (or WITH ... SELECT) query is allowed." };
  if (/;/.test(statement.replace(/'(?:[^']|'')*'/g, ""))) return { error: "Only one statement per query." };
  if (/\battach\b|\bpragma\b/i.test(statement.replace(/'(?:[^']|'')*'/g, ""))) return { error: "ATTACH and PRAGMA aren't allowed." };

  const result = await runInWorker({
    file: dbPath(),
    sql: statement,
    player,
    moneyMakers: /money_maker/i.test(statement) ? await loadMoneyMakers() : undefined,
    freeToPlay,
    maxRows: MAX_ROWS,
  });
  if ("error" in result) return result;

  // Keep whole rows, up to the size limit.
  let chars = JSON.stringify(result.columns).length;
  let keep = 0;
  for (const row of result.rows) {
    chars += JSON.stringify(row).length + 1;
    if (chars > MAX_CHARS) break;
    keep++;
  }
  return {
    columns: result.columns,
    rows: result.rows.slice(0, keep),
    rowCount: keep,
    more: result.more || keep < result.rows.length,
    truncated: keep < result.rows.length,
  };
}
