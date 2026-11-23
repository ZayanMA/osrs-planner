//! The planner's HTTP server (the port of `backend/src/index.ts`), as a library so it can run
//! either as the `osrs-planner` binary (`src/main.rs`) or inside the desktop app's own process
//! (`crates/desktop`).
//!
//! [`start`] binds the listener and returns a [`ServerHandle`] once it's listening; the handle
//! gives the URL to open and stops the server with [`ServerHandle::shutdown`].

mod chat;
mod desktop_routes;
mod error;
mod providers;
mod routes;
mod state_routes;
mod static_files;
mod wiki_routes;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use planner_core::config;
use planner_core::settings::SettingsStore;
use planner_osrs::OsrsContext;
use planner_wiki::sync::SyncContext;
use planner_wiki::sync::service::WikiService;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub use static_files::dist_dir;

/// Shared across handlers: the resolved config (read-only after startup), the settings store
/// (its own in-memory cache, kept in sync with `settings.json`), the osrs crate's shared HTTP
/// client/caches (#85: Hiscores, WikiSync, prices, live wiki, Quest State Exporter), and the wiki
/// crate's graph/overview context (#88: `wiki.db`'s Explore, quest tree and overview views).
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<config::Config>,
    pub settings: Arc<SettingsStore>,
    pub osrs: Arc<OsrsContext>,
    /// Chats, plans and quest tracking (#87).
    pub state: Arc<planner_state::StateContext>,
    /// The chat providers, tools and system prompt the chat route uses (#87; tools and prompt
    /// are placeholders until #86).
    pub chat: Arc<chat::ChatHooks>,
    pub wiki: Arc<planner_wiki::GraphContext>,
    /// Background wiki syncs and the local copy's status (#91).
    pub wiki_sync: Arc<WikiService>,
    /// The desktop app's own actions, when the server runs inside it (#100); `None` otherwise.
    pub desktop: Option<Arc<dyn DesktopActions>>,
}

/// Something the desktop app does outside the web page, asked for from its Settings dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopAction {
    /// The App settings window: provider, API key, Ollama, port, RuneLite and Claude Code paths.
    AppSettings,
    OpenSettingsFile,
    OpenDataFolder,
    OpenLog,
    /// The planner in the player's own browser.
    OpenInBrowser,
}

impl DesktopAction {
    pub const ALL: [DesktopAction; 5] = [
        DesktopAction::AppSettings,
        DesktopAction::OpenSettingsFile,
        DesktopAction::OpenDataFolder,
        DesktopAction::OpenLog,
        DesktopAction::OpenInBrowser,
    ];

    pub fn id(self) -> &'static str {
        match self {
            DesktopAction::AppSettings => "app-settings",
            DesktopAction::OpenSettingsFile => "open-settings-file",
            DesktopAction::OpenDataFolder => "open-data-folder",
            DesktopAction::OpenLog => "open-log",
            DesktopAction::OpenInBrowser => "open-in-browser",
        }
    }

    pub fn from_id(id: &str) -> Option<DesktopAction> {
        DesktopAction::ALL.into_iter().find(|a| a.id() == id)
    }
}

/// Implemented by the desktop app and handed to [`start`] in [`StartOptions::desktop`].
pub trait DesktopActions: Send + Sync {
    fn run(&self, action: DesktopAction);
}

const JSON_BODY_LIMIT: usize = 1024 * 1024; // 1 MB, matching express.json({ limit: "1mb" }).

impl AppState {
    /// Everything the routes share, built from the resolved config.
    pub fn new(cfg: Arc<config::Config>) -> AppState {
        let settings = Arc::new(SettingsStore::new(&cfg));
        let osrs = Arc::new(OsrsContext::new(&cfg));
        let wiki = Arc::new(planner_wiki::GraphContext::new(&cfg.data_dir));
        let wiki_sync = Arc::new(
            WikiService::new(Arc::new(SyncContext::from_config(&cfg))).with_after_sync({
                // As the TS sync does: a finished sync changes the counts, so rebuild the overview
                // now rather than on its next visit.
                let wiki = wiki.clone();
                move || {
                    let wiki = wiki.clone();
                    std::thread::spawn(move || wiki.warm_wiki_map());
                }
            }),
        );
        let state_ctx = Arc::new(planner_state::StateContext::new(
            &cfg.data_dir,
            osrs.clone(),
        ));
        AppState {
            config: cfg.clone(),
            state: state_ctx.clone(),
            chat: Arc::new(chat::ChatHooks::standard(
                &cfg,
                settings.clone(),
                osrs.clone(),
                state_ctx,
            )),
            settings,
            osrs,
            wiki,
            wiki_sync,
            desktop: None,
        }
    }
}

