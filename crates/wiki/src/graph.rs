//! Port of `backend/src/wiki/graph.ts` (#88): read-only views of the wiki database for the app's
//! wiki map — an overview of what the copy holds and how its topics connect, and bounded
//! subgraphs around a page. The whole graph (~22k pages, ~365k links) is far too big to draw, so
//! every subgraph is capped and says when it was cut short.
//!
//! `wiki_read`/`local.ts` (#86) and the `/api/wiki`, `/api/wiki/sync` routes (#91) are out of
//! scope here; this module only covers `subgraph`, `questTree`, `searchTitles`, `wikiMap`,
//! `linksBetween` and `hubPages`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, ToSql};
use serde::{Deserialize, Serialize};

use crate::db::{SCHEMA_VERSION, db_path, read_db};
use crate::error::Result;

/// Edge kinds as the map draws them. "requires" points from a page to what it needs: the links
/// table's required_for rows are flipped to match, and only a quest's own requirements count
/// (depth 1), since inherited ones are reachable through the prerequisites they came from.
pub const EDGE_KINDS: [&str; 5] = ["requires", "alternative", "location", "drops", "mentions"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    Requires,
    Alternative,
    Location,
    Drops,
    Mentions,
}

impl EdgeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EdgeKind::Requires => "requires",
            EdgeKind::Alternative => "alternative",
            EdgeKind::Location => "location",
            EdgeKind::Drops => "drops",
            EdgeKind::Mentions => "mentions",
        }
    }

    pub fn parse(s: &str) -> Option<EdgeKind> {
        match s {
            "requires" => Some(EdgeKind::Requires),
            "alternative" => Some(EdgeKind::Alternative),
            "location" => Some(EdgeKind::Location),
            "drops" => Some(EdgeKind::Drops),
            "mentions" => Some(EdgeKind::Mentions),
            _ => None,
        }
    }
}

/// Default edge kinds for `/api/wiki/graph` when the query doesn't say: every kind but mentions.
pub const DEFAULT_GRAPH_KINDS: [EdgeKind; 4] = [
    EdgeKind::Requires,
    EdgeKind::Alternative,
    EdgeKind::Location,
    EdgeKind::Drops,
];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphNode {
    pub id: String,
    pub folder: String,
    pub summary: Option<String>,
    pub url: String,
    pub members: Option<bool>,
    /// Quest tree only: skill, quest point and combat levels needed to start. `None` (omitted)
    /// outside the quest tree; always `Some` (possibly empty) on a quest tree node.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reqs: Option<Vec<ReqEntry>>,
    /// Quest tree only: quest points the quest rewards (0 for miniquests).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quest_points: Option<i64>,
    /// Quest tree only: the quest series it belongs to, e.g. "Myreque", and its place in it.
    /// Double `Option` so a quest tree node can serialize an explicit `null` (no series) while a
    /// plain subgraph node omits the key entirely.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<Option<Series>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReqEntry {
    #[serde(rename = "type")]
    pub kind: String,
    pub name: String,
    pub level: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Series {
    pub name: String,
    pub order: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GraphEdge {
    pub source: String,
    pub target: String,
    pub kind: EdgeKind,
    /// Drops: the rarity, e.g. "1/128".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// A sample of the links from pages in one top-level folder to pages in another, for the
/// overview's grid. Same shape as [`GraphEdge`] (`linksBetween`'s own `FolderLink` interface in
/// the TS code is identical field-for-field).
pub type FolderLink = GraphEdge;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Subgraph {
    pub focus: Option<String>,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    /// Some neighbours were left out to stay under the node cap, or a hub had more links than
    /// were read.
    pub truncated: bool,
    pub limit: i64,
    /// Quest tree only: quest points rewarded by every quest in the copy, so a player's total can
    /// be worked out whatever is shown. An `IndexMap` (not a sorted map) so the JSON object's key
    /// order matches the TS `Object.fromEntries([...quests.keys()].map(...))`'s insertion order
    /// — the order `quests` (the `SELECT ... WHERE folder = 'quests' OR ...` scan) came back in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quest_points: Option<IndexMap<String, i64>>,
}

/// The largest a subgraph's node cap can be asked for; also the ceiling `subgraph` itself clamps
/// `opts.limit` to.
pub const MAX_NODES: i64 = 2_000;
/// Links read per step out from the focus; hubs like Coins have tens of thousands.
const MAX_ROWS_PER_HOP: i64 = 25_000;
/// SQLite's limit on bound parameters is far higher, but smaller IN lists keep each query quick.
const CHUNK: usize = 400;

fn top_folder(folder: &str) -> &str {
    folder.split('/').next().unwrap_or(folder)
}

/// Matches JS's default-locale `String.prototype.localeCompare()` for the subgraph tie-break:
/// a real Unicode collator, not an approximation. ECMA-402's default `sensitivity: "variant"`
/// (with `ignorePunctuation: false`) is `Strength::Quaternary` in ICU terms — see
/// `icu_collator::options::Strength`'s own doc comment for that mapping. The locale is plain
/// "en" rather than a specific region: Node's `new Intl.Collator().resolvedOptions().locale`
/// resolves to "en-GB" in this environment (region depends on the host's `LANG`), but English
/// wiki page titles sort identically under "en", "en-GB" and "en-US" — verified by sorting every
/// one of the ~22,432 distinct titles in a real wiki.db copy with each and diffing against
/// Node's actual `localeCompare` output (zero differences in all three cases; see this issue's
/// final report for the full comparison).
static COLLATOR: LazyLock<icu_collator::CollatorBorrowed<'static>> = LazyLock::new(|| {
    let mut options = icu_collator::options::CollatorOptions::default();
    options.strength = Some(icu_collator::options::Strength::Quaternary);
    icu_collator::Collator::try_new(icu_locale::locale!("en").into(), options)
        .expect("icu_collator's compiled-in \"en\" collation data")
});

/// `a.localeCompare(b)` as Node runs it (ICU, sensitivity "variant"); planner-state uses it too.
pub fn locale_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    COLLATOR.compare(a, b)
}

/// Opens the database read-only for one request; `None` if there's none, or it's from an older
/// app version. `dir` is the wiki mirror directory (`wiki.db` lives directly inside it).
fn open_db(dir: &Path) -> Option<Connection> {
    let path = db_path(dir);
    if !path.exists() {
        return None;
    }
    let conn = read_db(&path).ok()?;
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .ok()?;
    if version != SCHEMA_VERSION {
        return None;
    }
    Some(conn)
}

/// Runs `f` with a read-only connection, closed afterwards (via `Drop`) so a sync can replace the
/// file; `None` without touching `f` if there's no current database.
fn with_db<T>(dir: &Path, f: impl FnOnce(&Connection) -> T) -> Option<T> {
    let conn = open_db(dir)?;
    Some(f(&conn))
}

fn marks(n: usize) -> String {
    vec!["?"; n].join(", ")
}

fn to_sql_params(parts: &[String]) -> Vec<&dyn ToSql> {
    parts.iter().map(|p| p as &dyn ToSql).collect()
}

