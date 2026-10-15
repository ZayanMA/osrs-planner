// The desktop app: starts the backend as a child process (Electron's own binary running as plain Node,
// which has the node:sqlite the backend needs), shows the UI it serves in a window, and stops it on quit.
//
// Settings and data live in the per-user app-data folder (app.getPath("userData")), which updates and
// uninstalls leave alone:
//   config.env   the settings from backend/.env (provider, ANTHROPIC_API_KEY, PORT, RUNELITE_DIR, ...)
//   data/        chats, plans, model choices and the local wiki copy
//   logs/        the backend's output
//   window/      the window's caches and browser storage
const { app, BrowserWindow, Menu, dialog, ipcMain, nativeTheme, shell } = require("electron");
const { spawn, spawnSync } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");
const settings = require("./settings.cjs");

app.setName("OSRS Planner");
if (!app.requestSingleInstanceLock()) {
  app.quit();
  return;
}

const home = app.getPath("userData");
// Keep the window's own caches and storage in a subfolder, so the top level is just the planner's files.
app.setPath("sessionData", path.join(home, "window"));
// Packaged, the backend and frontend are in resources/app; running `npm start` here, they're the repo's.
const appRoot = app.isPackaged ? path.join(process.resourcesPath, "app") : path.resolve(__dirname, "..", "..");
const backendDir = path.join(appRoot, "backend");
const configFile = path.join(home, "config.env");
const logDir = path.join(home, "logs");
const logFile = path.join(logDir, "backend.log");

let backend = null; // { child, url }
let mainWindow = null;
let settingsWindow = null;
let quitting = false;

// The app's own page background (frontend/src/styles/tokens.css), so windows don't flash another colour.
const dark = () => nativeTheme.shouldUseDarkColors;
const bg = () => (dark() ? "#111113" : "#f6f6f4");

function ensureHome() {
  fs.mkdirSync(path.join(home, "data"), { recursive: true });
  fs.mkdirSync(logDir, { recursive: true });
  // First run: start from the commented example so the file documents every setting.
  if (!fs.existsSync(configFile)) {
    const example = path.join(backendDir, ".env.example");
    if (fs.existsSync(example)) fs.copyFileSync(example, configFile);
    else fs.writeFileSync(configFile, "");
  }
}

/** Starts the backend and resolves with its URL once it's listening. */
function startBackend() {
  ensureHome();
  if (fs.existsSync(logFile)) fs.renameSync(logFile, path.join(logDir, "backend.previous.log"));
  const log = fs.createWriteStream(logFile, { flags: "a" });
  const child = spawn(process.execPath, [path.join(backendDir, "dist", "index.js")], {
    cwd: home,
    env: { ...process.env, ELECTRON_RUN_AS_NODE: "1", OSRS_PLANNER_HOME: home },
    stdio: ["ignore", "pipe", "pipe", "ipc"],
    windowsHide: true,
  });
  let tail = "";
  const record = (chunk) => {
    log.write(chunk);
    tail = (tail + chunk).slice(-4000);
  };
  child.stderr.on("data", record);

  return new Promise((resolve, reject) => {
    child.stdout.on("data", (chunk) => {
      record(chunk);
      const m = /listening on (http:\/\/\S+)/.exec(String(chunk));
      if (m && !backend) {
        // 0.0.0.0 or :: means every interface; the window talks to it over loopback.
        const url = m[1].replace("//0.0.0.0:", "//127.0.0.1:").replace("//:::", "//127.0.0.1:");
        backend = { child, url };
        resolve(url);
      }
    });
    child.once("error", (err) => reject(err));
    child.once("exit", (code, signal) => {
      log.end();
      if (backend?.child === child) {
        backend = null;
        if (!quitting) backendDied(code, signal, tail);
      } else {
        reject(new Error(tail.trim() || `The server stopped (exit code ${code}).`));
      }
    });
  });
}

/** Asks the backend to stop, and kills it (and anything it started) if it hasn't within a few seconds. */
function stopBackend() {
  const current = backend;
  backend = null;
  if (!current) return Promise.resolve();
  const { child } = current;
  return new Promise((resolve) => {
    if (child.exitCode !== null) return resolve();
    const timer = setTimeout(() => {
      if (process.platform === "win32") spawnSync("taskkill", ["/pid", String(child.pid), "/T", "/F"], { windowsHide: true });
      else child.kill("SIGKILL");
    }, 5000);
    child.once("exit", () => {
      clearTimeout(timer);
      resolve();
    });
    try {
      child.send("shutdown");
    } catch {
      child.kill();
    }
  });
}

async function backendDied(code, signal, tail) {
  const { response } = await dialog.showMessageBox({
    type: "error",
    title: "OSRS Planner",
    message: "The planner's server stopped unexpectedly.",
    detail: `${tail.trim().split("\n").slice(-15).join("\n")}\n\n(exit code ${code ?? signal}; full log in ${logFile})`,
    buttons: ["Restart", "Quit"],
    defaultId: 0,
  });
  if (response === 0) launch();
  else app.quit();
}

