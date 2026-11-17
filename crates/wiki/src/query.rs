//! Port of `backend/src/wiki/query.ts` and `backend/src/wiki/queryWorker.ts`: running read-only
//! SQL against the wiki database for `wiki_query`.
//!
//! The TS version forks a child process per query so a slow one can be killed after 5s without
//! blocking the server (`node:sqlite`'s `DatabaseSync` can't be interrupted from another thread or
//! worker while it's busy in native code). `rusqlite`'s `InterruptHandle` (a thin wrapper over
//! `sqlite3_interrupt`) can stop a running query from another thread, so this port uses a timer
//! thread instead of a subprocess — no process spawn per query, which is the biggest speed gain
//! #83 calls for.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use regex::Regex;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, ErrorCode};
use serde_json::Value as Json;

use crate::db::read_db;
use crate::f2p::FREE_TO_PLAY_VIEWS;
use crate::types::{MoneyMakerRow, QueryPlayer};

const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_ROWS: usize = 200;
/// Roughly what the model gets back at most; longer results are cut to whole rows.
const MAX_CHARS: usize = 10_000;

/// Mirrors `QueryJob` in `query.ts`. `file` is the path to `wiki.db` to open read-only.
pub struct QueryJob {
    pub file: PathBuf,
    pub sql: String,
    pub player: Option<QueryPlayer>,
    /// Only loaded when the query uses the `money_maker` tables (same `/money_maker/i` check as
    /// the TS caller, applied by whoever builds the job — see `query_wiki_db`).
    pub money_makers: Option<Vec<MoneyMakerRow>>,
    /// Free-to-play mode: hide members pages and money makers (see `f2p.rs`).
    pub free_to_play: bool,
    pub max_rows: usize,
}

/// Mirrors the `QueryResult` union in `query.ts`.
pub enum QueryResult {
    Rows {
        columns: Vec<String>,
        rows: Vec<Vec<Json>>,
        row_count: usize,
        more: bool,
        truncated: bool,
    },
    Error {
        error: String,
    },
}

pub fn database_available(file: &Path) -> bool {
    file.exists()
}

fn strip_strings(sql: &str) -> String {
    static RE: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"'(?:[^']|'')*'").unwrap());
    RE.replace_all(sql, "").into_owned()
}

/// Checks the SQL the model wrote, word for word matching `query.ts`'s guard: only one `SELECT`
/// (or `WITH ... SELECT`) statement, no `ATTACH`/`PRAGMA`. Returns the trimmed statement to run, or
/// the exact error message `query.ts` would return.
fn validated_statement(sql: &str) -> std::result::Result<String, String> {
    static SELECT_WITH: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"(?i)^(select|with)\b").unwrap());
    static SEMICOLON: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r";").unwrap());
    static ATTACH_PRAGMA: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"(?i)\battach\b|\bpragma\b").unwrap());

    let trimmed = sql.trim();
    static TRAILING_SEMICOLON: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r";\s*$").unwrap());
    let statement = TRAILING_SEMICOLON.replace(trimmed, "").into_owned();

    if !SELECT_WITH.is_match(&statement) {
        return Err("Only a single SELECT (or WITH ... SELECT) query is allowed.".to_string());
    }
    let stripped = strip_strings(&statement);
    if SEMICOLON.is_match(&stripped) {
        return Err("Only one statement per query.".to_string());
    }
    if ATTACH_PRAGMA.is_match(&stripped) {
        return Err("ATTACH and PRAGMA aren't allowed.".to_string());
    }
    Ok(statement)
}

/// Whether `sql` touches the `money_maker` tables, case-insensitively — same check `query.ts` uses
/// to decide whether to load money makers before building the job.
pub fn mentions_money_makers(sql: &str) -> bool {
    static RE: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"(?i)money_maker").unwrap());
    RE.is_match(sql)
}