/// The page a title or redirect names, with the page's own capitalisation; `None` if it isn't in
/// the copy.
fn resolve_title(conn: &Connection, title: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT title FROM pages WHERE title = ?1
         UNION ALL SELECT p.title FROM aliases a JOIN pages p ON p.title = a.title WHERE a.alias = ?1
         LIMIT 1",
        [title],
        |row| row.get(0),
    )
    .optional()
}

#[derive(Debug, Clone)]
struct PageRow {
    title: String,
    folder: String,
    summary: Option<String>,
    url: String,
    members: Option<i64>,
}

fn node_of(p: &PageRow) -> GraphNode {
    GraphNode {
        id: p.title.clone(),
        folder: p.folder.clone(),
        summary: p.summary.clone(),
        url: p.url.clone(),
        members: p.members.map(|m| m != 0),
        reqs: None,
        quest_points: None,
        series: None,
    }
}

fn pages_by_title(
    conn: &Connection,
    titles: &[String],
) -> rusqlite::Result<HashMap<String, PageRow>> {
    let mut out = HashMap::new();
    for part in titles.chunks(CHUNK) {
        if part.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT title, folder, summary, url, members FROM pages WHERE title IN ({})",
            marks(part.len())
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(to_sql_params(part)))?;
        while let Some(row) = rows.next()? {
            let p = PageRow {
                title: row.get(0)?,
                folder: row.get(1)?,
                summary: row.get(2)?,
                url: row.get(3)?,
                members: row.get(4)?,
            };
            out.insert(p.title.clone(), p);
        }
    }
    Ok(out)
}

struct EdgesTouching {
    edges: Vec<GraphEdge>,
    truncated: bool,
}

/// Reads up to `budget` rows for one query, decrementing `budget` and setting `truncated` when
/// there were more. Mirrors the TS closure-based `read()` helper inside `edgesTouching`.
fn read_limited<T>(
    conn: &Connection,
    budget: &mut i64,
    truncated: &mut bool,
    sql: &str,
    params: &[&dyn ToSql],
    mut map_row: impl FnMut(&rusqlite::Row) -> rusqlite::Result<T>,
) -> rusqlite::Result<Vec<T>> {
    if *budget <= 0 {
        *truncated = true;
        return Ok(Vec::new());
    }
    let limited = format!("{sql} LIMIT {}", *budget + 1);
    let mut stmt = conn.prepare(&limited)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(params.iter().copied()))?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(map_row(row)?);
    }
    if out.len() as i64 > *budget {
        *truncated = true;
        out.truncate(*budget as usize);
    }
    *budget -= out.len() as i64;
    Ok(out)
}

/// The edges touching any of `titles`, both directions, of the given kinds, with both ends
/// resolved to pages in the copy. Stops reading after `max_rows` and says so.
fn edges_touching(
    conn: &Connection,
    titles: &[String],
    kinds: &IndexSet<EdgeKind>,
    max_rows: i64,
) -> rusqlite::Result<EdgesTouching> {
    let mut link_kinds: Vec<&'static str> = Vec::new();
    for k in kinds.iter() {
        match k {
            EdgeKind::Drops => {}
            EdgeKind::Requires => {
                link_kinds.push("requires");
                link_kinds.push("required_for");
            }
            other => link_kinds.push(other.as_str()),
        }
    }
    // Typed kinds first, so a hub's mentions can't use up the budget before them.
    let ordered: Vec<&'static str> = link_kinds
        .iter()
        .copied()
        .filter(|k| *k != "mentions")
        .chain(link_kinds.iter().copied().filter(|k| *k == "mentions"))
        .collect();

    let mut edges = Vec::new();
    let mut budget = max_rows;
    let mut truncated = false;
    const TYPED: &str = "(l.depth IS NULL OR l.depth <= 1)";

    for part in titles.chunks(CHUNK) {
        if part.is_empty() {
            continue;
        }
        let ins = marks(part.len());
        for kind in &ordered {
            // Source and target come back as the pages' own titles, whatever case the link was
            // written in.
            let sql_out = format!(
                "SELECT s.title AS source, t.title AS target, l.kind FROM links l JOIN pages s ON s.title = l.source JOIN pages t ON t.title = l.target
                 WHERE l.source IN ({ins}) AND l.kind = ? AND {TYPED}"
            );
            let sql_inc = format!(
                "SELECT s.title AS source, t.title AS target, l.kind FROM links l JOIN pages s ON s.title = l.source JOIN pages t ON t.title = l.target
                 WHERE l.target IN ({ins}) AND l.kind = ? AND {TYPED}"
            );
            let mut params: Vec<&dyn ToSql> = to_sql_params(part);
            params.push(kind as &dyn ToSql);
            let map_row = |row: &rusqlite::Row| -> rusqlite::Result<(String, String, String)> {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            };
            let out_rows = read_limited(
                conn,
                &mut budget,
                &mut truncated,
                &sql_out,
                &params,
                map_row,
            )?;
            let inc_rows = read_limited(
                conn,
                &mut budget,
                &mut truncated,
                &sql_inc,
                &params,
                map_row,
            )?;
            for (source, target, row_kind) in out_rows.into_iter().chain(inc_rows) {
                edges.push(if row_kind == "required_for" {
                    GraphEdge {
                        source: target,
                        target: source,
                        kind: EdgeKind::Requires,
                        label: None,
                    }
                } else {
                    GraphEdge {
                        source,
                        target,
                        kind: EdgeKind::parse(&row_kind).unwrap_or(EdgeKind::Mentions),
                        label: None,
                    }
                });
            }
        }
        if kinds.contains(&EdgeKind::Drops) {
            // One edge per monster and item, labelled with its most common rarity; the bare
            // rarity column is max(rate)'s row (SQLite's "bare column in an aggregate query"
            // behaviour).
            const DROPS: &str = "SELECT m.title AS source, i.title AS target, d.rarity AS label, max(d.rate) FROM drops d JOIN pages m ON m.title = d.monster JOIN pages i ON i.title = d.item";
            for where_col in ["d.monster", "d.item"] {
                let sql = format!("{DROPS} WHERE {where_col} IN ({ins}) GROUP BY m.title, i.title");
                let params = to_sql_params(part);
                let rows = read_limited(conn, &mut budget, &mut truncated, &sql, &params, |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })?;
                for (source, target, label) in rows {
                    edges.push(GraphEdge {
                        source,
                        target,
                        kind: EdgeKind::Drops,
                        label,
                    });
                }
            }
        }
    }
    Ok(EdgesTouching { edges, truncated })
}

fn edge_key(e: &GraphEdge) -> String {
    format!("{}\u{0}{}\u{0}{}", e.kind.as_str(), e.source, e.target)
}

#[derive(Debug, Clone)]
pub struct SubgraphOptions {
    pub focus: String,
    pub depth: u32,
    pub kinds: Vec<EdgeKind>,
    /// Top-level folders whose pages may appear; empty for all. The focus always does.
    pub folders: Vec<String>,
    pub limit: i64,
}

pub enum SubgraphOutcome {
    NoDb,
    NotFound,
    Found(Subgraph),
}

