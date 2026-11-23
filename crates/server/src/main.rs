//! The `osrs-planner` binary: `osrs-planner` serves the planner (see the library, `src/lib.rs`),
//! `osrs-planner wiki sync [--full]` and `osrs-planner wiki eval [...]` run those jobs.

use osrs_planner::{StartOptions, dist_dir};
use planner_core::config;
use planner_core::settings::SettingsStore;
use planner_osrs::OsrsContext;
use planner_wiki::sync::SyncContext;
use std::sync::Arc;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let (cfg, env_file) = config::load();
    // `osrs-planner wiki sync [--full]` and `osrs-planner wiki eval [...]`, in place of
    // `npm run wiki:sync`/`npm run wiki:eval`.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("wiki") {
        match args.get(1).map(String::as_str) {
            Some("sync") => {
                let sync = SyncContext::from_config(&cfg);
                std::process::exit(planner_wiki::sync::cli::run(&sync, &args[2..]).await);
            }
            Some("eval") => {
                let cfg = Arc::new(cfg);
                let settings = Arc::new(SettingsStore::new(&cfg));
                let osrs = Arc::new(OsrsContext::new(&cfg));
                let state = Arc::new(planner_state::StateContext::new(
                    &cfg.data_dir,
                    osrs.clone(),
                ));
                std::process::exit(
                    planner_eval::cli_run(&args[2..], &cfg, settings, osrs, state).await,
                );
            }
            _ => {
                eprintln!("Usage: osrs-planner wiki sync [--full] | osrs-planner wiki eval [...]");
                std::process::exit(2);
            }
        }
    }

    let mut server = match osrs_planner::start(StartOptions {
        config: cfg,
        env_file: env_file.path,
        dist: dist_dir(),
        desktop: None,
    })
    .await
    {
        Ok(server) => server,
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(1);
        }
    };
    println!("osrs-planner listening on {}", server.listen_url());

    tokio::select! {
        result = server.stopped() => result.expect("server error"),
        () = shutdown_signal() => {
            server.begin_shutdown();
            server.stopped().await.expect("server error");
        }
    }
}

/// Waits for SIGINT (ctrl-c) or SIGTERM (Windows: just ctrl-c), then lets `axum::serve` finish
/// in-flight requests before exiting. A 3-second hard exit backstops that in case something
/// (like an open SSE stream) keeps a graceful shutdown from ever finishing — matching
/// index.ts's `shutdown()`, which force-closes sockets and sets the same timeout.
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
