//! Reads and writes config.env, the app's copy of the repo root's `.env` (the port of the
//! Electron app's `settings.cjs`). Writing keeps the file's comments and any settings the form
//! doesn't show; an emptied setting is commented out so its default applies.

use std::collections::HashMap;
use std::io;
use std::path::Path;

/// The settings the App settings window edits.
pub const KEYS: &[&str] = &[
    "DEFAULT_PROVIDER",
    "ANTHROPIC_API_KEY",
    "OLLAMA_URL",
    "OLLAMA_MODEL",
    "PORT",
    "RUNELITE_DIR",
    "CLAUDE_CODE_PATH",
    "WIKI_USER_AGENT",
];

/// The file's settings, parsed the way the server reads them (empty if there's no file).
pub fn read(file: &Path) -> HashMap<String, String> {
    planner_core::config::read_env_file(file)
}

/// Quotes a value when the dotenv parser needs it to read it back as it is. Single quotes keep
/// backslashes (Windows paths) and `$` as they are; a value with a `'` in it goes in double
/// quotes with `\`, `"` and `$` escaped.
fn quote(value: &str) -> String {
    let needs = value
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '#' | '"' | '\'' | '`' | '\\' | '$'));
    if !needs {
        return value.to_string();
    }
    if !value.contains('\'') {
        return format!("'{value}'");
    }
    let mut out = String::from("\"");
    for c in value.chars() {
        if matches!(c, '\\' | '"' | '$') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// A line that sets (or, commented out, documents) a setting: `KEY=`, `export KEY=`, `# KEY=`.
/// Returns the key and whether it's commented out.
fn setting_on(line: &str) -> Option<(&str, bool)> {
    let mut rest = line.trim_start();
    let commented = rest.starts_with('#');
    if commented {
        rest = rest[1..].trim_start();
    }
    if let Some(after) = rest.strip_prefix("export")
        && after.starts_with(char::is_whitespace)
    {
        rest = after.trim_start();
    }
    let end = rest
        .find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
        .unwrap_or(rest.len());
    let key = &rest[..end];
    let first = key.chars().next()?;
    if first.is_ascii_digit() {
        return None;
    }
    rest[end..]
        .trim_start()
        .starts_with('=')
        .then_some((key, commented))
}

/// Writes the form's `values` (only the [`KEYS`]) into `file`.
pub fn write(file: &Path, values: &HashMap<String, String>) -> io::Result<()> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err),
    };
    std::fs::write(file, update(&text, values))
}

fn update(text: &str, values: &HashMap<String, String>) -> String {
    let mut todo: Vec<(&str, String)> = Vec::new();
    for key in KEYS {
        if let Some(value) = values.get(*key) {
            let value: String = value.chars().filter(|c| *c != '\r' && *c != '\n').collect();
            todo.push((key, value.trim().to_string()));
        }
    }
    let wanted = |key: &str| todo.iter().find(|(k, _)| *k == key).map(|(_, v)| v);

    let mut out: Vec<String> = Vec::new();
    let mut done: Vec<&str> = Vec::new();
    let lines: Vec<&str> = if text.is_empty() {
        Vec::new()
    } else {
        // The file's last newline ends its last line rather than starting an empty one, so new
        // settings go straight after it.
        text.strip_suffix('\n')
            .unwrap_or(text)
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l))
            .collect()
    };
    for line in lines {
        let Some((key, commented)) = setting_on(line) else {
            out.push(line.to_string());
            continue;
        };
        let Some(value) = wanted(key) else {
            out.push(line.to_string());
            continue;
        };
        if done.contains(&key) {
            // Drop later copies of the setting, keep commented examples.
            if commented {
                out.push(line.to_string());
            }
            continue;
        }
        done.push(KEYS.iter().find(|k| **k == key).unwrap());
        // The new value goes in the setting's first line; an emptied one is commented out so its
        // default applies.
        if !value.is_empty() {
            out.push(format!("{key}={}", quote(value)));
        } else if commented {
            out.push(line.to_string());
        } else {
            out.push(format!("# {key}="));
        }
    }
    for (key, value) in &todo {
        if !done.contains(key) && !value.is_empty() {
            out.push(format!("{key}={}", quote(value)));
        }
    }
    let joined = out.join("\n");
    format!("{}\n", joined.trim_end_matches('\n'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn updates_in_place_and_keeps_comments_and_other_settings() {
        let text = "# Settings\nDEFAULT_PROVIDER=claude-code\nHOST=127.0.0.1\nPORT=4100\n# RUNELITE_DIR=\n";
        let out = update(
            text,
            &values(&[
                ("PORT", "4200"),
                ("RUNELITE_DIR", "/games/rl"),
                ("DEFAULT_PROVIDER", ""),
            ]),
        );
        assert_eq!(
            out,
            "# Settings\n# DEFAULT_PROVIDER=\nHOST=127.0.0.1\nPORT=4200\nRUNELITE_DIR=/games/rl\n"
        );
    }

    #[test]
    fn appends_new_settings_and_drops_duplicates() {
        let text = "PORT=1\n# PORT=example\nPORT=2\n";
        let out = update(
            text,
            &values(&[("PORT", "3"), ("CLAUDE_CODE_PATH", "/opt/claude")]),
        );
        assert_eq!(
            out,
            "PORT=3\n# PORT=example\nCLAUDE_CODE_PATH=/opt/claude\n"
        );
    }

    #[test]
    fn ignores_keys_the_form_does_not_manage() {
        let out = update("HOST=1\n", &values(&[("HOST", "2")]));
        assert_eq!(out, "HOST=1\n");
    }

    #[test]
    fn values_round_trip_through_the_parser() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.env");
        std::fs::write(&file, crate::home::ENV_EXAMPLE).unwrap();
        let tricky = [
            ("RUNELITE_DIR", r"C:\Users\me\.runelite"),
            ("CLAUDE_CODE_PATH", r"C:\Program Files\it's\claude.exe"),
            ("ANTHROPIC_API_KEY", "sk-ant-$HOME#x"),
            ("WIKI_USER_AGENT", "osrs-planner/0.1 (me@example.com)"),
            ("OLLAMA_MODEL", "qwen3:8b"),
        ];
        write(&file, &values(&tricky)).unwrap();
        let read = read(&file);
        for (k, v) in tricky {
            assert_eq!(read.get(k).map(String::as_str), Some(v), "{k}");
        }
        // The example's other settings are still there.
        assert_eq!(read.get("HOST").map(String::as_str), Some("127.0.0.1"));
    }

    #[test]
    fn crlf_files_are_read() {
        let out = update("PORT=1\r\nHOST=x\r\n", &values(&[("PORT", "2")]));
        assert_eq!(out, "PORT=2\nHOST=x\n");
    }
}