/// Plain number-to-string formatting of a whole or fractional second count, matching JS's
/// `${n}` (`5` not `5.0`, `0.2` not `0.2000000000000001`).
fn format_secs(secs: f64) -> String {
    if secs == secs.trunc() {
        format!("{}", secs as i64)
    } else {
        let s = format!("{secs}");
        s
    }
}

fn value_to_json(v: ValueRef<'_>) -> Json {
    match v {
        ValueRef::Null => Json::Null,
        ValueRef::Integer(i) => Json::Number(i.into()),
        ValueRef::Real(f) => serde_json::Number::from_f64(f)
            .map(Json::Number)
            .unwrap_or(Json::Null),
        ValueRef::Text(t) => Json::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => {
            Json::Array(b.iter().map(|byte| Json::Number((*byte).into())).collect())
        }
    }
}

const MONEY_MAKER_COLUMNS: &str = "page TEXT COLLATE NOCASE, url TEXT, activity TEXT, category TEXT, members INTEGER, intensity TEXT, profit_per_hour INTEGER, \
recurring INTEGER, profit_per_run INTEGER, run_minutes REAL, recurrence TEXT, requirements TEXT, other_requirements TEXT, missing TEXT, obsolete_reason TEXT";

fn create_money_maker_tables(conn: &Connection, free_to_play: bool) -> rusqlite::Result<()> {
    let mut sql = format!(
        "CREATE TEMP TABLE money_makers ({MONEY_MAKER_COLUMNS});\n\
         CREATE TEMP TABLE obsolete_money_makers ({MONEY_MAKER_COLUMNS});\n"
    );
    if free_to_play {
        sql += &format!("CREATE TEMP TABLE members_money_makers ({MONEY_MAKER_COLUMNS});\n");
    }
    sql += "CREATE TEMP TABLE money_maker_requirements (page TEXT COLLATE NOCASE, type TEXT, name TEXT COLLATE NOCASE, level INTEGER, optional INTEGER);";
    conn.execute_batch(&sql)
}

fn insert_money_makers(
    conn: &Connection,
    rows: &[MoneyMakerRow],
    free_to_play: bool,
) -> rusqlite::Result<()> {
    let values = format!("VALUES ({})", vec!["?"; 15].join(", "));
    let mut guide = conn.prepare(&format!("INSERT INTO money_makers {values}"))?;
    let mut obsolete = conn.prepare(&format!("INSERT INTO obsolete_money_makers {values}"))?;
    let mut members = if free_to_play {
        Some(conn.prepare(&format!("INSERT INTO members_money_makers {values}"))?)
    } else {
        None
    };
    let mut req = conn.prepare("INSERT INTO money_maker_requirements VALUES (?, ?, ?, ?, ?)")?;

    for m in rows {
        let row = rusqlite::params![
            m.page,
            m.url,
            m.activity,
            m.category,
            m.members as i64,
            m.intensity,
            m.profit_per_hour,
            m.recurring as i64,
            m.profit_per_run,
            m.run_minutes,
            m.recurrence,
            m.requirements,
            m.other_requirements,
            m.missing,
            m.obsolete,
        ];
        if m.members && free_to_play {
            members
                .as_mut()
                .expect("members table created in free-to-play mode")
                .execute(row)?;
        } else if m.obsolete.is_some() {
            obsolete.execute(row)?;
        } else {
            guide.execute(row)?;
        }
        for s in &m.skills {
            req.execute(rusqlite::params![
                m.page,
                "skill",
                s.name,
                s.level,
                s.optional as i64
            ])?;
        }
        for q in &m.quests {
            req.execute(rusqlite::params![
                m.page,
                "quest",
                q.name,
                q.level,
                q.optional as i64
            ])?;
        }
    }
    Ok(())
}

