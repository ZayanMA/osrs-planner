//! The main window, the App settings window, and starting the server behind them (the port of
//! main.cjs's `launch`, `showLoading`, `createWindow` and `openSettings`).

use crate::backend::{Backend, STOP_TIMEOUT};
use crate::{home, settings};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tauri::webview::NewWindowResponse;
use tauri::window::Color;
use tauri::{AppHandle, Manager, Theme, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_dialog::{
    DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
};
use tauri_plugin_opener::OpenerExt;

pub const MAIN: &str = "main";
pub const SETTINGS: &str = "settings";
const TITLE: &str = "OSRS Planner";

/// The app's own page background (frontend/src/styles/tokens.css), so windows don't flash
/// another colour before the page paints.
fn background(theme: Theme) -> Color {
    match theme {
        Theme::Dark => Color(0x11, 0x11, 0x13, 0xff),
        _ => Color(0xf6, 0xf6, 0xf4, 0xff),
    }
}

fn backend(app: &AppHandle) -> Arc<Backend> {
    app.state::<Arc<Backend>>().inner().clone()
}

/// The page shown while the server starts (ui/index.html), at the URL the app's own files are
/// served from on this OS.
fn loading_url() -> Url {
    let url = if cfg!(windows) {
        "http://tauri.localhost/index.html"
    } else {
        "tauri://localhost/index.html"
    };
    url.parse().expect("valid URL")
}

/// The app's own pages (the loading page and App settings).
fn is_app_page(url: &Url) -> bool {
    url.scheme() == "tauri" || url.host_str() == Some("tauri.localhost")
}

/// Turns a click on a `target="_blank"` web link into a plain navigation, which `on_navigation`
/// sends to the user's browser, rather than leaving it to the webview's new-window path (which
/// WebKitGTK's popup blocker can drop before `on_new_window` hears of it).
const BLANK_LINKS: &str = r#"document.addEventListener("click", (e) => {
  const a = e.target instanceof Element ? e.target.closest("a[href]") : null;
  if (!a || e.defaultPrevented || e.button !== 0 || a.target !== "_blank" || !/^(https?|mailto):/.test(a.href)) return;
  e.preventDefault();
  location.href = a.href;
});"#;

/// Opens a link in the user's browser (only web and mail links).
pub fn open_external(app: &AppHandle, url: &str) {
    if (url.starts_with("http:") || url.starts_with("https:") || url.starts_with("mailto:"))
        && let Err(err) = app.opener().open_url(url, None::<&str>)
    {
        tracing::warn!("Couldn't open {url}: {err}");
    }
}

pub fn open_path(app: &AppHandle, path: &std::path::Path) {
    if let Err(err) = app.opener().open_path(path.to_string_lossy(), None::<&str>) {
        tracing::warn!("Couldn't open {}: {err}", path.display());
    }
}

fn create_main(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let nav_backend = backend(app);
    let nav_app = app.clone();
    let new_window_app = app.clone();
    let mut builder = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App("index.html".into()))
        .title(TITLE)
        .inner_size(1400.0, 900.0)
        .min_inner_size(800.0, 500.0)
        .visible(false)
        .initialization_script(BLANK_LINKS)
        // Links to the wiki and elsewhere open in the normal browser, not in the app.
        .on_navigation(move |url| {
            let ours = nav_backend
                .url()
                .is_some_and(|base| url.as_str().starts_with(&base));
            if ours || is_app_page(url) || matches!(url.scheme(), "about" | "data" | "blob") {
                return true;
            }
            open_external(&nav_app, url.as_str());
            false
        })
        .on_new_window(move |url, _features| {
            open_external(&new_window_app, url.as_str());
            NewWindowResponse::Deny
        });
    if let Some(dir) = home::window_data_dir(backend(app).home()) {
        builder = builder.data_directory(dir);
    }
    let window = builder.build()?;
    // The theme is known once the window exists; it's still hidden, so set the background first.
    let theme = window.theme().unwrap_or(Theme::Light);
    let _ = window.set_background_color(Some(background(theme)));
    window.show()?;
    let _ = window.set_focus();
    Ok(window)
}

fn main_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(MAIN)
}

fn show_loading(app: &AppHandle) {
    let window = match main_window(app) {
        Some(window) => window,
        None => match create_main(app) {
            Ok(window) => window,
            Err(err) => {
                tracing::error!("Couldn't open the window: {err}");
                return;
            }
        },
    };
    if !window
        .url()
        .is_ok_and(|u| u.as_str() == loading_url().as_str())
    {
        let _ = window.navigate(loading_url());
    }
}

