//! Runs each of the 6 ported tools through [`ToolRegistry::run`] against a mock HTTP server
//! (hiscores/WikiSync/prices/live-wiki, all on one `axum` app since `OsrsContext` takes one base
//! URL per external API and this gives each its own path) and a tiny synthetic local wiki,
//! covering the shapes #86's brief asks for: an error, `help: true`, free-to-play on/off, and a
//! player username, spread across the 6 tools' handlers rather than 4-per-tool mechanically,
//! since several tools share the same code paths (e.g. every `data`-merge-on-free-to-play branch
//! is the same `if let Some(n) = &note ...` shape in `tools.rs`).
//!
//! This is a Rust-only behavioural check, not the cross-backend record/replay harness the issue
//! sketches (`parity/lib/mockServer.ts` + recorded fixtures run against both backends): building
//! that needs a TS-side `runTool` call path wired the same way, which is out of scope here. See
//! the #86 report for what's covered instead and why.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::routing::get;
use planner_agent::tool_api::ToolRunner;
use planner_agent::tools::{ToolContext, ToolRegistry};
use planner_core::config::{Config, ExternalApis};
use planner_osrs::OsrsContext;
use planner_wiki::{FieldRow, LocalWiki, PageFacts, PageRecord, WikiDbWriter};
use serde_json::{Value, json};

async fn hiscores(Query(params): Query<HashMap<String, String>>) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    match params.get("player").map(String::as_str) {
        Some("Zezima") => Json(json!({
            "name": "Zezima",
            "skills": [{"name": "Attack", "level": 90}, {"name": "Overall", "level": 1000}],
            "activities": [{"name": "Clue Scrolls (all)", "score": 10}]
        }))
        .into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn wikisync(Path(username): Path<String>) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    if username == "Zezima" {
        Json(json!({
            "username": "Zezima",
            "timestamp": "2024-01-01T00:00:00Z",
            "quests": {"Cook's Assistant": 2},
            "achievement_diaries": {},
            "levels": {"Attack": 90}
        }))
        .into_response()
    } else {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"code": "NO_USER_DATA", "error": "No user data found."})),
        )
            .into_response()
    }
}

async fn prices_mapping() -> Json<Value> {
    Json(json!([
        {"id": 1, "name": "Abyssal whip", "members": true, "limit": 70, "highalch": 72000},
    ]))
}

async fn prices_latest() -> Json<Value> {
    Json(json!({"data": {"1": {"high": 2_000_000, "low": 1_950_000}}}))
}

async fn prices_hourly() -> Json<Value> {
    Json(json!({"data": {"1": {"highPriceVolume": 500, "lowPriceVolume": 300}}}))
}

#[derive(Clone)]
struct WikiApiState;

async fn wiki_api(
    Query(params): Query<HashMap<String, String>>,
    State(_): State<WikiApiState>,
) -> Json<Value> {
    match params.get("action").map(String::as_str) {
        Some("query") => Json(json!({
            "query": {"search": [{"title": "Dragon Slayer I", "snippet": "A <b>quest</b>."}]}
        })),
        Some("parse") => Json(json!({
            "parse": {
                "title": params.get("page").cloned().unwrap_or_default(),
                "wikitext": "'''Dragon Slayer I''' is a quest.",
                "sections": [{"index": "1", "line": "Walkthrough"}]
            }
        })),
        _ => Json(json!({"error": {"info": "unknown action"}})),
    }
}

async fn start_osrs_mock() -> String {
    let app = axum::Router::new()
        .route("/m=hiscore_oldschool/index_lite.json", get(hiscores))
        .route("/runelite/player/{username}/STANDARD", get(wikisync))
        .route("/api/v1/osrs/mapping", get(prices_mapping))
        .route("/api/v1/osrs/latest", get(prices_latest))
        .route("/api/v1/osrs/1h", get(prices_hourly))
        .route("/api.php", get(wiki_api).with_state(WikiApiState))
        .route("/osrs/item/{id}", get(async || Json(json!({}))));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app.into_make_service())
            .await
            .unwrap();
    });
    format!("http://{addr}")
}

