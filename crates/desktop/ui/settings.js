// The App settings window. Talks to the app through its commands (src/settings_window.rs).
const KEYS = ["DEFAULT_PROVIDER", "ANTHROPIC_API_KEY", "OLLAMA_URL", "OLLAMA_MODEL", "PORT", "RUNELITE_DIR", "CLAUDE_CODE_PATH", "WIKI_USER_AGENT"];
const $ = (id) => document.getElementById(id);
const { invoke } = window.__TAURI__.core;

const planner = {
  load: () => invoke("settings_load"),
  save: (values) => invoke("settings_save", { values }),
  browse: (kind) => invoke("settings_browse", { kind }),
  openFile: () => invoke("settings_open_file"),
  close: () => invoke("settings_close"),
};

planner.load().then(({ values, file }) => {
  for (const key of KEYS) $(key).value = values[key] ?? "";
  if (!$("DEFAULT_PROVIDER").value) $("DEFAULT_PROVIDER").value = "claude-code";
  $("file").textContent = file;
});

$("file").addEventListener("click", (e) => {
  e.preventDefault();
  planner.openFile();
});
$("open").addEventListener("click", () => planner.openFile());
$("cancel").addEventListener("click", () => planner.close());
addEventListener("keydown", (e) => e.key === "Escape" && planner.close());
$("browse").addEventListener("click", async () => {
  const dir = await planner.browse("runelite");
  if (dir) $("RUNELITE_DIR").value = dir;
});
$("browse-claude").addEventListener("click", async () => {
  const file = await planner.browse("claude");
  if (file) $("CLAUDE_CODE_PATH").value = file;
});

$("form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const values = Object.fromEntries(KEYS.map((k) => [k, $(k).value.trim()]));
  if (values.PORT && !(/^\d+$/.test(values.PORT) && +values.PORT >= 1 && +values.PORT <= 65535)) {
    $("error").textContent = "The port must be a number from 1 to 65535.";
    return;
  }
  $("error").textContent = "";
  $("save").disabled = true;
  try {
    await planner.save(values);
    planner.close();
  } catch (err) {
    $("error").textContent = String(err.message ?? err);
    $("save").disabled = false;
  }
});