fn create_and_fill_player_tables(conn: &Connection, player: &QueryPlayer) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TEMP TABLE player (username TEXT, combat_level INTEGER, total_level INTEGER, quest_data INTEGER);
         CREATE TEMP TABLE player_skills (skill TEXT COLLATE NOCASE, level INTEGER);
         CREATE TEMP TABLE player_quests (quest TEXT COLLATE NOCASE, status TEXT);
         CREATE TEMP TABLE player_diaries (area TEXT COLLATE NOCASE, tier TEXT COLLATE NOCASE);",
    )?;
    conn.execute(
        "INSERT INTO player VALUES (?, ?, ?, ?)",
        rusqlite::params![
            player.username,
            player.combat_level,
            player.total_level,
            player.quests.is_some() as i64
        ],
    )?;
    {
        let mut stmt = conn.prepare("INSERT INTO player_skills VALUES (?, ?)")?;
        for (skill, level) in &player.levels {
            stmt.execute(rusqlite::params![skill, level])?;
        }
    }
    if let Some(quests) = &player.quests {
        let mut stmt = conn.prepare("INSERT INTO player_quests VALUES (?, ?)")?;
        // Matches `Object.entries(player.quests ?? {})`'s key order in player.ts's `Player.quests`
        // type: completed, inProgress, notStarted.
        for q in &quests.completed {
            stmt.execute(rusqlite::params![q, "completed"])?;
        }
        for q in &quests.in_progress {
            stmt.execute(rusqlite::params![q, "in progress"])?;
        }
        for q in &quests.not_started {
            stmt.execute(rusqlite::params![q, "not started"])?;
        }
    }
    {
        let mut stmt = conn.prepare("INSERT INTO player_diaries VALUES (?, ?)")?;
        for (area, tiers) in &player.diaries {
            for tier in tiers {
                stmt.execute(rusqlite::params![area, tier])?;
            }
        }
    }
    Ok(())
}

struct RunOutput {
    columns: Vec<String>,
    rows: Vec<Vec<Json>>,
    more: bool,
}

/// Port of `queryWorker.ts`'s `run()`: sets up the views/temp tables on a fresh read-only
/// connection and runs the statement.
fn run_on_connection(
    conn: &Connection,
    job: &QueryJob,
    statement: &str,
) -> rusqlite::Result<RunOutput> {
    if job.free_to_play {
        conn.execute_batch(FREE_TO_PLAY_VIEWS)?;
    }
    if let Some(rows) = &job.money_makers {
        create_money_maker_tables(conn, job.free_to_play)?;
        insert_money_makers(conn, rows, job.free_to_play)?;
    }
    if let Some(player) = &job.player {
        create_and_fill_player_tables(conn, player)?;
    }

    let mut stmt = conn.prepare(statement)?;
    let columns: Vec<String> = stmt
        .column_names()
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut rows_out = Vec::new();
    let mut more = false;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        if rows_out.len() == job.max_rows {
            more = true;
            break;
        }
        let mut values = Vec::with_capacity(columns.len());
        for i in 0..columns.len() {
            values.push(value_to_json(row.get_ref(i)?));
        }
        rows_out.push(values);
    }
    Ok(RunOutput {
        columns,
        rows: rows_out,
        more,
    })
}

/// `(columns, rows, more)`, mirroring the shape `runInWorker` resolves with.
pub type RunResult = (Vec<String>, Vec<Vec<Json>>, bool);

