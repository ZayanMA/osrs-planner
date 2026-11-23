/**
 * Orchestrates the tool-output parity check (issue #86): builds one fixture, copies it once per
 * backend (so writes in one run never leak into the other's starting state), starts one mock
 * server shared by both, runs every case in cases.json through each backend's own tool registry
 * (run-ts.ts; the Rust example crates/agent/examples/tool_cases.rs), then diffs the two backends'
 * output case by case (compare.ts) and prints the result.
 *
 * Run from the repo root: `npm run parity:tools` (package.json's own script), or directly:
 *   backend/node_modules/.bin/tsx parity/tools/run.ts
 *
 * Exits non-zero if any case differs (or a backend fails to run at all), the same convention
 * parity/runner.ts uses, so this is a normal CI-style pass/fail check too.
 */
import { spawn } from "node:child_process";
import { cp, mkdir, mkdtemp, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { buildFixture } from "../fixtures/build.js";
import { startMockServer } from "../lib/mockServer.js";
import { REPO_ROOT, TS_BACKEND_DIR } from "../lib/paths.js";
import { compareRuns, type CaseResult } from "./compare.js";

const here = path.dirname(fileURLToPath(import.meta.url));

/** Runs a command, collecting stdout/stderr; rejects only if the process itself can't start. */
function run(command: string, args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<{ code: number | null; stdout: string; stderr: string }> {
  return new Promise((resolve, reject) => {
    const proc = spawn(command, args, { cwd, env });
    let stdout = "";
    let stderr = "";
    proc.stdout.on("data", (d) => (stdout += d));
    proc.stderr.on("data", (d) => (stderr += d));
    proc.once("error", reject);
    proc.once("close", (code) => resolve({ code, stdout, stderr }));
  });
}

/** Parses a backend's JSONL output into one CaseResult per line, skipping any non-JSON log lines (e.g. buildFixture's own console.log, which only run.ts's own fixture build produces — the backends themselves don't). */
function parseJsonl(output: string): CaseResult[] {
  const results: CaseResult[] = [];
  for (const line of output.split("\n")) {
    if (!line.trim().startsWith("{")) continue;
    results.push(JSON.parse(line));
  }
  return results;
}

async function main() {
  const root = await mkdtemp(path.join(os.tmpdir(), "osrs-planner-tool-parity-"));
  const baseDir = path.join(root, "base");
  const tsDir = path.join(root, "ts", "data");
  const rustDir = path.join(root, "rust", "data");

  console.log(`Building fixture in ${baseDir}`);
  await buildFixture(baseDir);
  await mkdir(path.dirname(tsDir), { recursive: true });
  await mkdir(path.dirname(rustDir), { recursive: true });
  await cp(baseDir, tsDir, { recursive: true });
  await cp(baseDir, rustDir, { recursive: true });

  console.log("Starting the mock server");
  const mock = await startMockServer();
  const envFor = (dataDir: string): NodeJS.ProcessEnv => {
    const env = { ...process.env };
    delete env.OSRS_PLANNER_HOME;
    return {
      ...env,
      DATA_DIR: dataDir,
      HISCORES_BASE_URL: mock.bases.hiscores,
      WIKISYNC_BASE_URL: mock.bases.wikiSync,
      PRICES_BASE_URL: mock.bases.prices,
      WIKI_BASE_URL: mock.bases.wiki,
    };
  };

  try {
    console.log("Running cases through the TS backend");
    const tsxBin = path.join(TS_BACKEND_DIR, "backend/node_modules/.bin/tsx");
    const ts = await run(tsxBin, [path.join(here, "run-ts.ts")], REPO_ROOT, envFor(tsDir));
    if (ts.code !== 0) {
      console.error(ts.stderr);
      throw new Error(`run-ts.ts exited with code ${ts.code}`);
    }

    console.log("Running cases through the Rust backend (cargo run, debug build)");
    const rust = await run(
      "cargo",
      ["run", "--quiet", "-p", "planner-agent", "--example", "tool_cases"],
      REPO_ROOT,
      envFor(rustDir),
    );
    if (rust.code !== 0) {
      console.error(rust.stderr);
      throw new Error(`tool_cases exited with code ${rust.code}`);
    }

    const tsResults = parseJsonl(ts.stdout);
    const rustResults = parseJsonl(rust.stdout);

    const genDir = path.join(REPO_ROOT, "parity/.generated/tools");
    await mkdir(genDir, { recursive: true });
    await writeFile(path.join(genDir, "ts.jsonl"), ts.stdout);
    await writeFile(path.join(genDir, "rust.jsonl"), rust.stdout);

    const { differences, total } = compareRuns(tsResults, rustResults);
    if (differences.length === 0) {
      console.log(`${total} of ${total} cases match.`);
    } else {
      for (const d of differences) console.log(d);
      console.log(`${differences.length} of ${total} cases differ.`);
      process.exitCode = 1;
    }
  } finally {
    await mock.stop();
  }
}

await main();
