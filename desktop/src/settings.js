// The App settings window. Talks to the main process through window.planner (preload.cjs).
const KEYS = ["DEFAULT_PROVIDER", "CLAUDE_CODE_PATH", "ANTHROPIC_API_KEY", "OLLAMA_URL", "OLLAMA_MODEL", "PORT", "RUNELITE_DIR", "WIKI_USER_AGENT"];
const $ = (id) => document.getElementById(id);

window.planner.load().then(({ values, file }) => {
  for (const key of KEYS) $(key).value = values[key] ?? "";
  if (!$("DEFAULT_PROVIDER").value) $("DEFAULT_PROVIDER").value = "claude-code";
  $("file").textContent = file;
});

$("file").addEventListener("click", (e) => {
  e.preventDefault();
  window.planner.openFile();
});
$("open").addEventListener("click", () => window.planner.openFile());
$("cancel").addEventListener("click", () => window.close());
$("browse").addEventListener("click", async () => {
  const dir = await window.planner.browse();
  if (dir) $("RUNELITE_DIR").value = dir;
});
$("browse-claude").addEventListener("click", async () => {
  const file = await window.planner.browseClaude();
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
    await window.planner.save(values);
    window.close();
  } catch (err) {
    $("error").textContent = String(err.message ?? err);
    $("save").disabled = false;
  }
});
