import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));

/** The parity/ folder itself. */
export const PARITY_ROOT = path.resolve(here, "..");
/** The repo root, one level up from parity/. */
export const REPO_ROOT = path.resolve(PARITY_ROOT, "..");
/** Where parity/ puts everything it generates: fixtures, per-run data copies and logs. Gitignored. */
export const GENERATED_ROOT = path.join(PARITY_ROOT, ".generated");

/**
 * Where the TS backend being compared against lives. This repo's own `backend/` was deleted once
 * the Rust port replaced it (#95), so proving parity now needs a separate checkout of a commit
 * that still has it — `main`, until this branch merges. Defaults to a sibling `ts-backend/` next
 * to this repo's root, the path `git worktree add ../ts-backend main` (run from the repo root)
 * creates; override with the `TS_BACKEND_DIR` env var for a checkout elsewhere. See parity/README.md.
 */
export const TS_BACKEND_DIR = path.resolve(process.env.TS_BACKEND_DIR ?? path.join(REPO_ROOT, "../ts-backend"));
