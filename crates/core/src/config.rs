//! Port of `backend/src/config.ts`. Every env rule and default is kept identical so the TS and
//! Rust backends can share a data folder and a `.env`/`config.env` file.
//!
//! The logic is split into a pure [`resolve`] function (testable without touching real process
//! env) and [`load`], which does the real dotenv/env dance and calls it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Which chat provider a request/setting refers to. The TS code casts `DEFAULT_PROVIDER` to this
/// type without validating it — matched here by keeping `default_provider` a plain String (see
/// [`Config::default_provider`]) rather than parsing it into this enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderId {
    ClaudeCode,
    AnthropicApi,
    Ollama,
}

impl ProviderId {
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderId::ClaudeCode => "claude-code",
            ProviderId::AnthropicApi => "anthropic-api",
            ProviderId::Ollama => "ollama",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    /// Where to tell people to change a setting: the app's settings UI (desktop, OSRS_PLANNER_HOME
    /// set) or `.env` at the repo root (running from a clone).
    pub settings_location: String,
    pub host: String,
    pub port: u16,
    /// Chats, plans, settings and the local wiki copy live here.
    pub data_dir: PathBuf,
    /// RuneLite's folder on this machine, where local plugins such as Quest State Exporter write.
    pub runelite_dir: PathBuf,
    pub user_agent: String,
    /// Not validated against [`ProviderId`], matching the TS `as ProviderId` cast.
    pub default_provider: String,
    pub claude_code_model: String,
    /// Where the `claude` executable is, when it isn't on PATH or in its usual install folder.
    /// Claude Code mode runs the user's own Claude Code; this app doesn't ship a copy.
    pub claude_code_path: Option<String>,
    pub anthropic_api_key: Option<String>,
    pub anthropic_model: String,
    pub ollama_url: String,
    pub ollama_model: String,
    /// The external OSRS services the osrs crate calls. Overridable so the parity harness (and
    /// the osrs crate's own tests) can point both backends at a local mock server instead of the
    /// real wiki, hiscores and prices sites; defaults are the real hosts. Field names mirror
    /// `backend/src/config.ts`'s `externalApis` (added on `rust-port/82-parity-harness`), so both
    /// backends read the same env var names.
    pub external_apis: ExternalApis,
}

#[derive(Debug, Clone)]
pub struct ExternalApis {
    pub hiscores_base_url: String,
    pub wiki_sync_base_url: String,
    pub prices_base_url: String,
    /// The OSRS Wiki itself: its MediaWiki API (sync, money makers, AI wiki search) and
    /// page/image URLs.
    pub wiki_base_url: String,
}

/// Where to look for `OSRS_PLANNER_HOME`'s `config.env`, or the cwd's `.env` otherwise. Mirrors
/// `config.ts`'s `envFile` export, computed *before* dotenv loads anything.
#[derive(Debug, Clone)]
pub struct EnvFile {
    pub path: PathBuf,
    /// `Some` when `OSRS_PLANNER_HOME` was set — the desktop app's per-user folder.
    pub home: Option<PathBuf>,
}

/// Resolves a path the way Node's `path.resolve` would: absolute paths pass through, relative
/// ones are joined to `cwd` and lexically normalized (no symlink resolution, no existence check).
fn resolve_like_node(cwd: &Path, value: &str) -> PathBuf {
    let candidate = if Path::new(value).is_absolute() {
        PathBuf::from(value)
    } else {
        cwd.join(value)
    };
    std::path::absolute(&candidate).unwrap_or(candidate)
}

/// `OSRS_PLANNER_HOME` set → read `config.env` there; otherwise `.env` in `cwd`.
pub fn env_file(osrs_planner_home: Option<&str>, cwd: &Path) -> EnvFile {
    match osrs_planner_home {
        Some(home) => {
            let home = resolve_like_node(cwd, home);
            let path = home.join("config.env");
            EnvFile {
                path,
                home: Some(home),
            }
        }
        None => EnvFile {
            path: resolve_like_node(cwd, ".env"),
            home: None,
        },
    }
}

