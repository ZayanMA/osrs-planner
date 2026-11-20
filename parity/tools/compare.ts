/**
 * Diffs the TS and Rust backends' tool-call results case by case (issue #86's acceptance check):
 * both are given the same cases.json in the same order against the same fixture, so whatever
 * differs is a real difference in what the model would be sent, not a quirk of the run.
 *
 * Reuses lib/compare.ts's normalise() (the same key-based timestamp/id replacement the HTTP
 * parity harness uses), then goes one step further: a tool's `output` is itself a JSON *string*
 * (not a parsed body, the way an HTTP response is), and an id can show up embedded inside other
 * text rather than as a whole field's value — a plan's `link` is `"#plan/<uuid>"`, not just
 * `"<uuid>"`, and `step.detail`/`step.label` are plain strings a normalised id substring still
 * has to be caught in. So after the key-based pass, every string anywhere in the tree (including
 * `step.label`/`step.detail`, which aren't nested under `output` at all) gets a second,
 * string-level pass that blanks out anything UUID- or ISO-timestamp-shaped.
 */
import { normalise } from "../lib/compare.js";

export interface CaseResult {
  case: number;
  name: string;
  args: unknown;
  ok: boolean;
  output: string;
  step: {
    name: string;
    label: string;
    detail?: string;
    sources: { title: string; url: string }[];
    ok: boolean;
    plan?: { id: string; title: string };
  };
}

const UUID_RE = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi;
const ISO_TIMESTAMP_RE = /\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z/g;

/** Blanks a generated id or timestamp wherever it appears inside a string, not just when the whole string is one (lib/compare.ts's normalise() only catches the latter, by object key). */
function scrubText(s: string): string {
  return s.replace(UUID_RE, "<id>").replace(ISO_TIMESTAMP_RE, "<timestamp>");
}

/** Recursively applies scrubText to every string left after normalise()'s key-based pass. */
function scrubDeep(value: unknown): unknown {
  if (typeof value === "string") return scrubText(value);
  if (Array.isArray(value)) return value.map(scrubDeep);
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, scrubDeep(v)]));
  return value;
}

/** A case's result, normalised for comparison: `output` parsed (falling back to the raw string if it isn't JSON — an error message never is) so its fields get the same key-based treatment as everything else, then both passes applied to the whole thing including `step`. */
function normaliseCase(r: CaseResult): unknown {
  let output: unknown;
  try {
    output = JSON.parse(r.output);
  } catch {
    output = r.output;
  }
  return scrubDeep(normalise({ ok: r.ok, output, step: r.step }));
}

export function compareRuns(ts: CaseResult[], rust: CaseResult[]): { differences: string[]; total: number } {
  const total = Math.max(ts.length, rust.length);
  const differences: string[] = [];
  for (let i = 0; i < total; i++) {
    const a = ts[i];
    const b = rust[i];
    if (!a || !b) {
      differences.push(`Case ${i}: ${!a ? "missing from TS output" : `missing from Rust output (TS ran "${a?.name}")`}`);
      continue;
    }
    if (a.name !== b.name) {
      differences.push(`Case ${i}: name differs — TS "${a.name}" vs Rust "${b.name}"`);
      continue;
    }
    const na = JSON.stringify(normaliseCase(a), null, 2);
    const nb = JSON.stringify(normaliseCase(b), null, 2);
    if (na !== nb) {
      differences.push(`Case ${i} (${a.name}, args ${JSON.stringify(a.args)}):\n  TS:   ${na}\n  Rust: ${nb}`);
    }
  }
  return { differences, total };
}