async function launch() {
  showLoading();
  try {
    const url = await startBackend();
    if (mainWindow && !mainWindow.isDestroyed()) await mainWindow.loadURL(url);
  } catch (err) {
    const { response } = await dialog.showMessageBox({
      type: "error",
      title: "OSRS Planner",
      message: "The planner's server couldn't start.",
      detail: `${String(err.message ?? err).split("\n").slice(-15).join("\n")}\n\nIf another program uses the port, change it in App settings.\nFull log: ${logFile}`,
      buttons: ["App settings", "Retry", "Quit"],
      defaultId: 1,
    });
    if (response === 0) openSettings();
    else if (response === 1) launch();
    else app.quit();
  }
}

function showLoading() {
  if (!mainWindow || mainWindow.isDestroyed()) createWindow();
  const html = `<!doctype html><meta charset="utf-8"><title>OSRS Planner</title>
    <body style="margin:0;height:100vh;display:grid;place-items:center;font:15px system-ui,sans-serif;background:${bg()};color:${dark() ? "#a1a1aa" : "#5f5f66"}">
    Starting the planner…</body>`;
  mainWindow.loadURL(`data:text/html;charset=utf-8,${encodeURIComponent(html)}`);
}

function createWindow() {
  mainWindow = new BrowserWindow({
    width: 1400,
    height: 900,
    minWidth: 800,
    minHeight: 500,
    title: "OSRS Planner",
    backgroundColor: bg(),
    webPreferences: { contextIsolation: true, sandbox: true },
  });
  const ours = (url) => backend && url.startsWith(backend.url);
  // Links to the wiki and elsewhere open in the normal browser, not in the app.
  mainWindow.webContents.setWindowOpenHandler(({ url }) => {
    if (/^https?:/.test(url)) shell.openExternal(url);
    return { action: "deny" };
  });
  mainWindow.webContents.on("will-navigate", (event, url) => {
    if (ours(url) || url.startsWith("data:")) return;
    event.preventDefault();
    if (/^https?:/.test(url)) shell.openExternal(url);
  });
  mainWindow.on("closed", () => (mainWindow = null));
}

function openSettings() {
  if (settingsWindow && !settingsWindow.isDestroyed()) return settingsWindow.focus();
  settingsWindow = new BrowserWindow({
    width: 620,
    height: 880,
    title: "App settings",
    parent: mainWindow ?? undefined,
    autoHideMenuBar: true,
    backgroundColor: bg(),
    webPreferences: { preload: path.join(__dirname, "preload.cjs"), contextIsolation: true, sandbox: true },
  });
  settingsWindow.loadFile(path.join(__dirname, "settings.html"));
  settingsWindow.webContents.setWindowOpenHandler(({ url }) => {
    if (/^https?:/.test(url)) shell.openExternal(url);
    return { action: "deny" };
  });
  settingsWindow.on("closed", () => (settingsWindow = null));
}

ipcMain.handle("settings:load", () => ({ values: settings.read(configFile), file: configFile }));
ipcMain.handle("settings:save", async (_e, values) => {
  settings.write(configFile, values);
  // The backend reads its settings at startup, so restart it to apply them.
  await stopBackend();
  launch();
  return true;
});
ipcMain.handle("settings:browse", async () => {
  const r = await dialog.showOpenDialog(settingsWindow, { properties: ["openDirectory", "showHiddenFiles"], title: "RuneLite folder" });
  return r.canceled ? null : r.filePaths[0];
});
ipcMain.handle("settings:browse-claude", async () => {
  const filters = process.platform === "win32" ? [{ name: "Claude Code", extensions: ["exe", "cmd"] }] : [];
  const r = await dialog.showOpenDialog(settingsWindow, { properties: ["openFile", "showHiddenFiles"], title: "Claude Code (claude)", filters });
  return r.canceled ? null : r.filePaths[0];
});
ipcMain.handle("settings:open-file", () => shell.openPath(configFile));

function buildMenu() {
  const isMac = process.platform === "darwin";
  const settingsItems = [
    { label: "App settings…", accelerator: "CmdOrCtrl+,", click: openSettings },
    { label: "Open settings file", click: () => shell.openPath(configFile) },
    { label: "Open data folder", click: () => shell.openPath(home) },
    { label: "Open server log", click: () => shell.openPath(logFile) },
    { type: "separator" },
    { label: "Open in browser", click: () => backend && shell.openExternal(backend.url) },
  ];
  Menu.setApplicationMenu(
    Menu.buildFromTemplate([
      ...(isMac ? [{ role: "appMenu" }] : [{ label: "File", submenu: [{ role: "quit" }] }]),
      { label: "Settings", submenu: settingsItems },
      { role: "editMenu" },
      { role: "viewMenu" },
      { role: "windowMenu" },
      { role: "help", submenu: [{ label: "Project page", click: () => shell.openExternal("https://github.com/ZayanMA/osrs-planner") }] },
    ]),
  );
}

app.on("second-instance", () => {
  if (!mainWindow) return;
  if (mainWindow.isMinimized()) mainWindow.restore();
  mainWindow.focus();
});

app.whenReady().then(() => {
  buildMenu();
  launch();
});

// The server goes with the last window, on macOS too: nothing in the app runs without a window.
app.on("window-all-closed", () => app.quit());

app.on("before-quit", (event) => {
  if (!backend) return;
  event.preventDefault();
  quitting = true;
  stopBackend().finally(() => app.quit());
});