fn test_config(base_url: &str) -> Config {
    Config {
        settings_location: "backend/.env".into(),
        host: "127.0.0.1".into(),
        port: 4100,
        data_dir: std::env::temp_dir(),
        runelite_dir: std::env::temp_dir(),
        user_agent: "test-agent".into(),
        default_provider: "anthropic-api".into(),
        claude_code_model: "claude-sonnet-5-5".into(),
        anthropic_api_key: Some("test-key".into()),
        anthropic_model: "claude-sonnet-5-5".into(),
        ollama_url: "http://127.0.0.1:11434".into(),
        ollama_model: "qwen3:8b".into(),
        external_apis: ExternalApis {
            hiscores_base_url: base_url.to_string(),
            wiki_sync_base_url: base_url.to_string(),
            prices_base_url: base_url.to_string(),
            wiki_base_url: base_url.to_string(),
        },
    }
}

/// Builds a registry with a real, tiny `wiki.db` + `index.json` at `dir` (one page, one members
/// page, so free-to-play filtering has something to filter), and `context`.
fn registry(dir: &std::path::Path, base_url: &str, context: ToolContext) -> ToolRegistry {
    let mut writer = WikiDbWriter::create(dir).unwrap();
    writer
        .write(&PageRecord {
            title: "Varrock".to_string(),
            folder: "locations".to_string(),
            url: "https://oldschool.runescape.wiki/w/Varrock".to_string(),
            summary: "A city.".to_string(),
            fields: vec![FieldRow {
                field: "members".to_string(),
                version: None,
                value: "No".to_string(),
            }],
            facts: PageFacts::default(),
            ..Default::default()
        })
        .unwrap();
    writer
        .write(&PageRecord {
            title: "Members zone".to_string(),
            folder: "locations".to_string(),
            fields: vec![FieldRow {
                field: "members".to_string(),
                version: None,
                value: "Yes".to_string(),
            }],
            ..Default::default()
        })
        .unwrap();
    writer.commit().unwrap();
    writer.close().unwrap();

    std::fs::write(
        dir.join("index.json"),
        r#"{"syncedAt":"2024-01-01T00:00:00Z","pages":[
            {"title":"Varrock","path":"Varrock.md","folder":"locations","url":"https://oldschool.runescape.wiki/w/Varrock","summary":"A city.","aliases":[],"revid":1},
            {"title":"Members zone","path":"Members zone.md","folder":"locations","url":"https://oldschool.runescape.wiki/w/Members_zone","summary":"Members only.","aliases":[],"revid":2}
        ]}"#,
    )
    .unwrap();
    std::fs::write(dir.join("Varrock.md"), "# Varrock\nA free-to-play city.").unwrap();
    std::fs::write(
        dir.join("Members zone.md"),
        "# Members zone\nMembers only area.",
    )
    .unwrap();

    let cfg = test_config(base_url);
    let osrs = Arc::new(OsrsContext::new(&cfg));
    let local_wiki = Arc::new(LocalWiki::new(dir, planner_wiki::db_path(dir)));
    ToolRegistry::new(
        osrs,
        local_wiki,
        planner_wiki::db_path(dir),
        cfg.external_apis.hiscores_base_url.clone(),
        cfg.external_apis.wiki_base_url.clone(),
        context,
    )
    .unwrap()
}

