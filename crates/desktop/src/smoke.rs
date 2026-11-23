//! `osrs-planner-desktop --smoke`: checks a packaged build without opening a window (the port of
//! desktop/scripts/smoke.mjs). Runs the server the way the app does — in this process, with the
//! app's own data-folder setup, config.env and log — against a temporary folder, and checks:
//!
//! - first run: config.env is the embedded example, data/ and logs/ exist;
//! - the UI and the API are served, and saving a setting lands in the folder's data/;
//! - whether the user's `claude` is found (reported; `--require-claude` makes it a failure);
//! - saving App settings and restarting in-process: the new port is used, the old one is closed,
//!   and the last run's log is kept as backend.previous.log;
//! - quitting stops the server within 5 seconds.
//!
//! `--home DIR` runs it on an existing folder instead (an Electron install's, say), and leaves it
//! in place (its config.env is restored afterwards); the API then also reports how many chats
//! and plans it found there.

use crate::backend::{Backend, STOP_TIMEOUT};
use crate::logging::{self, LogFile};
use crate::{home, settings};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn run(args: &[String], env: HashMap<String, String>) -> i32 {
    match smoke(args, env) {
        Ok(()) => {
            println!("smoke test passed");
            0
        }
        Err(err) => {
            println!("FAILED: {err}");
            1
        }
    }
}

fn arg_value<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

/// A port in 4300..4400 (not 4190, fetch's "bad port", as the old smoke test noted).
pub fn random_port() -> u16 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    4300 + (nanos % 99) as u16
}

/// A new, empty folder under the system temp folder.
pub fn temp_home() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("osrs-planner-smoke-{}-{nanos}", std::process::id()))
}

/// The environment for a run on `home`: the app's own, without what would point it elsewhere
/// or override config.env's port.
pub fn smoke_env(mut env: HashMap<String, String>) -> HashMap<String, String> {
    for key in ["OSRS_PLANNER_HOME", "PORT", "HOST", "DATA_DIR"] {
        env.remove(key);
    }
    env
}

fn set_port(home: &Path, port: u16) -> Result<(), String> {
    let values = HashMap::from([("PORT".to_string(), port.to_string())]);
    settings::write(&home::config_file(home), &values)
        .map_err(|e| format!("couldn't write config.env: {e}"))
}

fn check(ok: bool, what: impl Into<String>) -> Result<(), String> {
    if ok { Ok(()) } else { Err(what.into()) }
}

