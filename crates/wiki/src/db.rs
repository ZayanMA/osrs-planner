//! Port of `backend/src/wiki/db.ts`: the mirror as a SQLite database, for `wiki_query` — pages are
//! nodes, links are typed edges, and infobox fields, categories, drops and requirements are
//! tables. Written alongside the markdown files by every sync (the sync itself is #85/#91, not
//! this crate).
//!
//! Also fixes #73 ("database is locked" during a sync): every connection opens in WAL mode (the
//! writer) or with a busy timeout (every connection), matching the approach already taken on
//! `origin/fix/73-wiki-db-locked` for the TS backend.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

use crate::error::Result;
use crate::types::{FieldRow, PageRecord};

pub const DB_FILE: &str = "wiki.db";

pub fn db_path(dir: &Path) -> PathBuf {
    dir.join(DB_FILE)
}

/// Bump when SCHEMA or what's extracted changes, so the next sync rebuilds the database from scratch.
pub const SCHEMA_VERSION: i64 = 7;

/// How long a connection waits for another's lock before failing, in milliseconds. Matches the fix
/// on `origin/fix/73-wiki-db-locked`.
pub const BUSY_TIMEOUT_MS: u64 = 10_000;

/// Shown to the model in `wiki_query`'s description, so keep it accurate and short. Verbatim from
/// `backend/src/wiki/db.ts`'s `SCHEMA` (trimmed the same way).
pub const SCHEMA: &str = r#"CREATE TABLE pages (title TEXT COLLATE NOCASE, folder TEXT, url TEXT, summary TEXT, infobox TEXT, members INTEGER, variant TEXT, out_of_date TEXT);
CREATE TABLE aliases (alias TEXT COLLATE NOCASE, title TEXT COLLATE NOCASE);
CREATE TABLE fields (title TEXT COLLATE NOCASE, field TEXT COLLATE NOCASE, version TEXT, value TEXT, num REAL);
CREATE TABLE categories (title TEXT COLLATE NOCASE, category TEXT COLLATE NOCASE);
CREATE TABLE links (source TEXT COLLATE NOCASE, target TEXT COLLATE NOCASE, kind TEXT, depth INTEGER);
CREATE TABLE drops (monster TEXT COLLATE NOCASE, version TEXT, item TEXT COLLATE NOCASE, quantity TEXT, rarity TEXT, rate REAL);
CREATE TABLE requirements (title TEXT COLLATE NOCASE, type TEXT, name TEXT COLLATE NOCASE, level INTEGER, boostable INTEGER);
CREATE TABLE sections (id INTEGER PRIMARY KEY, title TEXT COLLATE NOCASE, idx INTEGER, heading TEXT, path TEXT, level INTEGER, chars INTEGER, text TEXT, out_of_date INTEGER);
CREATE VIRTUAL TABLE sections_fts USING fts5(title, path, text, content='sections', content_rowid='id', tokenize='porter unicode61');
CREATE TABLE training_methods (guide TEXT COLLATE NOCASE, skill TEXT COLLATE NOCASE, section TEXT, method TEXT, levels TEXT, min_level INTEGER, max_level INTEGER, xp_per_hour TEXT, xp_rate INTEGER, details TEXT, out_of_date INTEGER);
CREATE TABLE quest_order (position INTEGER, quest TEXT COLLATE NOCASE, quest_points INTEGER, notes TEXT, location TEXT);
CREATE TABLE places (title TEXT COLLATE NOCASE, version TEXT, x INTEGER, y INTEGER, plane INTEGER, map_id INTEGER);"#;

const INDEXES: &str = r#"
CREATE UNIQUE INDEX pages_title_exact ON pages(title COLLATE BINARY);
CREATE INDEX pages_title ON pages(title);
CREATE INDEX pages_folder ON pages(folder);
CREATE INDEX aliases_alias ON aliases(alias);
CREATE INDEX fields_title ON fields(title);
CREATE INDEX fields_field ON fields(field, num);
CREATE INDEX categories_title ON categories(title);
CREATE INDEX categories_category ON categories(category);
CREATE INDEX links_source ON links(source, kind);
CREATE INDEX links_target ON links(target, kind);
CREATE INDEX drops_monster ON drops(monster);
CREATE INDEX drops_item ON drops(item);
CREATE INDEX requirements_title ON requirements(title);
CREATE INDEX sections_title ON sections(title, idx);
CREATE INDEX training_methods_skill ON training_methods(skill, min_level);
CREATE INDEX training_methods_guide ON training_methods(guide);
CREATE INDEX quest_order_position ON quest_order(position);
CREATE INDEX places_title ON places(title);
-- Keeps the full-text index in step with sections, including when a sync deletes a page's rows.
CREATE TRIGGER sections_insert AFTER INSERT ON sections BEGIN
  INSERT INTO sections_fts(rowid, title, path, text) VALUES (new.id, new.title, new.path, new.text);
