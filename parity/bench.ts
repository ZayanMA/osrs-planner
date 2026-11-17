/**
 * Benchmarks one or two backend builds on the same fixture: startup time, idle memory, wiki_query-
 * equivalent latency (GET /api/wiki/search, which hits wiki.db the same way the AI's wiki_query
 * tool does) and a quest guide load. Prints a table per backend — the before/after numbers #96
 * (the tracking issue) wants for the Rust port.
 *
 * Usage:
 *   backend/node_modules/.bin/tsx parity/bench.ts
 *   backend/node_modules/.bin/tsx parity/bench.ts --a "node dist/index.js" --a-cwd backend --a-label TS \
 *     --b "cargo run -p osrs-planner --release" --b-cwd . --b-label Rust
 *   backend/node_modules/.bin/tsx parity/bench.ts --runs 100
 */
import { mkdir, rm } from "node:fs/promises";
import path from "node:path";
import { buildFixture, FIXTURE_QUEST } from "./fixtures/build.js";
import { startBackend, type BackendHandle } from "./lib/backend.js";
import { envFor } from "./lib/env.js";
import { freePort } from "./lib/freePort.js";
import { GENERATED_ROOT } from "./lib/paths.js";
import { startMockServer } from "./lib/mockServer.js";

interface Args { targets: { label: string; cmd: string; cwd: string }[]; runs: number; keep: boolean }

function parseArgs(argv: string[]): Args {
  const tsx = path.resolve(import.meta.dirname, "../backend/node_modules/.bin/tsx");
  const defaultCwd = path.resolve(import.meta.dirname, "../backend");
  const defaultCmd = `${tsx} src/index.ts`;
  const get = (flag: string, fallback?: string) => {
    const i = argv.indexOf(flag);
    return i >= 0 && argv[i + 1] ? argv[i + 1] : fallback;
  };
  const targets = [
    { label: get("--a-label", "A")!, cmd: get("--a", defaultCmd)!, cwd: path.resolve(get("--a-cwd", defaultCwd)!) },
  ];
  // --b is optional: with just one backend, bench still prints its row (useful on its own, before a Rust build exists).
  if (get("--b")) targets.push({ label: get("--b-label", "B")!, cmd: get("--b")!, cwd: path.resolve(get("--b-cwd", defaultCwd)!) });
  return { targets, runs: Number(get("--runs", "50")), keep: argv.includes("--keep") };
}

async function timeIt<T>(fn: () => Promise<T>): Promise<{ ms: number; value: T }> {
  const start = performance.now();
  const value = await fn();
  return { ms: performance.now() - start, value };
}

function percentile(sorted: number[], p: number): number {
  const idx = Math.min(sorted.length - 1, Math.floor((p / 100) * sorted.length));
  return sorted[idx];
}

interface Stats { p50: number; p95: number; mean: number }

async function latencyStats(url: string, runs: number): Promise<Stats> {
  const times: number[] = [];
  for (let i = 0; i < runs; i++) {
    const { ms } = await timeIt(() => fetch(url));
    times.push(ms);
  }
  times.sort((a, b) => a - b);
  return { p50: percentile(times, 50), p95: percentile(times, 95), mean: times.reduce((a, b) => a + b, 0) / times.length };
}

const fmtMs = (n: number) => `${n.toFixed(1)}ms`;
const fmtMb = (bytes: number | undefined) => (bytes === undefined ? "n/a" : `${(bytes / 1e6).toFixed(1)}MB`);

async function benchOne(target: Args["targets"][number], dataDir: string, mock: Awaited<ReturnType<typeof startMockServer>>, runs: number) {
  const port = await freePort();
  const backend: BackendHandle = await startBackend({ label: target.label, command: target.cmd, cwd: target.cwd, port, env: envFor(dataDir, port, mock) });
  try {
    // Idle RSS: sampled right after the first successful request, before any load.
    const idleRss = await backend.rssBytes();

    const search = await latencyStats(`${backend.baseUrl}/api/wiki/search?q=dragon`, runs);
    const guide = await latencyStats(`${backend.baseUrl}/api/quest-guide/${encodeURIComponent(FIXTURE_QUEST)}`, Math.min(runs, 20));
    const loadedRss = await backend.rssBytes();

    return { label: target.label, startupMs: backend.startupMs, idleRss, loadedRss, search, guide };
  } finally {
    await backend.stop();
  }
}

function printTable(rows: Awaited<ReturnType<typeof benchOne>>[]): void {
  const cols: [string, (r: typeof rows[number]) => string][] = [
    ["backend", (r) => r.label],
    ["startup", (r) => fmtMs(r.startupMs)],
    ["idle RSS", (r) => fmtMb(r.idleRss)],
    ["RSS after load", (r) => fmtMb(r.loadedRss)],
    ["wiki_query p50", (r) => fmtMs(r.search.p50)],
    ["wiki_query p95", (r) => fmtMs(r.search.p95)],
    ["quest guide p50", (r) => fmtMs(r.guide.p50)],
    ["quest guide p95", (r) => fmtMs(r.guide.p95)],
  ];
  const widths = cols.map(([name, get]) => Math.max(name.length, ...rows.map((r) => get(r).length)));
  const line = (cells: string[]) => cells.map((c, i) => c.padEnd(widths[i])).join("  ");
  console.log(line(cols.map(([name]) => name)));
  console.log(line(widths.map((w) => "-".repeat(w))));
  for (const r of rows) console.log(line(cols.map(([, get]) => get(r))));
}

async function main(): Promise<void> {
  const args = parseArgs(process.argv.slice(2));
  const runDir = path.join(GENERATED_ROOT, "bench", new Date().toISOString().replace(/[:.]/g, "-"));
  await mkdir(runDir, { recursive: true });
  const fixtureBase = path.join(runDir, "fixture-base");
  await buildFixture(fixtureBase);

  const mock = await startMockServer();
  const rows: Awaited<ReturnType<typeof benchOne>>[] = [];
  try {
    for (const target of args.targets) {
      // Each backend gets its own copy, so one benchmark run's writes (the wiki map's cache file,
      // which GET /api/wiki/search builds on first use) can't affect the other's numbers.
      const dataDir = path.join(runDir, target.label.replace(/\W+/g, "_"), "data");
      await mkdir(path.dirname(dataDir), { recursive: true });
      const { cp } = await import("node:fs/promises");
      await cp(fixtureBase, dataDir, { recursive: true });
      console.log(`Benchmarking ${target.label} (${target.cmd})...`);
      rows.push(await benchOne(target, dataDir, mock, args.runs));
    }
  } finally {
    await mock.stop();
  }

  console.log(`\n${args.runs} runs for wiki_query latency, ${Math.min(args.runs, 20)} for the quest guide:\n`);
  printTable(rows);

  if (!args.keep) await rm(runDir, { recursive: true, force: true });
  // fetch()'s keep-alive sockets to the (now-stopped) backends can otherwise leave the process
  // waiting on handles nothing else needs.
  process.exit(0);
}

await main();
