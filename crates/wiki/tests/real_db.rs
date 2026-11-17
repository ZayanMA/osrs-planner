//! Opens the real wiki.db from `backend/data/wiki` (a full sync, schema version 7) and runs a few
//! `wiki_query`-shaped queries against it. Skipped (not failed) when that data isn't present —
//! it's real, ~200MB mirror data that isn't checked in, so CI and other worktrees won't have it;
//! see the #83 brief's "parity verification" and `crates/wiki/parity/` for the full comparison
//! against the TS backend over the same copy.

use std::path::{Path, PathBuf};

use planner_wiki::{QueryResult, SCHEMA_VERSION, db_is_current, query_wiki_db, simple_job};

/// `backend/data/wiki/wiki.db` relative to the repo root this crate sits under
/// (`crates/wiki/../../backend/data/wiki`) — only present in a full checkout that's run a wiki
/// sync, never in a worktree or CI.
fn real_wiki_dir() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("WIKI_DB_DIR") {
        return Some(PathBuf::from(p));
    }
    let candidate = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../backend/data/wiki");
    candidate.join("wiki.db").exists().then_some(candidate)
}

#[test]
fn opens_a_real_mirror_and_runs_wiki_query() {
    let Some(dir) = real_wiki_dir() else {
        eprintln!(
            "skipping: no real wiki.db found (set WIKI_DB_DIR or run from a checkout with backend/data/wiki synced)"
        );
        return;
    };

    assert!(
        db_is_current(&dir),
        "expected a schema v{SCHEMA_VERSION} database"
    );

    let file = planner_wiki::db_path(&dir);
    match query_wiki_db(simple_job(
        file.clone(),
        "SELECT title FROM pages WHERE title = 'Dragon Slayer II'",
        false,
    )) {
        QueryResult::Rows { rows, .. } => assert_eq!(rows.len(), 1),
        QueryResult::Error { error } => panic!("unexpected error: {error}"),
    }

    match query_wiki_db(simple_job(
        file.clone(),
        "SELECT COUNT(*) FROM sections_fts WHERE sections_fts MATCH 'fish'",
        false,
    )) {
        QueryResult::Rows { rows, .. } => assert!(!rows.is_empty()),
        QueryResult::Error { error } => panic!("unexpected error: {error}"),
    }

    // The join across pages/fields the quest guide and tracker rely on.
    match query_wiki_db(simple_job(
        file,
        "SELECT p.title FROM pages p JOIN fields f ON f.title = p.title WHERE f.field = 'members' AND f.value = 'Yes' LIMIT 1",
        false,
    )) {
        QueryResult::Rows { rows, .. } => assert_eq!(rows.len(), 1),
        QueryResult::Error { error } => panic!("unexpected error: {error}"),
    }
}
