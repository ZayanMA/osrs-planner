//! Runs wiki syncs in the background for the app, and reports how up to date the mirror is.
//! Port of `backend/src/wiki/service.ts`. The app's top bar asks for this status every 15
//! minutes (frontend/src/WikiSync.tsx); the recent-changes check behind it reuses its answer for
//! 10 minutes (see `changes.rs`).

use std::sync::{Arc, Mutex};

use serde::Serialize;

use super::changes::{summarise, too_old_for_changes};
use super::mirror::{iso_from_ms, now_iso, quest_files_to_refresh, read_index};
use super::{SyncContext, SyncMode, SyncProgress, SyncResult, read_checkpoint, sync_wiki};
use crate::db::db_is_current;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunningSync {
    #[serde(flatten)]
    pub progress: SyncProgress,
    #[serde(rename = "startedAt")]
    pub started_at: String,
    /// A full resync was asked for, rather than an update or a resumed download.
    pub full: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LastSync {
    pub ok: bool,
    pub message: String,
    #[serde(rename = "finishedAt")]
    pub finished_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Partial {
    #[serde(rename = "startedAt")]
    pub started_at: String,
    pub seen: u64,
    pub kept: u64,
}

/// `GET /api/wiki`. Fields are in the order the TS object builds them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WikiStatus {
    pub running: Option<RunningSync>,
    pub last: Option<LastSync>,
    /// An interrupted download that the next sync carries on from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partial: Option<Partial>,
    /// Mirrored pages edited, moved or deleted on the wiki since the last sync.
    pub outdated: u64,
    /// New pages on the wiki since the last sync, which may belong in the mirror.
    pub created: u64,
    pub available: bool,
    #[serde(rename = "syncedAt", skip_serializing_if = "Option::is_none")]
    pub synced_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pages: Option<usize>,
    /// Too old for the wiki's recent changes to say what changed: a sync compares every page's revision instead.
    pub stale: bool,
    /// The copy has no database, or one from an older version of the app: the next sync downloads everything to build it.
    #[serde(rename = "needsDatabase")]
    pub needs_database: bool,
    /// When the wiki was last asked what changed.
    #[serde(rename = "checkedAt", skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
    #[serde(rename = "checkError", skip_serializing_if = "Option::is_none")]
    pub check_error: Option<String>,
}

#[derive(Default)]
struct State {
    running: Option<RunningSync>,
    last: Option<LastSync>,
}

/// The app's wiki syncs: one at a time, in the background.
pub struct WikiService {
    pub sync: Arc<SyncContext>,
    state: Arc<Mutex<State>>,
    /// Called after a successful sync (the TS service warms the wiki map's overview here).
    after_sync: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// `n.toLocaleString("en-US")` for a whole number.
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `x.toFixed(digits)` for a non-negative number: rounds the exact value, ties going up.
pub fn to_fixed(x: f64, digits: usize) -> String {
    let exact = format!("{:.*}", digits + 80, x);
    let (kept, rest) = exact.split_at(exact.len() - 80);
    let tie = rest.starts_with('5') && rest[1..].bytes().all(|b| b == b'0');
    if tie {
        // Rust rounds an exact tie to even; JS picks the larger.
        let step = 10f64.powi(-(digits as i32));
        let up = kept.parse::<f64>().unwrap_or(x) + step;
        format!("{up:.digits$}")
    } else {
        format!("{x:.digits$}")
    }
}

fn count(n: u64, what: &str) -> String {
    format!("{} {what}{}", thousands(n), if n == 1 { "" } else { "s" })
}

/// What the app says when a sync finishes.
pub fn finished_message(r: &SyncResult) -> String {
    let message = if r.mode == SyncMode::Full {
        format!(
            "{}: {}.",
            if r.resumed == Some(true) {
                "Finished the download"
            } else {
                "Downloaded the wiki"
            },
            count(r.pages as u64, "page")
        )
    } else if let Some(fetched) = r.fetched.filter(|f| *f > 0) {
        format!(
            "Updated {}{}; {} in the copy.",
            count(fetched as u64, "changed page"),
            if r.compared == Some(true) {
                " after comparing every page"
            } else {
                ""
            },
            count(r.pages as u64, "page")
        )
    } else {
        format!(
            "Already up to date; {} in the copy.",
            count(r.pages as u64, "page")
        )
    };
    let images = if r.images.downloaded > 0 {
        format!(
            " Downloaded {} ({} MB).",
            count(r.images.downloaded, "quest guide image"),
            to_fixed(r.images.downloaded_bytes as f64 / 1e6, 1)
        )
    } else {
        String::new()
    };
    message + &images
}

impl WikiService {
    pub fn new(sync: Arc<SyncContext>) -> Self {
        Self {
            sync,
            state: Arc::default(),
            after_sync: None,
        }
    }

    /// Runs `f` after each successful sync, e.g. to count the new copy for the wiki map.
    pub fn with_after_sync(mut self, f: impl Fn() + Send + Sync + 'static) -> Self {
        self.after_sync = Some(Arc::new(f));
        self
    }

    pub async fn wiki_status(&self) -> WikiStatus {
        let index = read_index(&self.sync.wiki_dir());
        let checkpoint = read_checkpoint(&self.sync);
        let (running, last) = {
            let st = self.state.lock().unwrap();
            (st.running.clone(), st.last.clone())
        };
        let partial = checkpoint.map(|c| Partial {
            started_at: c.started_at,
            seen: c.seen,
            kept: c.kept,
        });
        let mut status = WikiStatus {
            running,
            last,
            partial,
            outdated: 0,
            created: 0,
            available: false,
            synced_at: None,
            pages: None,
            stale: false,
            needs_database: false,
            checked_at: None,
            check_error: None,
        };
        let Some(index) = index else {
            return status;
        };
        status.available = true;
        status.synced_at = Some(index.synced_at.clone());
        status.pages = Some(index.pages.len());
        status.stale = too_old_for_changes(&index);
        status.needs_database = status.running.is_none() && !db_is_current(&self.sync.wiki_dir());
        // While syncing, or when a sync is due whatever changed, there's nothing worth asking the wiki.
        if status.running.is_some() || status.stale || status.needs_database {
            return status;
        }
        match self
            .sync
            .tracker
            .changes_since(&self.sync.wiki, &index, super::changes::CHECK_TTL_MS)
            .await
        {
            Ok((changes, checked_at)) => {
                let (outdated, created) = summarise(&index, &changes);
                status.outdated = outdated;
                status.created = created;
                status.checked_at = iso_from_ms(checked_at);
                // Quest pages this version of the app reads more from count as changed, so the copy offers to update.
                status.outdated += quest_files_to_refresh(&index).len() as u64;
            }
            Err(err) => status.check_error = Some(err),
        }
        status
    }

    /// Starts a sync in the background; false if one is already running here.
    pub fn start_sync(&self, full: bool) -> bool {
        let started_at = now_iso();
        {
            let mut st = self.state.lock().unwrap();
            if st.running.is_some() {
                return false;
            }
            st.running = Some(RunningSync {
                progress: SyncProgress {
                    mode: if full {
                        SyncMode::Full
                    } else {
                        SyncMode::Incremental
                    },
                    phase: "Starting".to_string(),
                    done: 0,
                    total: None,
                    estimated: None,
                    resumed_from: None,
                    kept: None,
                },
                started_at: started_at.clone(),
                full,
            });
        }
        let sync = self.sync.clone();
        let state = self.state.clone();
        let after_sync = self.after_sync.clone();
        tokio::spawn(async move {
            let on_progress = {
                let state = state.clone();
                move |p: SyncProgress| {
                    state.lock().unwrap().running = Some(RunningSync {
                        progress: p,
                        started_at: started_at.clone(),
                        full,
                    });
                }
            };
            let result = sync_wiki(&sync, full, &on_progress).await;
            let last = match result {
                Ok(r) => {
                    // Count the new copy for the wiki map's overview now, as part of the sync, not on the map's next visit.
                    if let Some(f) = &after_sync {
                        f();
                    }
                    LastSync {
                        ok: true,
                        message: finished_message(&r),
                        finished_at: now_iso(),
                    }
                }
                Err(err) => {
                    tracing::error!("[wiki sync] {err}");
                    LastSync {
                        ok: false,
                        message: err.to_string(),
                        finished_at: now_iso(),
                    }
                }
            };
            let mut st = state.lock().unwrap();
            st.last = Some(last);
            st.running = None;
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_print_as_js_does() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(to_fixed(0.25, 1), "0.3");
        assert_eq!(to_fixed(0.35, 1), "0.3"); // 0.35 is just under in binary
        assert_eq!(to_fixed(1.25, 1), "1.3");
        assert_eq!(to_fixed(14.04, 1), "14.0");
        assert_eq!(to_fixed(0.0, 1), "0.0");
    }
}
