/**
 * Normalises the volatile parts of a JSON response (timestamps, generated ids) so two backends'
 * answers can be compared for equality even though each ran its own clock and its own randomUUID.
 */

/** Object keys whose string value is a point in time, wherever they appear in the tree. */
const TIMESTAMP_KEYS = new Set([
  "createdAt", "updatedAt", "addedAt", "startedAt", "finishedAt", "checkedAt", "syncedAt",
  "timestamp", "wikisyncUpdated", "questExportUpdated",
]);

/** Object keys whose string value is a generated id (a chat's UUID, a group's random hex8, a session id). */
const ID_KEYS = new Set(["id", "chatId", "group", "parent", "session"]);

/** Object keys whose numeric value is a point in time or otherwise tied to this filesystem/run (a file's mtime). */
const TIMESTAMP_NUMBER_KEYS = new Set(["mtimeMs"]);

const ID_LIKE = /^[0-9a-f-]{4,36}$/i;

export function normalise(value: unknown, key?: string): unknown {
  if (Array.isArray(value)) return value.map((v) => normalise(v));
  if (value && typeof value === "object") {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) out[k] = normalise(v, k);
    return out;
  }
  if (key && typeof value === "number" && TIMESTAMP_NUMBER_KEYS.has(key)) return "<timestamp>";
  if (typeof value === "string" && key) {
    if (TIMESTAMP_KEYS.has(key)) return "<timestamp>";
    // "session" itself is an object (handled by the recursion above); only its string id matters here.
    if (ID_KEYS.has(key) && key !== "session" && ID_LIKE.test(value)) return "<id>";
  }
  return value;
}

/** A deep-equal-after-normalising diff: empty string if the two values match, else a human-readable summary. */
export function diffNormalised(a: unknown, b: unknown): string {
  const na = JSON.stringify(normalise(a), null, 2);
  const nb = JSON.stringify(normalise(b), null, 2);
  if (na === nb) return "";
  return `  A: ${na.slice(0, 2000)}\n  B: ${nb.slice(0, 2000)}`;
}
