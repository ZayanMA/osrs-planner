#!/usr/bin/env node
// Diffs ts-results.json against rust-results.json (both written by ts_run.ts / parity_runner.rs
// against the same wiki.db copy) and reports p50/p95 latency from ts-timings.json/rust-timings.json.
// Numbers compare loosely (1e-9) so float formatting differences between node:sqlite and
// serde_json (e.g. "5" vs "5.0") don't register as a mismatch.
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const tsResults = JSON.parse(readFileSync(path.join(here, "ts-results.json"), "utf8"));
const rustResults = JSON.parse(readFileSync(path.join(here, "rust-results.json"), "utf8"));
const tsTimings = JSON.parse(readFileSync(path.join(here, "ts-timings.json"), "utf8"));
const rustTimings = JSON.parse(readFileSync(path.join(here, "rust-timings.json"), "utf8"));
const queries = JSON.parse(readFileSync(path.join(here, "queries.json"), "utf8"));

function deepEqual(a, b) {
  if (typeof a === "number" && typeof b === "number") return Math.abs(a - b) < 1e-9 || (Number.isNaN(a) && Number.isNaN(b));
  if (a === b) return true;
  if (a === null || b === null) return a === b;
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    return a.every((v, i) => deepEqual(v, b[i]));
  }
  if (typeof a === "object" && typeof b === "object") {
    const keys = new Set([...Object.keys(a), ...Object.keys(b)]);
    return [...keys].every((k) => deepEqual(a[k], b[k]));
  }
  return false;
}

function percentile(sorted, p) {
  const idx = Math.min(sorted.length - 1, Math.floor((p / 100) * sorted.length));
  return sorted[idx];
}

let failures = 0;
for (const q of queries) {
  const ts = tsResults[q.id];
  const rust = rustResults[q.id];
  if (ts === undefined || rust === undefined) {
    console.error(`MISSING  ${q.id}: ts=${ts !== undefined} rust=${rust !== undefined}`);
    failures++;
    continue;
  }
  if (!deepEqual(ts, rust)) {
    console.error(`MISMATCH ${q.id}`);
    console.error("  ts:  ", JSON.stringify(ts).slice(0, 500));
    console.error("  rust:", JSON.stringify(rust).slice(0, 500));
    failures++;
  }
}

console.log(`\n${queries.length - failures}/${queries.length} queries match.`);

console.log("\nLatency (ms), p50/p95 over all runs:");
console.log("query".padEnd(42), "ts p50".padStart(10), "ts p95".padStart(10), "rust p50".padStart(10), "rust p95".padStart(10));
let tsAll = [];
let rustAll = [];
for (const q of queries) {
  const t = [...(tsTimings[q.id] ?? [])].sort((a, b) => a - b);
  const r = [...(rustTimings[q.id] ?? [])].sort((a, b) => a - b);
  tsAll.push(...t);
  rustAll.push(...r);
  if (!t.length || !r.length) continue;
  console.log(
    q.id.padEnd(42),
    percentile(t, 50).toFixed(2).padStart(10),
    percentile(t, 95).toFixed(2).padStart(10),
    percentile(r, 50).toFixed(2).padStart(10),
    percentile(r, 95).toFixed(2).padStart(10),
  );
}
tsAll.sort((a, b) => a - b);
rustAll.sort((a, b) => a - b);
console.log("-".repeat(90));
console.log(
  "OVERALL".padEnd(42),
  percentile(tsAll, 50).toFixed(2).padStart(10),
  percentile(tsAll, 95).toFixed(2).padStart(10),
  percentile(rustAll, 50).toFixed(2).padStart(10),
  percentile(rustAll, 95).toFixed(2).padStart(10),
);

if (failures > 0) {
  console.error(`\n${failures} quer${failures === 1 ? "y" : "ies"} mismatched.`);
  process.exit(1);
}