END;
CREATE TRIGGER sections_delete AFTER DELETE ON sections BEGIN
  INSERT INTO sections_fts(sections_fts, rowid, title, path, text) VALUES ('delete', old.id, old.title, old.path, old.text);
END;
"#;

/// Not in SCHEMA, since queries don't need it: the redirect each link target or drop item was
/// written as before close() pointed it at the page, so later syncs can redo that when redirects
/// are deleted, retargeted or turned into pages.
const RESOLVED: &str = "CREATE TABLE resolved (tbl TEXT, row INTEGER, written TEXT, PRIMARY KEY (tbl, row)) WITHOUT ROWID;";

/// The page quest_order is read from.
const QUEST_GUIDE: &str = "Optimal quest guide";

/// Tables with a column close() resolves redirects in, and the column naming the page each row
/// belongs to: (table, resolved column, owner column).
const RESOLVABLE: [(&str, &str, &str); 2] =
    [("links", "target", "source"), ("drops", "item", "monster")];

/// What every connection gets: waiting for a brief lock rather than failing at once (#73).
fn set_busy_timeout(conn: &Connection) -> Result<()> {
    conn.busy_timeout(std::time::Duration::from_millis(BUSY_TIMEOUT_MS))?;
    Ok(())
}

/// A connection that only reads the copy. The database is in WAL mode (see `WikiDbWriter`), so
/// this sees the last committed copy while a sync is writing; the busy timeout outlasts
/// checkpoints and schema changes.
pub fn read_db(file: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        file,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    set_busy_timeout(&conn)?;
    Ok(conn)
}

/// A connection that writes the copy, in WAL mode: readers keep seeing the last commit while a
/// sync writes, instead of failing with "database is locked". The mode is stored in the file, so
/// opening an incremental sync's copy this way also converts one made by an older version.
fn write_db(file: &Path) -> Result<Connection> {
    let conn = Connection::open(file)?;
    set_busy_timeout(&conn)?;
    conn.execute_batch("PRAGMA journal_mode = WAL;")?;
    Ok(conn)
}

/// When the copy's database last changed, for caches keyed on it. In WAL mode commits can sit in
/// the `-wal` file until a checkpoint, so that file's time counts too.
pub fn db_changed_at(dir: &Path) -> std::time::SystemTime {
    let mtime = |p: &Path| {
        fs::metadata(p)
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH)
    };
    let main = db_path(dir);
    let wal = with_suffix(&main, "-wal");
    mtime(&main).max(mtime(&wal))
}

/// Whether the mirror has a database an incremental sync can update.
pub fn db_is_current(dir: &Path) -> bool {
    let path = db_path(dir);
    if !path.exists() {
        return false;
    }
    // Not read-only: if a sync was killed mid-write, opening it has to roll back or recover the
    // unfinished write (matches the TS comment, carried over from the #73 fix).
    let conn = match Connection::open(&path) {
        Ok(c) => c,
        Err(_) => return false,
    };
    if set_busy_timeout(&conn).is_err() {
        return false;
    }
    conn.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
        .map(|v| v == SCHEMA_VERSION)
        .unwrap_or(false)
}

/// The first number in a field's text: "+12" -> 12, "1,020" -> 1020, "30 (Magic), 32 (Ranged)" -> 30.
fn number_in(value: &str) -> Option<f64> {
    static RE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"-?\d[\d,]*(?:\.\d+)?").unwrap());
    RE.find(value)
        .and_then(|m| m.as_str().replace(',', "").parse().ok())
}

/// Why a page isn't the normal, current in-game version of something, or `None` if it is: e.g.
/// "Ultor ring (Last Man Standing)" or a Leagues-only reward next to the real item.
fn variant_of(title: &str, categories: &HashSet<String>) -> Option<String> {
    static BETA: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i) \((beta|RuneScape 2 Beta)\)$").unwrap()
    });
    static LEAGUE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r" League$|^Leagues").unwrap());
    static DEADMAN: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r" \(Deadman\)$").unwrap());
    static INTERFACE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i) \((interface|animation) item\)$").unwrap()
    });
    static SUFFIX: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"(?i) \((Nightmare Zone|historical|Realm of Memories|2013 Rare Drops)\)$",
        )
        .unwrap()
    });

    if categories.contains("Last Man Standing")
        || categories.contains("Last Man Standing in-game items")
    {
        return Some("Last Man Standing".to_string());
    }
    if categories.contains("Beta items") || BETA.is_match(title) {
        return Some("beta".to_string());
    }
    if categories.iter().any(|c| LEAGUE.is_match(c)) {
        return Some("Leagues".to_string());
    }
    if categories.contains("Deadman seasonal items") || DEADMAN.is_match(title) {
        return Some("Deadman".to_string());
    }
    if categories.contains("Interface items") || INTERFACE.is_match(title) {
        return Some("interface".to_string());
    }
    if categories.contains("Unobtainable items") {
        return Some("unobtainable".to_string());
    }
    if categories.contains("Discontinued content") {
        return Some("discontinued".to_string());
    }
    SUFFIX.captures(title).map(|c| c[1].to_string())
}