/// Starts (or restarts) the server and shows it in the main window; if it can't start, says why.
pub fn launch(app: AppHandle) {
    std::thread::spawn(move || {
        show_loading(&app);
        match backend(&app).start() {
            Ok(url) => {
                if let Some(window) = main_window(&app)
                    && let Ok(url) = url.parse()
                {
                    let _ = window.navigate(url);
                }
            }
            Err(message) => start_failed(&app, &message),
        }
    });
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

fn start_failed(app: &AppHandle, message: &str) {
    let log = backend(app).log_file().display().to_string();
    let mut dialog = app
        .dialog()
        .message(format!(
            "The planner's server couldn't start.\n\n{}\n\nIf another program uses the port, change it in App settings.\nFull log: {log}",
            last_lines(message, 15)
        ))
        .title(TITLE)
        .kind(MessageDialogKind::Error)
        .buttons(MessageDialogButtons::YesNoCancelCustom(
            "App settings".into(),
            "Retry".into(),
            "Quit".into(),
        ));
    if let Some(window) = main_window(app) {
        dialog = dialog.parent(&window);
    }
    match dialog.blocking_show_with_result() {
        MessageDialogResult::Yes => open_settings(app),
        MessageDialogResult::Custom(label) if label == "App settings" => open_settings(app),
        MessageDialogResult::No => launch(app.clone()),
        MessageDialogResult::Custom(label) if label == "Retry" => launch(app.clone()),
        _ => app.exit(0),
    }
}

/// Watches for the server stopping by itself, and offers to restart it (main.cjs's `backendDied`).
pub fn watch(app: AppHandle) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let backend = backend(&app);
            if !backend.died() {
                continue;
            }
            let mut dialog = app
                .dialog()
                .message(format!(
                    "The planner's server stopped unexpectedly.\n\n{}\n\n(full log in {})",
                    backend.log_tail(),
                    backend.log_file().display()
                ))
                .title(TITLE)
                .kind(MessageDialogKind::Error)
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "Restart".into(),
                    "Quit".into(),
                ));
            if let Some(window) = main_window(&app) {
                dialog = dialog.parent(&window);
            }
            match dialog.blocking_show_with_result() {
                MessageDialogResult::Ok => launch(app.clone()),
                MessageDialogResult::Custom(label) if label == "Restart" => launch(app.clone()),
                _ => app.exit(0),
            }
        }
    });
}

pub fn open_settings(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(SETTINGS) {
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }
    let nav_app = app.clone();
    let mut builder =
        WebviewWindowBuilder::new(app, SETTINGS, WebviewUrl::App("settings.html".into()))
            .title("App settings")
            .inner_size(620.0, 820.0)
            .visible(false)
            .on_navigation(move |url| {
                if is_app_page(url) {
                    return true;
                }
                open_external(&nav_app, url.as_str());
                false
            });
    let main = main_window(app);
    if let Some(main) = &main {
        builder = match builder.parent(main) {
            Ok(b) => b,
            Err(err) => {
                tracing::warn!("Couldn't attach App settings to the main window: {err}");
                return;
            }
        };
    }
    if let Some(dir) = home::window_data_dir(backend(app).home()) {
        builder = builder.data_directory(dir);
    }
    match builder.build() {
        Ok(window) => {
            // The menu bar is the main window's; App settings doesn't need one (macOS has one
            // menu bar for the app anyway).
            #[cfg(not(target_os = "macos"))]
            let _ = window.remove_menu();
            let theme = window.theme().unwrap_or(Theme::Light);
            let _ = window.set_background_color(Some(background(theme)));
            let _ = window.show();
            let _ = window.set_focus();
        }
        Err(err) => tracing::error!("Couldn't open App settings: {err}"),
    }
}

// The App settings window's commands (settings.js). Only that window may use them.

fn only_settings(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == SETTINGS {
        Ok(())
    } else {
        Err("Not available here.".into())
    }
}

#[derive(serde::Serialize)]
pub struct Loaded {
    values: HashMap<String, String>,
    file: String,
}

#[tauri::command]
pub fn settings_load(window: WebviewWindow, app: AppHandle) -> Result<Loaded, String> {
    only_settings(&window)?;
    let file = backend(&app).config_file();
    Ok(Loaded {
        values: settings::read(&file),
        file: file.display().to_string(),
    })
}

#[tauri::command]
pub fn settings_save(
    window: WebviewWindow,
    app: AppHandle,
    values: HashMap<String, String>,
) -> Result<(), String> {
    only_settings(&window)?;
    let file = backend(&app).config_file();
    settings::write(&file, &values)
        .map_err(|e| format!("Couldn't save {}: {e}", file.display()))?;
    // The server reads its settings when it starts, so restart it to apply them.
    launch(app);
    Ok(())
}

#[tauri::command]
pub async fn settings_browse(
    window: WebviewWindow,
    app: AppHandle,
    kind: String,
) -> Result<Option<String>, String> {
    only_settings(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let dialog = app.dialog().file().set_parent(&window);
        let picked = if kind == "claude" {
            dialog.set_title("Claude Code program").blocking_pick_file()
        } else {
            dialog.set_title("RuneLite folder").blocking_pick_folder()
        };
        picked.map(|p| p.to_string())
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_open_file(window: WebviewWindow, app: AppHandle) -> Result<(), String> {
    only_settings(&window)?;
    open_path(&app, &backend(&app).config_file());
    Ok(())
}

#[tauri::command]
pub fn settings_close(window: WebviewWindow) -> Result<(), String> {
    only_settings(&window)?;
    window.close().map_err(|e| e.to_string())
}

/// Stops the server when the app quits, waiting at most [`STOP_TIMEOUT`].
pub fn on_exit(app: &AppHandle) {
    backend(app).stop(STOP_TIMEOUT);
}
