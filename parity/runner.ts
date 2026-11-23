/**
 * The parity harness: starts two backend builds on separate copies of the same fixture data,
 * sends them the same list of requests (parity/requests.ts), and diffs the normalised JSON
 * responses. Prints a result per route and exits non-zero if anything differs.
 *
 * Usage (see parity/README.md for more):
 *   backend/node_modules/.bin/tsx parity/runner.ts
 *   backend/node_modules/.bin/tsx parity/runner.ts --a "node dist/index.js" --a-cwd backend --b "cargo run -p osrs-planner --release" --b-cwd .
 *
 * With no --a/--b, both sides run the TS backend against itself (via tsx), which must come back
 * with zero differences — that's the harness proving itself before a Rust backend exists to
 * compare against (see #82).
 */
import { cp, mkdir, readFile, readdir, rm } from "node:fs/promises";
import path from "node:path";
import { buildFixture, FIXTURE_USERNAME } from "./fixtures/build.js";
import { startBackend, type BackendHandle } from "./lib/backend.js";
import { diffNormalised, normalise } from "./lib/compare.js";
import { freePort } from "./lib/freePort.js";
import { GENERATED_ROOT, TS_BACKEND_DIR } from "./lib/paths.js";
import { envFor } from "./lib/env.js";
import { startMockServer, type MockServer } from "./lib/mockServer.js";
import { REQUESTS, type StepContext } from "./requests.js";

interface Args { aCmd: string; aCwd: string; aLabel: string; bCmd: string; bCwd: string; bLabel: string; keep: boolean }

function parseArgs(argv: string[]): Args {
  const tsx = path.join(TS_BACKEND_DIR, "backend/node_modules/.bin/tsx");
  const defaultCmd = `${tsx} src/index.ts`;
  const defaultCwd = path.join(TS_BACKEND_DIR, "backend");
  const get = (flag: string, fallback: string) => {
    const i = argv.indexOf(flag);
    return i >= 0 && argv[i + 1] ? argv[i + 1] : fallback;
  };
  return {
    aCmd: get("--a", defaultCmd), aCwd: path.resolve(get("--a-cwd", defaultCwd)), aLabel: get("--a-label", "A"),
    bCmd: get("--b", defaultCmd), bCwd: path.resolve(get("--b-cwd", defaultCwd)), bLabel: get("--b-label", "B"),
    keep: argv.includes("--keep"),
  };
}

interface RouteResult { name: string; status: "ok" | "diff" | "error" | "skipped"; detail?: string }

async function fetchJson(baseUrl: string, step: { method: string; path: string; body?: unknown }): Promise<{ status: number; data: unknown }> {
  const res = await fetch(`${baseUrl}${step.path}`, {
    method: step.method,
    headers: step.body !== undefined ? { "content-type": "application/json" } : undefined,
    body: step.body !== undefined ? JSON.stringify(step.body) : undefined,
  });
  if (step.method === "DELETE" && res.status === 204) return { status: res.status, data: null };
  const text = await res.text();
  try {
    return { status: res.status, data: text ? JSON.parse(text) : null };
  } catch {
    return { status: res.status, data: text }; // Not JSON — shouldn't happen for a non-binary route.
  }
}

async function fetchBinary(baseUrl: string, p: string): Promise<{ status: number; length: number }> {
  const res = await fetch(`${baseUrl}${p}`);
  const buf = await res.arrayBuffer();
  return { status: res.status, length: buf.byteLength };
}

/** Every JSON file under a data dir, by its path relative to it. */
async function jsonFiles(dir: string): Promise<Map<string, unknown>> {
  const out = new Map<string, unknown>();
  let entries: string[] = [];
  try {
    entries = await readdir(dir, { recursive: true }) as string[];
  } catch {
    return out;
  }
  for (const rel of entries) {
    if (!rel.endsWith(".json") || rel === "wiki.db") continue;
    if (rel.split(path.sep)[0] === "wiki") continue; // The wiki copy isn't written by these requests; see requests.ts's "sync" TODO.
    try {
      out.set(rel.split(path.sep).join("/"), JSON.parse(await readFile(path.join(dir, rel), "utf8")));
    } catch {
      // Not JSON, or a half-written temp file; skip it.
    }
  }
  return out;
}

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi;