/// `pages.members`: `None` without a `members` field, else `Some(true)`/`Some(false)` for a value
/// starting with y/n (case-insensitive), else `None` (an unrecognised value).
fn members_flag(fields: &[FieldRow]) -> Option<bool> {
    let value = fields.iter().find(|f| f.field == "members")?.value.as_str();
    let first = value.chars().next()?.to_ascii_lowercase();
    match first {
        'y' => Some(true),
        'n' => Some(false),
        _ => None,
    }
}

/// Where a page is on the game map, as `places.json` holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacePoint {
    pub x: f64,
    pub y: f64,
    pub plane: f64,
    pub map_id: Option<f64>,
}

/// Every mirrored page whose infobox has a map, by title, at its first point (the first version's,
/// on multi-version pages): what `places.json` holds. Read from the database, so a partial sync
/// and a full one write the same file.
pub fn places_from(dir: &Path) -> Result<Vec<(String, PlacePoint)>> {
    let conn = read_db(&db_path(dir))?;
    let mut stmt = conn.prepare(
        "SELECT title, x, y, plane, map_id FROM places ORDER BY title COLLATE BINARY, rowid",
    )?;
    let mut out: Vec<(String, PlacePoint)> = Vec::new();
    let mut seen = HashSet::new();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let title: String = row.get(0)?;
        if seen.insert(title.clone()) {
            out.push((
                title,
                PlacePoint {
                    x: row.get(1)?,
                    y: row.get(2)?,
                    plane: row.get(3)?,
                    map_id: row.get(4)?,
                },
            ));
        }
    }
    Ok(out)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

/// After a full rebuild writes a new database to `new_path` (beside the live one, not over it, so
/// readers keep seeing the old copy throughout), swaps it in for `live_path`. Fix for #73's "a full
/// rebuild should also leave the old copy readable until the new one is ready": a `rename` over an
/// existing file is atomic on the same filesystem on every platform this app ships for, so a reader
/// that already opened the old file keeps its own handle until it closes, and anyone opening by
/// path afterwards gets the new one.
///
/// `WikiDbWriter::close()` checkpoints and truncates the WAL before returning, so `new_path`
/// normally has no `-wal`/`-shm` sidecars left; this still handles them if present, and always
/// removes the live file's own sidecars first, since they describe commits against the file being
/// replaced and would otherwise be read against the new one's schema.
pub fn finalize_full_rebuild(new_path: &Path, live_path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm"] {
        let sidecar = with_suffix(live_path, suffix);
        if sidecar.exists() {
            fs::remove_file(&sidecar)?;
        }
    }
    fs::rename(new_path, live_path)?;
    for suffix in ["-wal", "-shm"] {
        let sidecar = with_suffix(new_path, suffix);
        if sidecar.exists() {
            fs::rename(&sidecar, with_suffix(live_path, suffix))?;
        }
    }
    Ok(())
}

/// Port of `WikiDbWriter` in `backend/src/wiki/db.ts`.
pub struct WikiDbWriter {
    conn: Connection,
}

impl WikiDbWriter {
    fn new(file: &Path, create: bool) -> Result<Self> {
        let conn = write_db(file)?;
        if create {
            conn.execute_batch(&format!(
                "{SCHEMA}\n{INDEXES}\n{RESOLVED}\nPRAGMA user_version = {SCHEMA_VERSION};"
            ))?;
        }
        conn.execute_batch("BEGIN")?;
        Ok(Self { conn })
    }

    /// A new, empty database (full sync). `dir` is normally a staging directory beside the live
    /// one (see `finalize_full_rebuild`), not the live mirror directory itself.
    pub fn create(dir: &Path) -> Result<Self> {
        Self::new(&db_path(dir), true)
    }

    /// The existing database, to update in place (incremental sync).
    pub fn open(dir: &Path) -> Result<Self> {
        Self::new(&db_path(dir), false)
    }

