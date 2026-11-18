//! `planner-state`: the player's own data, ported from `backend/src/chats.ts`, `plans.ts` and
//! `quests.ts` (#87). Chats (`data/chats`), goal plans (`data/plans`) and quest tracking
//! (`data/quest-tracking`), with the quest guides they're built on, read from the local wiki copy.
//!
//! The files on disk are the TS backend's, byte for byte: each chat, plan and tracking entry is kept
//! as a JSON object whose keys stay in the order they were first set (see [`js`]), so a file the
//! Rust backend rewrites comes out the same as the TS one would, and either backend can read the
//! other's. One [`StateContext`] per server holds the caches the TS modules kept at module level.

pub mod chats;
pub mod js;
pub mod plans;
pub mod quests;
pub mod wiki_local;
pub mod zod;

use planner_osrs::OsrsContext;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

pub use plans::{Check, Evaluation};
pub use quests::QuestError;

/// What the TS modules threw. [`StateError::Quest`] is `QuestError` (an unknown quest or group:
/// the routes answer 404, or 400 for a plan's quests), [`StateError::InvalidId`] the "Invalid chat
/// id"/"Invalid plan id" errors index.ts's error handler turns into a 400, and anything else a 500.
#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error("{0}")]
    Quest(String),
    #[error("{0}")]
    InvalidId(&'static str),
    #[error("{0}")]
    Other(String),
}

impl StateError {
    pub fn other(err: impl std::fmt::Display) -> Self {
        StateError::Other(err.to_string())
    }
}

impl From<std::io::Error> for StateError {
    fn from(err: std::io::Error) -> Self {
        StateError::Other(err.to_string())
    }
}

impl From<serde_json::Error> for StateError {
    fn from(err: serde_json::Error) -> Self {
        StateError::Other(err.to_string())
    }
}

impl From<rusqlite::Error> for StateError {
    fn from(err: rusqlite::Error) -> Self {
        StateError::Other(err.to_string())
    }
}

impl From<planner_wiki::WikiDbError> for StateError {
    fn from(err: planner_wiki::WikiDbError) -> Self {
        StateError::Other(err.to_string())
    }
}

pub type Result<T> = std::result::Result<T, StateError>;

/// Shared state for one server: where the data lives, the osrs client (players, prices), the local
/// wiki copy's caches, and the per-player locks and change broadcasts for quest tracking.
pub struct StateContext {
    pub(crate) data_dir: PathBuf,
    pub(crate) osrs: Arc<OsrsContext>,
    pub(crate) wiki: wiki_local::LocalWiki,
    /// When each account was last fetched, by lower-cased username (`plans.ts`'s `fetchedAt`).
    pub(crate) fetched_at: Mutex<HashMap<String, (std::time::Instant, String)>>,
    /// One change at a time per tracking file (`quests.ts`'s `queues`).
    tracking_locks: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
    /// Writes to a chat or plan file, one at a time: two at once would share its `.tmp` file.
    file_locks: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
    /// Who's listening for each tracking file's changes (`quests.ts`'s `changes` emitter).
    changes: Mutex<HashMap<PathBuf, broadcast::Sender<()>>>,
}

impl StateContext {
    /// `data_dir` is the config's data folder (chats, plans, quest-tracking and the wiki copy
    /// live under it).
    pub fn new(data_dir: impl Into<PathBuf>, osrs: Arc<OsrsContext>) -> Self {
        let data_dir = data_dir.into();
        Self {
            wiki: wiki_local::LocalWiki::new(data_dir.join("wiki")),
            data_dir,
            osrs,
            fetched_at: Mutex::new(HashMap::new()),
            tracking_locks: Mutex::new(HashMap::new()),
            file_locks: Mutex::new(HashMap::new()),
            changes: Mutex::new(HashMap::new()),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// The local wiki copy (`data/wiki`) and its caches.
    pub fn wiki(&self) -> &wiki_local::LocalWiki {
        &self.wiki
    }

    /// The osrs client the player lookups and prices go through.
    pub fn osrs(&self) -> &Arc<OsrsContext> {
        &self.osrs
    }

    pub(crate) fn tracking_lock(&self, file: &Path) -> Arc<tokio::sync::Mutex<()>> {
        self.tracking_locks
            .lock()
            .unwrap()
            .entry(file.to_path_buf())
            .or_default()
            .clone()
    }

    /// Writes a chat or plan file, holding that file's lock for the write.
    pub(crate) fn write_file(&self, file: &Path, value: &serde_json::Value) -> Result<()> {
        let lock = self
            .file_locks
            .lock()
            .unwrap()
            .entry(file.to_path_buf())
            .or_default()
            .clone();
        let _held = lock.lock().unwrap();
        js::write_json_atomic(file, value)?;
        Ok(())
    }

    /// Hears each saved change to a player's tracking (`onTrackingChange`). "Some Player" and
    /// "some_player" share a file, so they share changes too. Dropping the receiver stops listening.
    pub fn on_tracking_change(&self, username: &str) -> broadcast::Receiver<()> {
        let file = quests::tracking_file(self, username);
        self.changes
            .lock()
            .unwrap()
            .entry(file)
            .or_insert_with(|| broadcast::channel(64).0)
            .subscribe()
    }

    /// Tells everyone listening to a player's tracking that it changed. Called after every saved
    /// change; also for anything else that changes what their overview shows (the Quest State
    /// Exporter rewriting its file).
    pub fn notify_tracking_change(&self, username: &str) {
        let file = quests::tracking_file(self, username);
        self.notify_file(&file);
    }

    pub(crate) fn notify_file(&self, file: &Path) {
        let mut changes = self.changes.lock().unwrap();
        if let Some(tx) = changes.get(file) {
            if tx.receiver_count() == 0 {
                changes.remove(file);
            } else {
                let _ = tx.send(());
            }
        }
    }
}