/**
 * Data files hold generated ids in places the response normaliser doesn't look: as values under
 * keys of their own (a tracked quest's "quest:<name>" → chat id), inside keys ("group:<hex8>"), and
 * in file names (chats/<uuid>.json). Blank those too, on top of normalise().
 */
function normaliseStored(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(normaliseStored);
  if (value && typeof value === "object") {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) out[k.replace(/^group:[0-9a-f]{8}$/i, "group:<id>")] = normaliseStored(v);
    return out;
  }
  return typeof value === "string" ? value.replace(UUID, "<id>") : value;
}

/**
 * Compares every JSON file (settings, chats, plans, quest-tracking) the two backends wrote, after
 * normalising. Files named after a generated id (each chat) can't be paired by name, so files whose
 * paths only differ by that id are compared as a set of contents.
 */
async function compareDataDirs(dirA: string, dirB: string): Promise<RouteResult[]> {
  const [a, b] = await Promise.all([jsonFiles(dirA), jsonFiles(dirB)]);
  const group = (files: Map<string, unknown>) => {
    const byPath = new Map<string, string[]>();
    for (const [p, json] of files) {
      const key = p.replace(UUID, "<id>");
      byPath.set(key, [...(byPath.get(key) ?? []), JSON.stringify(normaliseStored(normalise(json)), null, 2)]);
    }
    for (const list of byPath.values()) list.sort();
    return byPath;
  };
  const [ga, gb] = [group(a), group(b)];
  const results: RouteResult[] = [];
  for (const p of new Set([...ga.keys(), ...gb.keys()])) {
    const [la, lb] = [ga.get(p) ?? [], gb.get(p) ?? []];
    const name = `data file: ${p}${Math.max(la.length, lb.length) > 1 ? ` (${la.length} in A, ${lb.length} in B)` : ""}`;
    if (!lb.length) { results.push({ name, status: "diff", detail: "only in A's data dir" }); continue; }
    if (!la.length) { results.push({ name, status: "diff", detail: "only in B's data dir" }); continue; }
    const same = la.length === lb.length && la.every((x, i) => x === lb[i]);
    results.push(same ? { name, status: "ok" } : { name, status: "diff", detail: `  A: ${la.join("\n").slice(0, 2000)}\n  B: ${lb.join("\n").slice(0, 2000)}` });
  }
  return results;
}

/**
 * Starts `label`'s command pointed at `dataDir` (someone else's output) and checks it can read
 * the chats, plans and quest tracking written there — the file-format interoperability #82 asks
 * for, beyond the request-by-request comparison above.
 */
async function checkCrossRead(label: string, command: string, cwd: string, dataDir: string, mock: MockServer): Promise<RouteResult[]> {
  const port = await freePort();
  const results: RouteResult[] = [];
  let backend: BackendHandle | undefined;
  try {
    backend = await startBackend({ label: `${label} (cross-read)`, command, cwd, port, env: envFor(dataDir, port, mock) });
    for (const p of ["/api/chats", "/api/plans", `/api/quests/${encodeURIComponent(FIXTURE_USERNAME)}`, "/api/settings"]) {
      const res = await fetch(`${backend.baseUrl}${p}`);
      results.push(res.ok
        ? { name: `cross-read ${label} -> ${p}`, status: "ok" }
        : { name: `cross-read ${label} -> ${p}`, status: "error", detail: `HTTP ${res.status}` });
    }
  } catch (err) {
    results.push({ name: `cross-read ${label}`, status: "error", detail: err instanceof Error ? err.message : String(err) });
  } finally {
    await backend?.stop();
  }
  return results;
}

function printResult(r: RouteResult): void {
  const mark = { ok: "OK   ", diff: "DIFF ", error: "ERROR", skipped: "SKIP " }[r.status];
  console.log(`  ${mark} ${r.name}`);
  if (r.detail) console.log(r.detail.split("\n").map((l) => `    ${l}`).join("\n"));
}

