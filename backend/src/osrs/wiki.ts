import { config } from "../config.js";
import { cached, getJson, HOUR } from "./http.js";

const API = `${config.externalApis.wikiBaseUrl}/api.php`;
const MAX_CHARS = 15_000;

export function wikiUrl(title: string): string {
  return `${config.externalApis.wikiBaseUrl}/w/${encodeURI(title.replace(/ /g, "_"))}`;
}

function apiUrl(params: Record<string, string>): string {
  return `${API}?${new URLSearchParams({ format: "json", formatversion: "2", ...params })}`;
}

export const searchWiki = cached(HOUR, async (query: string) => {
  const data = await getJson<{ query?: { search: { title: string; snippet: string }[] } }>(
    apiUrl({ action: "query", list: "search", srsearch: query, srlimit: "8" }),
  );
  return (data.query?.search ?? []).map((r) => ({
    title: r.title,
    url: wikiUrl(r.title),
    snippet: r.snippet.replace(/<[^>]+>/g, ""),
  }));
});

/** Strip the noisiest wikitext so more of the actual content fits in the model's context. */
function tidyWikitext(text: string): string {
  return text
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/<ref[^>]*\/>/g, "")
    .replace(/<ref[^>]*>[\s\S]*?<\/ref>/g, "")
    .replace(/\[\[File:[^\]]*\]\]/g, "")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

export const readWikiPage = cached(HOUR, async (title: string, section?: number) => {
  const params: Record<string, string> = { action: "parse", page: title, prop: "wikitext|sections", redirects: "1" };
  if (section !== undefined) params.section = String(section);
  const data = await getJson<{
    parse?: { title: string; wikitext: string; sections: { index: string; line: string; level: string }[] };
    error?: { info: string };
  }>(apiUrl(params));
  if (!data.parse) throw new Error(data.error?.info ?? `Wiki page "${title}" not found`);

  const text = tidyWikitext(data.parse.wikitext);
  return {
    title: data.parse.title,
    url: wikiUrl(data.parse.title),
    sections: data.parse.sections.map((s) => `${s.index}: ${s.line.replace(/<[^>]+>/g, "")}`),
    truncated: text.length > MAX_CHARS,
    wikitext: text.slice(0, MAX_CHARS),
  };
});