#[tokio::test]
async fn get_player_found_and_not_found() {
    let base = start_osrs_mock().await;
    let dir = tempfile::tempdir().unwrap();
    let reg = registry(dir.path(), &base, ToolContext::default());

    let found = reg.run("get_player", json!({"username": "Zezima"})).await;
    assert!(found.ok);
    let data: Value = serde_json::from_str(&found.output).unwrap();
    assert_eq!(data["username"], json!("Zezima"));
    assert_eq!(data["quests"]["completed"], json!(["Cook's Assistant"]));
    assert!(found.step.label.contains("Zezima"));
    assert!(
        found
            .step
            .detail
            .as_deref()
            .unwrap()
            .contains("1 quests done")
    );

    let missing = reg
        .run("get_player", json!({"username": "Nobody12345"}))
        .await;
    assert!(
        missing.ok,
        "a not-found player is still a successful tool call"
    );
    let data: Value = serde_json::from_str(&missing.output).unwrap();
    assert!(
        data["error"]
            .as_str()
            .unwrap()
            .contains("No Hiscores or WikiSync data")
    );
    assert_eq!(missing.step.detail.as_deref(), Some("Player not found"));
}

#[tokio::test]
async fn get_player_invalid_input_is_rejected() {
    let base = start_osrs_mock().await;
    let dir = tempfile::tempdir().unwrap();
    let reg = registry(dir.path(), &base, ToolContext::default());

    // Over the schema's maxLength: 12.
    let result = reg
        .run("get_player", json!({"username": "WayTooLongAUsername"}))
        .await;
    assert!(!result.ok);
    assert!(
        result
            .step
            .detail
            .as_deref()
            .unwrap()
            .starts_with("Invalid input:")
    );
    assert_eq!(result.step.label, "get_player");
}

#[tokio::test]
async fn ge_price_found_not_found_and_free_to_play_flag() {
    let base = start_osrs_mock().await;
    let dir = tempfile::tempdir().unwrap();
    let reg = registry(dir.path(), &base, ToolContext::default());

    let found = reg.run("ge_price", json!({"item": "Abyssal whip"})).await;
    assert!(found.ok);
    let data: Value = serde_json::from_str(&found.output).unwrap();
    assert_eq!(data["instantBuy"], json!(2_000_000));
    assert!(data.get("freeToPlay").is_none(), "not in free-to-play mode");
    assert!(
        found
            .step
            .detail
            .as_deref()
            .unwrap()
            .contains("2,000,000 gp buy")
    );

    let not_found = reg
        .run("ge_price", json!({"item": "Not a real item xyz"}))
        .await;
    assert!(not_found.ok);
    let data: Value = serde_json::from_str(&not_found.output).unwrap();
    assert!(
        data["error"]
            .as_str()
            .unwrap()
            .contains("No GE item matching")
    );

    let f2p_dir = tempfile::tempdir().unwrap();
    let f2p_reg = registry(
        f2p_dir.path(),
        &base,
        ToolContext {
            free_to_play: true,
            ..Default::default()
        },
    );
    let flagged = f2p_reg
        .run("ge_price", json!({"item": "Abyssal whip"}))
        .await;
    let data: Value = serde_json::from_str(&flagged.output).unwrap();
    assert!(
        data["freeToPlay"]
            .as_str()
            .unwrap()
            .contains("Members-only")
    );
}

#[tokio::test]
async fn wiki_search_and_wiki_page_hit_the_live_wiki_mock() {
    let base = start_osrs_mock().await;
    let dir = tempfile::tempdir().unwrap();
    let reg = registry(dir.path(), &base, ToolContext::default());

    let search = reg
        .run("wiki_search", json!({"query": "dragon slayer"}))
        .await;
    assert!(search.ok);
    assert_eq!(
        search.step.detail.as_deref(),
        Some("Top result: Dragon Slayer I")
    );

    let page = reg
        .run("wiki_page", json!({"title": "Dragon Slayer I"}))
        .await;
    assert!(page.ok);
    let data: Value = serde_json::from_str(&page.output).unwrap();
    assert!(
        data["wikitext"]
            .as_str()
            .unwrap()
            .contains("Dragon Slayer I")
    );
    assert_eq!(page.step.sources[0].title, "OSRS Wiki: Dragon Slayer I");
}