    /// Deletes a page's rows. Matches the title exactly rather than ignoring case as the columns
    /// do: after a move from "Fishing trawler" to "Fishing Trawler", removing the old title must
    /// keep the new one.
    pub fn remove(&mut self, title: &str) -> Result<()> {
        for (table, _, owner) in RESOLVABLE {
            self.conn.execute(
                &format!(
                    "DELETE FROM resolved WHERE tbl = '{table}' AND row IN (SELECT rowid FROM {table} WHERE {owner} = ?1 AND {owner} = ?1 COLLATE BINARY)"
                ),
                [title],
            )?;
        }
        for (table, col) in [
            ("pages", "title"),
            ("aliases", "title"),
            ("fields", "title"),
            ("categories", "title"),
            ("links", "source"),
            ("drops", "monster"),
            ("requirements", "title"),
            ("sections", "title"),
            ("training_methods", "guide"),
            ("places", "title"),
        ] {
            self.conn.execute(
                &format!("DELETE FROM {table} WHERE {col} = ?1 AND {col} = ?1 COLLATE BINARY"),
                [title],
            )?;
        }
        if title == QUEST_GUIDE {
            self.conn.execute_batch("DELETE FROM quest_order")?;
        }
        Ok(())
    }

    /// Stops a title being an alias of any page but `owner`'s: the redirect was deleted,
    /// retargeted or became a page.
    pub fn remove_alias(&mut self, alias: &str, owner: Option<&str>) -> Result<()> {
        self.conn.execute(
            "DELETE FROM aliases WHERE alias = ?1 AND alias = ?1 COLLATE BINARY AND (?2 IS NULL OR title != ?2 COLLATE BINARY)",
            rusqlite::params![alias, owner],
        )?;
        Ok(())
    }

    pub fn write(&mut self, record: &PageRecord) -> Result<()> {
        let t = record.title.as_str();
        let members = members_flag(&record.fields);
        let categories: HashSet<String> = record.categories.iter().cloned().collect();
        let variant = variant_of(t, &categories);

        self.conn.execute(
            "INSERT OR REPLACE INTO pages VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                t,
                record.folder,
                record.url,
                record.summary,
                record.infobox,
                members.map(|m| m as i64),
                variant,
                record.out_of_date,
            ],
        )?;

        {
            let mut stmt = self.conn.prepare("INSERT INTO aliases VALUES (?1, ?2)")?;
            for a in &record.aliases {
                stmt.execute(rusqlite::params![a, t])?;
            }
        }

        {
            let mut stmt = self
                .conn
                .prepare("INSERT INTO fields VALUES (?1, ?2, ?3, ?4, ?5)")?;
            for f in &record.fields {
                if f.field == "versions" {
                    continue;
                }
                stmt.execute(rusqlite::params![
                    t,
                    f.field,
                    f.version,
                    f.value,
                    number_in(&f.value)
                ])?;
            }
            for f in &record.facts.fields {
                if f.field == "versions" {
                    continue;
                }
                stmt.execute(rusqlite::params![
                    t,
                    f.field,
                    Option::<&str>::None,
                    f.value,
                    number_in(&f.value)
                ])?;
            }
        }

        {
            let mut stmt = self
                .conn
                .prepare("INSERT INTO categories VALUES (?1, ?2)")?;
            for c in &record.categories {
                stmt.execute(rusqlite::params![t, c])?;
            }
        }

        {
            let mut stmt = self
                .conn
                .prepare("INSERT INTO links VALUES (?1, ?2, ?3, ?4)")?;
            for l in &record.facts.links {
                stmt.execute(rusqlite::params![t, l.target, l.kind.as_str(), l.depth])?;
            }
        }

