//! Exercises `cli::run`'s own argument handling (unknown provider, `--compare` on files that
//! don't exist) end to end, the same entry point `main.rs` calls for `osrs-planner wiki eval`,
//! without needing a real model or a `claude` login.

use std::sync::Arc;

use planner_core::config::{Config, ExternalApis};
use planner_core::settings::SettingsStore;
use planner_osrs::OsrsContext;
use planner_state::StateContext;

fn test_config(data_dir: &std::path::Path) -> Config {
    Config {
        settings_location: "test".into(),
        host: "127.0.0.1".into(),
        port: 0,
        data_dir: data_dir.to_path_buf(),
        runelite_dir: data_dir.join(".runelite"),
        user_agent: "test".into(),
        default_provider: "claude-code".into(),
        claude_code_model: "m".into(),
        claude_code_path: Some(
            data_dir
                .join("no-claude-here")
                .to_string_lossy()
                .into_owned(),
        ),
        anthropic_api_key: None,
        anthropic_model: "m".into(),
        ollama_url: "http://127.0.0.1:1".into(),
        ollama_model: "m".into(),
        external_apis: ExternalApis {
            hiscores_base_url: "http://127.0.0.1:1".into(),
            wiki_sync_base_url: "http://127.0.0.1:1".into(),
            prices_base_url: "http://127.0.0.1:1".into(),
            wiki_base_url: "http://127.0.0.1:1".into(),
        },
    }
}

#[tokio::test]
async fn unknown_provider_exits_1_without_starting_a_run() {
    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let settings = Arc::new(SettingsStore::new(&config));
    let osrs = Arc::new(OsrsContext::new(&config));
    let state = Arc::new(StateContext::new(dir.path(), osrs.clone()));

    let args = vec![
        "--provider".to_string(),
        "not-a-real-provider".to_string(),
        "--only".to_string(),
        "thanks".to_string(),
    ];
    let code = planner_eval::cli_run(&args, &config, settings, osrs, state).await;
    assert_eq!(code, 1);
    // No file should have been saved: the provider lookup fails before any question runs.
    assert!(!planner_eval::save::eval_dir(dir.path()).exists());
}

#[tokio::test]
async fn compare_on_missing_files_exits_1() {
    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let settings = Arc::new(SettingsStore::new(&config));
    let osrs = Arc::new(OsrsContext::new(&config));
    let state = Arc::new(StateContext::new(dir.path(), osrs.clone()));

    let args = vec![
        "--compare".to_string(),
        "no-such-a.json".to_string(),
        "no-such-b.json".to_string(),
    ];
    let code = planner_eval::cli_run(&args, &config, settings, osrs, state).await;
    assert_eq!(code, 1);
}

#[tokio::test]
async fn compare_with_only_one_file_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let config = test_config(dir.path());
    let settings = Arc::new(SettingsStore::new(&config));
    let osrs = Arc::new(OsrsContext::new(&config));
    let state = Arc::new(StateContext::new(dir.path(), osrs.clone()));

    let args = vec!["--compare".to_string(), "only-one.json".to_string()];
    let code = planner_eval::cli_run(&args, &config, settings, osrs, state).await;
    assert_eq!(code, 2);
}
