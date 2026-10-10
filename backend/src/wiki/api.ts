import { config } from "../config.js";

/** The OSRS Wiki's MediaWiki API, used by the mirror's sync and change checks. */

const API = "https://oldschool.runescape.wiki/api.php";

export type Params = Record<string, string>;

export const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

export async function api<T>(params: Params): Promise<T> {
  const url = `${API}?${new URLSearchParams({ action: "query", format: "json", formatversion: "2", maxlag: "5", ...params })}`;
  for (let attempt = 0; ; attempt++) {
    const res = await fetch(url, { headers: { "User-Agent": config.userAgent } });
    const retryable = res.status === 429 || res.status >= 500;
    if (res.ok) {
      const body = (await res.json()) as T & { error?: { code: string; info: string } };
      if (body.error?.code === "maxlag" && attempt < 6) {
        await sleep(5000);
        continue;
      }
      if (body.error) throw new Error(`Wiki API: ${body.error.info}`);
      return body;
    }
    if (!retryable || attempt >= 5) throw new Error(`Wiki API returned HTTP ${res.status}`);
    await sleep(Number(res.headers.get("retry-after")) * 1000 || 2000 * 2 ** attempt);
  }
}

export interface ApiPage {
  pageid?: number;
  title: string;
  missing?: boolean;
  redirect?: boolean;
  revisions?: { revid: number; slots: { main: { content: string } } }[];
  categories?: { title: string }[];
  /** Titles that redirect to this page. */
  redirects?: { title: string }[];
}

/**
 * Runs a query and all its continuations, yielding each complete batch of pages.
 * A batch can span several responses when one page's categories spill over.
 */
export async function* queryPages(params: Params): AsyncGenerator<ApiPage[]> {
  let cont: Params = {};
  let batch = new Map<number | string, ApiPage>();
  for (;;) {
    const res = await api<{ query?: { pages?: ApiPage[] }; continue?: Params; batchcomplete?: boolean }>({ ...params, ...cont });
    for (const page of res.query?.pages ?? []) {
      const key = page.pageid ?? page.title;
      const seen = batch.get(key);
      if (!seen) batch.set(key, page);
      else {
        seen.categories = [...(seen.categories ?? []), ...(page.categories ?? [])];
        seen.redirects = [...(seen.redirects ?? []), ...(page.redirects ?? [])];
        seen.revisions ??= page.revisions;
      }
    }
    if (res.batchcomplete) {
      yield [...batch.values()];
      batch = new Map();
    }
    if (!res.continue) break;
    cont = res.continue;
    await sleep(150);
  }
  if (batch.size) yield [...batch.values()];
}