/// The repo root at dev time: `DATA_DIR`'s "relative to the backend root" rule needs *some*
/// folder to resolve against. Before #95 this was `backend/` (where the old TS backend, and thus
/// its data folder, lived); now that it's gone, `.env`/`data/` live at the repo root itself —
/// `crates/core`'s own `CARGO_MANIFEST_DIR` (fixed at compile time), two levels up.
/// `PLANNER_BACKEND_ROOT` overrides it, for packaging or tests where that layout doesn't hold.
pub fn default_backend_root() -> PathBuf {
    if let Ok(dir) = std::env::var("PLANNER_BACKEND_ROOT") {
        return PathBuf::from(dir);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Expands a leading `~` the way `config.ts` does: only when it's the whole path or followed by
/// a (back)slash, not e.g. `~foo`.
fn expand_tilde(value: &str, home_dir: &Path) -> PathBuf {
    if value == "~" {
        return home_dir.to_path_buf();
    }
    if let Some(rest) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        return home_dir.join(rest);
    }
    PathBuf::from(value)
}

impl Config {
    /// Every default, with data (and RuneLite's folder) in `data_dir`: for tests, which then
    /// change only the fields they care about with `Config { ..Config::for_tests(dir) }`. Building
    /// a Config field by field breaks every such test whenever a setting is added.
    pub fn for_tests(data_dir: impl Into<PathBuf>) -> Config {
        let data_dir = data_dir.into();
        let mut config = resolve(&HashMap::new(), &data_dir, &data_dir, &data_dir, None);
        config.runelite_dir = data_dir.clone();
        config.data_dir = data_dir;
        config
    }
}

/// Pure config resolution from an env map (as if read from `process.env` after dotenv loaded),
/// the backend root, and the user's home directory — no real env/filesystem access, so tests can
/// drive it without mutating global process state.
pub fn resolve(
    env: &HashMap<String, String>,
    backend_root: &Path,
    home_dir: &Path,
    cwd: &Path,
    app_home: Option<&Path>,
) -> Config {
    let get = |key: &str| env.get(key).map(|s| s.as_str());

    let settings_location = match app_home {
        Some(_) => "the app's settings (Settings → App settings in the menu bar)".to_string(),
        None => ".env".to_string(),
    };

    let host = get("HOST").unwrap_or("127.0.0.1").to_string();
    let port = get("PORT")
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(4100);

    let data_dir = match get("DATA_DIR") {
        Some(dir) => {
            // `path.resolve(backendRoot, dir)`: an absolute `dir` wins outright; a relative one
            // joins onto backendRoot.
            if Path::new(dir).is_absolute() {
                PathBuf::from(dir)
            } else {
                resolve_like_node(backend_root, dir)
            }
        }
        None => match app_home {
            Some(home) => home.join("data"),
            None => backend_root.join("data"),
        },
    };

    let runelite_dir = match get("RUNELITE_DIR") {
        Some(dir) => {
            let expanded = expand_tilde(dir, home_dir);
            resolve_like_node(cwd, expanded.to_string_lossy().as_ref())
        }
        None => home_dir.join(".runelite"),
    };

    let user_agent = get("WIKI_USER_AGENT")
        .unwrap_or("osrs-planner/0.1 (self-hosted; github.com/ZayanMA/osrs-planner)")
        .to_string();

    let default_provider = get("DEFAULT_PROVIDER").unwrap_or("claude-code").to_string();

    let claude_code_model = non_empty(get("CLAUDE_CODE_MODEL"))
        .unwrap_or("claude-sonnet-5-5")
        .to_string();
    let claude_code_path = non_empty(get("CLAUDE_CODE_PATH")).map(str::to_string);
    let anthropic_api_key = non_empty(get("ANTHROPIC_API_KEY")).map(str::to_string);
    let anthropic_model = non_empty(get("ANTHROPIC_MODEL"))
        .unwrap_or("claude-sonnet-5-5")
        .to_string();

    // `.replace(/\/$/, "")` trims exactly one trailing slash, not every trailing slash.
    let ollama_url_raw = get("OLLAMA_URL").unwrap_or("http://127.0.0.1:11434");
    let ollama_url = ollama_url_raw
        .strip_suffix('/')
        .unwrap_or(ollama_url_raw)
        .to_string();
    let ollama_model = get("OLLAMA_MODEL").unwrap_or("qwen3:8b").to_string();

    let trim_slash = |s: &str| s.strip_suffix('/').unwrap_or(s).to_string();
    let external_apis = ExternalApis {
        hiscores_base_url: trim_slash(
            get("HISCORES_BASE_URL").unwrap_or("https://secure.runescape.com"),
        ),
        wiki_sync_base_url: trim_slash(
            get("WIKISYNC_BASE_URL").unwrap_or("https://sync.runescape.wiki"),
        ),
        prices_base_url: trim_slash(
            get("PRICES_BASE_URL").unwrap_or("https://prices.runescape.wiki"),
        ),
        wiki_base_url: trim_slash(
            get("WIKI_BASE_URL").unwrap_or("https://oldschool.runescape.wiki"),
        ),
    };

    Config {
        settings_location,
        host,
        port,
        data_dir,
        runelite_dir,
        user_agent,
        default_provider,
        claude_code_model,
        claude_code_path,
        anthropic_api_key,
        anthropic_model,
        ollama_url,
        ollama_model,
        external_apis,
    }
}

/// `env.FOO || "default"` in TS falls through on `""` too, unlike `??`. `CLAUDE_CODE_MODEL`,
/// `CLAUDE_CODE_PATH`, `ANTHROPIC_API_KEY` and `ANTHROPIC_MODEL` use `||`; everything else uses
/// `??` (empty string is kept). This helper matches the `||` fields.
fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|v| !v.is_empty())
}