        {
            let mut stmt = self
                .conn
                .prepare("INSERT INTO drops VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
            for d in &record.facts.drops {
                stmt.execute(rusqlite::params![
                    t, d.version, d.item, d.quantity, d.rarity, d.rate
                ])?;
            }
        }

        {
            let mut stmt = self
                .conn
                .prepare("INSERT INTO requirements VALUES (?1, ?2, ?3, ?4, ?5)")?;
            for r in &record.facts.requirements {
                stmt.execute(rusqlite::params![
                    t,
                    r.kind.as_str(),
                    r.name,
                    r.level,
                    r.boostable.map(|b| b as i64)
                ])?;
            }
        }

        {
            let mut stmt = self
                .conn
                .prepare("INSERT INTO sections (title, idx, heading, path, level, chars, text, out_of_date) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")?;
            for s in &record.sections {
                // Matches the JS `.length` the TS version stores: UTF-16 code units, not bytes or chars.
                let chars = s.text.encode_utf16().count() as i64;
                stmt.execute(rusqlite::params![
                    t,
                    s.idx,
                    s.heading,
                    s.path,
                    s.level,
                    chars,
                    s.text,
                    s.out_of_date as i64
                ])?;
            }
        }

        if let Some(skill) = &record.training_skill {
            let mut stmt = self
                .conn
                .prepare("INSERT INTO training_methods VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)")?;
            for m in &record.training_methods {
                stmt.execute(rusqlite::params![
                    t,
                    skill,
                    m.section,
                    m.method,
                    m.levels,
                    m.min_level,
                    m.max_level,
                    m.xp_per_hour,
                    m.xp_rate,
                    m.details,
                    m.out_of_date as i64,
                ])?;
            }
        }

        {
            let mut stmt = self
                .conn
                .prepare("INSERT INTO places VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
            for p in &record.places {
                stmt.execute(rusqlite::params![t, p.version, p.x, p.y, p.plane, p.map_id])?;
            }
        }

        if t == QUEST_GUIDE {
            let mut stmt = self
                .conn
                .prepare("INSERT INTO quest_order VALUES (?1, ?2, ?3, ?4, ?5)")?;
            for q in &record.quest_order {
                stmt.execute(rusqlite::params![
                    q.position,
                    q.quest,
                    q.quest_points,
                    q.notes,
                    q.location
                ])?;
            }
        }

        Ok(())
    }

    /// Saves what's been written so far, so an interrupted sync can carry on from here.
    pub fn commit(&mut self) -> Result<()> {
        self.conn.execute_batch("COMMIT")?;
        self.conn.execute_batch("BEGIN")?;
        Ok(())
    }

    /// Points links and drops written as redirects (e.g. "DS2") at the page they redirect to, then
    /// saves. Also checkpoints and truncates the WAL before closing, so a full rebuild's staging
    /// file has no `-wal`/`-shm` sidecars left for `finalize_full_rebuild` to worry about.
    pub fn close(self) -> Result<()> {
        for (table, col, _) in RESOLVABLE {
            self.conn.execute_batch(&format!(
                "UPDATE {table} SET {col} = (SELECT written FROM resolved WHERE tbl = '{table}' AND row = {table}.rowid)
                WHERE rowid IN (SELECT row FROM resolved WHERE tbl = '{table}');
                DELETE FROM resolved WHERE tbl = '{table}';
                INSERT INTO resolved SELECT '{table}', rowid, {col} FROM {table}
                WHERE {col} NOT IN (SELECT title FROM pages) AND {col} IN (SELECT alias FROM aliases);
                UPDATE {table} SET {col} = (SELECT title FROM aliases WHERE alias = {table}.{col} LIMIT 1)
                WHERE rowid IN (SELECT row FROM resolved WHERE tbl = '{table}');"
            ))?;
        }
        // Redirects that differ only in case ("ADDRESS FORM", "Address Form") are one alias here,
        // since the column ignores case; keep one row each so queries joining aliases don't repeat pages.
        self.conn
            .execute_batch("DELETE FROM aliases WHERE rowid NOT IN (SELECT MIN(rowid) FROM aliases GROUP BY alias, title)")?;
        self.conn.execute_batch("COMMIT")?;
        self.conn.execute_batch("ANALYZE")?;
        self.conn
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        drop(self.conn);
        Ok(())
    }

    /// Abandons the changes since open/create.
    pub fn abort(self) -> Result<()> {
        self.conn.execute_batch("ROLLBACK")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{
        DropFact, FieldRow, LinkFact, LinkKind, PageFacts, PageRecord, Place, QuestOrderRow,
        RequirementFact, RequirementKind, SectionRow, SimpleField, TrainingMethodRow,
    };
    use std::collections::HashSet;

    fn sample_record(title: &str) -> PageRecord {
        PageRecord {
            title: title.to_string(),
            folder: "monsters".to_string(),
            url: format!("https://oldschool.runescape.wiki/w/{title}"),
            summary: "A test monster.".to_string(),
            infobox: Some("Monster".to_string()),
            aliases: vec!["Test alias".to_string()],
            categories: vec!["Test category".to_string()],
            out_of_date: None,
            fields: vec![FieldRow {
                field: "members".to_string(),
                version: None,
                value: "Yes".to_string(),
            }],
            facts: PageFacts {
                links: vec![LinkFact {
                    target: "Other page".to_string(),
                    kind: LinkKind::Mentions,
                    depth: None,
                }],
                drops: vec![DropFact {
                    version: None,
                    item: "Bones".to_string(),
                    quantity: Some("1".to_string()),
                    rarity: Some("Always".to_string()),
                    rate: Some(1.0),
                }],
                requirements: vec![RequirementFact {
                    kind: RequirementKind::Combat,
                    name: "Combat level".to_string(),
                    level: 50.0,
                    boostable: Some(false),
                }],
                fields: vec![SimpleField {
                    field: "quest points".to_string(),
                    value: "+2".to_string(),
                }],
            },
            sections: vec![SectionRow {
                idx: 0,
                heading: None,
                path: title.to_string(),
                level: 0,
                text: "Intro text.".to_string(),
                out_of_date: false,
            }],
            training_skill: None,
            training_methods: vec![],
            quest_order: vec![],
            places: vec![Place {
                x: 100.0,
                y: 200.0,
                plane: 0.0,
                map_id: None,
                version: None,
            }],
        }
    }

    #[test]
    fn create_sets_schema_version_and_journal_mode() {
        let dir = tempfile::tempdir().unwrap();
        let writer = WikiDbWriter::create(dir.path()).unwrap();
        writer.close().unwrap();

        let conn = read_db(&db_path(dir.path())).unwrap();
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let mode: String = conn
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
    }

    /// `sqlite_master`'s table/index/trigger definitions, captured from a real wiki.db the TS
    /// `WikiDbWriter` wrote (schema version 7) — see the #83 brief's acceptance criteria that a
    /// database this crate writes has the same schema. `sections_fts`'s own shadow tables
    /// (`sections_fts_data` etc.) and `sqlite_stat1` (written by ANALYZE, order/content depends on
    /// data) are left out since they aren't part of SCHEMA/INDEXES.
    const EXPECTED_SCHEMA: &[(&str, &str, &str)] = &[
        (
            "table",
            "pages",
            "CREATE TABLE pages (title TEXT COLLATE NOCASE, folder TEXT, url TEXT, summary TEXT, infobox TEXT, members INTEGER, variant TEXT, out_of_date TEXT)",
        ),
        (
            "table",
            "aliases",
            "CREATE TABLE aliases (alias TEXT COLLATE NOCASE, title TEXT COLLATE NOCASE)",
        ),
        (
            "table",
            "fields",
            "CREATE TABLE fields (title TEXT COLLATE NOCASE, field TEXT COLLATE NOCASE, version TEXT, value TEXT, num REAL)",
        ),
        (
            "table",
            "categories",
            "CREATE TABLE categories (title TEXT COLLATE NOCASE, category TEXT COLLATE NOCASE)",
        ),
        (
            "table",
            "links",
            "CREATE TABLE links (source TEXT COLLATE NOCASE, target TEXT COLLATE NOCASE, kind TEXT, depth INTEGER)",
        ),
        (
            "table",
            "drops",
            "CREATE TABLE drops (monster TEXT COLLATE NOCASE, version TEXT, item TEXT COLLATE NOCASE, quantity TEXT, rarity TEXT, rate REAL)",
        ),
        (
            "table",
            "requirements",
            "CREATE TABLE requirements (title TEXT COLLATE NOCASE, type TEXT, name TEXT COLLATE NOCASE, level INTEGER, boostable INTEGER)",
        ),
        (
            "table",
            "sections",
            "CREATE TABLE sections (id INTEGER PRIMARY KEY, title TEXT COLLATE NOCASE, idx INTEGER, heading TEXT, path TEXT, level INTEGER, chars INTEGER, text TEXT, out_of_date INTEGER)",
        ),
        (
            "table",
            "sections_fts",
            "CREATE VIRTUAL TABLE sections_fts USING fts5(title, path, text, content='sections', content_rowid='id', tokenize='porter unicode61')",
        ),
        (
            "table",
            "training_methods",
            "CREATE TABLE training_methods (guide TEXT COLLATE NOCASE, skill TEXT COLLATE NOCASE, section TEXT, method TEXT, levels TEXT, min_level INTEGER, max_level INTEGER, xp_per_hour TEXT, xp_rate INTEGER, details TEXT, out_of_date INTEGER)",
        ),
        (
            "table",
            "quest_order",
            "CREATE TABLE quest_order (position INTEGER, quest TEXT COLLATE NOCASE, quest_points INTEGER, notes TEXT, location TEXT)",
        ),
        (
            "table",
            "places",
            "CREATE TABLE places (title TEXT COLLATE NOCASE, version TEXT, x INTEGER, y INTEGER, plane INTEGER, map_id INTEGER)",
        ),
        (
            "index",
            "pages_title_exact",
            "CREATE UNIQUE INDEX pages_title_exact ON pages(title COLLATE BINARY)",
        ),
        (
            "index",
            "pages_title",
            "CREATE INDEX pages_title ON pages(title)",
        ),
        (
            "index",
            "pages_folder",
            "CREATE INDEX pages_folder ON pages(folder)",
        ),
        (
            "index",
            "aliases_alias",
            "CREATE INDEX aliases_alias ON aliases(alias)",
        ),
        (
            "index",
            "fields_title",
            "CREATE INDEX fields_title ON fields(title)",
        ),
        (
            "index",
            "fields_field",
            "CREATE INDEX fields_field ON fields(field, num)",
        ),
        (
            "index",
            "categories_title",
            "CREATE INDEX categories_title ON categories(title)",
        ),
        (
            "index",
            "categories_category",
            "CREATE INDEX categories_category ON categories(category)",
        ),
        (
            "index",
            "links_source",
            "CREATE INDEX links_source ON links(source, kind)",
        ),
        (
            "index",
            "links_target",
            "CREATE INDEX links_target ON links(target, kind)",
        ),
        (
            "index",
            "drops_monster",
            "CREATE INDEX drops_monster ON drops(monster)",
        ),
        (
            "index",
            "drops_item",
            "CREATE INDEX drops_item ON drops(item)",
        ),
        (
            "index",
            "requirements_title",
            "CREATE INDEX requirements_title ON requirements(title)",
        ),
        (
            "index",
            "sections_title",
            "CREATE INDEX sections_title ON sections(title, idx)",
        ),
        (
            "index",
            "training_methods_skill",
            "CREATE INDEX training_methods_skill ON training_methods(skill, min_level)",
        ),
        (
            "index",
            "training_methods_guide",
            "CREATE INDEX training_methods_guide ON training_methods(guide)",
        ),
        (
            "index",
            "quest_order_position",
            "CREATE INDEX quest_order_position ON quest_order(position)",
        ),
        (
            "index",
            "places_title",
            "CREATE INDEX places_title ON places(title)",
        ),
        (
            "trigger",
            "sections_insert",
            "CREATE TRIGGER sections_insert AFTER INSERT ON sections BEGIN\n  INSERT INTO sections_fts(rowid, title, path, text) VALUES (new.id, new.title, new.path, new.text);\nEND",
        ),
        (
            "trigger",
            "sections_delete",
            "CREATE TRIGGER sections_delete AFTER DELETE ON sections BEGIN\n  INSERT INTO sections_fts(sections_fts, rowid, title, path, text) VALUES ('delete', old.id, old.title, old.path, old.text);\nEND",
        ),
    ];

    #[test]
    fn schema_matches_ts_writer_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        let writer = WikiDbWriter::create(dir.path()).unwrap();
        writer.close().unwrap();

        let conn = read_db(&db_path(dir.path())).unwrap();
        for (kind, name, sql) in EXPECTED_SCHEMA {
            let got: String = conn
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type = ?1 AND name = ?2",
                    [kind, name],
                    |r| r.get(0),
                )
                .unwrap_or_else(|e| panic!("missing {kind} {name}: {e}"));
            assert_eq!(&got, sql, "schema mismatch for {kind} {name}");
        }
    }