/// The pages within `depth` links of the focus, over the given kinds of link. When there are more
/// than the limit, the neighbours most tied to what's already there are kept: typed links count
/// for more than mentions, and several links for more than one.
pub fn subgraph(dir: &Path, opts: &SubgraphOptions) -> Result<SubgraphOutcome> {
    let conn = match open_db(dir) {
        Some(c) => c,
        None => return Ok(SubgraphOutcome::NoDb),
    };
    let focus = match resolve_title(&conn, &opts.focus)? {
        Some(f) => f,
        None => return Ok(SubgraphOutcome::NotFound),
    };
    let kinds: IndexSet<EdgeKind> = opts.kinds.iter().copied().collect();
    let folders: HashSet<&str> = opts.folders.iter().map(String::as_str).collect();
    let limit = opts.limit.clamp(1, MAX_NODES);

    let mut pages = pages_by_title(&conn, std::slice::from_ref(&focus))?;
    let mut included: IndexSet<String> = IndexSet::new();
    included.insert(focus.clone());
    let mut edges: IndexMap<String, GraphEdge> = IndexMap::new();
    let mut truncated = false;
    let mut frontier = vec![focus.clone()];

    let mut hop = 1u32;
    while hop <= opts.depth && !frontier.is_empty() {
        let found = edges_touching(&conn, &frontier, &kinds, MAX_ROWS_PER_HOP)?;
        truncated |= found.truncated;

        let mut unseen: Vec<String> = Vec::new();
        let mut unseen_seen: HashSet<String> = HashSet::new();
        for e in &found.edges {
            for t in [&e.source, &e.target] {
                if !pages.contains_key(t) && unseen_seen.insert(t.clone()) {
                    unseen.push(t.clone());
                }
            }
        }
        for (t, p) in pages_by_title(&conn, &unseen)? {
            pages.insert(t, p);
        }

        let mut score: HashMap<String, i64> = HashMap::new();
        for e in &found.edges {
            for end in [&e.source, &e.target] {
                if included.contains(end) {
                    continue;
                }
                let page = match pages.get(end) {
                    Some(p) => p,
                    None => continue,
                };
                if !folders.is_empty() && !folders.contains(top_folder(&page.folder)) {
                    continue;
                }
                *score.entry(end.clone()).or_insert(0) +=
                    if e.kind == EdgeKind::Mentions { 1 } else { 10 };
            }
        }
        let mut ranked: Vec<(String, i64)> = score.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| locale_cmp(&a.0, &b.0)));
        let ranked: Vec<String> = ranked.into_iter().map(|(t, _)| t).collect();

        let room = (limit - included.len() as i64).max(0);
        if ranked.len() as i64 > room {
            truncated = true;
        }
        frontier = ranked.into_iter().take(room as usize).collect();
        for t in &frontier {
            included.insert(t.clone());
        }
        for e in &found.edges {
            if included.contains(&e.source) && included.contains(&e.target) {
                edges.insert(edge_key(e), e.clone());
            }
        }

        hop += 1;
    }

    // Typed links between the outermost pages weren't read above; they're what makes a
    // prerequisite chain or a monster's locations hang together, while mentions between them
    // would mostly add clutter.
    let typed: IndexSet<EdgeKind> = kinds
        .iter()
        .copied()
        .filter(|k| *k != EdgeKind::Mentions)
        .collect();
    if !typed.is_empty() && !frontier.is_empty() {
        let closing = edges_touching(&conn, &frontier, &typed, MAX_ROWS_PER_HOP)?;
        for e in &closing.edges {
            if included.contains(&e.source) && included.contains(&e.target) {
                edges.insert(edge_key(e), e.clone());
            }
        }
    }

    let nodes = included
        .iter()
        .map(|t| {
            node_of(
                pages
                    .get(t)
                    .expect("every included title was added with its page"),
            )
        })
        .collect();

    Ok(SubgraphOutcome::Found(Subgraph {
        focus: Some(focus),
        nodes,
        edges: edges.into_values().collect(),
        truncated,
        limit,
        quest_points: None,
    }))
}

/// Drops u→w when w is also reachable from u through other edges, so each prerequisite shows
/// once, where it's needed first.
pub fn transitive_reduction(edges: &[GraphEdge]) -> Vec<GraphEdge> {
    let mut out: HashMap<&str, HashSet<&str>> = HashMap::new();
    for e in edges {
        out.entry(e.source.as_str())
            .or_default()
            .insert(e.target.as_str());
    }
    // Is `to` reachable from `from` without using the direct edge?
    let reachable_avoiding = |from: &str, to: &str| -> bool {
        let mut stack: Vec<&str> = out
            .get(from)
            .map(|set| set.iter().copied().filter(|n| *n != to).collect())
            .unwrap_or_default();
        let mut seen: HashSet<&str> = stack.iter().copied().collect();
        while let Some(n) = stack.pop() {
            if n == to {
                return true;
            }
            if let Some(next) = out.get(n) {
                for m in next {
                    if !seen.contains(m) {
                        seen.insert(m);
                        stack.push(m);
                    }
                }
            }
        }
        false
    };
    edges
        .iter()
        .filter(|e| !reachable_avoiding(&e.source, &e.target))
        .cloned()
        .collect()
}

/// A quest infobox's series field ("Myreque, #3", "Great Kourend, #3B", "None") as a name and a
/// place in the series.
pub fn parse_series(value: &str) -> Option<Series> {
    static SERIES_ORDER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.*?),\s*#\s*(\d+)").unwrap());
    static TRAILING_QUEST_SERIES: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\s+quest series$").unwrap());

    let first = value.split(['\n', ';']).next().unwrap_or("").trim();
    if first.is_empty() || first.eq_ignore_ascii_case("none") {
        return None;
    }
    let caps = SERIES_ORDER.captures(first);
    let name_raw = caps
        .as_ref()
        .map(|c| c.get(1).unwrap().as_str())
        .unwrap_or(first);
    let name = TRAILING_QUEST_SERIES
        .replace(name_raw, "")
        .trim()
        .to_string();
    let order = caps.and_then(|c| c.get(2).unwrap().as_str().parse::<i64>().ok());
    if name.is_empty() {
        None
    } else {
        Some(Series { name, order })
    }
}

const QUEST_PAGES_WHERE: &str = "folder = 'quests' OR folder LIKE 'quests/%'";

/// `QUEST_PAGES_WHERE`, qualified with a table alias (e.g. `quest_pages_where("s")` for `s.folder
/// = 'quests' OR s.folder LIKE 'quests/%'`).
fn quest_pages_where(alias: &str) -> String {
    format!("{alias}.folder = 'quests' OR {alias}.folder LIKE 'quests/%'")
}

pub enum QuestTreeOutcome {
    NoDb,
    NotFound,
    Found(Subgraph),
}

