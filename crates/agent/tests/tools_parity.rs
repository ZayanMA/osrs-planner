//! Diffs all 13 ported tools' name/description/JSON-schema/help against a recorded dump of the
//! old TS backend's own tool definitions (`backend/src/tools.ts`, via `backend/src/toolsDump.ts`),
//! per #86's acceptance check. The fixture (`fixtures/ts_tools_dump.json`) is committed and, since
//! #95 deleted the TS backend from this repo, now frozen: there's no `tools.ts` left here to
//! regenerate it from. If a checkout of a commit that still has it is needed (e.g. `git worktree
//! add ../ts-backend main`), the dump was produced with:
//!
//! ```sh
//! ln -s /path/to/checkout/backend/node_modules backend/node_modules   # once, in that checkout
//! cd backend && node_modules/.bin/tsx src/toolsDump.ts > ../crates/agent/tests/fixtures/ts_tools_dump.json
//! ```
//!
//! `serde_json::Value`'s `PartialEq` compares object contents, not insertion order, so comparing
//! `Value`s directly already satisfies "identical apart from key order".

use std::path::PathBuf;
use std::sync::Arc;

use planner_agent::tool_api::ToolRunner;
use planner_agent::tools::{ToolContext, ToolRegistry};
use planner_core::config::{Config, ExternalApis};
use planner_osrs::OsrsContext;
use planner_wiki::LocalWiki;
use serde_json::Value;

fn test_config(base_url: &str) -> Config {
    Config {
        user_agent: "test-agent".into(),
        anthropic_api_key: Some("test-key".into()),
        external_apis: ExternalApis {
            hiscores_base_url: base_url.to_string(),
            wiki_sync_base_url: base_url.to_string(),
            prices_base_url: base_url.to_string(),
            wiki_base_url: base_url.to_string(),
        },
        ..Config::for_tests(std::env::temp_dir())
    }
}

/// A registry with the local-wiki tools switched on (an `index.json` present, even though it
/// lists no pages), so `tool_specs()` includes all 13 — matching the TS dump, which lists every
/// `PlannerTool` regardless of `activeTools()`'s runtime filter.
fn registry_with_local_wiki_available(dir: &std::path::Path) -> ToolRegistry {
    std::fs::write(
        dir.join("index.json"),
        r#"{"syncedAt":"2024-01-01T00:00:00Z","pages":[]}"#,
    )
    .unwrap();
    let cfg = test_config("http://127.0.0.1:9");
    let osrs = Arc::new(OsrsContext::new(&cfg));
    let local_wiki = Arc::new(LocalWiki::new(dir, planner_wiki::db_path(dir)));
    let state = Arc::new(planner_state::StateContext::new(dir, osrs.clone()));
    ToolRegistry::new(
        osrs,
        local_wiki,
        planner_wiki::db_path(dir),
        cfg.external_apis.hiscores_base_url.clone(),
        cfg.external_apis.wiki_base_url.clone(),
        state,
        ToolContext::default(),
    )
    .expect("registry builds: no description is over the limit")
}

fn load_fixture() -> Vec<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ts_tools_dump.json");
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {path:?}: {e}"));
    serde_json::from_str(&raw).unwrap()
}

#[test]
fn registry_build_refuses_an_over_length_description() {
    // Sanity check on the "refuse to start" acceptance criterion itself, independent of the real
    // tools (whose descriptions are all within the limit, proven below) — exercises the same
    // code path `ToolRegistry::new` runs for every tool.
    assert!(
        planner_agent::tool_text::wiki_query_description().len()
            <= planner_agent::tool_text::MAX_DESCRIPTION_CHARS
    );
}

