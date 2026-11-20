//! `osrs-planner-desktop --smoke-ui [--frame FILE]`: the window's half of the smoke test. Opens
//! the app as usual (on a temporary data folder unless OSRS_PLANNER_HOME is set), waits for the
//! planner's page, runs `ui_probe.js` in it — the page renders, WebGL is there, and with a local
//! wiki copy the wiki map's 3D view draws — prints what it found, then quits through the app's
//! normal quit path. Needs a display (xvfb-run on a headless Linux machine).

use crate::backend::Backend;
use crate::window::MAIN;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

const PROBE: &str = include_str!("ui_probe.js");
const TIMEOUT: Duration = Duration::from_secs(150);

fn parse(raw: &str) -> Option<serde_json::Value> {
    // The callback gets the result as JSON: here, the JSON of the string JSON.stringify made.
    let inner: String = serde_json::from_str(raw).ok()?;
    serde_json::from_str(&inner).ok()
}

pub fn start(app: AppHandle, frame: Option<PathBuf>) {
    std::thread::spawn(move || {
        let began = Instant::now();
        let backend = app.state::<Arc<Backend>>().inner().clone();
        let mut result = None;
        while began.elapsed() < TIMEOUT {
            std::thread::sleep(Duration::from_secs(1));
            let (Some(window), Some(base)) = (app.get_webview_window(MAIN), backend.url()) else {
                continue;
            };
            if !window.url().is_ok_and(|u| u.as_str().starts_with(&base)) {
                continue;
            }
            let _ = window.eval(PROBE);
            let (tx, rx) = mpsc::channel();
            let _ =
                window.eval_with_callback("JSON.stringify(window.__smoke ?? null)", move |raw| {
                    let _ = tx.send(raw);
                });
            if let Ok(raw) = rx.recv_timeout(Duration::from_secs(5))
                && let Some(value) = parse(&raw)
                && value["done"] == true
            {
                result = Some(value);
                break;
            }
        }

        let code = match result {
            None => {
                println!("FAILED: the window's checks didn't finish within {TIMEOUT:?}");
                1
            }
            Some(mut value) => {
                let frame_data = value["frame"].as_str().map(str::to_string);
                if let Some(obj) = value.as_object_mut() {
                    obj.remove("frame");
                }
                println!(
                    "window: {}",
                    serde_json::to_string_pretty(&value).unwrap_or_default()
                );
                if let (Some(path), Some(data)) = (&frame, frame_data)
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
                let three_d = value["wikiAvailable"] != true
                    || (value["canvas3d"] == true
                        && value["draws"].as_u64().unwrap_or(0) > 0
                        && value["framePixelsDrawn"].as_u64().unwrap_or(0) > 0);
                if value["wikiAvailable"] != true {
                    println!(
                        "(no local wiki copy in this data folder, so the 3D map wasn't tried)"
                    );
                }
                if rendered && webgl && three_d {
                    println!("window checks passed");
                    0
                } else {
                    println!(
                        "FAILED: page rendered={rendered}, WebGL={webgl}, 3D map drawing={three_d}"
                    );
                    1
                }
            }
        };
        app.exit(code);
    });
}
