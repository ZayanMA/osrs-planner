/**
 * Spawns one backend (the TS one today; a Rust one once #81 exists) from a shell command string,
 * waits for it to answer its first request, and can report its memory and stop it cleanly. Used by
 * both the parity runner (parity/runner.ts) and the benchmark script (parity/bench.ts).
 */
import { type ChildProcess, spawn } from "node:child_process";
import { readdir, readFile } from "node:fs/promises";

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

/** This pid's own RSS (bytes), from /proc/<pid>/status, or undefined if it's gone or unreadable. */
async function rssOf(pid: number): Promise<number | undefined> {
  try {
    const status = await readFile(`/proc/${pid}/status`, "utf8");
    const m = /^VmRSS:\s*(\d+)\s*kB/m.exec(status);
    return m ? Number(m[1]) * 1024 : undefined;
  } catch {
    return undefined;
  }
}

/** This pid's direct children, by scanning every /proc/<pid>/stat for a matching PPid. */
async function childrenOf(pid: number): Promise<number[]> {
  const kids: number[] = [];
  let entries: string[];
  try {
    entries = await readdir("/proc");
  } catch {
    return kids;
  }
  await Promise.all(entries.filter((e) => /^\d+$/.test(e)).map(async (e) => {
    try {
      const stat = await readFile(`/proc/${e}/stat`, "utf8");
      // Fields are space-separated after the ")" that closes the (possibly space-containing) comm field; PPid is field 4.
      const afterComm = stat.slice(stat.lastIndexOf(")") + 2);
      const ppid = Number(afterComm.split(" ")[1]);
      if (ppid === pid) kids.push(Number(e));
    } catch {
      // The process exited between readdir and read; not a child worth counting.
    }
  }));
  return kids;
}

/** Sums RSS across `pid` and every process descended from it — see rssBytes()'s comment for why. */
async function rssOfTree(pid: number): Promise<number | undefined> {
  const own = await rssOf(pid);
  const kids = await childrenOf(pid);
  const childTotals = await Promise.all(kids.map(rssOfTree));
  const total = (own ?? 0) + childTotals.reduce((a: number, b) => a + (b ?? 0), 0);
  return own === undefined && !childTotals.some((t) => t !== undefined) ? undefined : total;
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
      // Reads Linux's /proc; not available on macOS/Windows, where benchmarking would need a
      // different source (e.g. `ps -o rss=`) — left as a TODO, see README. We spawn with
      // shell:true so `command` can be an arbitrary string (quotes, flags and all), and tsx's own
      // bin script re-execs node rather than replacing itself — so proc.pid is a shell, or a thin
      // wrapper, a couple of forks above the process actually holding the backend's memory. Sum
      // the whole tree under proc.pid instead of trusting that one pid's own (near-zero) RSS.
      return await rssOfTree(proc.pid);
    } catch {
      return undefined;
    }
  };

  return { label: opts.label, proc, baseUrl, port: opts.port, startupMs, stop, rssBytes };
}
