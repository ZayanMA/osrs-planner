import { mkdir, readFile, rename, writeFile } from "node:fs/promises";
import path from "node:path";
import { z } from "zod";
import { config } from "./config.js";

export interface ModelOption { id: string; label: string }

export const MODEL_OPTIONS: Record<"claudeCode" | "anthropic", ModelOption[]> = {
  claudeCode: [
    { id: "claude-haiku-5-5", label: "Haiku 5.5 (lightest on your usage limits)" },
    { id: "claude-sonnet-5-5", label: "Sonnet 5.5 (balanced)" },
    { id: "claude-opus-5-5", label: "Opus 5.5 (most capable, uses limits fastest)" },
  ],
  anthropic: [
    { id: "claude-haiku-5-5", label: "Haiku 5.5 ($0.10 / $0.50 per M tokens)" },
    { id: "claude-sonnet-5-5", label: "Sonnet 5.5 ($2 / $10 per M tokens)" },
    { id: "claude-opus-5-5", label: "Opus 5.5 ($4 / $20 per M tokens)" },
  ],
};

const Settings = z.object({
  claudeCodeModel: z.string().min(1).max(100),
  anthropicModel: z.string().min(1).max(100),
  /** Keep everything the AI suggests to what a free-to-play account can do: stated in the prompt and enforced by the tools. */
  freeToPlay: z.boolean(),
});
export type Settings = z.infer<typeof Settings>;
export const SettingsPatch = Settings.partial();

const file = path.join(config.dataDir, "settings.json");
let current: Settings | undefined;

/** Saved settings win over the .env values, which are only the starting defaults. */
export async function getSettings(): Promise<Settings> {
  if (current) return current;
  const defaults: Settings = { claudeCodeModel: config.claudeCode.model, anthropicModel: config.anthropic.model, freeToPlay: false };
  try {
    const saved = Settings.partial().parse(JSON.parse(await readFile(file, "utf8")));
    current = { ...defaults, ...saved };
  } catch {
    current = defaults; // Missing or unreadable file: fall back to the defaults.
  }
  return current;
}

export async function updateSettings(patch: z.infer<typeof SettingsPatch>): Promise<Settings> {
  const next = { ...(await getSettings()), ...patch };
  await mkdir(config.dataDir, { recursive: true });
  await writeFile(`${file}.tmp`, JSON.stringify(next, null, 2));
  await rename(`${file}.tmp`, file);
  current = next;
  return next;
}
