//! Port of `backend/src/settings.ts`. Saved values in `settings.json` win over the config's env
//! defaults (which are only the starting point), the file is written atomically, and the result
//! is cached in memory until the next `patch`.

use crate::config::Config;
use crate::error::Result;
use crate::storage::{read_json, write_json_atomic};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
}

fn model_option(id: &str, label: &str) -> ModelOption {
    ModelOption {
        id: id.to_string(),
        label: label.to_string(),
    }
}

/// `MODEL_OPTIONS` from settings.ts, unchanged.
pub fn model_options() -> ModelOptions {
    ModelOptions {
        claude_code: vec![
            model_option(
                "claude-haiku-5-5",
                "Haiku 5.5 (lightest on your usage limits)",
            ),
            model_option("claude-sonnet-5-5", "Sonnet 5.5 (balanced)"),
            model_option(
                "claude-opus-5-5",
                "Opus 5.5 (most capable, uses limits fastest)",
            ),
        ],
        anthropic: vec![
            model_option("claude-haiku-5-5", "Haiku 5.5 ($0.10 / $0.50 per M tokens)"),
            model_option("claude-sonnet-5-5", "Sonnet 5.5 ($2 / $10 per M tokens)"),
            model_option("claude-opus-5-5", "Opus 5.5 ($4 / $20 per M tokens)"),
        ],
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelOptions {
    #[serde(rename = "claudeCode")]
    pub claude_code: Vec<ModelOption>,
    pub anthropic: Vec<ModelOption>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub claude_code_model: String,
    pub anthropic_model: String,
    /// Keep everything the AI suggests to what a free-to-play account can do: stated in the
    /// prompt and enforced by the tools.
    pub free_to_play: bool,
}

/// A PATCH body: every field optional, validated the way the zod schema does (strings 1..=100
/// chars, `freeToPlay` a plain bool). `Value`s that fail validation make [`SettingsPatch::parse`]
/// return an error naming the first bad field, matching the shape (not the exact wording) of the
/// zod error the TS route reports.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SettingsPatch {
    pub claude_code_model: Option<String>,
    pub anthropic_model: Option<String>,
    pub free_to_play: Option<bool>,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct PatchValidationError(pub String);

impl SettingsPatch {
    /// Parses and validates a raw JSON object the way `SettingsPatch.safeParse` does: unknown
    /// extra keys are ignored (zod's default), known keys are validated, anything else is a
    /// validation error naming the field.
    pub fn parse(
        value: &serde_json::Value,
    ) -> std::result::Result<SettingsPatch, PatchValidationError> {
        let obj = value
            .as_object()
            .ok_or_else(|| PatchValidationError("expected an object".to_string()))?;

        let mut patch = SettingsPatch::default();

        if let Some(v) = obj.get("claudeCodeModel") {
            patch.claude_code_model = Some(validate_model_string(v, "claudeCodeModel")?);
        }
        if let Some(v) = obj.get("anthropicModel") {
            patch.anthropic_model = Some(validate_model_string(v, "anthropicModel")?);
        }
        if let Some(v) = obj.get("freeToPlay") {
            patch.free_to_play =
                Some(v.as_bool().ok_or_else(|| {
                    PatchValidationError("freeToPlay: expected boolean".to_string())
                })?);
        }

        Ok(patch)
    }
}

fn validate_model_string(
    value: &serde_json::Value,
    field: &str,
) -> std::result::Result<String, PatchValidationError> {
    let s = value.as_str().ok_or_else(|| {
        PatchValidationError(format!(
            "{field}: expected string, received {}",
            type_name(value)
        ))
    })?;
    let len = s.chars().count();
    if !(1..=100).contains(&len) {
        return Err(PatchValidationError(format!(
            "{field}: must be 1-100 characters"
        )));
    }
    Ok(s.to_string())
}

fn type_name(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "boolean",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

/// Holds the settings file path, the env defaults to fall back to, and the in-memory cache.
pub struct SettingsStore {
    file: PathBuf,
    data_dir: PathBuf,
    defaults: Settings,
    current: Mutex<Option<Settings>>,
}

impl SettingsStore {
    pub fn new(config: &Config) -> Self {
        Self {
            file: config.data_dir.join("settings.json"),
            data_dir: config.data_dir.clone(),
            defaults: Settings {
                claude_code_model: config.claude_code_model.clone(),
                anthropic_model: config.anthropic_model.clone(),
                free_to_play: false,
            },
            current: Mutex::new(None),
        }
    }

    /// For tests: builds a store pointed at an arbitrary data dir with explicit defaults.
    pub fn with_defaults(data_dir: &Path, defaults: Settings) -> Self {
        Self {
            file: data_dir.join("settings.json"),
            data_dir: data_dir.to_path_buf(),
            defaults,
            current: Mutex::new(None),
        }
    }

    /// Saved settings win over the env defaults, which are only the starting point. A missing or
    /// unreadable/invalid file falls back to the defaults, like the TS `catch` block.
    pub fn get(&self) -> Result<Settings> {
        let mut guard = self.current.lock().expect("settings lock");
        if let Some(settings) = guard.as_ref() {
            return Ok(settings.clone());
        }
        let settings = self.load_from_disk();
        *guard = Some(settings.clone());
        Ok(settings)
    }

    fn load_from_disk(&self) -> Settings {
        // Partial, like `Settings.partial().parse(...)`: any one saved field can be missing,
        // and the rest fall back to defaults. An unreadable or invalid file is the same as a
        // missing one here.
        match read_json::<PartialSettings>(&self.file) {
            Ok(Some(saved)) => Settings {
                claude_code_model: saved
                    .claude_code_model
                    .unwrap_or_else(|| self.defaults.claude_code_model.clone()),
                anthropic_model: saved
                    .anthropic_model
                    .unwrap_or_else(|| self.defaults.anthropic_model.clone()),
                free_to_play: saved.free_to_play.unwrap_or(self.defaults.free_to_play),
            },
            _ => self.defaults.clone(),
        }
    }

    pub fn patch(&self, patch: SettingsPatch) -> Result<Settings> {
        let mut next = self.get()?;
        if let Some(v) = patch.claude_code_model {
            next.claude_code_model = v;
        }
        if let Some(v) = patch.anthropic_model {
            next.anthropic_model = v;
        }
        if let Some(v) = patch.free_to_play {
            next.free_to_play = v;
        }

        std::fs::create_dir_all(&self.data_dir)?;
        write_json_atomic(&self.file, &next)?;
        *self.current.lock().expect("settings lock") = Some(next.clone());
        Ok(next)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PartialSettings {
    claude_code_model: Option<String>,
    anthropic_model: Option<String>,
    free_to_play: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Settings {
        Settings {
            claude_code_model: "default-cc".into(),
            anthropic_model: "default-api".into(),
            free_to_play: false,
        }
    }

    #[test]
    fn missing_file_falls_back_to_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::with_defaults(dir.path(), defaults());
        assert_eq!(store.get().unwrap(), defaults());
    }

    #[test]
    fn saved_values_win_over_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("settings.json"), r#"{"freeToPlay": true}"#).unwrap();
        let store = SettingsStore::with_defaults(dir.path(), defaults());
        let settings = store.get().unwrap();
        assert!(settings.free_to_play);
        assert_eq!(settings.claude_code_model, "default-cc"); // untouched field keeps the default
    }

    #[test]
    fn invalid_file_falls_back_to_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("settings.json"), "not json").unwrap();
        let store = SettingsStore::with_defaults(dir.path(), defaults());
        assert_eq!(store.get().unwrap(), defaults());
    }

    #[test]
    fn patch_merges_writes_atomically_and_updates_cache() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::with_defaults(dir.path(), defaults());
        let patch = SettingsPatch {
            free_to_play: Some(true),
            ..Default::default()
        };
        let after = store.patch(patch).unwrap();
        assert!(after.free_to_play);
        assert_eq!(after.claude_code_model, "default-cc");

        // Cached, and re-readable from a fresh store pointed at the same file.
        assert_eq!(store.get().unwrap(), after);
        let fresh = SettingsStore::with_defaults(dir.path(), defaults());
        assert_eq!(fresh.get().unwrap(), after);

        let body = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
        assert_eq!(
            body,
            "{\n  \"claudeCodeModel\": \"default-cc\",\n  \"anthropicModel\": \"default-api\",\n  \"freeToPlay\": true\n}"
        );
    }

    #[test]
    fn parse_accepts_partial_valid_patch() {
        let v: serde_json::Value = serde_json::json!({ "freeToPlay": true });
        let patch = SettingsPatch::parse(&v).unwrap();
        assert_eq!(patch.free_to_play, Some(true));
        assert_eq!(patch.claude_code_model, None);
    }

    #[test]
    fn parse_rejects_wrong_type() {
        let v: serde_json::Value = serde_json::json!({ "claudeCodeModel": 123 });
        assert!(SettingsPatch::parse(&v).is_err());
    }

    #[test]
    fn parse_rejects_empty_string() {
        let v: serde_json::Value = serde_json::json!({ "claudeCodeModel": "" });
        assert!(SettingsPatch::parse(&v).is_err());
    }

    #[test]
    fn parse_rejects_too_long_string() {
        let v: serde_json::Value = serde_json::json!({ "claudeCodeModel": "x".repeat(101) });
        assert!(SettingsPatch::parse(&v).is_err());
    }

    #[test]
    fn parse_accepts_100_char_string() {
        let v: serde_json::Value = serde_json::json!({ "claudeCodeModel": "x".repeat(100) });
        assert!(SettingsPatch::parse(&v).is_ok());
    }

    #[test]
    fn parse_ignores_unknown_keys() {
        let v: serde_json::Value = serde_json::json!({ "somethingElse": 1 });
        let patch = SettingsPatch::parse(&v).unwrap();
        assert_eq!(patch, SettingsPatch::default());
    }
}
