//! Parity test for issue #85: the `Player` JSON this crate's `get_player` builds must be
//! byte-for-byte identical (as JSON values) to what `backend/src/osrs/player.ts`'s `getPlayer`
//! builds from the *same* recorded responses.
//!
//! Reuses the parity harness's already-recorded fixtures (`parity/fixtures/recorded/`) instead
//! of recording new ones: real Hiscores and WikiSync responses for the wiki's own public example
//! account, "Lynx Titan" (WikiSync's is the "never synced" 400/NO_USER_DATA case, since that
//! account has never used the plugin). Both backends are pointed at a local mock server replaying
//! those exact bytes, so the comparison never touches the network.
//!
//! This repo's own `backend/` was deleted once the Rust port replaced it (#95), so the TS side
//! needs a separate checkout of a commit that still has it — `TS_BACKEND_DIR` (default: a sibling
//! `../ts-backend`, the path `git worktree add ../ts-backend main` creates from the repo root),
//! with `backend/node_modules` installed there. Skips itself with a message if that `tsx` isn't
//! found, rather than failing a checkout that hasn't set one up.

use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(serde::Deserialize)]
struct Recorded {
    status: u16,
    headers: std::collections::HashMap<String, String>,
    body: String,
}

fn repo_root() -> PathBuf {
    // crates/osrs -> repo root.
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn load_recorded(name: &str) -> Recorded {
    let path = repo_root()
        .join("parity/fixtures/recorded")
        .join(format!("{name}.json"));
    let body = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    serde_json::from_str(&body).unwrap()
}

fn response_from(recorded: &Recorded) -> ResponseTemplate {
    let mut template = ResponseTemplate::new(recorded.status).set_body_raw(
        recorded.body.clone(),
        recorded
            .headers
            .get("content-type")
            .map(String::as_str)
            .unwrap_or("application/json"),
    );
    for (k, v) in &recorded.headers {
        if k.to_lowercase() != "content-type" {
            template = template.insert_header(k.as_str(), v.as_str());
        }
    }
    template
}

/// Runs `getPlayer` on the TS side via `tsx`, pointed at the same mock server, and returns the
/// JSON it printed. `None` if no `backend/node_modules` is found under `TS_BACKEND_DIR`.
fn ts_get_player(mock_base: &str, runelite_dir: &std::path::Path, username: &str) -> Option<Value> {
    let root = repo_root();
    let ts_backend_dir = std::env::var("TS_BACKEND_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| root.join("../ts-backend"));
    let tsx = ts_backend_dir.join("backend/node_modules/.bin/tsx");
    if !tsx.exists() {
        eprintln!(
            "skipping TS-side comparison: {} not found (see this file's doc comment for TS_BACKEND_DIR)",
            tsx.display()
        );
        return None;
    }

    let script = root.join("target/tmp-parity-get-player.mjs");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    let player_ts = ts_backend_dir.join("backend/src/osrs/player.js");
    std::fs::write(
        &script,
        format!(
            r#"
import {{ getPlayer }} from "file://{}";
const player = await getPlayer(process.argv[2]);
process.stdout.write(JSON.stringify(player));
"#,
            player_ts.display()
        ),
    )
    .unwrap();

    let output = Command::new(&tsx)
        .arg(&script)
        .arg(username)
        .current_dir(&root)
        .env("HISCORES_BASE_URL", mock_base)
        .env("WIKISYNC_BASE_URL", mock_base)
        .env("PRICES_BASE_URL", mock_base)
        .env("WIKI_BASE_URL", mock_base)
        .env("RUNELITE_DIR", runelite_dir)
        .env("DATA_DIR", runelite_dir)
        .output()
        .expect("spawning tsx");
    if !output.status.success() {
        panic!(
            "tsx getPlayer failed: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Some(serde_json::from_slice(&output.stdout).expect("TS side printed valid JSON"))
}

#[tokio::test]
async fn get_player_matches_ts_backend_on_recorded_lynx_titan_data() {
    let hiscores = load_recorded("hiscores-lynx-titan");
    let wikisync = load_recorded("wikisync-lynx-titan");

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/m=hiscore_oldschool/index_lite.json"))
        .and(query_param("player", "Lynx Titan"))
        .respond_with(response_from(&hiscores))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path_regex(r"^/runelite/player/.*/STANDARD$"))
        .respond_with(response_from(&wikisync))
        .mount(&server)
        .await;

    let runelite_dir = tempfile::tempdir().unwrap();
    let mock_base = server.uri();

    let mut env = std::collections::HashMap::new();
    env.insert("HOST".to_string(), "127.0.0.1".to_string());
    let cfg = planner_core::config::resolve(
        &env,
        std::path::Path::new("/repo/backend"),
        std::path::Path::new("/home/test"),
        std::path::Path::new("/repo/backend"),
        None,
    );
    let cfg = planner_core::config::Config {
        runelite_dir: runelite_dir.path().to_path_buf(),
        external_apis: planner_core::config::ExternalApis {
            hiscores_base_url: mock_base.clone(),
            wiki_sync_base_url: mock_base.clone(),
            prices_base_url: mock_base.clone(),
            wiki_base_url: mock_base.clone(),
        },
        ..cfg
    };

    let ctx = planner_osrs::OsrsContext::new(&cfg);
    let player = ctx
        .get_player("Lynx Titan")
        .await
        .expect("get_player should succeed")
        .expect("Lynx Titan has hiscores data");
    let rust_json = serde_json::to_value(&player).unwrap();

    let Some(ts_json) = ts_get_player(&mock_base, runelite_dir.path(), "Lynx Titan") else {
        return;
    };

    assert_eq!(
        rust_json,
        ts_json,
        "Rust and TS getPlayer disagree.\nRust: {}\nTS:   {}",
        serde_json::to_string_pretty(&rust_json).unwrap(),
        serde_json::to_string_pretty(&ts_json).unwrap()
    );
}
