//! `osrs-planner-desktop --smoke-ui [--frame FILE]`: the window's half of the smoke test. Opens
//! the app as usual (on a temporary data folder unless OSRS_PLANNER_HOME is set), and:
//!
//! 1. waits for the planner's page and runs `ui_probe.js` in it: the page renders, WebGL is
//!    there, and with a local wiki copy the wiki map's 3D view draws (`--frame` saves a frame);
//! 2. opens App settings, checks it loaded config.env through the app's commands, changes the
//!    port and presses Save, then checks the server restarted on the new port, the main window
//!    followed it and the settings window closed;
//!
//! prints what it found, puts config.env back, and quits through the app's normal quit path.
//! Needs a display (xvfb-run on a headless Linux machine).

use crate::backend::Backend;
use crate::home;
use crate::window::{self, MAIN, SETTINGS};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, WebviewWindow};

const PROBE: &str = include_str!("ui_probe.js");
const TIMEOUT: Duration = Duration::from_secs(150);

/// Evaluates `js` (an expression giving a JSON string) and parses what it gives.
fn eval_json(window: &WebviewWindow, js: &str) -> Option<Value> {
    let (tx, rx) = mpsc::channel();
    window
        .eval_with_callback(js, move |raw| {
            let _ = tx.send(raw);
        })
        .ok()?;
    let raw = rx.recv_timeout(Duration::from_secs(5)).ok()?;
    // The callback gets the result as JSON: here, the JSON of the string the page made.
    let inner: String = serde_json::from_str(&raw).ok()?;
    serde_json::from_str(&inner).ok()
}

/// Polls `check` every half second until it gives something or `limit` passes.
fn wait_for<T>(limit: Duration, mut check: impl FnMut() -> Option<T>) -> Option<T> {
    let began = Instant::now();
    while began.elapsed() < limit {
        if let Some(v) = check() {
            return Some(v);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    None
}

fn page_checks(app: &AppHandle, backend: &Backend, frame: &Option<PathBuf>) -> Result<(), String> {
    let result = wait_for(TIMEOUT, || {
        let window = app.get_webview_window(MAIN)?;
        let base = backend.url()?;
        if !window.url().is_ok_and(|u| u.as_str().starts_with(&base)) {
            return None;
        }
        let _ = window.eval(PROBE);
        eval_json(&window, "JSON.stringify(window.__smoke ?? null)").filter(|v| v["done"] == true)
    });
    let Some(mut value) = result else {
        return Err(format!("the page checks didn't finish within {TIMEOUT:?}"));
    };
    let frame_data = value["frame"].as_str().map(str::to_string);
    if let Some(obj) = value.as_object_mut() {
        obj.remove("frame");
    }
    println!(
        "window: {}",
        serde_json::to_string_pretty(&value).unwrap_or_default()
    );
    if let (Some(path), Some(data)) = (frame, frame_data)
        && let Some(b64) = data.strip_prefix("data:image/png;base64,")
    {
        use base64::Engine;
        match base64::engine::general_purpose::STANDARD.decode(b64) {
            Ok(bytes) => {
                let _ = std::fs::write(path, bytes);
                println!("3D frame saved to {}", path.display());
            }
            Err(err) => println!("couldn't decode the 3D frame: {err}"),
        }
    }
    let webgl = value["webgl"] == true;
    let rendered = value["rendered"] == true;
    let wiki = value["wikiAvailable"] == true;
    let three_d = !wiki
        || (value["canvas3d"] == true
            && value["draws"].as_u64().unwrap_or(0) > 0
            && value["framePixelsDrawn"].as_u64().unwrap_or(0) > 0);
    if !wiki {
        println!("(no local wiki copy in this data folder, so the 3D map wasn't tried)");
    }
    if rendered && webgl && three_d {
        Ok(())
    } else {
        Err(format!(
            "page rendered={rendered}, WebGL={webgl}, 3D map drawing={three_d}"
        ))
    }
}

fn settings_checks(app: &AppHandle, backend: &Backend) -> Result<(), String> {
    let old_url = backend.url().ok_or("the server isn't running")?;
    window::open_settings(app);
    let loaded = wait_for(Duration::from_secs(20), || {
        let w = app.get_webview_window(SETTINGS)?;
        eval_json(
            &w,
            "JSON.stringify({ file: document.getElementById('file')?.textContent || '', port: document.getElementById('PORT')?.value, provider: document.getElementById('DEFAULT_PROVIDER')?.value, tauri: !!window.__TAURI__ })",
        )
        .filter(|v| v["file"].as_str().is_some_and(|f| !f.is_empty()))
    })
    .ok_or("App settings didn't load config.env")?;
    println!("App settings loaded: {loaded}");
    let config = backend.config_file();
    if loaded["file"].as_str() != Some(config.display().to_string().as_str()) {
        return Err(format!(
            "App settings shows {} rather than {}",
            loaded["file"],
            config.display()
        ));
    }
    let old_port: u16 = loaded["port"]
        .as_str()
        .and_then(|p| p.parse().ok())
        .ok_or("no PORT in the form")?;
    let new_port = if old_port >= 4399 { 4300 } else { old_port + 1 };

    let settings = app
        .get_webview_window(SETTINGS)
        .ok_or("App settings closed")?;
    let began = Instant::now();
    settings
        .eval(format!(
            "document.getElementById('PORT').value = '{new_port}'; document.getElementById('form').requestSubmit();"
        ))
        .map_err(|e| e.to_string())?;
    let new_url = format!("http://127.0.0.1:{new_port}");
    wait_for(Duration::from_secs(30), || {
        let main = app.get_webview_window(MAIN)?;
        let on_new = main.url().ok()?.as_str().starts_with(&new_url);
        (backend.url().as_deref() == Some(new_url.as_str())
            && on_new
            && app.get_webview_window(SETTINGS).is_none())
        .then_some(())
    })
    .ok_or_else(|| {
        format!(
            "after Save: server at {:?}, settings window open: {}",
            backend.url(),
            app.get_webview_window(SETTINGS).is_some()
        )
    })?;
    println!(
        "App settings saved: the server moved from {old_url} to {new_url} and the window followed, in {} ms; the settings window closed",
        began.elapsed().as_millis()
    );
    let saved = crate::settings::read(&config);
    if saved.get("PORT").map(String::as_str) != Some(new_port.to_string().as_str()) {
        return Err("config.env doesn't have the new PORT".into());
    }
    if std::net::TcpStream::connect(("127.0.0.1", old_port)).is_ok() {
        return Err(format!("the old port {old_port} still answers"));
    }
    Ok(())
}

pub fn start(app: AppHandle, frame: Option<PathBuf>, original_config: Option<String>) {
    std::thread::spawn(move || {
        let backend = app.state::<Arc<Backend>>().inner().clone();
        let outcome =
            page_checks(&app, &backend, &frame).and_then(|()| settings_checks(&app, &backend));
        if let Some(text) = original_config {
            let _ = std::fs::write(home::config_file(backend.home()), text);
        }
        let code = match outcome {
            Ok(()) => {
                println!("window checks passed");
                0
            }
            Err(err) => {
                println!("FAILED: {err}");
                1
            }
        };
        app.exit(code);
    });
}
