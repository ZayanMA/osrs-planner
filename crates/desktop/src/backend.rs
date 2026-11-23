//! Runs the planner's server inside the app: each start gets its own tokio runtime, so stopping
//! it (on quit, or to apply new settings) also ends everything the server started — open
//! streams, chats in progress and the `claude` processes they run.
//!
//! Start and stop block, so call them from a plain thread: not the UI thread (it would freeze
//! the window) and not from inside a tokio runtime (a runtime can't be shut down from one).

use crate::home;
use crate::logging::LogFile;
use osrs_planner::{DesktopActions, ServerHandle, StartOptions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long quitting (or restarting) waits for the server to stop, at most.
pub const STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// Of that, how long in-flight requests get to finish before the rest is cancelled.
const GRACE: Duration = Duration::from_millis(1500);

struct Running {
    runtime: tokio::runtime::Runtime,
    server: ServerHandle,
}

pub struct Backend {
    home: PathBuf,
    /// The environment the app started with. Settings in it win over config.env's, as they did
    /// for the Electron app's backend (dotenv doesn't override the environment).
    env: HashMap<String, String>,
    log: LogFile,
    running: Mutex<Option<Running>>,
    /// Set while a stop is under way, so the watcher doesn't take it for a crash.
    stopping: Mutex<bool>,
    /// What the planner's Settings dialog can ask the app to do (#100), set once the app is up.
    desktop: OnceLock<Arc<dyn DesktopActions>>,
}

impl Backend {
    pub fn new(home: PathBuf, env: HashMap<String, String>, log: LogFile) -> Backend {
        Backend {
            home,
            env,
            log,
            running: Mutex::new(None),
            stopping: Mutex::new(false),
            desktop: OnceLock::new(),
        }
    }

    /// Hands the server the app's own actions; every start after this passes them on.
    pub fn set_desktop(&self, actions: Arc<dyn DesktopActions>) {
        let _ = self.desktop.set(actions);
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn config_file(&self) -> PathBuf {
        home::config_file(&self.home)
    }

    pub fn log_file(&self) -> &Path {
        self.log.path()
    }

    /// The running server's URL.
    pub fn url(&self) -> Option<String> {
        self.running
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| r.server.url().to_string())
    }

    /// Starts the server (stopping the current one first, if any) and returns its URL once it's
    /// listening. The error is what to tell the user.
    pub fn start(&self) -> Result<String, String> {
        self.stop(STOP_TIMEOUT);
        home::ensure_home(&self.home).map_err(|e| {
            format!(
                "Couldn't set up the app's folder {}: {e}",
                self.home.display()
            )
        })?;
        if let Err(err) = self.log.rotate() {
            eprintln!("Couldn't open {}: {err}", self.log.path().display());
        }
        let (config, env_file) = planner_core::config::load_for_home(&self.home, &self.env);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("planner-server")
            .build()
            .map_err(|e| format!("Couldn't start the server's runtime: {e}"))?;
        let started = runtime.block_on(osrs_planner::start(StartOptions {
            config,
            env_file: env_file.path,
            dist: osrs_planner::dist_dir(),
            desktop: self.desktop.get().cloned(),
        }));
        match started {
            Ok(server) => {
                self.log.line(&format!(
                    "osrs-planner listening on {}",
                    server.listen_url()
                ));
                let url = server.url().to_string();
                *self.running.lock().unwrap() = Some(Running { runtime, server });
                Ok(url)
            }
            Err(err) => {
                let message = err.to_string();
                for line in message.lines() {
                    self.log.line(line);
                }
                runtime.shutdown_timeout(Duration::from_secs(1));
                Err(message)
            }
        }
    }

    /// Stops the server, taking at most `timeout`; returns how long it took. Does nothing if it
    /// isn't running.
    pub fn stop(&self, timeout: Duration) -> Duration {
        let began = Instant::now();
        let Some(Running { runtime, server }) = self.running.lock().unwrap().take() else {
            return Duration::ZERO;
        };
        *self.stopping.lock().unwrap() = true;
        let graceful = runtime.block_on(server.shutdown(GRACE.min(timeout)));
        // Whatever is still running (an open stream, a chat in progress) is cancelled; blocking
        // work that can't be interrupted gets the rest of the time.
        runtime.shutdown_timeout(timeout.saturating_sub(began.elapsed()));
        let took = began.elapsed();
        self.log.line(&format!(
            "Server stopped in {} ms{}",
            took.as_millis(),
            if graceful {
                ""
            } else {
                " (open connections were closed)"
            }
        ));
        *self.stopping.lock().unwrap() = false;
        took
    }

    /// Whether the server stopped by itself (it was started, nobody stopped it, and it isn't
    /// serving any more).
    pub fn died(&self) -> bool {
        if *self.stopping.lock().unwrap() {
            return false;
        }
        let mut running = self.running.lock().unwrap();
        let dead = running.as_ref().is_some_and(|r| r.server.is_finished());
        if dead && let Some(Running { runtime, .. }) = running.take() {
            runtime.shutdown_background();
        }
        dead
    }

    /// The end of the log, for the "stopped unexpectedly" message: the last 15 lines.
    pub fn log_tail(&self) -> String {
        let text = std::fs::read_to_string(self.log.path()).unwrap_or_default();
        let lines: Vec<&str> = text.trim().lines().collect();
        lines[lines.len().saturating_sub(15)..].join("\n")
    }
}