/// What [`start`] needs: the resolved config and where it came from.
pub struct StartOptions {
    pub config: config::Config,
    /// The settings file the config was read from (`.env` at the repo root, or the desktop app's
    /// `config.env`), named in the "port in use" message.
    pub env_file: PathBuf,
    /// `frontend/dist`, served from disk when the frontend isn't embedded (the `embed-frontend`
    /// feature); ignored when it is. [`dist_dir`] gives the default.
    pub dist: PathBuf,
    /// The desktop app's actions, when it's the one starting the server.
    pub desktop: Option<Arc<dyn DesktopActions>>,
}

/// Why the server couldn't start.
#[derive(Debug)]
pub enum StartError {
    /// The listener couldn't bind `host:port`.
    Bind {
        host: String,
        port: u16,
        source: std::io::Error,
        /// For "address in use": where to change `PORT`.
        hint: Option<String>,
    },
}

impl std::fmt::Display for StartError {
    /// The same lines the binary has always printed when it can't listen.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartError::Bind {
                host,
                port,
                source,
                hint,
            } => {
                write!(f, "Couldn't listen on {host}:{port}: {source}")?;
                if let Some(hint) = hint {
                    write!(f, "\n{hint}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for StartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StartError::Bind { source, .. } => Some(source),
        }
    }
}

/// A running server. Dropping it leaves the server running until its runtime stops; call
/// [`ServerHandle::shutdown`] to stop it.
pub struct ServerHandle {
    addr: SocketAddr,
    listen_url: String,
    url: String,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl ServerHandle {
    /// The address it's bound to.
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// `http://HOST:PORT` as configured, as the "listening on" line prints it.
    pub fn listen_url(&self) -> &str {
        &self.listen_url
    }

    /// The URL to open it at from this machine: the configured address, except that a wildcard
    /// one (`0.0.0.0`, `::`) becomes `127.0.0.1`, as the Electron app did.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Stops accepting connections and asks open ones to finish, without waiting.
    pub fn begin_shutdown(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }

    /// Resolves when the server stops: after a shutdown, or on its own if serving failed.
    /// `Ok` after a graceful shutdown.
    pub async fn stopped(&mut self) -> std::io::Result<()> {
        match (&mut self.task).await {
            Ok(result) => result,
            Err(join) => Err(std::io::Error::other(join.to_string())),
        }
    }

    /// Whether the server has stopped (see [`ServerHandle::stopped`]).
    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    /// Stops the server: stops accepting, lets in-flight requests finish for up to `grace`, then
    /// stops waiting. Returns whether everything finished within `grace`. Connections still open
    /// after it (an SSE stream, say) end when their runtime shuts down or the process exits —
    /// the binary exits, and the desktop app shuts down the runtime it started the server on.
    pub async fn shutdown(mut self, grace: Duration) -> bool {
        self.begin_shutdown();
        match tokio::time::timeout(grace, &mut self.task).await {
            Ok(_) => true,
            Err(_) => {
                self.task.abort();
                false
            }
        }
    }
}

/// Binds `HOST:PORT` from the config and starts serving on the current tokio runtime. Returns
/// once it's listening. Also starts warming the wiki map's overview in the background, as
/// `index.ts` does right after `listen()`.
pub async fn start(options: StartOptions) -> Result<ServerHandle, StartError> {
    let StartOptions {
        config: cfg,
        env_file,
        dist,
        desktop,
    } = options;
    let cfg = Arc::new(cfg);
    let state = AppState {
        desktop,
        ..AppState::new(cfg.clone())
    };
    let wiki_for_warmup = state.wiki.clone();
    let app = build_app(state, dist);

    let addr = format!("{}:{}", cfg.host, cfg.port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|source| StartError::Bind {
            host: cfg.host.clone(),
            port: cfg.port,
            hint: (source.kind() == std::io::ErrorKind::AddrInUse).then(|| {
                format!(
                    "Is the app already running? Stop it, or set another PORT in {} ({}).",
                    cfg.settings_location,
                    env_file.display()
                )
            }),
            source,
        })?;
    let local = listener.local_addr().map_err(|source| StartError::Bind {
        host: cfg.host.clone(),
        port: cfg.port,
        hint: None,
        source,
    })?;

    let listen_url = format!("http://{}:{}", cfg.host, cfg.port);
    let url = if local.ip().is_unspecified() {
        format!("http://127.0.0.1:{}", local.port())
    } else {
        format!("http://{local}")
    };

    // Matches index.ts's un-awaited `warmWikiMap()` call right after `listen()`: builds the
    // overview ahead of time (or loads it from wiki-map-cache.json) on its own blocking OS
    // thread, so the map's first visit doesn't pay for the aggregate queries.
    std::thread::spawn(move || wiki_for_warmup.warm_wiki_map());

    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        axum::serve(listener, app.into_make_service())
            .with_graceful_shutdown(async move {
                // A dropped handle isn't a request to stop.
                if rx.await.is_err() {
                    std::future::pending::<()>().await;
                }
            })
            .await
    });

    Ok(ServerHandle {
        addr: local,
        listen_url,
        url,
        shutdown: Some(tx),
        task,
    })
}