fn smoke(args: &[String], env: HashMap<String, String>) -> Result<(), String> {
    let given = arg_value(args, "--home").map(PathBuf::from);
    let require_claude = args.iter().any(|a| a == "--require-claude");
    let home = given.clone().unwrap_or_else(temp_home);
    println!(
        "binary: {}",
        std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    );
    println!("data folder: {}", home.display());
    println!(
        "the app's data folder on this machine would be: {}",
        home::electron_user_data(&env).display()
    );

    let first_run = !home::config_file(&home).exists();
    home::ensure_home(&home).map_err(|e| format!("couldn't set up {}: {e}", home.display()))?;
    if first_run {
        let text = std::fs::read_to_string(home::config_file(&home)).unwrap_or_default();
        check(
            text == home::ENV_EXAMPLE,
            "config.env isn't the example on first run",
        )?;
    }
    for dir in ["data", "logs"] {
        check(home.join(dir).is_dir(), format!("{dir}/ wasn't made"))?;
    }

    // An existing folder's config.env is put back as it was afterwards.
    let original_config = given
        .as_ref()
        .and_then(|_| std::fs::read_to_string(home::config_file(&home)).ok());
    let port = random_port();
    set_port(&home, port)?;
    let log = LogFile::new(home::log_file(&home));
    logging::init(&log);
    let backend = Backend::new(home.clone(), smoke_env(env), log);

    let began = Instant::now();
    let url = backend
        .start()
        .map_err(|e| format!("the server didn't start: {e}"))?;
    println!(
        "server: {url} (listening after {} ms)",
        began.elapsed().as_millis()
    );
    check(
        url == format!("http://127.0.0.1:{port}"),
        format!("unexpected URL {url} (config.env's PORT is {port})"),
    )?;

    let client_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;

    client_rt.block_on(async {
        let page = client
            .get(format!("{url}/"))
            .send()
            .await
            .map_err(|e| format!("GET /: {e}"))?;
        let status = page.status();
        let body = page.text().await.unwrap_or_default();
        check(
            status == 200 && body.contains("<title>"),
            format!("the UI isn't served (GET / was {status})"),
        )?;
        let deep = client
            .get(format!("{url}/some/client/route"))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        check(
            deep.status() == 200,
            "client-side routes don't get index.html",
        )?;

        let providers: serde_json::Value = client
            .get(format!("{url}/api/providers"))
            .send()
            .await
            .map_err(|e| format!("GET /api/providers: {e}"))?
            .json()
            .await
            .map_err(|e| format!("/api/providers: {e}"))?;
        let list = providers["providers"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        println!(
            "providers: {}",
            list.iter()
                .map(|p| format!("{}={}", p["id"].as_str().unwrap_or("?"), p["ready"]))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let claude = list
            .iter()
            .find(|p| p["id"] == "claude-code")
            .ok_or("no claude-code provider")?;
        let ready = claude["ready"].as_bool().unwrap_or(false);
        println!(
            "claude: {} ({})",
            if ready { "found" } else { "not usable" },
            claude["detail"].as_str().unwrap_or("")
        );
        if require_claude && !ready {
            return Err("Claude Code wasn't found (--require-claude)".to_string());
        }

        let wiki = client
            .get(format!("{url}/api/wiki"))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        check(wiki.status() == 200, "/api/wiki failed")?;
        let wiki: serde_json::Value = wiki.json().await.map_err(|e| e.to_string())?;
        println!(
            "wiki copy: available={} needsDatabase={}",
            wiki["available"], wiki["needsDatabase"]
        );

        for path in ["chats", "plans"] {
            let res = client
                .get(format!("{url}/api/{path}"))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            check(res.status() == 200, format!("/api/{path} failed"))?;
            let json: serde_json::Value = res.json().await.map_err(|e| e.to_string())?;
            let count = json.as_array().map(Vec::len).or_else(|| {
                json.as_object()
                    .and_then(|o| o.values().find_map(|v| v.as_array().map(Vec::len)))
            });
            println!(
                "{path}: {}",
                count.map(|n| n.to_string()).unwrap_or_else(|| "?".into())
            );
        }

        // Saving a setting writes data/settings.json, which should land in the app's folder.
        let res = client
            .patch(format!("{url}/api/settings"))
            .json(&serde_json::json!({ "freeToPlay": false }))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        check(
            res.status() == 200,
            format!("PATCH /api/settings was {}", res.status()),
        )?;
        check(
            home.join("data").join("settings.json").is_file(),
            format!("settings weren't saved in {}", home.display()),
        )?;
        Ok::<(), String>(())
    })?;

    let log_text = std::fs::read_to_string(home::log_file(&home)).unwrap_or_default();
    check(
        log_text.contains(&format!("listening on http://127.0.0.1:{port}")),
        "logs/backend.log doesn't have the server's start",
    )?;

    // App settings → Save: config.env changes and the server restarts in this process.
    let new_port = if port == 4399 { 4300 } else { port + 1 };
    set_port(&home, new_port)?;
    let began = Instant::now();
    let new_url = backend
        .start()
        .map_err(|e| format!("the server didn't restart: {e}"))?;
    println!(
        "restarted on {new_url} in {} ms",
        began.elapsed().as_millis()
    );
    check(
        new_url.ends_with(&format!(":{new_port}")),
        "the restart didn't use the new PORT",
    )?;
    client_rt.block_on(async {
        let res = client
            .get(format!("{new_url}/api/wiki"))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        check(res.status() == 200, "the restarted server doesn't answer")?;
        check(
            client.get(format!("{url}/api/wiki")).send().await.is_err(),
            "the old server still answers",
        )
    })?;
    let previous =
        std::fs::read_to_string(home.join("logs").join("backend.previous.log")).unwrap_or_default();
    check(
        previous.contains(&format!("listening on http://127.0.0.1:{port}")),
        "backend.previous.log isn't the last run's log",
    )?;

    // Quitting.
    let took = backend.stop(STOP_TIMEOUT);
    println!("stopped in {} ms", took.as_millis());
    check(
        took <= STOP_TIMEOUT + Duration::from_millis(500),
        "stopping took longer than 5 s",
    )?;
    check(
        std::net::TcpStream::connect(("127.0.0.1", new_port)).is_err(),
        "the port is still open after stopping",
    )?;

    match original_config {
        Some(text) => std::fs::write(home::config_file(&home), text).map_err(|e| e.to_string())?,
        None => {
            let _ = std::fs::remove_dir_all(&home);
        }
    }
    Ok(())
}
