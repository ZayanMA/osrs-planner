//! Tracks what has changed on the wiki since the mirror was last synced, using the wiki's recent
//! changes feed. Each check only asks for changes newer than the previous check, so keeping up
//! costs about one request no matter how old the mirror is. Port of `backend/src/wiki/changes.ts`.

use std::sync::Mutex;
use std::time::Duration;

use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::Value;

use super::WikiClient;
use super::mirror::{IndexEntry, WikiIndex, iso_from_ms, now_iso, now_ms, parse_iso_ms};
use planner_osrs::wiki_api::Params;

/// Recent changes only go back so far; older mirrors are compared with the wiki page by page instead.
pub const INCREMENTAL_MAX_AGE_DAYS: f64 = 25.0;
/// Checks within this long of the last one reuse its answer.
pub const CHECK_TTL_MS: i64 = 10 * 60_000;
/// Edits can show up in recent changes a little after their timestamp, so each check overlaps the last.
const OVERLAP_MS: i64 = 5 * 60_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// Newest revision seen; 0 when the only changes were log events.
    pub revid: u64,
    /// Moved, deleted, imported etc.: the page needs re-fetching whatever its revision.
    pub logged: bool,
    pub created: bool,
    /// Whether the newest revision is a redirect.
    pub redirect: bool,
    /// Newest change, ISO.
    pub timestamp: String,
}

pub type Changes = IndexMap<String, Change>;

struct Tracker {
    synced_at: String,
    /// Changes up to here have been fetched.
    checked_until: String,
    checked_at: i64,
    changes: Changes,
    /// Bumped by every finished check, so callers that waited on one in flight share its answer.
    generation: u64,
}

#[derive(Deserialize)]
struct RecentChange {
    #[serde(rename = "type")]
    kind: String,
    title: String,
    #[serde(default)]
    revid: u64,
    timestamp: String,
    #[serde(default)]
    redirect: bool,
    #[serde(default)]
    logparams: Value,
}

#[derive(Deserialize)]
struct RecentChangesResponse {
    query: RecentChangesQuery,
    #[serde(rename = "continue")]
    cont: Option<Params>,
}

#[derive(Deserialize)]
struct RecentChangesQuery {
    recentchanges: Vec<RecentChange>,
}

/// The recent-changes tracker, shared by the app's status checks and its incremental syncs (one per
/// process, as changes.ts's module state is).
#[derive(Default)]
pub struct ChangeTracker {
    tracker: Mutex<Option<Tracker>>,
    /// Held while a check runs: concurrent callers share one check.
    in_flight: tokio::sync::Mutex<()>,
}

pub fn mirror_age_days(index: &WikiIndex) -> f64 {
    match parse_iso_ms(&index.synced_at) {
        Some(ms) => (now_ms() - ms) as f64 / 86_400_000.0,
        None => f64::NAN,
    }
}

/// Too old for the recent changes feed to say everything that changed since.
pub fn too_old_for_changes(index: &WikiIndex) -> bool {
    mirror_age_days(index) >= INCREMENTAL_MAX_AGE_DAYS
}

fn note(changes: &mut Changes, title: &str, rc: &RecentChange, via_log: bool) {
    let logged = via_log || rc.kind == "log";
    let created = rc.kind == "new";
    match changes.get_mut(title) {
        // Results come newest first, so the first one seen decides redirect and timestamp.
        None => {
            changes.insert(
                title.to_string(),
                Change {
                    revid: rc.revid,
                    logged,
                    created,
                    redirect: rc.redirect,
                    timestamp: rc.timestamp.clone(),
                },
            );
        }
        Some(seen) => {
            seen.revid = seen.revid.max(rc.revid);
            seen.logged |= logged;
            seen.created |= created;
        }
    }
}