/// Loads `config.env`/`.env` into the real process environment (quietly ignoring a missing
/// file, like `dotenv.config({ quiet: true })`) and resolves the real [`Config`].
pub fn load() -> (Config, EnvFile) {
    let cwd = std::env::current_dir().expect("current dir");
    let osrs_planner_home = std::env::var("OSRS_PLANNER_HOME").ok();
    let mut env_file = env_file(osrs_planner_home.as_deref(), &cwd);
    // A clone set up before the Rust port kept its settings in backend/.env.
    if env_file.home.is_none() && !env_file.path.exists() {
        let legacy = cwd.join("backend").join(".env");
        if legacy.exists() {
            eprintln!(
                "Reading settings from {} (move it to .env to keep using it).",
                legacy.display()
            );
            env_file.path = legacy;
        }
    }

    // dotenvy doesn't override variables already set in the real environment, matching the JS
    // dotenv package's default behaviour.
    let _ = dotenvy::from_path(&env_file.path);

    let env: HashMap<String, String> = std::env::vars().collect();
    let backend_root = default_backend_root();
    let home_dir = dirs_home();

    let mut config = resolve(
        &env,
        &backend_root,
        &home_dir,
        &cwd,
        env_file.home.as_deref(),
    );
    // ...and its chats, plans and wiki copy in backend/data, which the old TS backend used. Keep
    // using that until it's moved, rather than starting an empty data/ beside it.
    if env_file.home.is_none()
        && !env.contains_key("DATA_DIR")
        && let Some(legacy) = legacy_data_dir(&config.data_dir, &backend_root)
    {
        eprintln!(
            "Using the data in {} (move it to {} to keep using it).",
            legacy.display(),
            config.data_dir.display()
        );
        config.data_dir = legacy;
    }
    (config, env_file)
}

/// `backend/data` beside the repo-root `data/` the Rust backend uses, when only the old one exists.
fn legacy_data_dir(data_dir: &Path, backend_root: &Path) -> Option<PathBuf> {
    let legacy = backend_root.join("backend").join("data");
    (!data_dir.exists() && legacy.is_dir()).then_some(legacy)
}

/// The desktop app's config, with `OSRS_PLANNER_HOME` semantics for `home` (its per-user
/// folder): settings from `home/config.env`, data in `home/data`, and the "change it in the app's
/// settings" wording. Unlike [`load`], nothing is put in the process environment: `config.env`
/// is read into a map, with `process_env` (the environment the app started with) taking
/// precedence as dotenv's no-override rule gives, so the app can call this again after the
/// settings change and pick the new values up. Relative `DATA_DIR`/`RUNELITE_DIR` values resolve
/// against `home`, the folder the Electron app ran the backend in.
pub fn load_for_home(home: &Path, process_env: &HashMap<String, String>) -> (Config, EnvFile) {
    let env_file = env_file(Some(&home.to_string_lossy()), home);
    let mut env: HashMap<String, String> = read_env_file(&env_file.path);
    env.extend(process_env.iter().map(|(k, v)| (k.clone(), v.clone())));
    let config = resolve(&env, home, &dirs_home(), home, env_file.home.as_deref());
    (config, env_file)
}

/// A dotenv file's settings (empty if it's missing or unreadable), parsed as [`load`] parses it.
pub fn read_env_file(path: &Path) -> HashMap<String, String> {
    match dotenvy::from_path_iter(path) {
        Ok(iter) => iter.filter_map(Result::ok).collect(),
        Err(_) => HashMap::new(),
    }
}

