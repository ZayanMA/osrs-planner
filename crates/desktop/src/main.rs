//! OSRS Planner's desktop app (Tauri 2), replacing the Electron one in desktop/: runs the
//! planner's server in this process on its own tokio runtime, and shows the UI it serves in a
//! window using the system's webview.
//!
//! Settings and data live in the per-user folder Electron used (see `home`), so installing this
//! over the Electron app keeps them.
//!
//! `--smoke` checks a build without a window (see `smoke`); `--smoke-ui` checks the window
//! (see `ui_probe`).

// No console window on Windows for the packaged app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod home;
mod logging;
mod menu;
mod settings;
mod smoke;
mod ui_probe;
mod window;

use backend::Backend;
use logging::LogFile;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{Manager, RunEvent};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let env: HashMap<String, String> = std::env::vars().collect();

    if args.iter().any(|a| a == "--smoke") {
        std::process::exit(smoke::run(&args, env));
    }

    let probe = args.iter().any(|a| a == "--smoke-ui");
    let mut original_config = None;
    let (home, env) = if probe {
        // The window check runs on its own folder (OSRS_PLANNER_HOME, e.g. one with a wiki copy,
        // or a new temporary one) and port, so it never touches the real install. The port goes
        // in config.env, as App settings would put it, and the file is put back afterwards.
        let home = match env.get("OSRS_PLANNER_HOME").filter(|v| !v.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => smoke::temp_home(),
        };
        if let Err(err) = home::ensure_home(&home) {
            eprintln!("Couldn't set up {}: {err}", home.display());
            std::process::exit(1);
        }
        original_config = std::fs::read_to_string(home::config_file(&home)).ok();
        let port = smoke::random_port().to_string();
        if let Err(err) = settings::write(
            &home::config_file(&home),
            &HashMap::from([("PORT".to_string(), port)]),
        ) {
            eprintln!("Couldn't write config.env: {err}");
            std::process::exit(1);
        }
        (home, smoke::smoke_env(env))
    } else {
        (home::app_home(&env), env)
    };
    let frame = args
        .iter()
        .position(|a| a == "--frame")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from);

    let log = LogFile::new(home::log_file(&home));
    logging::init(&log);
    let backend = Arc::new(Backend::new(home, env, log));

    let mut builder = tauri::Builder::default();
    if !probe {
        // Must be the first plugin. A second launch focuses this one's window and exits.
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window(window::MAIN) {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }));
    }
    // Only macOS gets a menu bar: there it's the system one at the top of the screen, and what
    // makes Cmd+C/V and Cmd+Q work. On Windows and Linux it would sit inside the window above the
    // planner's own UI, so its actions are in the planner's Settings dialog instead (#100).
    if cfg!(target_os = "macos") {
        builder = builder.menu(menu::build).on_menu_event(menu::handle);
    }
    let actions_backend = backend.clone();
    let app = builder
        // Its click script would send target="_blank" links to the plugin over IPC, which the
        // planner's page (served by the backend, with no capabilities) isn't allowed to call, so
        // they did nothing. Without it they reach window.rs's on_new_window, which opens them.
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .manage(backend)
        .invoke_handler(tauri::generate_handler![
            window::settings_load,
            window::settings_save,
            window::settings_browse,
            window::settings_open_file,
            window::settings_close,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            actions_backend.set_desktop(Arc::new(menu::Actions(handle.clone())));
            window::launch(handle.clone());
            window::watch(handle.clone());
            if probe {
                ui_probe::start(handle, frame.clone(), original_config.clone());
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building the app");

    app.run(|app, event| {
        // The server goes with the app: quitting (from the menu, or by closing the last window,
        // on macOS too) stops it, waiting at most 5 seconds.
        if let RunEvent::Exit = event {
            window::on_exit(app);
        }
    });
}