impl ChangeTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every title changed on the wiki since the index was synced, checking again if the last
    /// check is older than `max_age_ms`. Concurrent callers share one check. Returns the changes
    /// and when they were last checked (ms since the epoch).
    pub async fn changes_since(
        &self,
        wiki: &WikiClient,
        index: &WikiIndex,
        max_age_ms: i64,
    ) -> Result<(Changes, i64), String> {
        let generation = {
            let mut t = self.tracker.lock().unwrap();
            if t.as_ref().is_none_or(|t| t.synced_at != index.synced_at) {
                *t = Some(Tracker {
                    synced_at: index.synced_at.clone(),
                    checked_until: index.synced_at.clone(),
                    checked_at: 0,
                    changes: Changes::new(),
                    generation: 0,
                });
            }
            let t = t.as_ref().unwrap();
            (now_ms() - t.checked_at >= max_age_ms).then_some(t.generation)
        };
        if let Some(generation) = generation {
            let _running = self.in_flight.lock().await;
            // A check that finished while this one waited is the answer this one shares.
            let current = self
                .tracker
                .lock()
                .unwrap()
                .as_ref()
                .filter(|t| t.synced_at == index.synced_at)
                .map(|t| t.generation);
            if current == Some(generation) {
                self.refresh(wiki, &index.synced_at).await?;
            }
        }
        let t = self.tracker.lock().unwrap();
        let t = t.as_ref().expect("set above");
        Ok((t.changes.clone(), t.checked_at))
    }

    async fn refresh(&self, wiki: &WikiClient, synced_at: &str) -> Result<(), String> {
        let started = now_iso();
        let checked_until = self
            .tracker
            .lock()
            .unwrap()
            .as_ref()
            .map(|t| t.checked_until.clone())
            .unwrap_or_default();
        let since = parse_iso_ms(&checked_until)
            .and_then(|ms| iso_from_ms(ms - OVERLAP_MS))
            .ok_or_else(|| "Invalid time value".to_string())?;
        let mut cont = Params::new();
        loop {
            let mut params: Vec<(&str, &str)> = vec![
                ("list", "recentchanges"),
                ("rcnamespace", "0"),
                ("rcend", &since),
                ("rcprop", "title|ids|loginfo|redirect|timestamp"),
                ("rctype", "edit|new|log"),
                ("rclimit", "max"),
            ];
            params.extend(cont.iter().map(|(k, v)| (k.as_str(), v.as_str())));
            let res: RecentChangesResponse = wiki.api(&params).await.map_err(|e| e.to_string())?;
            {
                let mut t = self.tracker.lock().unwrap();
                // Noted as they come, like the TS tracker, unless the copy was replaced meanwhile.
                if let Some(t) = t.as_mut().filter(|t| t.synced_at == synced_at) {
                    for rc in &res.query.recentchanges {
                        note(&mut t.changes, &rc.title, rc, false);
                        if let Some(target) =
                            rc.logparams.get("target_title").and_then(Value::as_str)
                            && !target.is_empty()
                        {
                            note(&mut t.changes, target, rc, true);
                        }
                    }
                }
            }
            match res.cont {
                None => break,
                Some(next) => {
                    cont = next;
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
            }
        }
        let mut t = self.tracker.lock().unwrap();
        if let Some(t) = t.as_mut().filter(|t| t.synced_at == synced_at) {
            t.checked_until = started;
            t.checked_at = now_ms();
            t.generation += 1;
        }
        Ok(())
    }
}

/// Whether a change still needs fetching, given what the mirror holds for that title.
pub fn is_pending(change: &Change, entry: Option<&IndexEntry>) -> bool {
    match entry {
        None => true,
        Some(e) => change.logged || change.revid > e.revid,
    }
}

/// Subpages the mirror never keeps; see classify().
fn skipped_subpage(title: &str) -> bool {
    title.contains('/')
        && !(title.starts_with("Money making guide/")
            || title.ends_with("/Strategies")
            || title.ends_with("/Quick guide"))
}

/// What the changes mean for the mirror, for showing whether it needs a sync: (outdated, created).
pub fn summarise(index: &WikiIndex, changes: &Changes) -> (u64, u64) {
    let by_title: std::collections::HashMap<&str, &IndexEntry> =
        index.pages.iter().map(|p| (p.title.as_str(), p)).collect();
    let mut outdated = 0;
    let mut created = 0;
    for (title, change) in changes {
        match by_title.get(title.as_str()) {
            Some(entry) => {
                if is_pending(change, Some(entry)) {
                    outdated += 1;
                }
            }
            None => {
                if change.created
                    && !change.redirect
                    && !skipped_subpage(title)
                    && change.timestamp.as_str() >= index.synced_at.as_str()
                {
                    created += 1;
                }
            }
        }
    }
    (outdated, created)
}
