mod error;
mod providers;
mod routes;
mod static_files;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use planner_core::config;
use planner_core::settings::SettingsStore;
use std::sync::Arc;

/// Shared across handlers: the resolved config (read-only after startup) and the settings store
/// (its own in-memory cache, kept in sync with `settings.json`).
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<config::Config>,
    pub settings: Arc<SettingsStore>,
}

const JSON_BODY_LIMIT: usize = 1024 * 1024; // 1 MB, matching express.json({ limit: "1mb" }).

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let (cfg, env_file) = config::load();
    let cfg = Arc::new(cfg);
    let settings = Arc::new(SettingsStore::new(&cfg));
    let state = AppState {
        config: cfg.clone(),
        settings,
    };

    let app = build_app(state, static_files::dist_dir());

    let addr = format!("{}:{}", cfg.host, cfg.port);
    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("Couldn't listen on {}:{}: {err}", cfg.host, cfg.port);
            if err.kind() == std::io::ErrorKind::AddrInUse {
                eprintln!(
                    "Is the app already running? Stop it, or set another PORT in {} ({}).",
                    cfg.settings_location,
                    env_file.path.display()
                );
            }
            std::process::exit(1);
        }
    };

    println!("osrs-planner listening on http://{}:{}", cfg.host, cfg.port);
    // TODO(#88): warm the wiki map's overview here, once the wiki crate exists, matching
    // index.ts's warmWikiMap() call right after listen.

    axum::serve(listener, app.into_make_service())
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("server error");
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

/// Waits for SIGINT (ctrl-c) or SIGTERM (Windows: just ctrl-c), then lets `axum::serve` finish
/// in-flight requests before exiting. A 3-second hard exit backstops that in case something
/// (like an open SSE stream, once those exist) keeps a graceful shutdown from ever finishing —
/// matching index.ts's `shutdown()`, which force-closes sockets and sets the same timeout.
async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to listen for ctrl_c");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        std::process::exit(0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use planner_core::config::Config;
    use tower::ServiceExt;

    fn test_state(data_dir: &std::path::Path) -> AppState {
        let config = Config {
            settings_location: "backend/.env".into(),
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
        };
        let config = Arc::new(config);
        let settings = Arc::new(SettingsStore::new(&config));
        AppState { config, settings }
    }

    fn empty_dist(dir: &std::path::Path) -> std::path::PathBuf {
        let dist = dir.join("empty-dist");
        std::fs::create_dir_all(&dist).unwrap();
        dist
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
}