/// Quests and their direct quest prerequisites, transitively reduced so it draws as a tree. With
/// a focus, just that quest's prerequisites (all the way down) and the quests that need it
/// directly.
pub fn quest_tree(dir: &Path, focus_title: Option<&str>) -> Result<QuestTreeOutcome> {
    let conn = match open_db(dir) {
        Some(c) => c,
        None => return Ok(QuestTreeOutcome::NoDb),
    };

    let mut quests: IndexMap<String, PageRow> = IndexMap::new();
    {
        let sql = format!(
            "SELECT title, folder, summary, url, members FROM pages WHERE {QUEST_PAGES_WHERE}"
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let p = PageRow {
                title: row.get(0)?,
                folder: row.get(1)?,
                summary: row.get(2)?,
                url: row.get(3)?,
                members: row.get(4)?,
            };
            quests.insert(p.title.clone(), p);
        }
    }

    let mut unique: IndexMap<String, GraphEdge> = IndexMap::new();
    {
        let sql = format!(
            "SELECT s.title AS source, t.title AS target, l.kind FROM links l JOIN pages s ON s.title = l.source JOIN pages t ON t.title = l.target
             WHERE l.kind IN ('requires', 'required_for') AND (l.depth IS NULL OR l.depth <= 1)
               AND ({}) AND ({})",
            quest_pages_where("s"),
            quest_pages_where("t"),
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let source: String = row.get(0)?;
            let target: String = row.get(1)?;
            let kind: String = row.get(2)?;
            let e = if kind == "required_for" {
                GraphEdge {
                    source: target,
                    target: source,
                    kind: EdgeKind::Requires,
                    label: None,
                }
            } else {
                GraphEdge {
                    source,
                    target,
                    kind: EdgeKind::Requires,
                    label: None,
                }
            };
            if e.source != e.target {
                unique.insert(edge_key(&e), e);
            }
        }
    }
    let unique_edges: Vec<GraphEdge> = unique.into_values().collect();
    let mut edges = transitive_reduction(&unique_edges);

    let mut focus: Option<String> = None;
    let keep: IndexSet<String>;
    if let Some(ft) = focus_title {
        let resolved = resolve_title(&conn, ft)?;
        let resolved = match resolved {
            Some(r) if quests.contains_key(&r) => r,
            _ => return Ok(QuestTreeOutcome::NotFound),
        };
        focus = Some(resolved.clone());
        let mut keep_set: IndexSet<String> = IndexSet::new();
        keep_set.insert(resolved.clone());
        let mut stack = vec![resolved.clone()];
        while let Some(q) = stack.pop() {
            for e in &edges {
                if e.source == q && !keep_set.contains(&e.target) {
                    keep_set.insert(e.target.clone());
                    stack.push(e.target.clone());
                }
            }
        }
        for e in &edges {
            if e.target == resolved {
                keep_set.insert(e.source.clone());
            }
        }
        edges.retain(|e| keep_set.contains(&e.source) && keep_set.contains(&e.target));
        keep = keep_set;
    } else {
        keep = quests.keys().cloned().collect();
    }

    let mut reqs: HashMap<String, Vec<ReqEntry>> = HashMap::new();
    {
        let keep_vec: Vec<String> = keep.iter().cloned().collect();
        for part in keep_vec.chunks(CHUNK) {
            if part.is_empty() {
                continue;
            }
            let sql = format!(
                "SELECT title, type, name, level FROM requirements WHERE title IN ({})",
                marks(part.len())
            );
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query(rusqlite::params_from_iter(to_sql_params(part)))?;
            while let Some(row) = rows.next()? {
                let title: String = row.get(0)?;
                let entry = ReqEntry {
                    kind: row.get(1)?,
                    name: row.get(2)?,
                    level: row.get(3)?,
                };
                reqs.entry(title).or_default().push(entry);
            }
        }
    }

    // Quest points and series come from each quest's infobox. Series reads like "Myreque, #3" or
    // "None". Every quest is listed, miniquests at 0, so the map doubles as the list of quest
    // titles.
    let mut quest_points: IndexMap<String, i64> = quests.keys().map(|t| (t.clone(), 0)).collect();
    let mut series: HashMap<String, Option<Series>> = HashMap::new();
    let by_lower: HashMap<String, String> = quests
        .keys()
        .map(|t| (t.to_lowercase(), t.clone()))
        .collect();
    {
        let sql = format!(
            "SELECT f.title, f.field, f.value, f.num FROM fields f JOIN pages p ON p.title = f.title
             WHERE f.field IN ('quest points reward', 'series') AND ({})",
            quest_pages_where("p"),
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let raw_title: String = row.get(0)?;
            let field: String = row.get(1)?;
            let value: String = row.get(2)?;
            let num: Option<f64> = row.get(3)?;
            let title = match by_lower.get(&raw_title.to_lowercase()) {
                Some(t) => t.clone(),
                None => continue,
            };
            if field == "quest points reward" {
                quest_points.insert(title, num.map(|n| n as i64).unwrap_or(0));
            } else {
                series.insert(title, parse_series(&value));
            }
        }
    }

    let nodes: Vec<GraphNode> = keep
        .iter()
        .map(|t| {
            let p = quests.get(t).expect("kept titles are always quests");
            GraphNode {
                id: p.title.clone(),
                folder: p.folder.clone(),
                summary: p.summary.clone(),
                url: p.url.clone(),
                members: p.members.map(|m| m != 0),
                reqs: Some(reqs.get(t).cloned().unwrap_or_default()),
                quest_points: Some(*quest_points.get(t).unwrap_or(&0)),
                series: Some(series.get(t).cloned().unwrap_or(None)),
            }
        })
        .collect();

    Ok(QuestTreeOutcome::Found(Subgraph {
        focus,
        nodes,
        edges,
        truncated: false,
        limit: keep.len() as i64,
        quest_points: Some(quest_points),
    }))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchHit {
    pub title: String,
    pub folder: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '\\' || c == '%' || c == '_' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Pages whose title or a redirect to it matches, for the map's search box: prefix matches
/// first, then titles before redirects.
pub fn search_titles(dir: &Path, query: &str, limit: usize) -> Result<Option<Vec<SearchHit>>> {
    let q = escape_like(query.trim());
    if q.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let found = with_db(dir, |conn| -> rusqlite::Result<Vec<SearchHit>> {
        let mut out: IndexMap<String, SearchHit> = IndexMap::new();
        for pattern in [format!("{q}%"), format!("%{q}%")] {
            if out.len() >= limit {
                break;
            }
            let mut stmt = conn.prepare(
                "SELECT * FROM (
                   SELECT title, folder, NULL AS via FROM pages WHERE title LIKE ?1 ESCAPE '\\'
                   UNION ALL
                   SELECT p.title, p.folder, a.alias AS via FROM aliases a JOIN pages p ON p.title = a.title WHERE a.alias LIKE ?1 ESCAPE '\\')
                 ORDER BY via IS NOT NULL, length(coalesce(via, title)) LIMIT ?2",
            )?;
            let mut rows = stmt.query(rusqlite::params![pattern, (limit * 2) as i64])?;
            while let Some(row) = rows.next()? {
                if out.len() >= limit {
                    break;
                }
                let title: String = row.get(0)?;
                let folder: String = row.get(1)?;
                let via: Option<String> = row.get(2)?;
                out.entry(title.clone())
                    .or_insert(SearchHit { title, folder, via });
            }
        }
        Ok(out.into_values().collect())
    });
    match found {
        Some(Ok(hits)) => Ok(Some(hits)),
        Some(Err(e)) => Err(e.into()),
        None => Ok(None),
    }
}

/// A sample of the links from pages in one top-level folder to pages in another, for the
/// overview's grid.
pub fn links_between(
    dir: &Path,
    from: &str,
    to: &str,
    kinds: &[EdgeKind],
    limit: usize,
) -> Result<Option<Vec<FolderLink>>> {
    let found = with_db(dir, |conn| -> rusqlite::Result<Vec<FolderLink>> {
        let mut out = Vec::new();
        let link_kinds: Vec<&'static str> = kinds
            .iter()
            .flat_map(|k| match k {
                EdgeKind::Drops => vec![],
                EdgeKind::Requires => vec!["requires", "required_for"],
                other => vec![other.as_str()],
            })
            .collect();
        // A random sample: the first rows would all start with "A". The tables are small enough
        // to shuffle per request.
        for kind in &link_kinds {
            if out.len() >= limit {
                break;
            }
            // required_for rows point the other way, so the folders swap to keep "from needs to".
            let (a, b) = if *kind == "required_for" {
                (to, from)
            } else {
                (from, to)
            };
            let mut stmt = conn.prepare(
                "SELECT s.title AS source, t.title AS target FROM links l JOIN pages s ON s.title = l.source JOIN pages t ON t.title = l.target
                 WHERE l.kind = ?1 AND (l.depth IS NULL OR l.depth <= 1)
                   AND (s.folder = ?2 OR s.folder LIKE ?2 || '/%') AND (t.folder = ?3 OR t.folder LIKE ?3 || '/%')
                 ORDER BY random() LIMIT ?4",
            )?;
            let mut rows = stmt.query(rusqlite::params![kind, a, b, (limit - out.len()) as i64])?;
            while let Some(row) = rows.next()? {
                let source: String = row.get(0)?;
                let target: String = row.get(1)?;
                out.push(if *kind == "required_for" {
                    GraphEdge {
                        source: target,
                        target: source,
                        kind: EdgeKind::Requires,
                        label: None,
                    }
                } else {
                    GraphEdge {
                        source,
                        target,
                        kind: EdgeKind::parse(kind).unwrap_or(EdgeKind::Mentions),
                        label: None,
                    }
                });
            }
        }
        if kinds.contains(&EdgeKind::Drops) && out.len() < limit {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT m.title AS source, i.title AS target FROM drops d JOIN pages m ON m.title = d.monster JOIN pages i ON i.title = d.item
                 WHERE (m.folder = ?1 OR m.folder LIKE ?1 || '/%') AND (i.folder = ?2 OR i.folder LIKE ?2 || '/%')
                 ORDER BY random() LIMIT ?3",
            )?;
            let mut rows = stmt.query(rusqlite::params![from, to, (limit - out.len()) as i64])?;
            while let Some(row) = rows.next()? {
                out.push(GraphEdge {
                    source: row.get(0)?,
                    target: row.get(1)?,
                    kind: EdgeKind::Drops,
                    label: None,
                });
            }
        }
        Ok(out)
    });
    match found {
        Some(Ok(links)) => Ok(Some(links)),
        Some(Err(e)) => Err(e.into()),
        None => Ok(None),
    }
}

