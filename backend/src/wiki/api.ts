import { config } from "../config.js";

/** The OSRS Wiki's MediaWiki API, used by the mirror's sync and change checks. */

const API = `${config.externalApis.wikiBaseUrl}/api.php`;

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
  /** With prop=info. */
  lastrevid?: number;
  revisions?: { revid: number; slots: { main: { content: string } } }[];
  categories?: { title: string }[];
  /** Titles that redirect to this page. */
  redirects?: { title: string }[];
}

/**
 * Runs a query and all its continuations, yielding each complete batch of pages along with
 * the continuation that picks up after it (null after the last), so a long run can resume.
 * A batch can span several responses when one page's categories spill over.
 */
export async function* queryPages(params: Params, from: Params = {}): AsyncGenerator<{ pages: ApiPage[]; next: Params | null }> {
  let cont: Params = from;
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
      yield { pages: [...batch.values()], next: res.continue ?? null };
      batch = new Map();
    }
    if (!res.continue) break;
    cont = res.continue;
    await sleep(150);
  }
  if (batch.size) yield { pages: [...batch.values()], next: null };
}

/** The newest revision id on the whole wiki. Revision ids only go up, so pages edited later have higher ones. */
export async function latestRevid(): Promise<number> {
  const res = await api<{ query: { recentchanges: { revid: number }[] } }>({ list: "recentchanges", rctype: "edit|new", rclimit: "1", rcprop: "ids" });
  return res.query.recentchanges[0]?.revid ?? 0;
}

/** Roughly how many content pages the wiki has, for estimating a full download's progress. */
export async function articleCount(): Promise<number | undefined> {
  try {
    const res = await api<{ query: { statistics: { articles: number } } }>({ meta: "siteinfo", siprop: "statistics" });
    return res.query.statistics.articles;
  } catch {
    return undefined;
  }
}
