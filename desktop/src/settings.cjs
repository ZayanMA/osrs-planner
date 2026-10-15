// Reads and writes config.env, the desktop app's copy of backend/.env. Writing keeps the file's comments
// and any settings the form doesn't show; an emptied setting is commented out so its default applies.
const fs = require("node:fs");
const dotenv = require("dotenv");

/** The settings the App settings window edits. */
const KEYS = ["DEFAULT_PROVIDER", "CLAUDE_CODE_PATH", "ANTHROPIC_API_KEY", "OLLAMA_URL", "OLLAMA_MODEL", "PORT", "RUNELITE_DIR", "WIKI_USER_AGENT"];

function read(file) {
  try {
    return dotenv.parse(fs.readFileSync(file, "utf8"));
  } catch {
    return {};
  }
}

/** Quotes a value for dotenv when it needs it. Single quotes keep backslashes in Windows paths as they are. */
function quote(value) {
  if (!/[\s#"'`\\]/.test(value)) return value;
  if (!value.includes("'")) return `'${value}'`;
  return `"${value.replace(/"/g, '\\"')}"`;
}

function write(file, values) {
  const lines = fs.existsSync(file) ? fs.readFileSync(file, "utf8").split(/\r?\n/) : [];
  const todo = new Map();
  for (const key of KEYS) {
    if (!(key in values)) continue;
    todo.set(key, String(values[key] ?? "").replace(/[\r\n]/g, "").trim());
  }
  const out = [];
  const done = new Set();
  for (const line of lines) {
    // A setting the form manages, or a commented-out one such as "# RUNELITE_DIR=".
    const m = /^\s*(#\s*)?(?:export\s+)?([A-Z_][A-Z0-9_]*)\s*=/.exec(line);
    const key = m?.[2];
    if (!key || !todo.has(key)) {
      out.push(line);
      continue;
    }
    const commented = !!m[1];
    const value = todo.get(key);
    if (done.has(key)) {
      if (commented) out.push(line); // Drop later copies of the setting, keep commented examples.
      continue;
    }
    done.add(key);
    // The new value goes in the setting's first line; an emptied one is commented out so its default applies.
    if (value) out.push(`${key}=${quote(value)}`);
    else out.push(commented ? line : `# ${key}=`);
  }
  for (const [key, value] of todo) if (!done.has(key) && value) out.push(`${key}=${quote(value)}`);
  fs.writeFileSync(file, out.join("\n").replace(/\n*$/, "\n"));
}

module.exports = { KEYS, read, write };
