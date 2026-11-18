//! Runs `wiki_query` and `wiki_read` through the real registry against the real wiki copy at
//! `backend/data/wiki` (schema v7, ~200MB) — read-only, same as `planner-wiki`'s
//! `tests/real_db.rs`, which this mirrors. Skipped (not failed) when that data isn't present: a
//! worktree doesn't have it (`backend/data` isn't shared), only a full checkout that's run a wiki
//! sync does.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use planner_agent::tool_api::ToolRunner;
use planner_agent::tools::{ToolContext, ToolRegistry};
use planner_core::config::{Config, ExternalApis};
use planner_osrs::OsrsContext;
use planner_wiki::LocalWiki;
use serde_json::{Value, json};

/// Same resolution `planner-wiki`'s `real_db.rs` uses: `WIKI_DB_DIR` env var, else
/// `<this crate>/../../backend/data/wiki` (only present in a full checkout with a synced mirror).
fn real_wiki_dir() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("WIKI_DB_DIR") {
        return Some(PathBuf::from(p));
    }
    let candidate = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../backend/data/wiki");
    candidate.join("wiki.db").exists().then_some(candidate)
}

fn test_config() -> Config {
    Config {
        settings_location: "backend/.env".into(),
        host: "127.0.0.1".into(),
        port: 4100,
        data_dir: std::env::temp_dir(),
        runelite_dir: std::env::temp_dir(),
        user_agent: "test-agent".into(),
        default_provider: "anthropic-api".into(),
        claude_code_model: "claude-sonnet-5-5".into(),
        anthropic_api_key: None,
        anthropic_model: "claude-sonnet-5-5".into(),
        ollama_url: "http://127.0.0.1:11434".into(),
        ollama_model: "qwen3:8b".into(),
        external_apis: ExternalApis {
            hiscores_base_url: "http://127.0.0.1:9".into(),
            wiki_sync_base_url: "http://127.0.0.1:9".into(),
            prices_base_url: "http://127.0.0.1:9".into(),
            wiki_base_url: "http://127.0.0.1:9".into(),
        },
    }
}

#[tokio::test]
async fn wiki_query_and_wiki_read_work_against_the_real_mirror() {
    let Some(dir) = real_wiki_dir() else {
        eprintln!(
            "skipping: no real wiki.db found (set WIKI_DB_DIR or run from a checkout with backend/data/wiki synced)"
        );
        return;
    };

    let cfg = test_config();
    let osrs = Arc::new(OsrsContext::new(&cfg));
    let local_wiki = Arc::new(LocalWiki::new(&dir, planner_wiki::db_path(&dir)));
    let registry = ToolRegistry::new(
        osrs,
        local_wiki,
        planner_wiki::db_path(&dir),
        cfg.external_apis.hiscores_base_url.clone(),
        cfg.external_apis.wiki_base_url.clone(),
        ToolContext::default(),
    )
    .unwrap();

    // wiki_query is offered (the mirror is available) and reads real rows.
    let names: Vec<String> = registry.tool_specs().into_iter().map(|s| s.name).collect();
    assert!(names.contains(&"wiki_query".to_string()));
    assert!(names.contains(&"wiki_read".to_string()));

    let query = registry
        .run(
            "wiki_query",
            json!({"sql": "SELECT title FROM pages WHERE title = 'Dragon Slayer II'"}),
        )
        .await;
    assert!(query.ok, "{:?}", query.output);
    let data: Value = serde_json::from_str(&query.output).unwrap();
    assert_eq!(data["rowCount"], json!(1));

    // A real quest page, read whole or in outline, depending on its length — either way it must
    // resolve by title.
    let read = registry
        .run("wiki_read", json!({"page": "Dragon Slayer II"}))
        .await;
    assert!(read.ok, "{:?}", read.output);
    let data: Value = serde_json::from_str(&read.output).unwrap();
    assert_eq!(data["found"], json!(true));
    assert_eq!(data["title"], json!("Dragon Slayer II"));
    assert!(read.step.sources[0].url.contains("Dragon_Slayer_II"));

    // A miss still returns suggestions rather than failing.
    let miss = registry
        .run("wiki_read", json!({"page": "Dragon Slayer Four"}))
        .await;
    let data: Value = serde_json::from_str(&miss.output).unwrap();
    assert!(!data["closestTitles"].as_array().unwrap().is_empty());
}
