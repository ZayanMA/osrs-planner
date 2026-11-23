//! Port of `backend/src/osrs/questExport.ts`.
//!
//! Quest states written on this machine by the Quest State Exporter RuneLite plugin
//! (github.com/iamthecodeDECODEDORG/runelite-quest-state-exporter, on the Plugin Hub). It writes
//! `~/.runelite/quest-state-exporter/<name>.json` atomically after login, on any quest change,
//! and every 5 minutes. Quest names are RuneLite's, the same ones WikiSync reports.
//!
//! The watcher deviates from the TS version on purpose: `questExport.ts` polls the file's mtime
//! every 2 seconds (`fs.watch` misses atomic renames on some platforms and can't watch a folder
//! the plugin hasn't created yet). The Rust port instead uses the `notify` crate (inotify/FSEvents/
//! ReadDirectoryChangesW), which reports a change within milliseconds rather than up to 2 seconds,
//! while keeping the same "wait for the directory, then watch" fallback for a not-yet-existing
//! plugin folder. The observable contract — `onChange` fires once per rewrite, with the freshly
//! read export, and never for the state the caller already had — is unchanged.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::player::QuestLists;

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QuestExport {
    /// When the plugin wrote the file (ISO).
    pub timestamp: String,
    pub quest_points: i64,
    pub quests: QuestLists,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportFile {
    schema_version: String,
    timestamp_iso: String,
    quests: ExportQuests,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportQuests {
    quest_points: i64,
    entries: Vec<ExportEntry>,
}

#[derive(Debug, Deserialize)]
struct ExportEntry {
    name: String,
    state: String,
}

pub fn quest_export_dir(runelite_dir: &Path) -> PathBuf {
    runelite_dir.join("quest-state-exporter")
}

/// The plugin swaps any character outside `[a-zA-Z0-9 _-]` for `_` (in-game names use
/// non-breaking spaces).
fn normalise(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_was_space = false;
    for ch in name.to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_was_space = false;
        } else if !last_was_space {
            out.push(' ');
            last_was_space = true;
        }
    }
    out.trim().to_string()
}

/// The export file for this account, matched loosely since players type names in any case or
/// spacing. `None` when the plugin isn't installed (no such folder) or hasn't written this
/// account's file yet.
pub async fn find_export_file(runelite_dir: &Path, username: &str) -> Option<PathBuf> {
    let dir = quest_export_dir(runelite_dir);
    let mut entries = tokio::fs::read_dir(&dir).await.ok()?;
    let want = normalise(username);
    while let Ok(Some(entry)) = entries.next_entry().await {
        let file_name = entry.file_name();
        let file_name = file_name.to_string_lossy();
        if let Some(stem) = file_name.strip_suffix(".json")
            && normalise(stem) == want
        {
            return Some(dir.join(file_name.as_ref()));
        }
    }
    None
}

/// Synchronous twin of [`find_export_file`], used by the blocking watcher thread.
fn find_export_file_sync(dir: &Path, want: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let file_name = file_name.to_string_lossy();
        if let Some(stem) = file_name.strip_suffix(".json")
            && normalise(stem) == want
        {
            return Some(dir.join(file_name.as_ref()));
        }
    }
    None
}

fn parse_export(body: &str, file: &Path) -> Option<QuestExport> {
    let data: ExportFile = match serde_json::from_str(body) {
        Ok(d) => d,
        Err(err) => {
            tracing::warn!("[quest-export] couldn't read {}: {err}", file.display());
            return None;
        }
    };
    if !data.schema_version.starts_with("1.") {
        tracing::warn!(
            "[quest-export] {}: unsupported schema {}",
            file.display(),
            data.schema_version
        );
        return None;
    }
    let by_state = |state: &str| {
        data.quests
            .entries
            .iter()
            .filter(|q| q.state == state)
            .map(|q| q.name.clone())
            .collect::<Vec<_>>()
    };
    Some(QuestExport {
        timestamp: data.timestamp_iso,
        quest_points: data.quests.quest_points,
        quests: QuestLists {
            completed: by_state("FINISHED"),
            in_progress: by_state("IN_PROGRESS"),
            not_started: by_state("NOT_STARTED"),
        },
    })
}

pub async fn read_export_file(file: &Path) -> Option<QuestExport> {
    let body = match tokio::fs::read_to_string(file).await {
        Ok(b) => b,
        Err(err) => {
            tracing::warn!("[quest-export] couldn't read {}: {err}", file.display());
            return None;
        }
    };
    parse_export(&body, file)
}

fn read_export_file_sync(file: &Path) -> Option<QuestExport> {
    let body = std::fs::read_to_string(file).ok()?;
    parse_export(&body, file)
}

pub async fn read_quest_export(runelite_dir: &Path, username: &str) -> Option<QuestExport> {
    let file = find_export_file(runelite_dir, username).await;
    match file {
        Some(f) => read_export_file(&f).await,
        None => None,
    }
}

/// Starts watching `username`'s export file under `runelite_dir` on a background thread, and
/// returns a receiver that yields a [`QuestExport`] each time the plugin rewrites the file (never
/// for the state the account was already in when watching started). Dropping the receiver stops
/// the watcher.
pub fn watch(runelite_dir: PathBuf, username: String) -> UnboundedReceiver<QuestExport> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || watch_loop_blocking(runelite_dir, username, tx));
    rx
}