/// Port of `runInWorker`: runs one query with a timeout, but via an `InterruptHandle` from a timer
/// thread rather than a child process. Trusts the SQL: `query_wiki_db` checks the model's queries
/// before they get here.
pub fn run_with_timeout(
    job: &QueryJob,
    statement: &str,
    timeout: Duration,
) -> std::result::Result<RunResult, String> {
    let conn = read_db(&job.file).map_err(|e| e.to_string())?;
    let interrupt = conn.get_interrupt_handle();

    // A condvar rather than a plain `sleep` so the timer thread wakes (and exits) the moment the
    // query finishes, instead of always sleeping out the full timeout.
    let pair = Arc::new((Mutex::new(false), Condvar::new()));
    let timer_pair = pair.clone();
    let timer = std::thread::spawn(move || {
        let (lock, cvar) = &*timer_pair;
        let guard = lock.lock().unwrap();
        let (_guard, timed_out) = cvar
            .wait_timeout_while(guard, timeout, |done| !*done)
            .unwrap();
        if timed_out.timed_out() {
            interrupt.interrupt();
        }
    });

    let result = run_on_connection(&conn, job, statement);

    {
        let (lock, cvar) = &*pair;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    timer.join().ok();

    match result {
        Ok(out) => Ok((out.columns, out.rows, out.more)),
        Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == ErrorCode::OperationInterrupted => {
            Err(format!(
                "The query took longer than {}s and was stopped. Narrow it, add LIMIT, or bound recursive queries.",
                // Matches the TS message's `${timeoutMs / 1000}`: plain JS number-to-string, so
                // 5000ms reads "5s" (the only value production code ever uses) and a fractional
                // one (only possible via `query_wiki_db_with_timeout`, used by the parity harness)
                // reads "0.2s" rather than Rust's default `Duration` formatting.
                format_secs(timeout.as_secs_f64())
            ))
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Port of `queryWikiDb` in `query.ts`: validates the SQL, runs it with the 5s timeout, and cuts
/// the result to `MAX_ROWS`/`MAX_CHARS`, at whole rows.
pub fn query_wiki_db(job: QueryJob) -> QueryResult {
    query_wiki_db_with_timeout(job, TIMEOUT)
}

/// Same as `query_wiki_db`, but with a caller-chosen timeout instead of the real 5s — only for the
/// parity harness (`examples/parity_runner.rs`), which needs a short timeout on its one
/// deliberately-slow query so the suite doesn't take 5s on every run; `ts_run.ts` does the same
/// via `runInWorker(job, timeoutMs)` directly. Production code should always use `query_wiki_db`.
pub fn query_wiki_db_with_timeout(job: QueryJob, timeout: Duration) -> QueryResult {
    let statement = match validated_statement(&job.sql) {
        Ok(s) => s,
        Err(error) => return QueryResult::Error { error },
    };

    let (columns, rows, more) = match run_with_timeout(&job, &statement, timeout) {
        Ok(r) => r,
        Err(error) => return QueryResult::Error { error },
    };

    // Keep whole rows, up to the size limit.
    let total = rows.len();
    let mut chars = serde_json::to_string(&columns)
        .map(|s| s.len())
        .unwrap_or(0);
    let mut keep = 0usize;
    for row in &rows {
        chars += serde_json::to_string(row).map(|s| s.len()).unwrap_or(0) + 1;
        if chars > MAX_CHARS {
            break;
        }
        keep += 1;
    }
    let kept_rows: Vec<Vec<Json>> = rows.into_iter().take(keep).collect();
    QueryResult::Rows {
        columns,
        rows: kept_rows,
        row_count: keep,
        more: more || keep < total,
        truncated: keep < total,
    }
}

/// Convenience constructor matching `QueryJob`'s TS shape, from a bare SQL string against a given
/// database file (no player/money-maker context) — e.g. for `membersFlags`' lookups.
pub fn simple_job(file: PathBuf, sql: impl Into<String>, free_to_play: bool) -> QueryJob {
    QueryJob {
        file,
        sql: sql.into(),
        player: None,
        money_makers: None,
        free_to_play,
        max_rows: MAX_ROWS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::WikiDbWriter;
    use crate::types::{FieldRow, MoneyMakerRequirement, PageFacts, PageRecord, PlayerQuests};

    fn empty_db() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = WikiDbWriter::create(dir.path()).unwrap();
        writer
            .write(&PageRecord {
                title: "Varrock".to_string(),
                folder: "locations".to_string(),
                url: "https://oldschool.runescape.wiki/w/Varrock".to_string(),
                summary: "A city.".to_string(),
                fields: vec![FieldRow {
                    field: "members".to_string(),
                    version: None,
                    value: "No".to_string(),
                }],
                facts: PageFacts::default(),
                ..Default::default()
            })
            .unwrap();
        let mut members_page = PageRecord {
            title: "Members zone".to_string(),
            folder: "locations".to_string(),
            ..Default::default()
        };
        members_page.fields = vec![FieldRow {
            field: "members".to_string(),
            version: None,
            value: "Yes".to_string(),
        }];
        writer.write(&members_page).unwrap();
        writer.commit().unwrap();
        writer.close().unwrap();
        dir
    }

    fn job(dir: &tempfile::TempDir, sql: &str) -> QueryJob {
        simple_job(db_path_for(dir), sql, false)
    }

    fn db_path_for(dir: &tempfile::TempDir) -> PathBuf {
        crate::db::db_path(dir.path())
    }

    #[test]
    fn rejects_non_select_statements() {
        let dir = empty_db();
        match query_wiki_db(job(&dir, "DELETE FROM pages")) {
            QueryResult::Error { error } => assert_eq!(
                error,
                "Only a single SELECT (or WITH ... SELECT) query is allowed."
            ),
            _ => panic!("expected an error"),
        }
    }

    #[test]
    fn rejects_multiple_statements() {
        let dir = empty_db();
        match query_wiki_db(job(&dir, "SELECT 1; SELECT 2")) {
            QueryResult::Error { error } => assert_eq!(error, "Only one statement per query."),
            _ => panic!("expected an error"),
        }
    }

    #[test]
    fn rejects_attach_and_pragma_outside_strings() {
        let dir = empty_db();
        match query_wiki_db(job(
            &dir,
            "SELECT title FROM pages -- let's attach more context",
        )) {
            QueryResult::Error { error } => assert_eq!(error, "ATTACH and PRAGMA aren't allowed."),
            _ => panic!("expected an error"),
        }
        match query_wiki_db(job(&dir, "PRAGMA journal_mode")) {
            QueryResult::Error { error } => assert_eq!(
                error,
                "Only a single SELECT (or WITH ... SELECT) query is allowed."
            ),
            _ => panic!("expected an error"),
        }
    }

    #[test]
    fn allows_the_word_pragma_inside_a_string_literal() {
        let dir = empty_db();
        match query_wiki_db(job(&dir, "SELECT 'pragma store' AS note")) {
            QueryResult::Rows { rows, .. } => {
                assert_eq!(rows, vec![vec![Json::String("pragma store".to_string())]])
            }
            QueryResult::Error { error } => panic!("unexpected error: {error}"),
        }
    }

    #[test]
    fn allows_with_select_and_strips_trailing_semicolon() {
        let dir = empty_db();
        match query_wiki_db(job(&dir, "SELECT 1;")) {
            QueryResult::Rows { rows, .. } => assert_eq!(rows, vec![vec![Json::Number(1.into())]]),
            QueryResult::Error { error } => panic!("unexpected error: {error}"),
        }
        match query_wiki_db(job(&dir, "WITH x AS (SELECT 1) SELECT * FROM x")) {
            QueryResult::Rows { rows, .. } => assert_eq!(rows, vec![vec![Json::Number(1.into())]]),
            QueryResult::Error { error } => panic!("unexpected error: {error}"),
        }
    }

    #[test]
    fn times_out_an_unbounded_recursive_query() {
        let dir = empty_db();
        let sql = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT COUNT(*) FROM c WHERE x < 100000000000";
        match query_wiki_db_with_timeout(job(&dir, sql), Duration::from_millis(200)) {
            QueryResult::Error { error } => {
                assert_eq!(
                    error,
                    "The query took longer than 0.2s and was stopped. Narrow it, add LIMIT, or bound recursive queries."
                );
            }
            QueryResult::Rows { .. } => panic!("expected a timeout"),
        }
    }

    #[test]
    fn free_to_play_view_hides_members_pages() {
        let dir = empty_db();
        let mut j = job(&dir, "SELECT COUNT(*) AS n FROM pages");
        j.free_to_play = true;
        match query_wiki_db(j) {
            QueryResult::Rows { rows, .. } => assert_eq!(rows, vec![vec![Json::Number(1.into())]]),
            QueryResult::Error { error } => panic!("unexpected error: {error}"),
        }
    }

    #[test]
    fn player_temp_tables_are_queryable() {
        let dir = empty_db();
        let mut j = job(
            &dir,
            "SELECT skill, level FROM player_skills ORDER BY skill",
        );
        j.player = Some(QueryPlayer {
            username: "Test".to_string(),
            combat_level: 50,
            total_level: 500,
            levels: vec![("Attack".to_string(), 40), ("Magic".to_string(), 30)],
            quests: Some(PlayerQuests {
                completed: vec!["Cook's Assistant".to_string()],
                in_progress: vec![],
                not_started: vec![],
            }),
            diaries: vec![],
        });
        match query_wiki_db(j) {
            QueryResult::Rows { rows, .. } => {
                assert_eq!(
                    rows,
                    vec![
                        vec![Json::String("Attack".to_string()), Json::Number(40.into())],
                        vec![Json::String("Magic".to_string()), Json::Number(30.into())]
                    ]
                );
            }
            QueryResult::Error { error } => panic!("unexpected error: {error}"),
        }
    }

    #[test]
    fn money_maker_tables_route_by_members_and_obsolete() {
        let dir = empty_db();
        let rows = vec![
            MoneyMakerRow {
                page: "Obsolete guide".to_string(),
                url: "https://example.com".to_string(),
                activity: "x".to_string(),
                category: "x".to_string(),
                members: false,
                intensity: None,
                profit_per_hour: Some(1),
                recurring: false,
                profit_per_run: None,
                run_minutes: None,
                recurrence: None,
                requirements: None,
                other_requirements: None,
                missing: None,
                obsolete: Some("too low".to_string()),
                skills: vec![MoneyMakerRequirement {
                    name: "Fishing".to_string(),
                    level: Some(1),
                    optional: false,
                }],
                quests: vec![],
            },
            MoneyMakerRow {
                page: "Good guide".to_string(),
                url: "https://example.com".to_string(),
                activity: "x".to_string(),
                category: "x".to_string(),
                members: false,
                intensity: None,
                profit_per_hour: Some(100_000),
                recurring: false,
                profit_per_run: None,
                run_minutes: None,
                recurrence: None,
                requirements: None,
                other_requirements: None,
                missing: None,
                obsolete: None,
                skills: vec![],
                quests: vec![],
            },
        ];
        let mut j = job(
            &dir,
            "SELECT page FROM money_makers UNION ALL SELECT page FROM obsolete_money_makers ORDER BY page",
        );
        j.money_makers = Some(rows);
        match query_wiki_db(j) {
            QueryResult::Rows { rows, .. } => {
                assert_eq!(
                    rows,
                    vec![
                        vec![Json::String("Good guide".to_string())],
                        vec![Json::String("Obsolete guide".to_string())]
                    ]
                );
            }
            QueryResult::Error { error } => panic!("unexpected error: {error}"),
        }
    }

    #[test]
    fn truncates_at_max_rows() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = WikiDbWriter::create(dir.path()).unwrap();
        for i in 0..5 {
            writer
                .write(&PageRecord {
                    title: format!("Page {i}"),
                    folder: "x".to_string(),
                    ..Default::default()
                })
                .unwrap();
        }
        writer.commit().unwrap();
        writer.close().unwrap();

        let mut j = simple_job(
            crate::db::db_path(dir.path()),
            "SELECT title FROM pages ORDER BY title",
            false,
        );
        j.max_rows = 2;
        match query_wiki_db(j) {
            QueryResult::Rows {
                rows,
                more,
                row_count,
                ..
            } => {
                assert_eq!(row_count, 2);
                assert_eq!(rows.len(), 2);
                assert!(more);
            }
            QueryResult::Error { error } => panic!("unexpected error: {error}"),
        }
    }
}
