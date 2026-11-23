/**
 * Runs every case in cases.json through the TS backend's own `runTool` (backend/src/tools.ts) —
 * the other half of the tool-output parity check (issue #86): proving the Rust port's tools
 * (crates/agent/examples/tool_cases.rs) give the model exactly what these do, case for case, not
 * just the same name/description/schema (tests/tools_parity.rs already covers that).
 *
 * Takes its data dir and external API base URLs from the environment — `run.ts` (the orchestrator
 * both this and the Rust example run under) builds one fixture, copies it once per backend, and
 * starts one mock server shared by both, the same way parity/runner.ts's HTTP harness does, so
 * this script doesn't build its own: DATA_DIR, HISCORES_BASE_URL, WIKISYNC_BASE_URL,
 * PRICES_BASE_URL, WIKI_BASE_URL (backend/src/config.ts's own env vars) must already be set.
 *
 * Cases run in one ordered sequence (not in isolation) because several of them are writes a later
 * case reads back — `track_quest` then `quest_progress`, `create_plan` then `get_plan`/
 * `update_plan`. A case can capture a value from its own result (so far only a created plan's
 * id, the one id a case can't know ahead of time) under a name with `"capture": "<name>"`; a
 * later case's args can reference it as the literal string `"$<name>"`, anywhere in the JSON tree
 * (recursively substituted before the case runs). Each backend captures and substitutes its own
 * run's ids, the same way parity/runner.ts's requests use a backend's own new chat/group id in
 * its own later steps.
 *
 * Output: one JSON line per case to stdout, `{ case, name, args, ok, output, step }` — `case` is
 * the case's index in cases.json, `args` the (substituted) input actually sent, and `ok`/`output`/
 * `step` straight from `runTool`'s own return shape. `compare.ts` reads this (and the Rust side's
 * matching output) back in.
 *
 * Run with the backend's own tsx, from the repo root (after setting the env vars above by hand,
 * or via `npm run parity:tools`, which does it for both backends):
 *   backend/node_modules/.bin/tsx parity/tools/run-ts.ts
 */
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { TS_BACKEND_DIR } from "../lib/paths.js";

const here = path.dirname(fileURLToPath(import.meta.url));

interface Case {
  name: string;
  args: unknown;
  context?: { username?: string; chatId?: string; freeToPlay?: boolean };
  capture?: string;
}

/** Recursively replaces any string exactly `"$name"` with `vars.name`, leaving everything else as is. */
function substitute(value: unknown, vars: Record<string, string>): unknown {
  if (typeof value === "string" && value.startsWith("$") && value.slice(1) in vars) return vars[value.slice(1)];
  if (Array.isArray(value)) return value.map((v) => substitute(v, vars));
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, substitute(v, vars)]));
  return value;
}

async function main() {
  for (const key of ["DATA_DIR", "HISCORES_BASE_URL", "WIKISYNC_BASE_URL", "PRICES_BASE_URL", "WIKI_BASE_URL"]) {
    if (!process.env[key]) throw new Error(`${key} must be set (see this file's own doc comment)`);
  }
  delete process.env.OSRS_PLANNER_HOME;

  // config.ts (and everything that imports it) reads these env vars once, at import time, so the
  // import has to happen after they're set — the same ordering fixtures/build.ts's buildWikiCopy
  // uses for the same reason.
  const { runTool } = await import(pathToFileURL(path.join(TS_BACKEND_DIR, "backend/src/tools.js")).href);

  const cases: Case[] = JSON.parse(await readFile(path.join(here, "cases.json"), "utf8"));
  const vars: Record<string, string> = {};

  for (let i = 0; i < cases.length; i++) {
    // A real session has gaps between calls; run back to back, two writes can land in the same
    // millisecond and tie on createdAt/updatedAt — which the Rust side, running independently
    // with its own clock and its own random ids, would then break differently (e.g. list_plans'
    // sort is stable on a tie, so it falls back to directory read order). A few ms apart avoids
    // the tie without slowing the run down meaningfully.
    await new Promise((r) => setTimeout(r, 5));
    const c = cases[i];
    const args = substitute(c.args, vars);
    const context = substitute(c.context ?? {}, vars) as { username?: string; chatId?: string; freeToPlay?: boolean };
    const result = await runTool(c.name, args, context);
    if (c.capture) {
      try {
        const data = JSON.parse(result.output);
        if (data && typeof data.id === "string") vars[c.capture] = data.id;
      } catch {
        // Not JSON, or no id: nothing to capture; a later case referencing it will just fail loudly.
      }
    }
    console.log(JSON.stringify({ case: i, name: c.name, args, ok: result.ok, output: result.output, step: result.step }));
  }
}

await main();