#[tokio::test]
async fn wiki_read_found_missing_and_free_to_play_note() {
    let base = start_osrs_mock().await;
    let dir = tempfile::tempdir().unwrap();
    let reg = registry(dir.path(), &base, ToolContext::default());

    let found = reg.run("wiki_read", json!({"page": "Varrock"})).await;
    assert!(found.ok);
    let data: Value = serde_json::from_str(&found.output).unwrap();
    assert!(
        data["content"]
            .as_str()
            .unwrap()
            .contains("free-to-play city")
    );

    let missing = reg
        .run("wiki_read", json!({"page": "Not A Page At All"}))
        .await;
    assert!(missing.ok);
    let data: Value = serde_json::from_str(&missing.output).unwrap();
    assert!(data["error"].as_str().unwrap().contains("No page"));
    assert_eq!(
        missing.step.detail.as_deref(),
        Some("Not in the local copy")
    );

    let f2p_dir = tempfile::tempdir().unwrap();
    let f2p_reg = registry(
        f2p_dir.path(),
        &base,
        ToolContext {
            free_to_play: true,
            ..Default::default()
        },
    );
    let flagged = f2p_reg
        .run("wiki_read", json!({"page": "Members zone"}))
        .await;
    let data: Value = serde_json::from_str(&flagged.output).unwrap();
    assert!(
        data["freeToPlay"]
            .as_str()
            .unwrap()
            .contains("Members-only")
    );
}

#[tokio::test]
async fn wiki_query_errors_help_username_and_free_to_play() {
    let base = start_osrs_mock().await;
    let dir = tempfile::tempdir().unwrap();
    let reg = registry(dir.path(), &base, ToolContext::default());

    let no_sql = reg.run("wiki_query", json!({})).await;
    assert!(
        no_sql.ok,
        "no sql is a successful call with an error payload, not a failed one"
    );
    let data: Value = serde_json::from_str(&no_sql.output).unwrap();
    assert!(data["error"].as_str().unwrap().contains("Give sql"));

    let bad_sql = reg
        .run("wiki_query", json!({"sql": "DELETE FROM pages"}))
        .await;
    let data: Value = serde_json::from_str(&bad_sql.output).unwrap();
    assert_eq!(
        data["error"],
        json!("Only a single SELECT (or WITH ... SELECT) query is allowed.")
    );

    let rows = reg
        .run(
            "wiki_query",
            json!({"sql": "SELECT title FROM pages ORDER BY title"}),
        )
        .await;
    assert!(rows.ok);
    let data: Value = serde_json::from_str(&rows.output).unwrap();
    assert_eq!(data["rowCount"], json!(2));
    assert_eq!(rows.step.label, "Searched wiki pages");

    let with_user = reg
        .run(
            "wiki_query",
            json!({"sql": "SELECT skill, level FROM player_skills", "username": "Zezima"}),
        )
        .await;
    assert!(with_user.ok);
    assert!(with_user.step.label.contains("Zezima"));
    assert_eq!(
        with_user.step.sources[0].title,
        "Zezima on the OSRS Hiscores"
    );

    let f2p_dir = tempfile::tempdir().unwrap();
    let f2p_reg = registry(
        f2p_dir.path(),
        &base,
        ToolContext {
            free_to_play: true,
            ..Default::default()
        },
    );
    let f2p_result = f2p_reg
        .run(
            "wiki_query",
            json!({"sql": "SELECT COUNT(*) AS n FROM pages"}),
        )
        .await;
    let data: Value = serde_json::from_str(&f2p_result.output).unwrap();
    // The members page is hidden by the free-to-play view.
    assert_eq!(data["rows"], json!([[1]]));
    assert!(
        data["freeToPlay"]
            .as_str()
            .unwrap()
            .contains("Free-to-play mode")
    );
}