/// The current user's home directory (`os.homedir()`'s equivalent).
fn dirs_home() -> PathBuf {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a Unix-style absolute path in these tests resolves to on this OS: itself on Unix, and on
    /// the current drive on Windows ("/abs" -> "D:\\abs"), as Node's path.resolve does.
    fn abs(p: &str) -> PathBuf {
        std::path::absolute(p).unwrap()
    }

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn falls_back_to_backend_data_only_when_data_is_missing() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        assert_eq!(legacy_data_dir(&data, root.path()), None);
        std::fs::create_dir_all(root.path().join("backend/data")).unwrap();
        assert_eq!(
            legacy_data_dir(&data, root.path()),
            Some(root.path().join("backend/data"))
        );
        std::fs::create_dir_all(&data).unwrap();
        assert_eq!(legacy_data_dir(&data, root.path()), None);
    }

    #[test]
    fn env_file_without_home_is_cwd_dot_env() {
        let cwd = Path::new("/work/dir");
        let f = env_file(None, cwd);
        assert_eq!(f.path, abs("/work/dir/.env"));
        assert!(f.home.is_none());
    }

    #[test]
    fn env_file_with_home_is_config_env_under_it() {
        let cwd = Path::new("/work/dir");
        let f = env_file(Some("/app/home"), cwd);
        assert_eq!(f.path, abs("/app/home/config.env"));
        assert_eq!(f.home, Some(abs("/app/home")));
    }

    #[test]
    fn env_file_home_relative_to_cwd() {
        let cwd = Path::new("/work/dir");
        let f = env_file(Some("sub/home"), cwd);
        assert_eq!(f.path, abs("/work/dir/sub/home/config.env"));
    }

    #[test]
    fn defaults_match_ts() {
        let backend_root = Path::new("/repo");
        let home_dir = Path::new("/home/user");
        let cwd = Path::new("/repo");
        let c = resolve(&env(&[]), backend_root, home_dir, cwd, None);

        assert_eq!(c.settings_location, ".env");
        assert_eq!(c.host, "127.0.0.1");
        assert_eq!(c.port, 4100);
        assert_eq!(c.data_dir, Path::new("/repo/data"));
        assert_eq!(c.runelite_dir, Path::new("/home/user/.runelite"));
        assert_eq!(
            c.user_agent,
            "osrs-planner/0.1 (self-hosted; github.com/ZayanMA/osrs-planner)"
        );
        assert_eq!(c.default_provider, "claude-code");
        assert_eq!(c.claude_code_model, "claude-sonnet-5-5");
        assert_eq!(c.anthropic_api_key, None);
        assert_eq!(c.anthropic_model, "claude-sonnet-5-5");
        assert_eq!(c.ollama_url, "http://127.0.0.1:11434");
        assert_eq!(c.ollama_model, "qwen3:8b");
        assert_eq!(
            c.external_apis.hiscores_base_url,
            "https://secure.runescape.com"
        );
        assert_eq!(
            c.external_apis.wiki_sync_base_url,
            "https://sync.runescape.wiki"
        );
        assert_eq!(
            c.external_apis.prices_base_url,
            "https://prices.runescape.wiki"
        );
        assert_eq!(
            c.external_apis.wiki_base_url,
            "https://oldschool.runescape.wiki"
        );
    }

    #[test]
    fn external_api_base_urls_are_overridable_and_trim_one_trailing_slash() {
        let backend_root = Path::new("/repo/backend");
        let home_dir = Path::new("/home/user");
        let cwd = Path::new("/repo/backend");
        let c = resolve(
            &env(&[
                ("HISCORES_BASE_URL", "http://localhost:1//"),
                ("WIKISYNC_BASE_URL", "http://localhost:2/"),
                ("PRICES_BASE_URL", "http://localhost:3/"),
                ("WIKI_BASE_URL", "http://localhost:4/"),
            ]),
            backend_root,
            home_dir,
            cwd,
            None,
        );
        assert_eq!(c.external_apis.hiscores_base_url, "http://localhost:1/");
        assert_eq!(c.external_apis.wiki_sync_base_url, "http://localhost:2");
        assert_eq!(c.external_apis.prices_base_url, "http://localhost:3");
        assert_eq!(c.external_apis.wiki_base_url, "http://localhost:4");
    }

    #[test]
    fn app_home_changes_settings_location_and_data_dir() {
        let backend_root = Path::new("/repo/backend");
        let home_dir = Path::new("/home/user");
        let cwd = Path::new("/anywhere");
        let app_home = Path::new("/app/home");
        let c = resolve(&env(&[]), backend_root, home_dir, cwd, Some(app_home));

        assert_eq!(
            c.settings_location,
            "the app's settings (Settings → App settings in the menu bar)"
        );
        assert_eq!(c.data_dir, Path::new("/app/home/data"));
    }

    #[test]
    fn data_dir_env_relative_is_from_backend_root() {
        let backend_root = Path::new("/repo/backend");
        let home_dir = Path::new("/home/user");
        let cwd = Path::new("/anywhere");
        let c = resolve(
            &env(&[("DATA_DIR", "mydata")]),
            backend_root,
            home_dir,
            cwd,
            None,
        );
        assert_eq!(c.data_dir, abs("/repo/backend/mydata"));
    }

    #[test]
    fn data_dir_env_absolute_wins_outright() {
        let backend_root = Path::new("/repo/backend");
        let home_dir = Path::new("/home/user");
        let cwd = Path::new("/anywhere");
        let c = resolve(
            &env(&[("DATA_DIR", "/abs/data")]),
            backend_root,
            home_dir,
            cwd,
            None,
        );
        assert_eq!(c.data_dir, abs("/abs/data"));
    }

    #[test]
    fn runelite_dir_expands_leading_tilde() {
        let backend_root = Path::new("/repo/backend");
        let home_dir = Path::new("/home/user");
        let cwd = Path::new("/anywhere");
        let c = resolve(
            &env(&[("RUNELITE_DIR", "~/custom")]),
            backend_root,
            home_dir,
            cwd,
            None,
        );
        assert_eq!(c.runelite_dir, abs("/home/user/custom"));
    }

    #[test]
    fn runelite_dir_does_not_expand_tilde_mid_name() {
        let backend_root = Path::new("/repo/backend");
        let home_dir = Path::new("/home/user");
        let cwd = Path::new("/anywhere");
        let c = resolve(
            &env(&[("RUNELITE_DIR", "~foo/bar")]),
            backend_root,
            home_dir,
            cwd,
            None,
        );
        assert_eq!(c.runelite_dir, abs("/anywhere/~foo/bar"));
    }

    #[test]
    fn ollama_url_trailing_slash_trimmed_once() {
        let backend_root = Path::new("/repo/backend");
        let home_dir = Path::new("/home/user");
        let cwd = Path::new("/anywhere");
        let c = resolve(
            &env(&[("OLLAMA_URL", "http://host:1234//")]),
            backend_root,
            home_dir,
            cwd,
            None,
        );
        assert_eq!(c.ollama_url, "http://host:1234/");
    }

    #[test]
    fn empty_string_env_vars_fall_back_like_js_or_operator() {
        let backend_root = Path::new("/repo/backend");
        let home_dir = Path::new("/home/user");
        let cwd = Path::new("/anywhere");
        let c = resolve(
            &env(&[
                ("CLAUDE_CODE_MODEL", ""),
                ("CLAUDE_CODE_PATH", ""),
                ("ANTHROPIC_API_KEY", ""),
            ]),
            backend_root,
            home_dir,
            cwd,
            None,
        );
        assert_eq!(c.claude_code_model, "claude-sonnet-5-5");
        assert_eq!(c.claude_code_path, None);
        assert_eq!(c.anthropic_api_key, None);
    }

    #[test]
    fn empty_string_host_is_kept_like_js_nullish_coalescing() {
        let backend_root = Path::new("/repo/backend");
        let home_dir = Path::new("/home/user");
        let cwd = Path::new("/anywhere");
        let c = resolve(&env(&[("HOST", "")]), backend_root, home_dir, cwd, None);
        assert_eq!(c.host, "");
    }

    #[test]
    fn load_for_home_reads_config_env_and_lets_the_environment_win() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::write(
            home.join("config.env"),
            "PORT=4321\n# OLLAMA_MODEL=commented\nOLLAMA_MODEL='llama 3'\nDEFAULT_PROVIDER=ollama\n",
        )
        .unwrap();
        let process = env(&[("DEFAULT_PROVIDER", "anthropic-api")]);
        let (c, f) = load_for_home(home, &process);
        assert_eq!(f.path, home.join("config.env"));
        assert_eq!(f.home.as_deref(), Some(home));
        assert_eq!(c.port, 4321);
        assert_eq!(c.ollama_model, "llama 3");
        assert_eq!(c.default_provider, "anthropic-api");
        assert_eq!(c.data_dir, home.join("data"));
        assert_eq!(
            c.settings_location,
            "the app's settings (Settings → App settings in the menu bar)"
        );

        // Read again after the file changes: the new value, not the first one.
        std::fs::write(home.join("config.env"), "PORT=4322\n").unwrap();
        assert_eq!(load_for_home(home, &process).0.port, 4322);
    }
}
