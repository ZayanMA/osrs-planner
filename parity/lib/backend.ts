/**
 * Spawns one backend (the TS one today; a Rust one once #81 exists) from a shell command string,
 * waits for it to answer its first request, and can report its memory and stop it cleanly. Used by
 * both the parity runner (parity/runner.ts) and the benchmark script (parity/bench.ts).
 */
import { type ChildProcess, spawn } from "node:child_process";
import { readFile } from "node:fs/promises";

export interface BackendHandle {
  label: string;
  proc: ChildProcess;
  baseUrl: string;
  port: number;
  /** Milliseconds from spawn to the first successful request. */
  startupMs: number;
  stop: () => Promise<void>;
  /** Resident set size of the process right now, in bytes (Linux /proc; undefined elsewhere or if it has exited). */
  rssBytes: () => Promise<number | undefined>;
}

export interface StartBackendOptions {
  label: string;
  /** A full shell command, e.g. "backend/node_modules/.bin/tsx src/index.ts" or a future "cargo run --release". */
  command: string;
  /** Working directory the command is run from (its PORT/DATA_DIR etc. are still given via env, not args). */
  cwd: string;
  port: number;
  env: NodeJS.ProcessEnv;
  /** How long to wait for the first successful request before giving up. */
  readyTimeoutMs?: number;
}

async function sleep(ms: number): Promise<void> {
  await new Promise((r) => setTimeout(r, ms));
}

/** Polls GET /api/wiki (present on every backend, needs no fixture data to answer) until it responds, or throws. */
async function waitUntilReady(baseUrl: string, proc: ChildProcess, timeoutMs: number): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  let lastError: unknown;
  while (Date.now() < deadline) {
    if (proc.exitCode !== null) throw new Error(`process exited (code ${proc.exitCode}) before answering a request`);
    try {
      const res = await fetch(`${baseUrl}/api/wiki`);
      if (res.ok || res.status === 404) return; // Any JSON answer means the server is up.
    } catch (err) {
      lastError = err;
    }
    await sleep(100);
  }
  throw new Error(`didn't answer a request within ${timeoutMs}ms${lastError ? `: ${String(lastError)}` : ""}`);
}

export async function startBackend(opts: StartBackendOptions): Promise<BackendHandle> {
  const startedAt = Date.now();
  const proc = spawn(opts.command, { cwd: opts.cwd, env: opts.env, shell: true, stdio: ["ignore", "pipe", "pipe"] });
  const output: string[] = [];
  proc.stdout?.on("data", (d) => output.push(String(d)));
  proc.stderr?.on("data", (d) => output.push(String(d)));

  const baseUrl = `http://127.0.0.1:${opts.port}`;
  try {
    await waitUntilReady(baseUrl, proc, opts.readyTimeoutMs ?? 30_000);
  } catch (err) {
    proc.kill();
    throw new Error(`${opts.label} (${opts.command}) ${(err as Error).message}\n--- output ---\n${output.join("").slice(-4000)}`);
  }
  const startupMs = Date.now() - startedAt;

  const stop = async (): Promise<void> => {
    if (proc.exitCode !== null) return;
    proc.kill("SIGTERM");
    await new Promise<void>((resolve) => {
      const timer = setTimeout(() => {
        proc.kill("SIGKILL");
        resolve();
      }, 5000);
      proc.once("exit", () => {
        clearTimeout(timer);
        resolve();
      });
    });
  };

  const rssBytes = async (): Promise<number | undefined> => {
    if (proc.pid === undefined || proc.exitCode !== null) return undefined;
    try {
      // VmRSS is in /proc/<pid>/status on Linux, in kB. Not available on macOS/Windows; benchmarks
      // there would need a different source (e.g. `ps -o rss=`) — left as a TODO, see README.
      const status = await readFile(`/proc/${proc.pid}/status`, "utf8");
      const m = /^VmRSS:\s*(\d+)\s*kB/m.exec(status);
      return m ? Number(m[1]) * 1024 : undefined;
    } catch {
      return undefined;
    }
  };

  return { label: opts.label, proc, baseUrl, port: opts.port, startupMs, stop, rssBytes };
}