async function main(): Promise<void> {
  const args = parseArgs(process.argv.slice(2));
  const runId = new Date().toISOString().replace(/[:.]/g, "-");
  const runDir = path.join(GENERATED_ROOT, "runs", runId);
  await mkdir(runDir, { recursive: true });

  console.log(`Parity run ${runId}`);
  console.log(`  A: ${args.aLabel} = ${args.aCmd} (cwd ${args.aCwd})`);
  console.log(`  B: ${args.bLabel} = ${args.bCmd} (cwd ${args.bCwd})`);

  const fixtureBase = path.join(runDir, "fixture-base");
  await buildFixture(fixtureBase);
  const dataA = path.join(runDir, "a", "data");
  const dataB = path.join(runDir, "b", "data");
  await cp(fixtureBase, dataA, { recursive: true });
  await cp(fixtureBase, dataB, { recursive: true });

  const mock = await startMockServer();
  const [portA, portB] = await Promise.all([freePort(), freePort()]);

  let a: BackendHandle | undefined;
  let b: BackendHandle | undefined;
  const results: RouteResult[] = [];
  try {
    [a, b] = await Promise.all([
      startBackend({ label: args.aLabel, command: args.aCmd, cwd: args.aCwd, port: portA, env: envFor(dataA, portA, mock) }),
      startBackend({ label: args.bLabel, command: args.bCmd, cwd: args.bCwd, port: portB, env: envFor(dataB, portB, mock) }),
    ]);
    console.log(`  A started in ${a.startupMs}ms, B started in ${b.startupMs}ms\n`);

    const ctxA: StepContext = {};
    const ctxB: StepContext = {};
    for (const step of REQUESTS) {
      if (step.skip) {
        results.push({ name: step.name, status: "skipped", detail: `TODO: ${step.skip}` });
        continue;
      }
      try {
        const pathA = typeof step.path === "function" ? step.path(ctxA) : step.path;
        const pathB = typeof step.path === "function" ? step.path(ctxB) : step.path;
        const bodyA = typeof step.body === "function" ? step.body(ctxA) : step.body;
        const bodyB = typeof step.body === "function" ? step.body(ctxB) : step.body;

        if (step.binary) {
          const [ra, rb] = await Promise.all([fetchBinary(a.baseUrl, pathA), fetchBinary(b.baseUrl, pathB)]);
          results.push(ra.status === rb.status && ra.length === rb.length
            ? { name: step.name, status: "ok" }
            : { name: step.name, status: "diff", detail: `  A: HTTP ${ra.status}, ${ra.length} bytes\n  B: HTTP ${rb.status}, ${rb.length} bytes` });
          continue;
        }

        const [ra, rb] = await Promise.all([
          fetchJson(a.baseUrl, { method: step.method, path: pathA, body: bodyA }),
          fetchJson(b.baseUrl, { method: step.method, path: pathB, body: bodyB }),
        ]);
        step.capture?.(ctxA, ra.data);
        step.capture?.(ctxB, rb.data);
        const statusDiff = ra.status !== rb.status ? `status: A=${ra.status} B=${rb.status}\n` : "";
        const bodyDiff = diffNormalised(ra.data, rb.data);
        results.push(statusDiff || bodyDiff
          ? { name: step.name, status: "diff", detail: `${statusDiff}${bodyDiff}` }
          : { name: step.name, status: "ok" });
      } catch (err) {
        results.push({ name: step.name, status: "error", detail: err instanceof Error ? err.message : String(err) });
      }
    }

    console.log("Per-route results:");
    for (const r of results) printResult(r);

    console.log("\nData files written (settings, chats, plans, quest-tracking):");
    const fileResults = await compareDataDirs(dataA, dataB);
    for (const r of fileResults) printResult(r);
    results.push(...fileResults);
  } finally {
    await Promise.all([a?.stop(), b?.stop()]);
  }

  console.log("\nCross-read: each backend started on the other's data dir");
  const [crossA, crossB] = await Promise.all([
    checkCrossRead(args.aLabel, args.aCmd, args.aCwd, dataB, mock),
    checkCrossRead(args.bLabel, args.bCmd, args.bCwd, dataA, mock),
  ]);
  for (const r of [...crossA, ...crossB]) printResult(r);
  results.push(...crossA, ...crossB);

  await mock.stop();
  if (!args.keep) await rm(runDir, { recursive: true, force: true });

  const diffs = results.filter((r) => r.status === "diff" || r.status === "error");
  const skipped = results.filter((r) => r.status === "skipped").length;
  console.log(`\n${diffs.length} of ${results.length - skipped} compared routes differ (${skipped} skipped, see TODOs above).`);
  process.exit(diffs.length ? 1 : 0);
}

await main();
