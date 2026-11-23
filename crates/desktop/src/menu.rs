//! The menu bar (main.cjs's `buildMenu`): the macOS app menu, Settings, Edit, View, Window and
//! Help, as Electron's standard roles gave them. Only macOS shows it, in the system menu bar;
//! Windows and Linux have none since #100, and its Settings items reach the app through
//! [`Actions`] from the planner's own Settings dialog instead.
//!
//! The non-macOS branches (File → Quit, and GTK's own undo/redo, minimize, maximize, close,
//! full-screen and quit items, since GTK has no built-in ones) are kept for if a platform's menu
//! bar comes back; zoom, reload and developer tools are the app's own everywhere.

use crate::backend::Backend;
use crate::window::{self, MAIN};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use tauri::menu::{
    AboutMetadata, Menu, MenuEvent, MenuItem, MenuItemKind, PredefinedMenuItem, Submenu,
};
use tauri::{AppHandle, Manager, Runtime, Wry};

const ZOOM_STEPS: [f64; 9] = [0.5, 0.67, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 2.0];
/// Index into ZOOM_STEPS (4 is 100%).
static ZOOM: AtomicU32 = AtomicU32::new(4);

fn item<R: Runtime>(
    app: &AppHandle<R>,
    id: &str,
    text: &str,
    accelerator: Option<&str>,
) -> tauri::Result<MenuItemKind<R>> {
    Ok(MenuItemKind::MenuItem(MenuItem::with_id(
        app,
        id,
        text,
        true,
        accelerator,
    )?))
}

fn sep<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<MenuItemKind<R>> {
    Ok(MenuItemKind::Predefined(PredefinedMenuItem::separator(
        app,
    )?))
}

fn pre<R: Runtime>(item: tauri::Result<PredefinedMenuItem<R>>) -> tauri::Result<MenuItemKind<R>> {
    Ok(MenuItemKind::Predefined(item?))
}

fn submenu<R: Runtime>(
    app: &AppHandle<R>,
    text: &str,
    items: Vec<MenuItemKind<R>>,
) -> tauri::Result<Submenu<R>> {
    let refs: Vec<&dyn tauri::menu::IsMenuItem<R>> = items
        .iter()
        .map(|i| i as &dyn tauri::menu::IsMenuItem<R>)
        .collect();
    Submenu::with_items(app, text, true, &refs)
}

const GTK: bool = cfg!(target_os = "linux");
const MAC: bool = cfg!(target_os = "macos");

pub fn build(app: &AppHandle<Wry>) -> tauri::Result<Menu<Wry>> {
    let mut menus: Vec<Submenu<Wry>> = Vec::new();

    if MAC {
        menus.push(submenu(
            app,
            "OSRS Planner",
            vec![
                pre(PredefinedMenuItem::about(
                    app,
                    None,
                    Some(AboutMetadata::default()),
                ))?,
                sep(app)?,
                pre(PredefinedMenuItem::services(app, None))?,
                sep(app)?,
                pre(PredefinedMenuItem::hide(app, None))?,
                pre(PredefinedMenuItem::hide_others(app, None))?,
                pre(PredefinedMenuItem::show_all(app, None))?,
                sep(app)?,
                pre(PredefinedMenuItem::quit(app, None))?,
            ],
        )?);
    } else {
        let quit = if GTK {
            item(app, "quit", "Quit", Some("CmdOrCtrl+Q"))?
        } else {
            pre(PredefinedMenuItem::quit(app, Some("Exit")))?
        };
        menus.push(submenu(app, "File", vec![quit])?);
    }

    menus.push(submenu(
        app,
        "Settings",
        vec![
            item(app, "app-settings", "App settings…", Some("CmdOrCtrl+,"))?,
            item(app, "open-settings-file", "Open settings file", None)?,
            item(app, "open-data-folder", "Open data folder", None)?,
            item(app, "open-log", "Open server log", None)?,
            sep(app)?,
            item(app, "open-in-browser", "Open in browser", None)?,
        ],
    )?);

    let mut edit = Vec::new();
    if GTK {
        edit.push(item(app, "undo", "Undo", Some("CmdOrCtrl+Z"))?);
        edit.push(item(app, "redo", "Redo", Some("CmdOrCtrl+Shift+Z"))?);
    } else {
        edit.push(pre(PredefinedMenuItem::undo(app, None))?);
        edit.push(pre(PredefinedMenuItem::redo(app, None))?);
    }
    edit.push(sep(app)?);
    edit.push(pre(PredefinedMenuItem::cut(app, None))?);
    edit.push(pre(PredefinedMenuItem::copy(app, None))?);
    edit.push(pre(PredefinedMenuItem::paste(app, None))?);
    edit.push(pre(PredefinedMenuItem::select_all(app, None))?);
    menus.push(submenu(app, "Edit", edit)?);

    let mut view = vec![
        item(app, "reload", "Reload", Some("CmdOrCtrl+R"))?,
        item(
            app,
            "force-reload",
            "Force reload",
            Some("CmdOrCtrl+Shift+R"),
        )?,
        item(
            app,
            "devtools",
            "Toggle developer tools",
            Some(if MAC { "Alt+Cmd+I" } else { "Ctrl+Shift+I" }),
        )?,
        sep(app)?,
        item(app, "zoom-reset", "Actual size", Some("CmdOrCtrl+0"))?,
        item(app, "zoom-in", "Zoom in", Some("CmdOrCtrl+="))?,
        item(app, "zoom-out", "Zoom out", Some("CmdOrCtrl+-"))?,
        sep(app)?,
    ];
    if MAC {
        view.push(pre(PredefinedMenuItem::fullscreen(app, None))?);
    } else {
        view.push(item(app, "fullscreen", "Toggle full screen", Some("F11"))?);
    }
    menus.push(submenu(app, "View", view)?);

    let window_items = if GTK {
        vec![
            item(app, "minimize", "Minimize", None)?,
            item(app, "maximize", "Maximize", None)?,
            item(app, "close", "Close", Some("CmdOrCtrl+W"))?,
        ]
    } else if MAC {
        vec![
            pre(PredefinedMenuItem::minimize(app, None))?,
            pre(PredefinedMenuItem::maximize(app, Some("Zoom")))?,
            sep(app)?,
            pre(PredefinedMenuItem::bring_all_to_front(app, None))?,
        ]
    } else {
        vec![
            pre(PredefinedMenuItem::minimize(app, None))?,
            pre(PredefinedMenuItem::maximize(app, None))?,
            pre(PredefinedMenuItem::close_window(app, None))?,
        ]
    };
    menus.push(submenu(app, "Window", window_items)?);

    menus.push(submenu(
        app,
        "Help",
        vec![item(app, "project-page", "Project page", None)?],
    )?);

    let refs: Vec<&dyn tauri::menu::IsMenuItem<Wry>> = menus
        .iter()
        .map(|m| m as &dyn tauri::menu::IsMenuItem<Wry>)
        .collect();
    Menu::with_items(app, &refs)
}

