import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { config } from "../config.js";

/**
 * Finds the Claude Code to run. The desktop app doesn't ship one (it would more than double the
 * download), so it uses the user's own install; a clone keeps using the Agent SDK's copy when npm
 * installed it. In order:
 *
 *   1. CLAUDE_CODE_PATH, when set.
 *   2. The Agent SDK's own copy for this OS and CPU (@anthropic-ai/claude-agent-sdk-<os>-<arch>).
 *   3. `claude` on PATH, then where the installers put it, since an app opened from the Dock or
 *      Start menu may not have the PATH a terminal has.
 */

export type ClaudeExecutable =
  | { ok: true; path?: string; source: string; executable?: "node" }
  | { ok: false; error: string };

const isWindows = process.platform === "win32";
const SETUP_URL = "https://code.claude.com/docs/en/setup";

export function notInstalled(): string {
  return (
    `Claude Code isn't installed on this computer (no claude command was found). Install it from ${SETUP_URL}, ` +
    `run claude in a terminal and use /login once, then restart the planner. ` +
    `If it's installed somewhere else, set its path as CLAUDE_CODE_PATH in ${config.settingsLocation}.`
  );
}

export function findClaude(): ClaudeExecutable {
  const configured = config.claudeCode.path;
  if (configured) {
    if (!isFile(configured)) return { ok: false, error: `CLAUDE_CODE_PATH is set to ${configured}, but there's no file there. Fix or clear it in ${config.settingsLocation}.` };
    return { ok: true, ...resolveShim(configured), source: "CLAUDE_CODE_PATH" };
  }
  if (sdkHasOwnCopy()) return { ok: true, source: "the Agent SDK's copy" };
  for (const dir of searchDirs()) {
    for (const name of isWindows ? ["claude.exe", "claude.cmd"] : ["claude"]) {
      const file = path.join(dir, name);
      if (isFile(file)) return { ok: true, ...resolveShim(file), source: file };
    }
  }
  return { ok: false, error: notInstalled() };
}

function isFile(p: string): boolean {
  try {
    return statSync(p).isFile();
  } catch {
    return false;
  }
}

function sdkHasOwnCopy(): boolean {
  try {
    const scope = path.resolve(path.dirname(fileURLToPath(import.meta.resolve("@anthropic-ai/claude-agent-sdk"))), "..");
    const prefix = `claude-agent-sdk-${process.platform}-${process.arch}`;
    return readdirSync(scope).some((d) => d === prefix || d === `${prefix}-musl`);
  } catch {
    return false;
  }
}

function searchDirs(): string[] {
  const home = os.homedir();
  const dirs = (process.env.PATH ?? "").split(path.delimiter).filter(Boolean);
  // The native installer, the old `claude migrate-installer` location, Homebrew, and npm's global bin on Windows.
  dirs.push(path.join(home, ".local", "bin"), path.join(home, ".claude", "local"));
  if (isWindows) {
    if (process.env.APPDATA) dirs.push(path.join(process.env.APPDATA, "npm"));
  } else {
    dirs.push("/opt/homebrew/bin", "/usr/local/bin", "/usr/bin");
  }
  return [...new Set(dirs)];
}

/**
 * npm's global install on Windows gives a claude.cmd wrapper, which can't be started without a shell.
 * Run what it wraps instead: the package's own binary, or its script with Node.
 */
function resolveShim(file: string): { path: string; executable?: "node" } {
  if (!/\.cmd$/i.test(file)) return { path: file };
  const pkgDir = path.join(path.dirname(file), "node_modules", "@anthropic-ai", "claude-code");
  try {
    const pkg = JSON.parse(readFileSync(path.join(pkgDir, "package.json"), "utf8"));
    const bin = typeof pkg.bin === "string" ? pkg.bin : pkg.bin?.claude;
    const target = bin && path.join(pkgDir, bin);
    if (target && existsSync(target)) return /\.[cm]?js$/i.test(target) ? { path: target, executable: "node" } : { path: target };
  } catch {
    // Not npm's layout; fall through and let the SDK report what goes wrong.
  }
  return { path: file };
}
