import { copyFile, mkdir, readdir, readFile, rm, stat, writeFile } from "node:fs/promises";
import path from "node:path";
import { config } from "../config.js";
import { api } from "./api.js";
import { QUEST_FILES, QUESTS_DIR } from "./mirror.js";
import type { ImageRef } from "./wikitext.js";

/**
 * The images quick guides show (maze maps, puzzle solutions), saved in each quest's images folder so
 * guide.md and the app's quest guide can show them offline. Each folder's images.json records the wiki
 * file's sha1, so an image is only downloaded again when the file on the wiki changes; a full resync
 * copies unchanged ones over from the old mirror. Wiki images are CC BY-NC-SA 3.0, like the text.
 */

const MANIFEST = "images.json";
/** Images wider than this are saved as the wiki's thumbnail of this width: plenty for a guide, and far smaller. */
const MAX_WIDTH = 800;

interface Saved {
  /** The wiki file's sha1, which changes whenever a new version is uploaded. */
  sha1: string;
  bytes: number;
}

export interface ImageStats {
  downloaded: number;
  bytes: number;
}

interface ImageInfo {
  sha1: string;
  url: string;
}

async function readManifest(dir: string): Promise<Record<string, Saved>> {
  try {
    return JSON.parse(await readFile(path.join(dir, MANIFEST), "utf8")) as Record<string, Saved>;
  } catch {
    return {};
  }
}

const exists = (file: string) => stat(file).then(() => true, () => false);

/** The current version of each file on the wiki, by file name; files the wiki doesn't have are left out. */
async function imageInfo(files: string[]): Promise<Map<string, ImageInfo>> {
  const out = new Map<string, ImageInfo>();
  for (let i = 0; i < files.length; i += 50) {
    const titles = files.slice(i, i + 50).map((f) => `File:${f}`);
    const res = await api<{ query?: { normalized?: { from: string; to: string }[]; pages?: { title: string; missing?: boolean; imageinfo?: { url: string; thumburl?: string; sha1: string }[] }[] } }>({
      prop: "imageinfo", iiprop: "url|sha1", iiurlwidth: String(MAX_WIDTH), titles: titles.join("|"),
    });
    const asked = new Map((res.query?.normalized ?? []).map((n) => [n.to, n.from]));
    for (const page of res.query?.pages ?? []) {
      const info = page.imageinfo?.[0];
      if (page.missing || !info) continue;
      const title = asked.get(page.title) ?? page.title;
      out.set(title.replace(/^File:/, ""), { sha1: info.sha1, url: info.thumburl ?? info.url });
    }
  }
  return out;
}

/**
 * Brings a quest folder's images in line with its guide: keeps or copies the ones whose wiki file hasn't
 * changed (from this folder, or the same folder under `reuse`, e.g. the old mirror during a full resync),
 * downloads the rest and removes ones the guide no longer shows. If the wiki can't be reached the folder
 * is left as it was, so a failed check never loses images.
 */
export async function mirrorImages(dir: string, questDir: string, images: ImageRef[], stats: ImageStats, reuse: string[] = []): Promise<void> {
  const target = path.join(dir, questDir, QUEST_FILES.images);
  const wanted = new Map(images.map((img) => [img.name, img]));
  if (!wanted.size) {
    await rm(target, { recursive: true, force: true });
    return;
  }
  let info: Map<string, ImageInfo>;
  try {
    info = await imageInfo([...new Set(images.map((img) => img.file))]);
  } catch (err) {
    console.warn(`[wiki images] couldn't check ${questDir}'s images: ${err instanceof Error ? err.message : err}`);
    return;
  }
  const sources = await Promise.all([target, ...reuse.map((r) => path.join(r, questDir, QUEST_FILES.images))]
    .map(async (folder) => ({ folder, saved: await readManifest(folder) })));

  await mkdir(target, { recursive: true });
  const manifest: Record<string, Saved> = {};
  for (const [name, img] of [...wanted].sort(([a], [b]) => (a < b ? -1 : 1))) {
    const current = info.get(img.file);
    if (!current) continue;
    const have = sources.find((s) => s.saved[name]?.sha1 === current.sha1);
    if (have && (await exists(path.join(have.folder, name)))) {
      if (have.folder !== target) await copyFile(path.join(have.folder, name), path.join(target, name));
      manifest[name] = have.saved[name];
      continue;
    }
    try {
      const res = await fetch(current.url, { headers: { "User-Agent": config.userAgent } });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const bytes = Buffer.from(await res.arrayBuffer());
      await writeFile(path.join(target, name), bytes);
      manifest[name] = { sha1: current.sha1, bytes: bytes.length };
      stats.downloaded++;
      stats.bytes += bytes.length;
    } catch (err) {
      console.warn(`[wiki images] couldn't download ${img.file}: ${err instanceof Error ? err.message : err}`);
    }
  }
  for (const f of await readdir(target)) if (f !== MANIFEST && !manifest[f]) await rm(path.join(target, f), { force: true });
  if (Object.keys(manifest).length) await writeFile(path.join(target, MANIFEST), JSON.stringify(manifest, null, 2));
  else await rm(target, { recursive: true, force: true });
}

/** How many images the mirror's quest folders hold, and their total size. */
export async function imageTotals(dir: string): Promise<{ files: number; bytes: number }> {
  let files = 0;
  let bytes = 0;
  const quests = await readdir(path.join(dir, QUESTS_DIR), { withFileTypes: true }).catch(() => []);
  for (const q of quests) {
    if (!q.isDirectory()) continue;
    for (const saved of Object.values(await readManifest(path.join(dir, QUESTS_DIR, q.name, QUEST_FILES.images)))) {
      files++;
      bytes += saved.bytes;
    }
  }
  return { files, bytes };
}

/**
 * Tidies the quest folders after pages were dropped: images and steps go with a removed quick guide,
 * details and walkthrough steps with a removed quest page, and a folder left with nothing in it goes too.
 */
export async function pruneQuestFolders(dir: string): Promise<void> {
  const quests = await readdir(path.join(dir, QUESTS_DIR), { withFileTypes: true }).catch(() => []);
  for (const q of quests) {
    if (!q.isDirectory() || q.name === "miniquests") continue;
    const folder = path.join(dir, QUESTS_DIR, q.name);
    if (!(await exists(path.join(folder, QUEST_FILES.guide)))) {
      await rm(path.join(folder, QUEST_FILES.images), { recursive: true, force: true });
      await rm(path.join(folder, QUEST_FILES.steps), { force: true });
    }
    // Read from the quest's own page, so they go with it.
    if (!(await exists(path.join(folder, QUEST_FILES.overview)))) {
      await rm(path.join(folder, QUEST_FILES.details), { force: true });
      await rm(path.join(folder, QUEST_FILES.walkthrough), { force: true });
    }
    if (!(await readdir(folder)).length) await rm(folder, { recursive: true, force: true });
  }
}
