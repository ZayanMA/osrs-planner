//! Runs every case in `parity/tools/cases.json` through the Rust tool registry, against a fresh
//! copy of the parity fixture and the mock server standing in for the Hiscores/WikiSync/prices/
//! wiki APIs — the Rust half of the tool-output parity check (issue #86); `parity/tools/run-ts.ts`
//! is the other half, and `npm run parity:tools` (`parity/tools/compare.ts`) diffs their output.
//!
//! Wiring mirrors `crates/server/src/chat.rs`'s `ChatHooks::standard`: one `OsrsContext` and one
//! `LocalWiki`/`StateContext` over the fixture's data dir, and a fresh `ToolRegistry` per case
//! bound to that case's own `ToolContext` (`tools.ts` rebuilds `ToolContext` per call too, so this
//! isn't a shortcut — ids and chat/plan state all live in the data dir, not the registry).
//!
//! Env vars (set by `npm run parity:tools`, which builds the fixture and starts the mock server
//! before running this): `DATA_DIR`, `HISCORES_BASE_URL`, `WIKISYNC_BASE_URL`, `PRICES_BASE_URL`,
//! `WIKI_BASE_URL`.
//!
//! Output: one JSON line per case to stdout, `{ case, name, args, ok, output, step }` — the same
//! shape `run-ts.ts` prints, `args` being what was actually sent after `$name` substitution (see
//! below).
//!
//! Run via `cargo run -p planner-agent --example tool_cases`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use planner_agent::tool_api::ToolRunner;
use planner_agent::tools::{ToolContext, ToolRegistry};
use planner_core::config::Config;
use planner_osrs::OsrsContext;
use planner_state::StateContext;
use planner_wiki::LocalWiki;
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Deserialize, Default)]
struct CaseContext {
    #[serde(default)]
    username: Option<String>,
    #[serde(default, rename = "chatId")]
    chat_id: Option<String>,
    #[serde(default, rename = "freeToPlay")]
    free_to_play: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct Case {
    name: String,
    args: Value,
    #[serde(default)]
    context: CaseContext,
    #[serde(default)]
    capture: Option<String>,
}

/// Recursively replaces any string exactly `"$name"` with `vars[name]`, mirroring `run-ts.ts`'s
/// `substitute()` (a case can only know another case's generated id, such as a new plan's, by
/// capturing it at run time — see the module doc).
fn substitute(value: &Value, vars: &HashMap<String, String>) -> Value {
    match value {
        Value::String(s) => match s.strip_prefix('$').and_then(|name| vars.get(name)) {
            Some(v) => Value::String(v.clone()),
            None => value.clone(),
        },
        Value::Array(items) => Value::Array(items.iter().map(|v| substitute(v, vars)).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), substitute(v, vars)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

fn cases_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../parity/tools/cases.json")
}

#[tokio::main]
async fn main() {
    let data_dir = PathBuf::from(std::env::var("DATA_DIR").expect("DATA_DIR must be set"));
    let mut cfg = Config::for_tests(&data_dir);
    cfg.external_apis.hiscores_base_url =
        std::env::var("HISCORES_BASE_URL").expect("HISCORES_BASE_URL must be set");
    cfg.external_apis.wiki_sync_base_url =
        std::env::var("WIKISYNC_BASE_URL").expect("WIKISYNC_BASE_URL must be set");
    cfg.external_apis.prices_base_url =
        std::env::var("PRICES_BASE_URL").expect("PRICES_BASE_URL must be set");
    cfg.external_apis.wiki_base_url =
        std::env::var("WIKI_BASE_URL").expect("WIKI_BASE_URL must be set");

    let osrs = Arc::new(OsrsContext::new(&cfg));
    let wiki_dir = cfg.data_dir.join("wiki");
    let wiki_db_path = planner_wiki::db_path(&wiki_dir);
    let local_wiki = Arc::new(LocalWiki::new(wiki_dir, wiki_db_path.clone()));
    let state = Arc::new(StateContext::new(cfg.data_dir.clone(), osrs.clone()));

    let raw = std::fs::read_to_string(cases_path()).expect("reading parity/tools/cases.json");
    let cases: Vec<Case> = serde_json::from_str(&raw).expect("parsing cases.json");

    let mut vars: HashMap<String, String> = HashMap::new();
    for (i, case) in cases.iter().enumerate() {
        // See run-ts.ts's matching sleep: without it, two writes this close together can tie on
        // createdAt/updatedAt, and each backend (its own clock, its own random ids) would then
        // break the tie differently.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let args = substitute(&case.args, &vars);
        let context = ToolContext {
            username: case.context.username.clone(),
            chat_id: case.context.chat_id.clone(),
            free_to_play: case.context.free_to_play.unwrap_or(false),
        };
        let registry = ToolRegistry::new(
            osrs.clone(),
            local_wiki.clone(),
            wiki_db_path.clone(),
            cfg.external_apis.hiscores_base_url.clone(),
            cfg.external_apis.wiki_base_url.clone(),
            state.clone(),
            context,
        )
        .expect("every tool's description is under the Claude Code cutoff");

        let result = registry.run(&case.name, args.clone()).await;
        if let Some(name) = &case.capture
            && let Ok(data) = serde_json::from_str::<Value>(&result.output)
            && let Some(id) = data.get("id").and_then(Value::as_str)
        {
            vars.insert(name.clone(), id.to_string());
        }

        let line = serde_json::json!({
            "case": i,
            "name": case.name,
            "args": args,
            "ok": result.ok,
            "output": result.output,
            "step": result.step,
        });
        println!("{line}");
    }
}