fn watch_loop_blocking(
    runelite_dir: PathBuf,
    username: String,
    tx: tokio::sync::mpsc::UnboundedSender<QuestExport>,
) {
    use notify::Watcher;

    let want = normalise(&username);
    let dir = quest_export_dir(&runelite_dir);

    // The plugin's folder may not exist yet (never installed, or never logged in with it).
    // Poll for it rather than giving up, matching the TS watcher's willingness to pick up a
    // plugin that gets installed/used after the server already started watching.
    while !dir.is_dir() {
        if tx.is_closed() {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }

    let (watch_tx, watch_rx) = std::sync::mpsc::channel();
    let mut watcher = match notify::recommended_watcher(watch_tx) {
        Ok(w) => w,
        Err(err) => {
            tracing::warn!(
                "[quest-export] couldn't start watching {}: {err}",
                dir.display()
            );
            return;
        }
    };
    if let Err(err) = watcher.watch(&dir, notify::RecursiveMode::NonRecursive) {
        tracing::warn!("[quest-export] couldn't watch {}: {err}", dir.display());
        return;
    }

    // Baseline: the caller already has the current state (from `get_player`), so the first
    // observed state should never be emitted, only genuine changes after this point.
    let mut last_timestamp = find_export_file_sync(&dir, &want)
        .and_then(|f| read_export_file_sync(&f))
        .map(|e| e.timestamp);

    loop {
        if tx.is_closed() {
            return;
        }
        match watch_rx.recv_timeout(Duration::from_secs(1)) {
            Ok(Ok(event)) => {
                if !is_relevant(&event) {
                    continue;
                }
                // A short settle delay lets an atomic rename (write temp file, then rename over
                // the real one) finish before we read.
                std::thread::sleep(Duration::from_millis(50));
                if let Some(file) = find_export_file_sync(&dir, &want)
                    && let Some(exp) = read_export_file_sync(&file)
                    && last_timestamp.as_deref() != Some(exp.timestamp.as_str())
                {
                    last_timestamp = Some(exp.timestamp.clone());
                    if tx.send(exp).is_err() {
                        return;
                    }
                }
            }
            Ok(Err(err)) => {
                tracing::warn!("[quest-export] watch error: {err}");
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn is_relevant(event: &notify::Event) -> bool {
    use notify::EventKind;
    matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Any
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Instant;

    fn export_body(timestamp: &str) -> String {
        format!(
            r#"{{"schemaVersion":"1.0","timestampIso":"{timestamp}","rsn":"Lynx Titan","quests":{{"questPoints":293,"entries":[
                {{"id":"1","name":"Cook's Assistant","state":"FINISHED"}},
                {{"id":"2","name":"Demon Slayer","state":"IN_PROGRESS"}},
                {{"id":"3","name":"Dragon Slayer I","state":"NOT_STARTED"}}
            ]}}}}"#
        )
    }

    #[tokio::test]
    async fn normalise_matches_loosely_cased_and_spaced_names() {
        let dir = tempfile::tempdir().unwrap();
        let export_dir = quest_export_dir(dir.path());
        fs::create_dir_all(&export_dir).unwrap();
        fs::write(
            export_dir.join("Lynx_Titan.json"),
            export_body("2024-01-01T00:00:00Z"),
        )
        .unwrap();

        let file = find_export_file(dir.path(), "lynx titan").await;
        assert!(file.is_some());
        let exp = read_export_file(&file.unwrap()).await.unwrap();
        assert_eq!(exp.quest_points, 293);
        assert_eq!(exp.quests.completed, vec!["Cook's Assistant".to_string()]);
        assert_eq!(exp.quests.in_progress, vec!["Demon Slayer".to_string()]);
        assert_eq!(exp.quests.not_started, vec!["Dragon Slayer I".to_string()]);
    }

    #[tokio::test]
    async fn missing_plugin_folder_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        assert!(find_export_file(dir.path(), "anyone").await.is_none());
        assert_eq!(read_quest_export(dir.path(), "anyone").await, None);
    }

    #[tokio::test]
    async fn unsupported_schema_version_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let export_dir = quest_export_dir(dir.path());
        fs::create_dir_all(&export_dir).unwrap();
        let body = r#"{"schemaVersion":"2.0","timestampIso":"2024-01-01T00:00:00Z","rsn":"x","quests":{"questPoints":0,"entries":[]}}"#;
        fs::write(export_dir.join("x.json"), body).unwrap();
        let file = find_export_file(dir.path(), "x").await.unwrap();
        assert!(read_export_file(&file).await.is_none());
    }

    #[tokio::test]
    async fn watch_emits_a_change_within_a_second_of_an_edit() {
        let dir = tempfile::tempdir().unwrap();
        let export_dir = quest_export_dir(dir.path());
        fs::create_dir_all(&export_dir).unwrap();
        let file = export_dir.join("Lynx_Titan.json");
        fs::write(&file, export_body("2024-01-01T00:00:00Z")).unwrap();

        let mut rx = watch(dir.path().to_path_buf(), "Lynx Titan".to_string());

        // Give the watcher time to read the baseline before we edit.
        tokio::time::sleep(Duration::from_millis(300)).await;
        fs::write(&file, export_body("2024-01-01T00:05:00Z")).unwrap();

        let started = Instant::now();
        let received = tokio::time::timeout(Duration::from_secs(1), rx.recv())
            .await
            .expect("expected a change within a second")
            .expect("channel stayed open");
        assert_eq!(received.timestamp, "2024-01-01T00:05:00Z");
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
