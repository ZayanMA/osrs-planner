import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));

/** The parity/ folder itself. */
export const PARITY_ROOT = path.resolve(here, "..");
/** The repo root, one level up from parity/. */
export const REPO_ROOT = path.resolve(PARITY_ROOT, "..");
/** Where parity/ puts everything it generates: fixtures, per-run data copies and logs. Gitignored. */
export const GENERATED_ROOT = path.join(PARITY_ROOT, ".generated");