/// The window the menu acts on: the focused one, else the main window.
fn target(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    app.webview_windows()
        .into_values()
        .find(|w| w.is_focused().unwrap_or(false))
        .or_else(|| app.get_webview_window(MAIN))
}

pub fn handle(app: &AppHandle, event: MenuEvent) {
    run(app, event.id().as_ref());
}

/// The app's actions for the planner's Settings dialog (#100). They have the same ids as the
/// menu items, and run on the UI thread as menu clicks do.
pub struct Actions(pub AppHandle);

impl osrs_planner::DesktopActions for Actions {
    fn run(&self, action: osrs_planner::DesktopAction) {
        let app = self.0.clone();
        let _ = self.0.run_on_main_thread(move || run(&app, action.id()));
    }
}

/// Carries out a menu item or desktop action by its id.
fn run(app: &AppHandle, id: &str) {
    let backend = app.state::<Arc<Backend>>().inner().clone();
    match id {
        "quit" => app.exit(0),
        "app-settings" => window::open_settings(app),
        "open-settings-file" => window::open_path(app, &backend.config_file()),
        "open-data-folder" => window::open_path(app, backend.home()),
        "open-log" => window::open_path(app, backend.log_file()),
        "open-in-browser" => {
            if let Some(url) = backend.url() {
                window::open_external(app, &url);
            }
        }
        "project-page" => window::open_external(app, "https://github.com/ZayanMA/osrs-planner"),
        _ => {
            let Some(w) = target(app) else { return };
            let _ = match id {
                "undo" => w.eval("document.execCommand('undo')"),
                "redo" => w.eval("document.execCommand('redo')"),
                "reload" => w.reload(),
                "force-reload" => w.eval("location.reload()"),
                "devtools" => {
                    if w.is_devtools_open() {
                        w.close_devtools();
                    } else {
                        w.open_devtools();
                    }
                    Ok(())
                }
                "zoom-reset" | "zoom-in" | "zoom-out" => {
                    let step = ZOOM.load(Ordering::Relaxed) as usize;
                    let step = match id {
                        "zoom-in" => (step + 1).min(ZOOM_STEPS.len() - 1),
                        "zoom-out" => step.saturating_sub(1),
                        _ => 4,
                    };
                    ZOOM.store(step as u32, Ordering::Relaxed);
                    w.set_zoom(ZOOM_STEPS[step])
                }
                "fullscreen" => w.set_fullscreen(!w.is_fullscreen().unwrap_or(false)),
                "minimize" => w.minimize(),
                "maximize" => {
                    if w.is_maximized().unwrap_or(false) {
                        w.unmaximize()
                    } else {
                        w.maximize()
                    }
                }
                "close" => w.close(),
                _ => Ok(()),
            };
        }
    }
}
