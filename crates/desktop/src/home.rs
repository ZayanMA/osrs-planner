//! The app's per-user folder: the same one the Electron app used, so an install of this one over
//! it keeps its settings, chats, plans and wiki copy.
//!
//!   config.env   the settings from the repo root's .env (provider, ANTHROPIC_API_KEY, PORT, RUNELITE_DIR, ...)
//!   data/        chats, plans, model choices and the local wiki copy
//!   logs/        the server's log (backend.log, and backend.previous.log from the run before)
//!   window/      the window's caches and browser storage (Windows and Linux; see `window_data_dir`)

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

/// Electron's `app.getName()` for this app, which names its folder.
pub const PRODUCT_NAME: &str = "OSRS Planner";

/// The repo root's `.env.example` (moved from `backend/.env.example` when the TS backend was
/// deleted, #95), copied to `config.env` on first run so the file documents every setting.
pub const ENV_EXAMPLE: &str = include_str!("../../../.env.example");

/// The folder Electron's `app.getPath("userData")` gives for `PRODUCT_NAME`: `appData/OSRS Planner`.
///
/// Electron's `appData` is `%APPDATA%` (the roaming known folder) on Windows,
/// `~/Library/Application Support` on macOS, and `$XDG_CONFIG_HOME` or `~/.config` on Linux.
pub fn electron_user_data(env: &HashMap<String, String>) -> PathBuf {
    app_data_dir(env).join(PRODUCT_NAME)
}

#[cfg(target_os = "linux")]
fn app_data_dir(env: &HashMap<String, String>) -> PathBuf {
    xdg_config_home(env)
}

/// Chromium's `GetXDGDirectory(env, "XDG_CONFIG_HOME", ".config")`, which Electron uses: the
/// variable as it is when it's set and not empty, else `~/.config`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn xdg_config_home(env: &HashMap<String, String>) -> PathBuf {
    match env.get("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => user_home(env).join(".config"),
    }
}

#[cfg(target_os = "macos")]
fn app_data_dir(env: &HashMap<String, String>) -> PathBuf {
    user_home(env).join("Library").join("Application Support")
}

#[cfg(windows)]
fn app_data_dir(env: &HashMap<String, String>) -> PathBuf {
    // The known folder (FOLDERID_RoamingAppData), as Electron asks for it; %APPDATA% if that fails.
    dirs::config_dir()
        .or_else(|| env.get("APPDATA").map(PathBuf::from))
        .unwrap_or_else(|| user_home(env).join("AppData").join("Roaming"))
}

#[cfg_attr(windows, allow(dead_code))]
fn user_home(env: &HashMap<String, String>) -> PathBuf {
    env.get("HOME")
        .or_else(|| env.get("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(std::env::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// The folder this run uses: `OSRS_PLANNER_HOME` when it's set (for trying a copy of the data,
/// and the smoke tests), else [`electron_user_data`].
pub fn app_home(env: &HashMap<String, String>) -> PathBuf {
    match env.get("OSRS_PLANNER_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => std::path::absolute(dir).unwrap_or_else(|_| PathBuf::from(dir)),
        None => electron_user_data(env),
    }
}

pub fn config_file(home: &Path) -> PathBuf {
    home.join("config.env")
}

pub fn log_dir(home: &Path) -> PathBuf {
    home.join("logs")
}

pub fn log_file(home: &Path) -> PathBuf {
    log_dir(home).join("backend.log")
}

/// Where the window keeps its caches and storage, when the webview lets us choose: WebView2
/// (Windows) and WebKitGTK (Linux) take a data folder; WKWebView (macOS) doesn't, and keeps
/// them under ~/Library/WebKit and ~/Library/Caches for the app's identifier.
pub fn window_data_dir(home: &Path) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        None
    } else {
        Some(home.join("window"))
    }
}

/// Makes `data/` and `logs/`, and on first run `config.env` from the example, as Electron's
/// `ensureHome()` did.
pub fn ensure_home(home: &Path) -> io::Result<()> {
    std::fs::create_dir_all(home.join("data"))?;
    std::fs::create_dir_all(log_dir(home))?;
    let config = config_file(home);
    if !config.exists() {
        std::fs::write(&config, ENV_EXAMPLE)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn xdg_config_home_as_electron_reads_it() {
        assert_eq!(
            xdg_config_home(&env(&[("HOME", "/home/u")])),
            Path::new("/home/u/.config")
        );
        assert_eq!(
            xdg_config_home(&env(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "")])),
            Path::new("/home/u/.config")
        );
        assert_eq!(
            xdg_config_home(&env(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "/cfg")])),
            Path::new("/cfg")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_user_data_is_electrons() {
        assert_eq!(
            electron_user_data(&env(&[("HOME", "/home/u")])),
            Path::new("/home/u/.config/OSRS Planner")
        );
        assert_eq!(
            electron_user_data(&env(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "/x")])),
            Path::new("/x/OSRS Planner")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_user_data_is_electrons() {
        assert_eq!(
            electron_user_data(&env(&[("HOME", "/Users/u")])),
            Path::new("/Users/u/Library/Application Support/OSRS Planner")
        );
    }

    #[cfg(unix)]
    #[test]
    fn osrs_planner_home_overrides() {
        assert_eq!(
            app_home(&env(&[
                ("HOME", "/home/u"),
                ("OSRS_PLANNER_HOME", "/elsewhere")
            ])),
            Path::new("/elsewhere")
        );
    }

    #[test]
    fn first_run_copies_the_example_and_keeps_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        ensure_home(dir.path()).unwrap();
        assert!(dir.path().join("data").is_dir());
        assert!(dir.path().join("logs").is_dir());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("config.env")).unwrap(),
            ENV_EXAMPLE
        );
        std::fs::write(dir.path().join("config.env"), "PORT=1\n").unwrap();
        ensure_home(dir.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("config.env")).unwrap(),
            "PORT=1\n"
        );
    }
}