    #[test]
    fn write_then_read_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = WikiDbWriter::create(dir.path()).unwrap();
        writer.write(&sample_record("Giant rat")).unwrap();
        writer.commit().unwrap();
        writer.close().unwrap();

        let conn = read_db(&db_path(dir.path())).unwrap();
        let (folder, members, out_of_date): (String, i64, Option<String>) = conn
            .query_row(
                "SELECT folder, members, out_of_date FROM pages WHERE title = 'Giant rat'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(folder, "monsters");
        assert_eq!(members, 1);
        assert_eq!(out_of_date, None);

        let field_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM fields WHERE title = 'Giant rat'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        // "members" (from `fields`) + "quest points" (from `facts.fields`).
        assert_eq!(field_count, 2);

        let num: Option<f64> = conn
            .query_row(
                "SELECT num FROM fields WHERE title = 'Giant rat' AND field = 'quest points'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(num, Some(2.0));

        let drop_item: String = conn
            .query_row(
                "SELECT item FROM drops WHERE monster = 'Giant rat'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(drop_item, "Bones");

        // Full-text index kept in step with sections via the trigger.
        let fts_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sections_fts WHERE sections_fts MATCH 'Intro'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fts_count, 1);

        // Case-insensitive alias lookup (COLLATE NOCASE on the column).
        let alias_title: String = conn
            .query_row(
                "SELECT title FROM aliases WHERE alias = 'TEST ALIAS'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(alias_title, "Giant rat");
    }

    #[test]
    fn remove_deletes_exact_title_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = WikiDbWriter::create(dir.path()).unwrap();
        writer.write(&sample_record("Fishing trawler")).unwrap();
        writer.commit().unwrap();
        // A page moved from "Fishing trawler" to "Fishing Trawler": write the new title, then
        // remove the old one by its exact (BINARY) spelling. The NOCASE index would otherwise
        // find — and a naive delete would remove — both.
        writer.write(&sample_record("Fishing Trawler")).unwrap();
        writer.remove("Fishing trawler").unwrap();
        writer.commit().unwrap();
        writer.close().unwrap();

        let conn = read_db(&db_path(dir.path())).unwrap();
        let remaining: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pages WHERE title = 'Fishing Trawler' COLLATE BINARY",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 1);
        let gone: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pages WHERE title = 'Fishing trawler' COLLATE BINARY",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(gone, 0);
    }

    #[test]
    fn close_resolves_redirect_links_to_the_page_they_point_to() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = WikiDbWriter::create(dir.path()).unwrap();
        // "DS2" is a redirect (an alias) of "Dragon Slayer II": a link written as "DS2" should
        // end up pointing at "Dragon Slayer II" after close() resolves it.
        let mut quest = sample_record("Some quest");
        quest.facts.links = vec![LinkFact {
            target: "DS2".to_string(),
            kind: LinkKind::Requires,
            depth: Some(1),
        }];
        writer.write(&quest).unwrap();
        let mut target = sample_record("Dragon Slayer II");
        target.aliases = vec!["DS2".to_string()];
        writer.write(&target).unwrap();
        writer.commit().unwrap();
        writer.close().unwrap();

        let conn = read_db(&db_path(dir.path())).unwrap();
        let resolved: String = conn
            .query_row(
                "SELECT target FROM links WHERE source = 'Some quest'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(resolved, "Dragon Slayer II");
    }

    #[test]
    fn db_is_current_checks_schema_version() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!db_is_current(dir.path()), "no file yet");
        let writer = WikiDbWriter::create(dir.path()).unwrap();
        writer.close().unwrap();
        assert!(db_is_current(dir.path()));
    }

    #[test]
    fn places_from_keeps_first_point_per_title() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = WikiDbWriter::create(dir.path()).unwrap();
        let mut record = sample_record("Varrock");
        record.places = vec![
            Place {
                x: 1.0,
                y: 1.0,
                plane: 0.0,
                map_id: None,
                version: Some("v1".to_string()),
            },
            Place {
                x: 2.0,
                y: 2.0,
                plane: 0.0,
                map_id: None,
                version: Some("v2".to_string()),
            },
        ];
        writer.write(&record).unwrap();
        writer.commit().unwrap();
        writer.close().unwrap();

        let places = places_from(dir.path()).unwrap();
        let (title, point) = places.iter().find(|(t, _)| t == "Varrock").unwrap();
        assert_eq!(title, "Varrock");
        assert_eq!(point.x, 1.0);
    }

    #[test]
    fn finalize_full_rebuild_swaps_the_file_in_and_clears_old_sidecars() {
        let dir = tempfile::tempdir().unwrap();
        let live = dir.path().join("wiki.db");
        std::fs::write(&live, b"old").unwrap();
        std::fs::write(with_suffix(&live, "-wal"), b"stale wal").unwrap();
        let new_db = dir.path().join("wiki.db.new");
        std::fs::write(&new_db, b"new").unwrap();

        finalize_full_rebuild(&new_db, &live).unwrap();

        assert_eq!(std::fs::read(&live).unwrap(), b"new");
        assert!(!with_suffix(&live, "-wal").exists());
        assert!(!new_db.exists());
    }

    #[test]
    fn variant_of_detects_last_man_standing_and_beta() {
        let mut cats = HashSet::new();
        cats.insert("Last Man Standing".to_string());
        assert_eq!(
            variant_of("Ultor ring (Last Man Standing)", &cats),
            Some("Last Man Standing".to_string())
        );

        let empty = HashSet::new();
        assert_eq!(
            variant_of("Some item (beta)", &empty),
            Some("beta".to_string())
        );
        assert_eq!(
            variant_of("Some item (Deadman)", &empty),
            Some("Deadman".to_string())
        );
        assert_eq!(variant_of("Ordinary item", &empty), None);
    }

    #[test]
    fn number_in_extracts_the_first_number() {
        assert_eq!(number_in("+12"), Some(12.0));
        assert_eq!(number_in("1,020"), Some(1020.0));
        assert_eq!(number_in("30 (Magic), 32 (Ranged)"), Some(30.0));
        assert_eq!(number_in("none"), None);
    }

    #[test]
    fn training_methods_and_quest_order_only_write_when_expected() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = WikiDbWriter::create(dir.path()).unwrap();
        let mut guide = sample_record("Free-to-play Fishing training");
        guide.training_skill = Some("Fishing".to_string());
        guide.training_methods = vec![TrainingMethodRow {
            section: "Shrimp".to_string(),
            method: "Net fishing".to_string(),
            levels: "1-20".to_string(),
            min_level: 1.0,
            max_level: Some(20.0),
            xp_per_hour: Some("10,000-20,000".to_string()),
            xp_rate: Some(15000.0),
            details: "At a fishing spot.".to_string(),
            out_of_date: false,
        }];
        writer.write(&guide).unwrap();

        let mut quest_guide = sample_record(QUEST_GUIDE);
        quest_guide.quest_order = vec![QuestOrderRow {
            position: 1,
            quest: "Cook's Assistant".to_string(),
            quest_points: Some(1.0),
            notes: "".to_string(),
            location: "Lumbridge".to_string(),
        }];
        writer.write(&quest_guide).unwrap();
        writer.commit().unwrap();
        writer.close().unwrap();

        let conn = read_db(&db_path(dir.path())).unwrap();
        let skill: String = conn
            .query_row(
                "SELECT skill FROM training_methods WHERE guide = 'Free-to-play Fishing training'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(skill, "Fishing");
        let quest: String = conn
            .query_row(
                "SELECT quest FROM quest_order WHERE position = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(quest, "Cook's Assistant");
    }
}
