import { useEffect, useState } from "react";
import type { EdgeKind } from "../api";

/**
 * The wiki's 13 top-level folders, folded into 8 groups so each gets one of the 8 categorical
 * colours (index.css --series-1..8, in this order). Colour is never the only cue: the legend,
 * hover labels and the details panel all name the folder.
 */
export const GROUPS = [
  { id: "quests", label: "Quests", folders: ["quests"] },
  { id: "items", label: "Items", folders: ["items"] },
  { id: "locations", label: "Locations", folders: ["locations"] },
  { id: "skills", label: "Skills, spells & guides", folders: ["skills", "spells", "guides"] },
  { id: "npcs", label: "NPCs & shops", folders: ["npcs", "shops"] },
  { id: "activities", label: "Activities & diaries", folders: ["activities", "achievement-diaries"] },
  { id: "concepts", label: "Concepts", folders: ["concepts"] },
  { id: "monsters", label: "Monsters & bosses", folders: ["monsters", "bosses"] },
] as const;

export type GroupId = (typeof GROUPS)[number]["id"];

export const topFolder = (folder: string) => folder.split("/")[0];

export function groupOf(folder: string): (typeof GROUPS)[number] {
  const top = topFolder(folder);
  return GROUPS.find((g) => (g.folders as readonly string[]).includes(top)) ?? GROUPS[6];
}

export const EDGE_STYLES: Record<EdgeKind, { label: string; out: string; in: string; dash: number[] | null; width: number; color: "strong" | "accent" | "muted" | "faint" }> = {
  requires: { label: "Requires", out: "Requires", in: "Required for", dash: null, width: 1.6, color: "strong" },
  alternative: { label: "Alternative", out: "Alternatives", in: "Alternative for", dash: [5, 3], width: 1.2, color: "strong" },
  location: { label: "Location", out: "Found at", in: "Found here", dash: [1.5, 2.5], width: 1.4, color: "muted" },
  drops: { label: "Drops", out: "Drops", in: "Dropped by", dash: null, width: 1.2, color: "accent" },
  mentions: { label: "Wiki links", out: "Links to", in: "Linked from", dash: null, width: 0.6, color: "faint" },
};

export const EDGE_KINDS = Object.keys(EDGE_STYLES) as EdgeKind[];

export interface Colors {
  series: Record<GroupId, string>;
  text: string;
  muted: string;
  faint: string;
  accent: string;
  surface: string;
  bg: string;
  ok: string;
  warn: string;
  danger: string;
}

function readColors(): Colors {
  const css = getComputedStyle(document.documentElement);
  const v = (name: string) => css.getPropertyValue(name).trim();
  return {
    series: Object.fromEntries(GROUPS.map((g, i) => [g.id, v(`--series-${i + 1}`)])) as Record<GroupId, string>,
    text: v("--text"),
    muted: v("--muted"),
    faint: v("--border"),
    accent: v("--accent"),
    surface: v("--surface"),
    bg: v("--bg"),
    ok: v("--ok"),
    warn: v("--warn"),
    danger: v("--danger"),
  };
}

/** The theme's colours as values, for drawing on a canvas; re-read when the system theme flips. */
export function useColors(): Colors {
  const [colors, setColors] = useState(readColors);
  useEffect(() => {
    const media = matchMedia("(prefers-color-scheme: dark)");
    const update = () => setColors(readColors());
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);
  return colors;
}

/** A colour at some opacity, for canvas and WebGL drawing; colours that aren't hex come back unchanged. */
export function withAlpha(color: string, alpha: number): string {
  let hex = color.trim();
  if (/^#[0-9a-f]{3}$/i.test(hex)) hex = `#${[...hex.slice(1)].map((c) => c + c).join("")}`;
  if (!/^#[0-9a-f]{6}$/i.test(hex)) return color;
  return `${hex}${Math.round(Math.min(Math.max(alpha, 0), 1) * 255).toString(16).padStart(2, "0")}`;
}

export function edgeColor(kind: EdgeKind, c: Colors): string {
  const tone = EDGE_STYLES[kind].color;
  return tone === "strong" ? c.text : tone === "accent" ? c.accent : tone === "muted" ? c.muted : c.faint;
}