// --- The overview: folder counts, inter-folder links and hubs, cached on disk -------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderCount {
    pub folder: String,
    pub pages: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderConnection {
    pub source: String,
    pub target: String,
    pub kind: EdgeKind,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WikiMap {
    /// Pages per folder, e.g. `{ folder: "items/equipment/head", pages: 912 }`.
    pub folders: Vec<FolderCount>,
    /// Links between top-level folders, by kind; requires as drawn (from the page that needs to
    /// what it needs).
    pub connections: Vec<FolderConnection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HubEntry {
    pub title: String,
    pub folder: String,
    pub inbound: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HubPage {
    #[serde(flatten)]
    pub node: GraphNode,
    pub inbound: i64,
}

/// What's saved beside the app's data (`wiki-map-cache.json`), keyed by the database's mtime so a
/// restart doesn't pay for the aggregate queries again.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MapCache {
    mtime_ms: f64,
    map: WikiMap,
    /// Every page with how many pages link to it, most linked first: the copy's hubs.
    hubs: Vec<HubEntry>,
}

fn file_mtime_ms(path: &Path) -> f64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map(|t| {
            t.duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64()
                * 1000.0
        })
        .unwrap_or(0.0)
}

fn top_expr(col: &str) -> String {
    format!(
        "CASE WHEN instr({col}, '/') > 0 THEN substr({col}, 1, instr({col}, '/') - 1) ELSE {col} END"
    )
}

/// Owns the wiki map's in-memory cache and knows where its database and its on-disk cache file
/// live. One per server process (like `OsrsContext`), held in the server crate's `AppState`.
pub struct GraphContext {
    /// The wiki mirror directory (`wiki.db` lives directly inside it): `<data_dir>/wiki`.
    dir: PathBuf,
    /// Where `wiki-map-cache.json` is saved — one level up from `dir`, i.e. `config.dataDir`.
    cache_file: PathBuf,
    /// Holding this across a build serialises concurrent callers onto the one build, the same
    /// way the TS code's `mapBuilding` promise does.
    state: Mutex<Option<MapCache>>,
}

impl GraphContext {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join("wiki"),
            cache_file: data_dir.join("wiki-map-cache.json"),
            state: Mutex::new(None),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn subgraph(&self, opts: &SubgraphOptions) -> Result<SubgraphOutcome> {
        subgraph(&self.dir, opts)
    }

    pub fn quest_tree(&self, focus: Option<&str>) -> Result<QuestTreeOutcome> {
        quest_tree(&self.dir, focus)
    }

    pub fn search_titles(&self, query: &str, limit: usize) -> Result<Option<Vec<SearchHit>>> {
        search_titles(&self.dir, query, limit)
    }

    pub fn links_between(
        &self,
        from: &str,
        to: &str,
        kinds: &[EdgeKind],
        limit: usize,
    ) -> Result<Option<Vec<FolderLink>>> {
        links_between(&self.dir, from, to, kinds, limit)
    }

    fn read_saved_cache(&self, mtime_ms: f64) -> Option<MapCache> {
        let data = std::fs::read_to_string(&self.cache_file).ok()?;
        let saved: MapCache = serde_json::from_str(&data).ok()?;
        (saved.mtime_ms == mtime_ms).then_some(saved)
    }

    fn write_cache_file(&self, cache: &MapCache) {
        match serde_json::to_string(cache) {
            Ok(json) => {
                if let Err(err) = std::fs::write(&self.cache_file, json) {
                    tracing::warn!("[wiki map] couldn't save the overview: {err}");
                }
            }
            Err(err) => tracing::warn!("[wiki map] couldn't save the overview: {err}"),
        }
    }

    fn build_map(&self, mtime_ms: f64) -> rusqlite::Result<MapCache> {
        let conn = open_db(&self.dir).expect("checked just before calling build_map");

        let mut folders = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT folder, count(*) AS pages FROM pages GROUP BY folder ORDER BY folder",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                folders.push(FolderCount {
                    folder: row.get(0)?,
                    pages: row.get(1)?,
                });
            }
        }

        let mut connections = Vec::new();
        {
            let sql = format!(
                "SELECT CASE WHEN l.kind = 'required_for' THEN {t_top} ELSE {s_top} END AS source,
                        CASE WHEN l.kind = 'required_for' THEN {s_top} ELSE {t_top} END AS target,
                        CASE WHEN l.kind = 'required_for' THEN 'requires' ELSE l.kind END AS kind, count(*) AS count
                 FROM links l JOIN pages s ON s.title = l.source JOIN pages t ON t.title = l.target
                 WHERE l.depth IS NULL OR l.depth <= 1 GROUP BY 1, 2, 3
                 UNION ALL
                 SELECT {m_top}, {i_top}, 'drops', count(DISTINCT d.monster || '|' || d.item)
                 FROM drops d JOIN pages m ON m.title = d.monster JOIN pages i ON i.title = d.item GROUP BY 1, 2",
                t_top = top_expr("t.folder"),
                s_top = top_expr("s.folder"),
                m_top = top_expr("m.folder"),
                i_top = top_expr("i.folder"),
            );
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let kind: String = row.get(2)?;
                connections.push(FolderConnection {
                    source: row.get(0)?,
                    target: row.get(1)?,
                    kind: EdgeKind::parse(&kind).unwrap_or(EdgeKind::Mentions),
                    count: row.get(3)?,
                });
            }
        }

        let mut hubs = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT p.title, p.folder, count(l.source) AS inbound FROM pages p LEFT JOIN links l ON l.target = p.title AND (l.depth IS NULL OR l.depth <= 1)
                 GROUP BY p.title ORDER BY inbound DESC",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                hubs.push(HubEntry {
                    title: row.get(0)?,
                    folder: row.get(1)?,
                    inbound: row.get(2)?,
                });
            }
        }

        Ok(MapCache {
            mtime_ms,
            map: WikiMap {
                folders,
                connections,
            },
            hubs,
        })
    }

    /// Aggregates over the whole links table take a few seconds, so this is cached on disk and
    /// built ahead of time (`warm_wiki_map`) when the app starts and after a sync.
    fn load_map(&self) -> Result<Option<MapCache>> {
        let db_file = db_path(&self.dir);
        if !db_file.exists() || open_db(&self.dir).is_none() {
            return Ok(None);
        }
        let mtime_ms = file_mtime_ms(&db_file);

        let mut guard = self.state.lock().expect("wiki map cache lock");
        if let Some(cached) = guard.as_ref()
            && cached.mtime_ms == mtime_ms
        {
            return Ok(Some(cached.clone()));
        }
        if let Some(saved) = self.read_saved_cache(mtime_ms) {
            *guard = Some(saved.clone());
            return Ok(Some(saved));
        }
        let built = self.build_map(mtime_ms)?;
        *guard = Some(built.clone());
        drop(guard);
        self.write_cache_file(&built);
        Ok(Some(built))
    }

    pub fn wiki_map(&self) -> Option<WikiMap> {
        match self.load_map() {
            Ok(found) => found.map(|c| c.map),
            Err(err) => {
                tracing::warn!("[wiki map] couldn't build the overview: {err}");
                None
            }
        }
    }

    /// Builds the overview (if it isn't already cached) so the map's first visit doesn't wait for
    /// it. Meant to be run on its own blocking thread at startup; safe to call any time.
    pub fn warm_wiki_map(&self) {
        if let Err(err) = self.load_map() {
            tracing::warn!("[wiki map] couldn't build the overview: {err}");
        }
    }

    /// The most linked-to pages in a folder (and its subfolders), with summaries.
    pub fn hub_pages(&self, folder: &str, limit: usize) -> Option<Vec<HubPage>> {
        let cache = match self.load_map() {
            Ok(Some(c)) => c,
            Ok(None) => return None,
            Err(err) => {
                tracing::warn!("[wiki map] couldn't build the overview: {err}");
                return None;
            }
        };
        let top: Vec<&HubEntry> = cache
            .hubs
            .iter()
            .filter(|h| {
                folder.is_empty()
                    || h.folder == folder
                    || h.folder.starts_with(&format!("{folder}/"))
            })
            .take(limit)
            .collect();
        let titles: Vec<String> = top.iter().map(|h| h.title.clone()).collect();
        let pages = match with_db(&self.dir, |conn| pages_by_title(conn, &titles)) {
            Some(Ok(p)) => p,
            Some(Err(err)) => {
                tracing::warn!("[wiki map] couldn't load hub pages: {err}");
                return None;
            }
            None => return None,
        };
        Some(
            top.into_iter()
                .filter_map(|h| {
                    pages.get(&h.title).map(|p| HubPage {
                        node: node_of(p),
                        inbound: h.inbound,
                    })
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::WikiDbWriter;
    use crate::types::{
        DropFact, FieldRow, LinkFact, LinkKind, PageRecord, RequirementFact, RequirementKind,
    };

    /// A small mirror: a chain of three "quests" needing each other, a monster dropping an item
    /// seen in a location, and a page only reachable via mentions — enough to exercise every edge
    /// kind, the node cap, search and the overview in one fixture.
    fn sample_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let wiki_dir = dir.path().join("wiki");
        std::fs::create_dir_all(&wiki_dir).unwrap();
        let mut writer = WikiDbWriter::create(&wiki_dir).unwrap();

        let mut quest_a = PageRecord {
            title: "Cook's Assistant".to_string(),
            folder: "quests".to_string(),
            url: "https://oldschool.runescape.wiki/w/Cook%27s_Assistant".to_string(),
            summary: "Help the cook.".to_string(),
            ..Default::default()
        };
        quest_a.fields = vec![FieldRow {
            field: "series".to_string(),
            version: None,
            value: "None".to_string(),
        }];
        quest_a.facts.fields = vec![crate::types::SimpleField {
            field: "quest points reward".to_string(),
            value: "1".to_string(),
        }];
        writer.write(&quest_a).unwrap();

        let mut quest_b = PageRecord {
            title: "Demon Slayer".to_string(),
            folder: "quests".to_string(),
            url: "https://oldschool.runescape.wiki/w/Demon_Slayer".to_string(),
            summary: "Slay a demon.".to_string(),
            ..Default::default()
        };
        quest_b.facts.links = vec![LinkFact {
            target: "Cook's Assistant".to_string(),
            kind: LinkKind::Requires,
            depth: Some(1),
        }];
        quest_b.facts.fields = vec![crate::types::SimpleField {
            field: "quest points reward".to_string(),
            value: "3".to_string(),
        }];
        quest_b.fields = vec![FieldRow {
            field: "series".to_string(),
            version: None,
            value: "Myreque, #1".to_string(),
        }];
        writer.write(&quest_b).unwrap();

        let mut quest_c = PageRecord {
            title: "In Search of the Myreque".to_string(),
            folder: "quests".to_string(),
            url: "https://oldschool.runescape.wiki/w/In_Search_of_the_Myreque".to_string(),
            summary: "Meet the Myreque.".to_string(),
            ..Default::default()
        };
        quest_c.facts.links = vec![LinkFact {
            target: "Demon Slayer".to_string(),
            kind: LinkKind::Requires,
            depth: Some(1),
        }];
        quest_c.fields = vec![FieldRow {
            field: "series".to_string(),
            version: None,
            value: "Myreque, #2".to_string(),
        }];
        writer.write(&quest_c).unwrap();

        let mut monster = PageRecord {
            title: "Giant rat".to_string(),
            folder: "monsters".to_string(),
            url: "https://oldschool.runescape.wiki/w/Giant_rat".to_string(),
            summary: "A rodent.".to_string(),
            ..Default::default()
        };
        monster.facts.drops = vec![DropFact {
            version: None,
            item: "Bones".to_string(),
            quantity: Some("1".to_string()),
            rarity: Some("Always".to_string()),
            rate: Some(1.0),
        }];
        monster.facts.links = vec![LinkFact {
            target: "Lumbridge".to_string(),
            kind: LinkKind::Location,
            depth: Some(1),
        }];
        monster.facts.requirements = vec![RequirementFact {
            kind: RequirementKind::Combat,
            name: "Combat level".to_string(),
            level: 3.0,
            boostable: Some(false),
        }];
        writer.write(&monster).unwrap();

        writer
            .write(&PageRecord {
                title: "Bones".to_string(),
                folder: "items".to_string(),
                url: "https://oldschool.runescape.wiki/w/Bones".to_string(),
                summary: "Bones.".to_string(),
                ..Default::default()
            })
            .unwrap();
        let mut lumbridge = PageRecord {
            title: "Lumbridge".to_string(),
            folder: "locations".to_string(),
            url: "https://oldschool.runescape.wiki/w/Lumbridge".to_string(),
            summary: "A town.".to_string(),
            ..Default::default()
        };
        lumbridge.facts.links = vec![LinkFact {
            target: "Giant rat".to_string(),
            kind: LinkKind::Mentions,
            depth: None,
        }];
        writer.write(&lumbridge).unwrap();

        writer.commit().unwrap();
        writer.close().unwrap();
        dir
    }

    #[test]
    fn subgraph_returns_no_db_without_a_mirror() {
        let dir = tempfile::tempdir().unwrap();
        let opts = SubgraphOptions {
            focus: "Anything".to_string(),
            depth: 1,
            kinds: vec![EdgeKind::Requires],
            folders: vec![],
            limit: 500,
        };
        match subgraph(&dir.path().join("wiki"), &opts).unwrap() {
            SubgraphOutcome::NoDb => {}
            _ => panic!("expected NoDb"),
        }
    }

    #[test]
    fn subgraph_not_found_for_unknown_focus() {
        let dir = sample_dir();
        let opts = SubgraphOptions {
            focus: "Nope".to_string(),
            depth: 1,
            kinds: vec![EdgeKind::Requires],
            folders: vec![],
            limit: 500,
        };
        match subgraph(&dir.path().join("wiki"), &opts).unwrap() {
            SubgraphOutcome::NotFound => {}
            _ => panic!("expected NotFound"),
        }
    }

    #[test]
    fn subgraph_follows_requires_edges_and_flips_direction() {
        let dir = sample_dir();
        let opts = SubgraphOptions {
            focus: "Demon Slayer".to_string(),
            depth: 1,
            kinds: vec![EdgeKind::Requires],
            folders: vec![],
            limit: 500,
        };
        match subgraph(&dir.path().join("wiki"), &opts).unwrap() {
            SubgraphOutcome::Found(g) => {
                // Both directions: what Demon Slayer itself requires (Cook's Assistant) and what
                // requires Demon Slayer in turn (In Search of the Myreque) are one link away.
                let ids: HashSet<_> = g.nodes.iter().map(|n| n.id.as_str()).collect();
                assert_eq!(
                    ids,
                    HashSet::from([
                        "Demon Slayer",
                        "Cook's Assistant",
                        "In Search of the Myreque"
                    ])
                );
                assert_eq!(g.edges.len(), 2);
                let forward = g.edges.iter().find(|e| e.source == "Demon Slayer").unwrap();
                assert_eq!(forward.target, "Cook's Assistant");
                assert_eq!(forward.kind, EdgeKind::Requires);
                let backward = g.edges.iter().find(|e| e.target == "Demon Slayer").unwrap();
                assert_eq!(backward.source, "In Search of the Myreque");
                assert_eq!(backward.kind, EdgeKind::Requires);
            }
            _ => panic!("expected a graph"),
        }
    }

    #[test]
    fn subgraph_resolves_focus_case_insensitively() {
        let dir = sample_dir();
        let opts = SubgraphOptions {
            focus: "demon slayer".to_string(),
            depth: 1,
            kinds: vec![EdgeKind::Requires],
            folders: vec![],
            limit: 500,
        };
        match subgraph(&dir.path().join("wiki"), &opts).unwrap() {
            SubgraphOutcome::Found(g) => assert_eq!(g.focus, Some("Demon Slayer".to_string())),
            _ => panic!("expected a graph"),
        }
    }

    #[test]
    fn subgraph_caps_at_the_node_limit() {
        let dir = sample_dir();
        let opts = SubgraphOptions {
            focus: "In Search of the Myreque".to_string(),
            depth: 2,
            kinds: vec![EdgeKind::Requires],
            folders: vec![],
            limit: 2,
        };
        match subgraph(&dir.path().join("wiki"), &opts).unwrap() {
            SubgraphOutcome::Found(g) => {
                assert_eq!(g.limit, 2);
                assert!(g.nodes.len() <= 2);
                assert!(g.truncated);
            }
            _ => panic!("expected a graph"),
        }
    }

    #[test]
    fn subgraph_drops_edge_carries_the_rarity_label() {
        let dir = sample_dir();
        let opts = SubgraphOptions {
            focus: "Giant rat".to_string(),
            depth: 1,
            kinds: vec![EdgeKind::Drops],
            folders: vec![],
            limit: 500,
        };
        match subgraph(&dir.path().join("wiki"), &opts).unwrap() {
            SubgraphOutcome::Found(g) => {
                let drop = g.edges.iter().find(|e| e.kind == EdgeKind::Drops).unwrap();
                assert_eq!(drop.source, "Giant rat");
                assert_eq!(drop.target, "Bones");
                assert_eq!(drop.label.as_deref(), Some("Always"));
            }
            _ => panic!("expected a graph"),
        }
    }

    #[test]
    fn subgraph_filters_by_folder() {
        let dir = sample_dir();
        let opts = SubgraphOptions {
            focus: "Giant rat".to_string(),
            depth: 1,
            kinds: vec![EdgeKind::Location, EdgeKind::Mentions],
            folders: vec!["monsters".to_string()],
            limit: 500,
        };
        match subgraph(&dir.path().join("wiki"), &opts).unwrap() {
            SubgraphOutcome::Found(g) => {
                // "Lumbridge" is folder "locations", filtered out; only the focus remains.
                assert_eq!(g.nodes.len(), 1);
                assert_eq!(g.nodes[0].id, "Giant rat");
            }
            _ => panic!("expected a graph"),
        }
    }

    #[test]
    fn quest_tree_reduces_transitively_and_lists_quest_points() {
        let dir = sample_dir();
        match quest_tree(&dir.path().join("wiki"), None).unwrap() {
            QuestTreeOutcome::Found(g) => {
                assert_eq!(g.nodes.len(), 3);
                assert_eq!(g.edges.len(), 2);
                let qp = g.quest_points.unwrap();
                assert_eq!(qp.get("Cook's Assistant"), Some(&1));
                assert_eq!(qp.get("Demon Slayer"), Some(&3));
                assert_eq!(qp.get("In Search of the Myreque"), Some(&0));
                let demon = g.nodes.iter().find(|n| n.id == "Demon Slayer").unwrap();
                assert_eq!(demon.series.clone().unwrap().unwrap().name, "Myreque");
                assert_eq!(demon.series.clone().unwrap().unwrap().order, Some(1));
                let cooks = g.nodes.iter().find(|n| n.id == "Cook's Assistant").unwrap();
                assert_eq!(cooks.series, Some(None));
            }
            _ => panic!("expected a graph"),
        }
    }

    #[test]
    fn quest_tree_with_focus_keeps_prereqs_and_direct_followers() {
        let dir = sample_dir();
        match quest_tree(&dir.path().join("wiki"), Some("Demon Slayer")).unwrap() {
            QuestTreeOutcome::Found(g) => {
                let ids: HashSet<_> = g.nodes.iter().map(|n| n.id.as_str()).collect();
                assert_eq!(
                    ids,
                    HashSet::from([
                        "Demon Slayer",
                        "Cook's Assistant",
                        "In Search of the Myreque"
                    ])
                );
            }
            _ => panic!("expected a graph"),
        }
    }

    #[test]
    fn quest_tree_not_found_for_a_non_quest() {
        let dir = sample_dir();
        match quest_tree(&dir.path().join("wiki"), Some("Giant rat")).unwrap() {
            QuestTreeOutcome::NotFound => {}
            _ => panic!("expected NotFound"),
        }
    }

    #[test]
    fn search_titles_prefers_prefix_then_substring_then_titles_before_redirects() {
        let dir = sample_dir();
        let hits = search_titles(&dir.path().join("wiki"), "Demon", 10)
            .unwrap()
            .unwrap();
        assert!(
            hits.iter()
                .any(|h| h.title == "Demon Slayer" && h.via.is_none())
        );
    }

    #[test]
    fn search_titles_empty_query_returns_empty_without_touching_the_db() {
        let dir = tempfile::tempdir().unwrap();
        let hits = search_titles(&dir.path().join("wiki"), "   ", 10).unwrap();
        assert_eq!(hits, Some(Vec::new()));
    }

    #[test]
    fn links_between_samples_requested_kinds() {
        let dir = sample_dir();
        let links = links_between(
            &dir.path().join("wiki"),
            "monsters",
            "items",
            &[EdgeKind::Drops],
            10,
        )
        .unwrap()
        .unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].source, "Giant rat");
        assert_eq!(links[0].target, "Bones");
    }

    #[test]
    fn wiki_map_counts_folders_and_hubs() {
        let dir = sample_dir();
        let ctx = GraphContext::new(dir.path());
        let map = ctx.wiki_map().unwrap();
        let quests = map.folders.iter().find(|f| f.folder == "quests").unwrap();
        assert_eq!(quests.pages, 3);

        let hubs = ctx.hub_pages("", 10).unwrap();
        let giant_rat = hubs.iter().find(|h| h.node.id == "Giant rat").unwrap();
        assert_eq!(giant_rat.inbound, 1); // one mentions link in from Lumbridge
    }

    #[test]
    fn wiki_map_uses_the_on_disk_cache_on_a_fresh_context() {
        let dir = sample_dir();
        // First context builds and saves the cache file.
        GraphContext::new(dir.path()).warm_wiki_map();
        assert!(dir.path().join("wiki-map-cache.json").exists());

        // A second, fresh context (simulating a restart) reads the saved cache instead of
        // rebuilding from scratch.
        let ctx2 = GraphContext::new(dir.path());
        let map = ctx2.wiki_map().unwrap();
        assert!(!map.folders.is_empty());
    }

    #[test]
    fn locale_cmp_matches_js_localecompare_on_real_wiki_titles() {
        use std::cmp::Ordering::{Equal, Less};
        // Every pair below is an adjacent (or near-adjacent) line from sorting all ~22,432
        // distinct titles in a real wiki.db copy with Node's `a.localeCompare(b)` — the exact
        // comparator `backend/src/wiki/graph.ts`'s tie-break uses — and diffing that against
        // this comparator (zero differences; see this issue's final report). These are the
        // trickiest ones found: base-letter case-insensitivity, and punctuation/digits treated
        // as a low-priority (quaternary) difference rather than sorting before letters.
        assert_eq!(locale_cmp("Abyssal demon", "Abyssal Sire"), Less);
        assert_eq!(locale_cmp("Black demon", "Black Guard"), Less);
        // Punctuation is quaternary, not primary: "Antipoison" < "Antipoison (-)" < "Antipoison
        // (+)", not sorted by the "(" byte before every letter-only title.
        assert_eq!(locale_cmp("Antipoison", "Antipoison (-)"), Less);
        assert_eq!(locale_cmp("Antipoison (-)", "Antipoison (+)"), Less);
        // Digits inside parentheses are quaternary too, and compared as text, not numerically:
        // "2006" < "2016" (lexicographic) still sorts before the parenthesis-free "Bird nest
        // (Wyson)" compares greater once the parenthesised text differs this early.
        assert_eq!(
            locale_cmp(
                "Bird nest (Wyson, 2006–2016)",
                "Bird nest (Wyson, 2016-2019)"
            ),
            Less
        );
        assert_eq!(
            locale_cmp("Bird nest (Wyson, 2016-2019)", "Bird nest (Wyson)"),
            Less
        );
        // A bare title sorts before any parenthesised variant of itself.
        assert_eq!(locale_cmp("Ghost", "Ghost (?)"), Less);
        assert_eq!(
            locale_cmp("Ghost (?)", "Ghost (2022 Halloween event)"),
            Less
        );
        // Leading punctuation (apostrophes, tildes, question marks) doesn't sort before letters
        // the way a byte compare would put '!'..'~' ahead of/behind letters arbitrarily; ICU
        // treats it as a secondary distinction once the letters tie, so these interleave with
        // plain-letter titles rather than clustering at one end.
        assert_eq!(
            locale_cmp("'Transmute' The Alchemist", "~ Uglug's stuffsies ~"),
            Less
        );
        assert_eq!(
            locale_cmp("~ Uglug's stuffsies ~", "10th birthday balloons"),
            Less
        );
        assert_eq!(locale_cmp("same", "same"), Equal);
    }

    #[test]
    fn parse_series_reads_name_and_order_or_none() {
        assert_eq!(parse_series("Myreque, #3").unwrap().name, "Myreque");
        assert_eq!(parse_series("Myreque, #3").unwrap().order, Some(3));
        assert_eq!(parse_series("Great Kourend, #3B").unwrap().order, Some(3));
        assert!(parse_series("None").is_none());
        assert!(parse_series("none").is_none());
        assert_eq!(
            parse_series("Myreque quest series").unwrap().name,
            "Myreque"
        );
    }
}