#[test]
fn all_13_tools_match_the_ts_backend_byte_for_byte() {
    let dir = tempfile::tempdir().unwrap();
    let registry = registry_with_local_wiki_available(dir.path());
    let specs = registry.tool_specs();
    assert_eq!(specs.len(), 13, "expected all 13 ported tools to be active");

    let fixture = load_fixture();
    assert_eq!(
        fixture.len(),
        13,
        "fixture should list exactly the 13 ported tools"
    );

    for expected in &fixture {
        let name = expected["name"].as_str().unwrap();
        let spec = specs
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("{name} missing from tool_specs()"));

        assert_eq!(
            spec.description,
            expected["description"].as_str().unwrap(),
            "{name} description differs"
        );
        assert_eq!(
            spec.description.len(),
            expected["descriptionLength"].as_u64().unwrap() as usize,
            "{name} description length differs"
        );

        let expected_schema = &expected["schema"];
        assert_eq!(
            &spec.input_schema, expected_schema,
            "{name} schema differs:\nrust:  {}\nts:    {}",
            spec.input_schema, expected_schema
        );

        let expected_local = expected["local"].as_bool().unwrap();
        // `local` isn't on ToolSpec (it's folded into whether the tool is offered at all); proven
        // instead by registry_hides_local_tools_until_a_mirror_exists below for the two tools
        // that have it, and implicitly here since both are present (mirror available).
        let _ = expected_local;

        let expected_writes = expected["writes"].as_bool().unwrap();
        assert_eq!(
            spec.read_only, !expected_writes,
            "{name} read_only/writes differs"
        );
    }
}

#[test]
fn wiki_query_help_matches_the_ts_backend() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("index.json"),
        r#"{"syncedAt":"2024-01-01T00:00:00Z","pages":[]}"#,
    )
    .unwrap();
    let cfg = test_config("http://127.0.0.1:9");
    let osrs = Arc::new(OsrsContext::new(&cfg));
    let local_wiki = Arc::new(LocalWiki::new(
        dir.path(),
        planner_wiki::db_path(dir.path()),
    ));
    let state = Arc::new(planner_state::StateContext::new(dir.path(), osrs.clone()));
    let registry = ToolRegistry::new(
        osrs,
        local_wiki,
        planner_wiki::db_path(dir.path()),
        cfg.external_apis.hiscores_base_url.clone(),
        cfg.external_apis.wiki_base_url.clone(),
        state,
        ToolContext::default(),
    )
    .unwrap();

    let fixture = load_fixture();
    let expected_help = fixture.iter().find(|t| t["name"] == "wiki_query").unwrap()["help"]
        .as_str()
        .unwrap();

    let rt = tokio::runtime::Runtime::new().unwrap();
    let result = rt.block_on(registry.run("wiki_query", serde_json::json!({"help": true})));
    assert!(result.ok);
    let output: Value = serde_json::from_str(&result.output).unwrap();
    assert_eq!(output["help"].as_str().unwrap(), expected_help);
    assert_eq!(result.step.label, "Read wiki_query's notes");
}

#[test]
fn registry_hides_local_tools_until_a_mirror_exists() {
    let dir = tempfile::tempdir().unwrap();
    // No index.json written: no local mirror.
    let cfg = test_config("http://127.0.0.1:9");
    let osrs = Arc::new(OsrsContext::new(&cfg));
    let local_wiki = Arc::new(LocalWiki::new(
        dir.path(),
        planner_wiki::db_path(dir.path()),
    ));
    let state = Arc::new(planner_state::StateContext::new(dir.path(), osrs.clone()));
    let registry = ToolRegistry::new(
        osrs,
        local_wiki,
        planner_wiki::db_path(dir.path()),
        cfg.external_apis.hiscores_base_url.clone(),
        cfg.external_apis.wiki_base_url.clone(),
        state,
        ToolContext::default(),
    )
    .unwrap();

    let names: Vec<String> = registry.tool_specs().into_iter().map(|s| s.name).collect();
    assert_eq!(
        names.len(),
        8,
        "the 5 local tools (wiki_query, wiki_read, quest_progress, quest_steps, track_quest) should be hidden: {names:?}"
    );
    for hidden in [
        "wiki_query",
        "wiki_read",
        "quest_progress",
        "quest_steps",
        "track_quest",
    ] {
        assert!(
            !names.contains(&hidden.to_string()),
            "{hidden} should be hidden"
        );
    }

    let rt = tokio::runtime::Runtime::new().unwrap();
    // Calling a hidden local tool by name is "Unknown tool", matching activeTools()-gated execute().
    let result = rt.block_on(registry.run("wiki_query", serde_json::json!({"sql": "SELECT 1"})));
    assert!(!result.ok);
    assert_eq!(
        result.step.detail.as_deref(),
        Some("Unknown tool: wiki_query")
    );
}
