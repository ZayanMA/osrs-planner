// Builds the frontend and backend and copies what the desktop app needs to run them into desktop/stage/,
// which electron-builder ships as the app's resources/app folder:
//
//   stage/backend/dist, package.json, .env.example, node_modules (production only)
//   stage/frontend/dist
//
// The backend finds the frontend at ../../frontend/dist from backend/dist, as in the repo.
import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readdirSync, rmSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const desktop = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repo = path.resolve(desktop, "..");
const stage = path.join(desktop, "stage");
const skipBuild = process.argv.includes("--skip-build");

function npm(cwd, ...args) {
  console.log(`\n> npm ${args.join(" ")}   (in ${path.relative(repo, cwd) || "."})`);
  // shell: npm is npm.cmd on Windows.
  const r = spawnSync(`npm ${args.join(" ")}`, { cwd, stdio: "inherit", shell: true });
  if (r.status !== 0) throw new Error(`npm ${args.join(" ")} failed in ${cwd}`);
}

if (!skipBuild) {
  for (const dir of ["frontend", "backend"]) {
    npm(path.join(repo, dir), "ci", "--no-audit", "--no-fund");
    npm(path.join(repo, dir), "run", "build");
  }
}

rmSync(stage, { recursive: true, force: true });
mkdirSync(stage, { recursive: true });

const backend = path.join(repo, "backend");
const out = path.join(stage, "backend");
cpSync(path.join(backend, "dist"), path.join(out, "dist"), { recursive: true, filter: (f) => !f.endsWith(".map") });
for (const f of ["package.json", "package-lock.json", ".env.example"]) cpSync(path.join(backend, f), path.join(out, f));
cpSync(path.join(repo, "frontend", "dist"), path.join(stage, "frontend", "dist"), { recursive: true });

// Production dependencies only, without optional ones: those are just the Agent SDK's copies of Claude
// Code for each OS, a 250 MB binary. The app runs the user's own `claude` instead (backend/src/providers/claudePath.ts).
// No install scripts are needed by any of them.
npm(out, "ci", "--omit=dev", "--omit=optional", "--ignore-scripts", "--no-audit", "--no-fund");

// Drop what Node never loads at runtime: type definitions, source maps, TypeScript sources (zod ships
// all of its own), docs, and the Agent SDK's browser and bridge builds, which we don't import.
const modules = path.join(out, "node_modules");
const unused = /\.(d\.[mc]?ts|[mc]?ts|map|md|markdown)$/i;
let pruned = 0;
function prune(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, entry.name);
    if (entry.isDirectory()) prune(p);
    else if (unused.test(entry.name)) {
      pruned += statSync(p).size;
      rmSync(p);
    }
  }
}
prune(modules);
for (const f of ["browser-sdk.js", "bridge.mjs"]) {
  const p = path.join(modules, "@anthropic-ai", "claude-agent-sdk", f);
  if (existsSync(p)) {
    pruned += statSync(p).size;
    rmSync(p);
  }
}
rmSync(path.join(out, "package-lock.json"));
console.log(`\nPruned ${(pruned / 1e6).toFixed(1)} MB of files the backend doesn't load.`);

const bundled = readdirSync(path.join(modules, "@anthropic-ai")).filter((d) => d.startsWith("claude-agent-sdk-"));
if (bundled.length) throw new Error(`A Claude Code binary was staged anyway (${bundled.join(", ")}); check for include=optional in an .npmrc.`);
if (!existsSync(path.join(stage, "frontend", "dist", "index.html"))) throw new Error("frontend/dist/index.html is missing.");
console.log(`\nStaged into ${stage}`);