fn build_app(
    state: AppState,
    #[cfg_attr(feature = "embed-frontend", allow(unused_variables))] dist: std::path::PathBuf,
) -> Router {
    let app = Router::new()
        .nest("/api", routes::api_router())
        .layer(DefaultBodyLimit::max(JSON_BODY_LIMIT))
        .with_state(state);

    #[cfg(feature = "embed-frontend")]
    {
        app.fallback(static_files::serve_embedded)
    }
    #[cfg(not(feature = "embed-frontend"))]
    {
        app.fallback_service(static_files::disk_service(dist))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use planner_core::config::Config;
    use tower::ServiceExt;

    fn test_state(data_dir: &std::path::Path) -> AppState {
        test_state_with_external_apis(data_dir, None)
    }

    /// Like [`test_state`], but with the external API base URLs pointed at `mock_base` (a local
    /// mock server) instead of the real hosts, for the `/api/player` route tests below.
    fn test_state_with_external_apis(
        data_dir: &std::path::Path,
        mock_base: Option<&str>,
    ) -> AppState {
        let base = |default: &str| mock_base.unwrap_or(default).to_string();
        let config = Config {
            settings_location: ".env".into(),
            host: "127.0.0.1".into(),
            port: 4100,
            data_dir: data_dir.to_path_buf(),
            runelite_dir: data_dir.join(".runelite"),
            user_agent: "test-agent".into(),
            default_provider: "claude-code".into(),
            claude_code_model: "claude-sonnet-5-5".into(),
            // Somewhere no `claude` is, so the providers test doesn't depend on this machine.
            claude_code_path: Some(data_dir.join("no-claude-here").to_string_lossy().into()),
            anthropic_api_key: None,
            anthropic_model: "claude-sonnet-5-5".into(),
            ollama_url: "http://127.0.0.1:11434".into(),
            ollama_model: "qwen3:8b".into(),
            external_apis: planner_core::config::ExternalApis {
                hiscores_base_url: base("https://secure.runescape.com"),
                wiki_sync_base_url: base("https://sync.runescape.wiki"),
                prices_base_url: base("https://prices.runescape.wiki"),
                wiki_base_url: base("https://oldschool.runescape.wiki"),
            },
        };
        let config = Arc::new(config);
        let settings = Arc::new(SettingsStore::new(&config));
        let osrs = Arc::new(OsrsContext::new(&config));
        let wiki = Arc::new(planner_wiki::GraphContext::new(&config.data_dir));
        let wiki_sync = Arc::new(WikiService::new(Arc::new(SyncContext::from_config(
            &config,
        ))));
        let state_ctx = Arc::new(planner_state::StateContext::new(
            &config.data_dir,
            osrs.clone(),
        ));
        AppState {
            state: state_ctx.clone(),
            chat: Arc::new(chat::ChatHooks::standard(
                &config,
                settings.clone(),
                osrs.clone(),
                state_ctx,
            )),
            config,
            settings,
            osrs,
            wiki,
            wiki_sync,
            desktop: None,
        }
    }

    fn empty_dist(dir: &std::path::Path) -> std::path::PathBuf {
        let dist = dir.join("empty-dist");
        std::fs::create_dir_all(&dist).unwrap();
        dist
    }

    /// Records the desktop actions it's asked for, standing in for the desktop app.
    #[derive(Default)]
    struct FakeDesktop(std::sync::Mutex<Vec<DesktopAction>>);

    impl DesktopActions for FakeDesktop {
        fn run(&self, action: DesktopAction) {
            self.0.lock().unwrap().push(action);
        }
    }

    async fn call(app: Router, method: &str, uri: &str, json_body: bool) -> (StatusCode, String) {
        let mut req = Request::builder().method(method).uri(uri);
        if json_body {
            req = req.header("content-type", "application/json");
        }
        let res = app
            .oneshot(
                req.body(Body::from(if json_body { "{}" } else { "" }))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    /// Outside the desktop app (#100) there are no desktop actions, so the Settings dialog leaves
    /// its Desktop app section out.
    #[tokio::test]
    async fn desktop_actions_are_404_outside_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let app = build_app(test_state(dir.path()), empty_dist(dir.path()));
        assert_eq!(
            call(app.clone(), "GET", "/api/desktop", false).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            call(app, "POST", "/api/desktop/open-log", true).await.0,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn desktop_actions_run_in_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let desktop = Arc::new(FakeDesktop::default());
        let state = AppState {
            desktop: Some(desktop.clone()),
            ..test_state(dir.path())
        };
        let app = build_app(state, empty_dist(dir.path()));

        let (status, body) = call(app.clone(), "GET", "/api/desktop", false).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            r#"{"actions":["app-settings","open-settings-file","open-data-folder","open-log","open-in-browser"]}"#
        );
        assert_eq!(
            call(app.clone(), "POST", "/api/desktop/open-data-folder", true)
                .await
                .0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            call(app.clone(), "POST", "/api/desktop/format-disk", true)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        // Without a JSON content type, as a form on another site would send it.
        assert_eq!(
            call(app, "POST", "/api/desktop/app-settings", false)
                .await
                .0,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(
            *desktop.0.lock().unwrap(),
            vec![DesktopAction::OpenDataFolder]
        );
    }

    /// `GET /api/wiki` with no copy yet: the same keys, in the same order, as `wikiStatus()`.
    #[tokio::test]
    async fn wiki_status_without_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let app = build_app(test_state(dir.path()), empty_dist(dir.path()));
        let res = app
            .oneshot(
                Request::builder()
                    .uri("/api/wiki")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(
            std::str::from_utf8(&body).unwrap(),
            r#"{"running":null,"last":null,"outdated":0,"created":0,"available":false,"stale":false,"needsDatabase":false}"#
        );
    }

    #[tokio::test]
    async fn settings_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let app = build_app(test_state(dir.path()), empty_dist(dir.path()));

        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/settings")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["freeToPlay"], false);
        assert_eq!(json["claudeCodeModel"], "claude-sonnet-5-5");
        assert!(json["options"]["claudeCode"].is_array());

        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/settings")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"freeToPlay":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["freeToPlay"], true);
    }

    #[tokio::test]
    async fn patch_settings_rejects_bad_type_with_400() {
        let dir = tempfile::tempdir().unwrap();
        let app = build_app(test_state(dir.path()), empty_dist(dir.path()));

        let res = app
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/settings")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"claudeCodeModel":123}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(json["error"].is_string());
    }

    #[tokio::test]
    async fn providers_shape() {
        let dir = tempfile::tempdir().unwrap();
        let app = build_app(test_state(dir.path()), empty_dist(dir.path()));

        let res = app
            .oneshot(
                Request::builder()
                    .uri("/api/providers")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["default"], "claude-code");
        let providers = json["providers"].as_array().unwrap();
        assert_eq!(providers.len(), 3);
        assert_eq!(providers[0]["id"], "claude-code");
        assert_eq!(providers[0]["ready"], false);
        assert_eq!(providers[1]["id"], "anthropic-api");
        assert_eq!(providers[1]["ready"], false);
        assert_eq!(providers[2]["id"], "ollama");
    }

    #[tokio::test]
    async fn unknown_api_route_is_express_style_404() {
        let dir = tempfile::tempdir().unwrap();
        let app = build_app(test_state(dir.path()), empty_dist(dir.path()));

        let res = app
            .oneshot(
                Request::builder()
                    .uri("/api/nope")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(text.contains("Cannot GET /api/nope"), "{text}");
    }

    #[tokio::test]
    async fn spa_fallback_serves_index_html_for_unknown_non_api_path() {
        let dir = tempfile::tempdir().unwrap();
        let dist = dir.path().join("dist");
        std::fs::create_dir_all(&dist).unwrap();
        std::fs::write(dist.join("index.html"), "<html>spa</html>").unwrap();

        let app = build_app(test_state(dir.path()), dist);
        let res = app
            .oneshot(
                Request::builder()
                    .uri("/some/client/route")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(body.as_ref(), b"<html>spa</html>");
    }

    #[tokio::test]
    async fn get_player_404s_when_no_source_has_the_account() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let app = build_app(
            test_state_with_external_apis(dir.path(), Some(&server.uri())),
            empty_dist(dir.path()),
        );
        let res = app
            .oneshot(
                Request::builder()
                    .uri("/api/player/nobody")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            json["error"],
            "Player not found on the Hiscores or WikiSync."
        );
    }

    #[tokio::test]
    async fn get_player_returns_the_merged_player_json() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/m=hiscore_oldschool/index_lite.json",
            ))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "name": "Zezima", "skills": [], "activities": [] }),
            ))
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path_regex(
                r"^/runelite/player/.*/STANDARD$",
            ))
            .respond_with(wiremock::ResponseTemplate::new(400).set_body_json(
                serde_json::json!({ "code": "NO_USER_DATA", "error": "No user data found." }),
            ))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let app = build_app(
            test_state_with_external_apis(dir.path(), Some(&server.uri())),
            empty_dist(dir.path()),
        );
        let res = app
            .oneshot(
                Request::builder()
                    .uri("/api/player/Zezima")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["username"], "Zezima");
        assert_eq!(json["sources"]["hiscores"], true);
        assert_eq!(json["sources"]["wikisync"], false);
        assert_eq!(json["quests"], serde_json::Value::Null);
    }

    #[tokio::test]
    async fn quests_live_connects_and_sets_sse_headers() {
        let dir = tempfile::tempdir().unwrap();
        let app = build_app(test_state(dir.path()), empty_dist(dir.path()));
        let res = app
            .oneshot(
                Request::builder()
                    .uri("/api/player/anyone/quests/live")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get("content-type").unwrap(),
            "text/event-stream"
        );
        assert_eq!(res.headers().get("cache-control").unwrap(), "no-cache");
    }

    /// `start` on a free port serves the API, gives a loopback URL, and stops on `shutdown`.
    #[tokio::test]
    async fn start_serves_and_shuts_down() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            port: 0,
            ..Config::for_tests(dir.path())
        };
        let handle = start(StartOptions {
            config,
            env_file: dir.path().join("config.env"),
            dist: empty_dist(dir.path()),
            desktop: None,
        })
        .await
        .unwrap();
        assert!(
            handle.url().starts_with("http://127.0.0.1:"),
            "{}",
            handle.url()
        );
        let port = handle.local_addr().port();
        assert_ne!(port, 0);

        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut conn = tokio::net::TcpStream::connect(handle.local_addr())
            .await
            .unwrap();
        conn.write_all(
            b"GET /api/wiki HTTP/1.1
Host: x
Connection: close

",
        )
        .await
        .unwrap();
        let mut out = String::new();
        conn.read_to_string(&mut out).await.unwrap();
        assert!(out.starts_with("HTTP/1.1 200"), "{out}");

        assert!(handle.shutdown(Duration::from_secs(5)).await);
        assert!(
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_err()
        );
    }

    /// A port that's taken gives the binary's "Couldn't listen" message with the PORT hint.
    #[tokio::test]
    async fn start_reports_a_port_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let config = Config {
            port,
            ..Config::for_tests(dir.path())
        };
        let err = match start(StartOptions {
            config,
            env_file: dir.path().join("config.env"),
            dist: empty_dist(dir.path()),
            desktop: None,
        })
        .await
        {
            Ok(_) => panic!("bound a port that's in use"),
            Err(err) => err.to_string(),
        };
        assert!(
            err.starts_with(&format!("Couldn't listen on 127.0.0.1:{port}: ")),
            "{err}"
        );
        assert!(
            err.contains(
                "
Is the app already running? Stop it, or set another PORT in "
            ),
            "{err}"
        );
    }
}
