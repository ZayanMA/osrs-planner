import { config } from "../config.js";

export class NotFoundError extends Error {}

export async function getJson<T>(url: string): Promise<T> {
  const res = await fetch(url, { headers: { "User-Agent": config.userAgent } });
  if (res.status === 404) throw new NotFoundError(`Not found: ${url}`);
  if (!res.ok) throw new Error(`HTTP ${res.status} from ${new URL(url).host}`);
  return (await res.json()) as T;
}

/** Tiny in-memory TTL cache; enough for a single-user self-hosted app. */
export function cached<A extends unknown[], R>(ttlMs: number, fn: (...args: A) => Promise<R>) {
  const store = new Map<string, { at: number; value: Promise<R> }>();
  return (...args: A): Promise<R> => {
    const key = JSON.stringify(args);
    const hit = store.get(key);
    if (hit && Date.now() - hit.at < ttlMs) return hit.value;
    const value = fn(...args);
    store.set(key, { at: Date.now(), value });
    // Don't cache failures.
    value.catch(() => store.delete(key));
    return value;
  };
}

export const MINUTE = 60_000;
export const HOUR = 60 * MINUTE;
