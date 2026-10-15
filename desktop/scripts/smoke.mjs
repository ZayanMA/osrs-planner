// Checks a packaged build without opening a window: runs the backend with the packaged app's own binary
// (as the app does), waits for it to serve the UI and API, and checks it finds (or asks for) Claude Code.
// Run after `npm run dist` (or `electron-builder --dir`), on the OS it was built for.
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const release = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "release");
const unpacked = readdirSync(release).map((d) => path.join(release, d)).find((d) => /(win|linux|mac)(-\w+)?-unpacked$|mac(-arm64)?$/.test(d));
if (!unpacked) throw new Error(`No unpacked build in ${release}`);

let exe, resources;
if (process.platform === "darwin") {
  const appDir = path.join(unpacked, readdirSync(unpacked).find((f) => f.endsWith(".app")));
  exe = path.join(appDir, "Contents", "MacOS", path.basename(appDir, ".app"));
  resources = path.join(appDir, "Contents", "Resources");
} else {
  const name = readdirSync(unpacked).find((f) => (process.platform === "win32" ? f.endsWith(".exe") && !/^Uninstall/.test(f) : /^osrs-planner/.test(f)));
  exe = path.join(unpacked, name);
  resources = path.join(unpacked, "resources");
}
const backend = path.join(resources, "app", "backend");
console.log(`app binary: ${exe}`);

const home = mkdtempSync(path.join(os.tmpdir(), "osrs-planner-smoke-"));
// Not 4190: it is on fetch's blocked "bad ports" list (ManageSieve), so fetch refuses it.
const port = 4300 + Math.floor(Math.random() * 100);
// The app doesn't include Claude Code, so hide any installed one: a user folder of our own, and a PATH without it.
const userHome = path.join(home, "user");
const claudeNames = process.platform === "win32" ? ["claude.exe", "claude.cmd"] : ["claude"];
const PATH = (process.env.PATH ?? "").split(path.delimiter).filter((d) => d && !claudeNames.some((n) => existsSync(path.join(d, n)))).join(path.delimiter);
const child = spawn(exe, [path.join(backend, "dist", "index.js")], {
  cwd: home,
  env: {
    ...process.env,
    ELECTRON_RUN_AS_NODE: "1",
    OSRS_PLANNER_HOME: home,
    PORT: String(port),
    PATH,
    Path: undefined, // Windows keeps it as Path; one name only.
    HOME: userHome,
    USERPROFILE: userHome,
    APPDATA: path.join(userHome, "AppData"),
    CLAUDE_CODE_PATH: "",
  },
  stdio: ["ignore", "pipe", "inherit", "ipc"],
});
const fail = (msg) => {
  console.error(`FAILED: ${msg}`);
  child.kill("SIGKILL");
  process.exit(1);
};
const timer = setTimeout(() => fail("the backend didn't start within 30s"), 30_000);
child.once("exit", (code) => fail(`the backend exited (code ${code})`));

await new Promise((resolve) => child.stdout.on("data", (d) => (process.stdout.write(d), /listening on/.test(String(d)) && resolve())));
clearTimeout(timer);

const base = `http://127.0.0.1:${port}`;
const page = await fetch(`${base}/`);
if (page.status !== 200 || !(await page.text()).includes("<title>")) fail("the UI isn't served");
const providers = await (await fetch(`${base}/api/providers`)).json();
console.log(`providers: ${providers.providers.map((p) => `${p.id}=${p.ready}`).join(", ")}`);
const wiki = await fetch(`${base}/api/wiki`);
if (wiki.status !== 200) fail("/api/wiki failed");
// Saving a setting writes data/settings.json, which should land in OSRS_PLANNER_HOME.
await fetch(`${base}/api/settings`, { method: "PATCH", headers: { "content-type": "application/json" }, body: JSON.stringify({ claudeCodeModel: "claude-haiku-5-5" }) });
if (!existsSync(path.join(home, "data", "settings.json"))) fail(`settings weren't saved in ${home}`);

// No Claude Code is shipped, so without one installed, Claude Code mode says how to install it...
if (readdirSync(path.join(backend, "node_modules", "@anthropic-ai")).some((d) => d.startsWith("claude-agent-sdk-"))) fail("a Claude Code binary was packaged");
const claudeCode = () => fetch(`${base}/api/providers`).then((r) => r.json()).then((r) => r.providers.find((p) => p.id === "claude-code"));
// (Unless it's in a system folder the backend always checks, which this can't hide.)
const systemDirs = process.platform === "win32" ? [] : ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"];
if (!systemDirs.some((d) => existsSync(path.join(d, "claude")))) {
  const missing = await claudeCode();
  if (missing.ready || !/isn't installed/.test(missing.detail)) fail(`Claude Code mode should say it isn't installed, got: ${JSON.stringify(missing)}`);
}
// ...and finds one where its installer puts it.
const bin = path.join(userHome, ".local", "bin");
mkdirSync(bin, { recursive: true });
writeFileSync(path.join(bin, claudeNames[0]), "");
const found = await claudeCode();
if (!found.ready) fail(`Claude Code in ${bin} wasn't found: ${found.detail}`);
console.log("Claude Code: reported missing, then found in ~/.local/bin");

// Quit the way the app does, and check the backend stops.
child.removeAllListeners("exit");
const exited = new Promise((r) => child.once("exit", r));
child.send("shutdown");
const stop = setTimeout(() => fail("the backend didn't stop when asked"), 10_000);
await exited;
clearTimeout(stop);
rmSync(home, { recursive: true, force: true });
console.log("smoke test passed");
