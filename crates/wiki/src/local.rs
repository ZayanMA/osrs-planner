//! Port of `backend/src/wiki/local.ts`: reading the local mirror `npm run wiki:sync` makes, for
//! `wiki_read` (and the mirror-availability check `wiki_query`/other tools use). Only the pieces
//! `local.ts` itself needs are ported here: the markdown "sections" splitter
//! (`backend/src/wiki/sections.ts`'s `sectionsOf`/`ownText`/`noticeSections`/`outOfDateSections`)
//! is small enough to inline rather than pull in the whole parsers crate (#84), which isn't in
//! `rust-integration` yet and has much more in it (table/training-method/quest-order parsing)
//! than `local.ts` touches.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::db::read_db;
use crate::error::Result;

/// Reading sections returns at most this much, shared between them (enough for a few, not a
/// whole page).
const MAX_SECTIONS_CHARS: usize = 8_000;
/// Pages up to this long are read whole; longer ones return their intro and outline unless asked
/// for more.
const SHORT_PAGE_CHARS: usize = 6_000;
const MAX_READ_CHARS: usize = 14_000;
const INTRO_CHARS: usize = 1_500;

/// The wiki's "may be outdated" notice marker (`wikitext.ts`'s `OUT_OF_DATE`).
const OUT_OF_DATE: &str = "Out of date:";

/// Mirrors `mirror.ts`'s `IndexEntry`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexEntry {
    pub title: String,
    /// Relative to the wiki dir, with forward slashes, e.g. "quests/Dragon Slayer I/overview.md".
    pub path: String,
    pub folder: String,
    pub url: String,
    pub summary: String,
    /// Other titles that redirect here, e.g. "DS1".
    #[serde(default)]
    pub aliases: Vec<String>,
    pub revid: i64,
    #[serde(default)]
    pub categories: Option<Vec<String>>,
    #[serde(default)]
    pub infobox: Option<String>,
}

/// Mirrors `mirror.ts`'s `WikiIndex`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WikiIndex {
    pub synced_at: String,
    #[serde(default)]
    pub latest_revid: Option<i64>,
    #[serde(default)]
    pub quest_files: Option<i64>,
    pub pages: Vec<IndexEntry>,
}

const INDEX_FILE: &str = "index.json";

/// One markdown section, mirroring `sections.ts`'s `Section`.
#[derive(Debug, Clone)]
struct Section {
    /// 0 is the intro before the first heading; headings count from 1, as `wiki_read` numbers them.
    index: usize,
    heading: String,
    /// 2 for "##", 3 for "###", ...; 1 for the intro.
    level: usize,
    /// The headings above this one and its own, e.g. "Rewards > Experience"; "" for the intro.
    path: String,
    start: usize,
    /// Where the section ends, subsections included.
    end: usize,
}

/// Where the page text starts: after the "---" header block and the "# Title" line.
fn body_start(text: &str) -> usize {
    let mut at = if text.starts_with("---") {
        // `text.indexOf("\n---", 3)`: the next "---" marker starting the search at byte 3.
        match text[3.min(text.len())..].find("\n---") {
            Some(rel) => 3.min(text.len()) + rel + 4,
            None => 4,
        }
    } else {
        0
    };
    let title_re = heading_title_re();
    if let Some(m) = title_re.find(&text[at.min(text.len())..])
        && text[at..at + m.start()].trim().is_empty()
    {
        at += m.end();
    }
    at
}

fn heading_title_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?m)^\s*# .*$").unwrap())
}

fn heading_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?m)^(#{2,6}) (.+)$").unwrap())
}

/// Port of `sections.ts`'s `sectionsOf`.
fn sections_of(text: &str) -> Vec<Section> {
    let start = body_start(text);
    let mut sections = vec![Section {
        index: 0,
        heading: "Introduction".to_string(),
        level: 1,
        path: String::new(),
        start,
        end: text.len(),
    }];
    for m in heading_re().captures_iter(&text[start.min(text.len())..]) {
        let whole = m.get(0).unwrap();
        sections.push(Section {
            index: sections.len(),
            heading: m.get(2).unwrap().as_str().trim().to_string(),
            level: m.get(1).unwrap().as_str().len(),
            path: String::new(),
            start: start + whole.start(),
            end: text.len(),
        });
    }
    let mut stack: Vec<usize> = Vec::new();
    for i in 1..sections.len() {
        let level = sections[i].level;
        // A section runs until the next heading at the same level or above.
        if let Some(next) = sections[i + 1..].iter().find(|o| o.level <= level) {
            sections[i].end = next.start;
        }
        while let Some(&top) = stack.last() {
            if sections[top].level >= level {
                stack.pop();
            } else {
                break;
            }
        }
        stack.push(i);
        sections[i].path = stack
            .iter()
            .map(|&idx| sections[idx].heading.clone())
            .collect::<Vec<_>>()
            .join(" > ");
    }
    let intro_end = sections.get(1).map(|s| s.start).unwrap_or(text.len());
    sections[0].end = intro_end;
    sections
}

/// A section's own text, without its heading line or subsections (`sections.ts`'s `ownText`, but
/// only for the "own end = start of next section" case `local.ts` needs — `ownEnd` there is
/// always the next section's start, same as `end` here since this port never needs a section's
/// *own* end distinct from where it fully ends; see the note on `inherited_notice` below).
fn own_text<'a>(text: &'a str, s: &Section, own_end: usize) -> &'a str {
    let from = if s.index == 0 {
        s.start
    } else {
        match text[s.start..].find('\n') {
            Some(rel) if s.start + rel < own_end => s.start + rel + 1,
            _ => own_end,
        }
    };
    text[from..own_end].trim()
}

/// The sections holding the wiki's out-of-date notice, in their own text, with each section's
/// `ownEnd` (next section's start, or the page end for the last one).
fn notice_sections(text: &str, sections: &[Section]) -> Vec<usize> {
    static NOTICE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let notice = NOTICE.get_or_init(|| regex::Regex::new(&format!("(?m)^{OUT_OF_DATE}")).unwrap());
    let mut out = Vec::new();
    for (i, s) in sections.iter().enumerate() {
        let own_end = sections.get(i + 1).map(|n| n.start).unwrap_or(text.len());
        if notice.is_match(own_text(text, s, own_end)) {
            out.push(i);
        }
    }
    out
}

/// Indexes of the sections an out-of-date notice covers: its own and its subsections, or all of
/// them when it's in the introduction (`sections.ts`'s `outOfDateSections`).
fn out_of_date_sections(text: &str, sections: &[Section]) -> HashSet<usize> {
    let mut covered = HashSet::new();
    for n in notice_sections(text, sections) {
        if n == 0 {
            return sections.iter().map(|s| s.index).collect();
        }
        let notice_start = sections[n].start;
        let notice_end = sections[n].end;
        for s in sections {
            if s.start >= notice_start && s.start < notice_end {
                covered.insert(s.index);
            }
        }
    }
    covered
}

/// The out-of-date notice on the introduction or a section above `s`, which reading `s` alone
/// wouldn't show, or `None`.
fn inherited_notice(text: &str, sections: &[Section], s: &Section) -> Option<String> {
    static LINE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let line = LINE.get_or_init(|| regex::Regex::new(&format!("(?m)^{OUT_OF_DATE}.*$")).unwrap());
    for n in notice_sections(text, sections) {
        let notice = &sections[n];
        if notice.start < s.start && (n == 0 || s.start < notice.end) {
            let own_end = sections.get(n + 1).map(|x| x.start).unwrap_or(text.len());
            let text_of = own_text(text, notice, own_end);
            if let Some(m) = line.find(text_of) {
                return Some(m.as_str().to_string());
            }
        }
    }
    None
}

/// The "---" block at the top of a page.
fn header_of(text: &str) -> &str {
    match text.get(3.min(text.len())..).and_then(|t| t.find("\n---")) {
        Some(rel) => {
            let end = (3.min(text.len()) + rel + 4).min(text.len());
            &text[..end]
        }
        None => &text[..4.min(text.len())],
    }
}

/// `trim().toLowerCase().replace(/_/g, " ")`.
fn key(s: &str) -> String {
    s.trim().to_lowercase().replace('_', " ")
}

const STOP_WORDS: &[&str] = &[
    "the", "of", "a", "an", "and", "or", "for", "to", "in", "on", "is", "what", "how", "best",
    "with",
];

/// Lowercase words, plus each plural's singular, so "rings" finds "Ring slot items".
fn tokens(text: &str) -> Vec<String> {
    static SPLIT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let split = SPLIT.get_or_init(|| regex::Regex::new(r"[^a-z0-9]+").unwrap());
    let cleaned = text.to_lowercase().replace(['\'', '’'], "");
    let mut out = Vec::new();
    for w in split.split(&cleaned) {
        if w.len() < 2 || STOP_WORDS.contains(&w) {
            continue;
        }
        out.push(w.to_string());
        if w.len() > 3 && w.ends_with('s') {
            out.push(w[..w.len() - 1].to_string());
        }
    }
    out
}

struct Loaded {
    mtime: SystemTime,
    index: WikiIndex,
    /// key(title/alias/path) -> index into `index.pages`.
    by_key: HashMap<String, usize>,
    /// word -> indexes into `index.pages` whose title, aliases, categories, infobox type or
    /// summary contain it.
    words: HashMap<String, HashSet<usize>>,
}

/// Reads the local mirror `npm run wiki:sync` makes: `wiki_read`'s page lookup, outline/section
/// reads, and closest-title suggestions on a miss. One instance per server process (held in
/// `AppState`), caching the index until a sync rewrites it — mirrors `local.ts`'s module-level
/// `loaded` cache, but as a value instead of a global so tests (and a future multi-instance
/// server) don't share state.
pub struct LocalWiki {
    wiki_dir: PathBuf,
    db_path: PathBuf,
    cache: Mutex<Option<Loaded>>,
}

impl LocalWiki {
    pub fn new(wiki_dir: impl Into<PathBuf>, db_path: impl Into<PathBuf>) -> Self {
        Self {
            wiki_dir: wiki_dir.into(),
            db_path: db_path.into(),
            cache: Mutex::new(None),
        }
    }

    fn index_path(&self) -> PathBuf {
        self.wiki_dir.join(INDEX_FILE)
    }

    pub fn mirror_available(&self) -> bool {
        self.index_path().exists()
    }

    /// The mirror's index, reloaded whenever a sync rewrites it; `None` if there's no mirror yet.
    pub fn mirror_index(&self) -> Result<Option<WikiIndex>> {
        if !self.mirror_available() {
            return Ok(None);
        }
        let mut guard = self.cache.lock().unwrap();
        self.ensure_loaded(&mut guard)?;
        Ok(guard.as_ref().map(|l| l.index.clone()))
    }

    fn ensure_loaded(&self, guard: &mut Option<Loaded>) -> Result<()> {
        let mtime = std::fs::metadata(self.index_path())?.modified()?;
        if guard.as_ref().is_some_and(|l| l.mtime == mtime) {
            return Ok(());
        }
        let raw = std::fs::read_to_string(self.index_path())?;
        let index: WikiIndex = serde_json::from_str(&raw)?;

        let mut by_key: HashMap<String, usize> = HashMap::new();
        for (i, page) in index.pages.iter().enumerate() {
            for alias in &page.aliases {
                by_key.insert(key(alias), i);
            }
        }
        // Real titles and paths win over aliases that happen to match them.
        static IN_FOLDER: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let in_folder = IN_FOLDER
            .get_or_init(|| regex::Regex::new(r"^quests/([^/]+)/(overview|guide)\.md$").unwrap());
        for (i, page) in index.pages.iter().enumerate() {
            // A quest's folder and the paths quest pages and quick guides had before they got
            // one: "quests/Dragon Slayer I", "guides/quick-guides/Dragon Slayer I". Set first, so
            // a page whose path is one of these keeps it.
            if let Some(m) = in_folder.captures(&page.path) {
                let quest = m.get(1).unwrap().as_str();
                by_key.insert(key(&format!("{}/{quest}", page.folder)), i);
                if m.get(2).unwrap().as_str() == "overview" {
                    by_key.insert(key(&format!("quests/{quest}")), i);
                }
            }
        }
        for (i, page) in index.pages.iter().enumerate() {
            by_key.insert(key(&page.title), i);
            by_key.insert(key(&page.path), i);
        }

        let mut words: HashMap<String, HashSet<usize>> = HashMap::new();
        for (i, page) in index.pages.iter().enumerate() {
            let text = [
                page.title.as_str(),
                &page.aliases.join(" "),
                &page.categories.clone().unwrap_or_default().join(" "),
                page.infobox.as_deref().unwrap_or(""),
                page.folder.as_str(),
                page.summary.as_str(),
            ]
            .join(" ");
            for w in tokens(&text) {
                words.entry(w).or_default().insert(i);
            }
        }

        *guard = Some(Loaded {
            mtime,
            index,
            by_key,
            words,
        });
        Ok(())
    }

    /// A title, alias or path; tolerates a missing ".md" and wrong or made-up folders like
    /// "Quests/Dragon Slayer I" (`local.ts`'s `resolve`).
    fn resolve<'a>(loaded: &'a Loaded, page: &str) -> Option<&'a IndexEntry> {
        let trimmed = page.trim();
        let bare = trimmed
            .strip_suffix(".md")
            .or_else(|| trimmed.strip_suffix(".MD"))
            .unwrap_or(trimmed);
        // Case-insensitive ".md" strip, matching the TS `replace(/\.md$/i, "")`.
        let bare = if bare.len() == trimmed.len() && trimmed.to_lowercase().ends_with(".md") {
            &trimmed[..trimmed.len() - 3]
        } else {
            bare
        };
        let parts: Vec<&str> = bare.split('/').collect();
        let mut tries: Vec<String> = vec![page.to_string(), format!("{bare}.md"), bare.to_string()];
        for i in 0..parts.len().saturating_sub(1) {
            tries.push(parts[i + 1..].join("/"));
        }
        for t in &tries {
            if let Some(&idx) = loaded.by_key.get(&key(t)) {
                return loaded.index.pages.get(idx);
            }
        }
        None
    }

    /// Pages whose text has every word of the query, best first, from the full-text index of
    /// sections in wiki.db (`local.ts`'s `textMatches`).
    fn text_matches(&self, query: &str, limit: usize) -> Vec<String> {
        static SPLIT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        let split = SPLIT.get_or_init(|| regex::Regex::new(r"[^a-z0-9]+").unwrap());
        let cleaned = query.to_lowercase().replace(['\'', '’', '"'], "");
        let mut seen = HashSet::new();
        let mut words = Vec::new();
        for w in split.split(&cleaned) {
            if w.len() > 1 && !STOP_WORDS.contains(&w) && seen.insert(w.to_string()) {
                words.push(format!("\"{w}\""));
            }
        }
        let m = words.join(" ");
        if m.is_empty() || !self.db_path.exists() {
            return Vec::new();
        }
        let run = || -> rusqlite::Result<Vec<String>> {
            let conn = read_db(&self.db_path).map_err(|e| match e {
                crate::error::WikiDbError::Sqlite(e) => e,
                other => rusqlite::Error::InvalidParameterName(other.to_string()),
            })?;
            let mut stmt = conn.prepare(
                "SELECT title FROM (SELECT title, bm25(sections_fts, 10, 3, 1) AS score FROM sections_fts WHERE sections_fts MATCH ?1 ORDER BY score LIMIT 200) \
                 GROUP BY title ORDER BY min(score) LIMIT ?2",
            )?;
            let rows = stmt.query_map(rusqlite::params![m, limit as i64], |r| {
                r.get::<_, String>(0)
            })?;
            rows.collect()
        };
        run().unwrap_or_default()
    }

    /// The pages closest to a page name that matched no title or alias, for `wiki_read` to
    /// suggest (`local.ts`'s `closestTitles`). Ranks pages by how well their title and aliases
    /// match, then by the words in their categories, infobox type and summary. Only searches the
    /// pages' text when that finds next to nothing.
    fn closest_titles(&self, loaded: &Loaded, query: &str, limit: usize) -> Vec<Json> {
        let q = key(query);
        let words: Vec<String> = {
            let mut seen = HashSet::new();
            tokens(&q)
                .into_iter()
                .filter(|w| seen.insert(w.clone()))
                .collect()
        };

        let mut scores: HashMap<usize, i64> = HashMap::new();
        let add = |i: usize, n: i64, scores: &mut HashMap<usize, i64>| {
            *scores.entry(i).or_insert(0) += n;
        };
        for (i, p) in loaded.index.pages.iter().enumerate() {
            let title = key(&p.title);
            if title.starts_with(&q) {
                add(i, 300, &mut scores);
            } else if title.contains(&q) {
                add(i, 200, &mut scores);
            } else if p.aliases.iter().any(|a| key(a).contains(&q)) {
                add(i, 100, &mut scores);
            }
            let in_title = words.iter().filter(|w| title.contains(w.as_str())).count();
            if in_title > 0 {
                add(
                    i,
                    if in_title == words.len() {
                        100
                    } else {
                        25 * in_title as i64
                    },
                    &mut scores,
                );
            }
        }
        // Keyword hits: a weaker signal, and only once at least half the query's words match.
        let mut hits: HashMap<usize, i64> = HashMap::new();
        for w in &words {
            for &i in loaded.words.get(w).into_iter().flatten() {
                *hits.entry(i).or_insert(0) += 1;
            }
        }
        for (&i, &n) in &hits {
            if n * 2 >= words.len() as i64 {
                add(
                    i,
                    5 * n + if n == words.len() as i64 { 10 } else { 0 },
                    &mut scores,
                );
            }
        }

        if scores.len() < 3 {
            for (rank, title) in self.text_matches(&q, 30).into_iter().enumerate() {
                if let Some(&idx) = loaded.by_key.get(&key(&title)) {
                    add(idx, 50 - rank as i64, &mut scores);
                }
            }
        }

        let mut ranked: Vec<(usize, i64)> = scores.into_iter().collect();
        ranked.sort_by(|a, b| {
            b.1.cmp(&a.1).then_with(|| {
                loaded.index.pages[a.0]
                    .title
                    .len()
                    .cmp(&loaded.index.pages[b.0].title.len())
            })
        });
        ranked
            .into_iter()
            .take(limit)
            .map(|(i, _)| {
                let p = &loaded.index.pages[i];
                json!({ "title": p.title, "path": p.path })
            })
            .collect()
    }

    /// The mirror's entry for a title, alias or path, as `wiki_read` finds it; `None` if there's
    /// no mirror or no such page.
    pub fn find_page(&self, page: &str) -> Result<Option<IndexEntry>> {
        if !self.mirror_available() {
            return Ok(None);
        }
        let mut guard = self.cache.lock().unwrap();
        self.ensure_loaded(&mut guard)?;
        Ok(guard.as_ref().and_then(|l| Self::resolve(l, page).cloned()))
    }

    /// Options `wiki_read` can pass (`local.ts`'s `ReadOptions`).
    pub fn read_wiki(&self, page: &str, options: &ReadOptions) -> Result<Json> {
        let mut guard = self.cache.lock().unwrap();
        self.ensure_loaded(&mut guard)?;
        let loaded = guard.as_ref().expect("just loaded");

        let Some(entry) = Self::resolve(loaded, page) else {
            let guess = page
                .trim_end_matches(".md")
                .trim_end_matches(".MD")
                .rsplit('/')
                .next()
                .unwrap_or(page);
            let suggestions = self.closest_titles(loaded, guess, 5);
            return Ok(json!({ "found": false, "page": page, "suggestions": suggestions }));
        };

        let entry = entry.clone();
        let full_path = self.wiki_dir.join(&entry.path);
        let text = std::fs::read_to_string(&full_path)?;
        let sections = sections_of(&text);
        let stale = out_of_date_sections(&text, &sections);

        // Each heading with the size of what reading it returns, subsections included.
        let outline: Vec<String> = sections[1..]
            .iter()
            .map(|s| {
                // `s.end - s.start` (`local.ts`'s `size()` call) is JS string `.length`: UTF-16
                // code units, not the UTF-8 byte offsets `s.start`/`s.end` are here — a section
                // with any multi-byte character (the wiki's "–" en dashes, say) would otherwise
                // come out longer than TS's own count.
                let sz = human_size(utf16_len(&text[s.start..s.end]));
                let indent = "  ".repeat(s.level.saturating_sub(2));
                let stale_note = if stale.contains(&s.index) {
                    ", out of date"
                } else {
                    ""
                };
                format!("{}: {indent}{} ({sz}{stale_note})", s.index, s.heading)
            })
            .collect();
        let redirected_from = if key(page) == key(&entry.title) || key(page) == key(&entry.path) {
            None
        } else {
            Some(page.to_string())
        };
        let header = header_of(&text);

        if options.header_only {
            let mut out = serde_json::Map::new();
            out.insert("found".to_string(), json!(true));
            out.insert("title".to_string(), json!(entry.title));
            out.insert("url".to_string(), json!(entry.url));
            if let Some(from) = &redirected_from {
                out.insert("redirectedFrom".to_string(), json!(from));
            }
            out.insert("header".to_string(), json!(header));
            out.insert("sections".to_string(), json!(outline));
            out.insert("length".to_string(), json!(utf16_len(&text)));
            return Ok(Json::Object(out));
        }

        let wanted: Vec<String> = options
            .section
            .iter()
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .collect();
        if !wanted.is_empty() {
            let mut found: Vec<usize> = Vec::new();
            let mut missing: Vec<String> = Vec::new();
            for want in &wanted {
                let w = want.to_lowercase();
                let w = w.trim();
                let found_idx = sections
                    .iter()
                    .position(|x| x.index.to_string() == w)
                    .or_else(|| sections.iter().position(|x| x.heading.to_lowercase() == w))
                    .or_else(|| {
                        sections
                            .iter()
                            .position(|x| x.heading.to_lowercase().contains(w))
                    })
                    .or_else(|| {
                        sections
                            .iter()
                            .position(|x| x.path.to_lowercase().contains(w))
                    });
                match found_idx {
                    Some(i) => found.push(i),
                    None => missing.push(want.clone()),
                }
            }
            // A section's text includes its subsections, so asking for both returns it once.
            let kept: Vec<usize> = found
                .iter()
                .enumerate()
                .filter(|&(i, &s)| {
                    !found.iter().enumerate().any(|(j, &o)| {
                        (sections[o].start < sections[s].start
                            || (sections[o].start == sections[s].start && j < i))
                            && sections[o].end >= sections[s].end
                    })
                })
                .map(|(_, &s)| s)
                .collect();
            if kept.is_empty() {
                let missing_quoted: Vec<String> =
                    missing.iter().map(|m| format!("\"{m}\"")).collect();
                return Ok(json!({
                    "found": true, "title": entry.title, "url": entry.url,
                    "error": format!("No section {}.", missing_quoted.join(", ")),
                    "sections": outline,
                }));
            }
            let each = MAX_SECTIONS_CHARS / kept.len();
            let mut parts_content: Vec<(String, Option<String>, String)> = Vec::new();
            for &i in &kept {
                let s = &sections[i];
                let content = text[s.start..s.end].trim().to_string();
                let out_of_date = inherited_notice(&text, &sections, s);
                let name = if s.path.is_empty() {
                    s.heading.clone()
                } else {
                    s.path.clone()
                };
                parts_content.push((name, out_of_date, content));
            }
            let truncated = parts_content.iter().any(|(_, _, c)| utf16_len(c) > each);
            // `{ section: p.section, ...(p.outOfDate ? { outOfDate: p.outOfDate } : {}), content:
            // ... }` (`local.ts`): outOfDate, when present, sits *between* section and content.
            let parts: Vec<Json> = parts_content
                .into_iter()
                .map(|(name, out_of_date, content)| {
                    let (clipped, _) = js_truncate(&content, each);
                    let mut v = serde_json::Map::new();
                    v.insert("section".to_string(), json!(name));
                    if let Some(o) = out_of_date {
                        v.insert("outOfDate".to_string(), json!(o));
                    }
                    v.insert("content".to_string(), json!(clipped));
                    Json::Object(v)
                })
                .collect();
            // `{ found, title, url, redirectedFrom, ...(missing.length ? { notFound } : {}),
            // truncated, ...(truncated ? { note } : {}), parts }` (`local.ts`): notFound and note
            // each sit where the spread puts them, not appended after parts.
            let mut out = serde_json::Map::new();
            out.insert("found".to_string(), json!(true));
            out.insert("title".to_string(), json!(entry.title));
            out.insert("url".to_string(), json!(entry.url));
            if let Some(from) = &redirected_from {
                out.insert("redirectedFrom".to_string(), json!(from));
            }
            if !missing.is_empty() {
                out.insert("notFound".to_string(), json!(missing));
            }
            out.insert("truncated".to_string(), json!(truncated));
            if truncated {
                out.insert(
                    "note".to_string(),
                    json!("Cut to fit. If you need the rest, read fewer sections at once, or their subsections (see the outline)."),
                );
            }
            out.insert("parts".to_string(), json!(parts));
            return Ok(Json::Object(out));
        }

        // Short pages come whole; there's nothing to save by reading them a section at a time.
        let char_len = utf16_len(&text);
        if options.full || char_len <= SHORT_PAGE_CHARS {
            let (content, _) = js_truncate(&text, MAX_READ_CHARS);
            // `{ found, title, url, redirectedFrom, ...(text.length > SHORT_PAGE_CHARS ?
            // { sections } : {}), truncated, content }` (`local.ts`): sections, when present,
            // sits *before* truncated/content, not appended after them.
            let mut out = serde_json::Map::new();
            out.insert("found".to_string(), json!(true));
            out.insert("title".to_string(), json!(entry.title));
            out.insert("url".to_string(), json!(entry.url));
            if let Some(from) = &redirected_from {
                out.insert("redirectedFrom".to_string(), json!(from));
            }
            if char_len > SHORT_PAGE_CHARS {
                out.insert("sections".to_string(), json!(outline));
            }
            out.insert("truncated".to_string(), json!(char_len > MAX_READ_CHARS));
            out.insert("content".to_string(), json!(content));
            return Ok(Json::Object(out));
        }

        let intro_full = text[sections[0].start..sections[0].end].trim();
        let intro = if utf16_len(intro_full) > INTRO_CHARS {
            let (clipped, _) = js_truncate(intro_full, INTRO_CHARS);
            format!("{clipped}…")
        } else {
            intro_full.to_string()
        };
        let mut out = serde_json::Map::new();
        out.insert("found".to_string(), json!(true));
        out.insert("title".to_string(), json!(entry.title));
        out.insert("url".to_string(), json!(entry.url));
        if let Some(from) = &redirected_from {
            out.insert("redirectedFrom".to_string(), json!(from));
        }
        out.insert("header".to_string(), json!(header));
        out.insert("intro".to_string(), json!(intro));
        out.insert("sections".to_string(), json!(outline));
        out.insert("length".to_string(), json!(char_len));
        out.insert(
            "note".to_string(),
            json!("This is the page's introduction and outline. Read the sections you need with section (a number, heading, or list of them), or the whole page with full: true."),
        );
        Ok(Json::Object(out))
    }
}

/// `section` is normalised to a list of strings before this is called (numbers stringified), `full`
/// and `headerOnly` as in `local.ts`'s `ReadOptions`.
#[derive(Debug, Clone, Default)]
pub struct ReadOptions {
    pub section: Vec<String>,
    pub full: bool,
    pub header_only: bool,
}

/// JS's `.length`/`.slice()` count UTF-16 code units, not Unicode scalar values (what Rust's
/// `str::chars` counts); every truncation cutoff ported from `local.ts` has to match that (see
/// the same fix in `planner-osrs`'s `wiki.rs`), or a page with astral characters would be cut at
/// a different point than the TS backend.
fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn js_truncate(s: &str, max_units: usize) -> (String, bool) {
    let units: Vec<u16> = s.encode_utf16().collect();
    let truncated = units.len() > max_units;
    let text = String::from_utf16_lossy(&units[..units.len().min(max_units)]);
    (text, truncated)
}

/// "2,140" -> "2.1k", for the outline (`local.ts`'s `size`).
fn human_size(n: usize) -> String {
    if n < 1000 {
        n.to_string()
    } else {
        format!("{:.1}k", n as f64 / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn write_index(dir: &Path, pages: &[IndexEntry]) {
        let index = WikiIndex {
            synced_at: "2024-01-01T00:00:00Z".to_string(),
            latest_revid: None,
            quest_files: None,
            pages: pages.to_vec(),
        };
        std::fs::write(dir.join(INDEX_FILE), serde_json::to_string(&index).unwrap()).unwrap();
    }

    fn entry(title: &str, path: &str) -> IndexEntry {
        IndexEntry {
            title: title.to_string(),
            path: path.to_string(),
            folder: "quests".to_string(),
            url: format!(
                "https://oldschool.runescape.wiki/w/{}",
                title.replace(' ', "_")
            ),
            summary: "A quest.".to_string(),
            aliases: vec!["DS1".to_string()],
            revid: 1,
            categories: None,
            infobox: None,
        }
    }

    #[test]
    fn mirror_available_reflects_index_file() {
        let dir = tempfile::tempdir().unwrap();
        let local = LocalWiki::new(dir.path(), dir.path().join("wiki.db"));
        assert!(!local.mirror_available());
        write_index(
            dir.path(),
            &[entry("Dragon Slayer I", "Dragon Slayer I.md")],
        );
        assert!(local.mirror_available());
    }

    #[test]
    fn reads_a_real_mirrors_camel_case_index_json() {
        // mirror.ts writes syncedAt/latestRevid/questFiles (camelCase); WikiIndex/IndexEntry must
        // deserialize that, not the snake_case a plain derive would expect by default — this is
        // the shape wiki:sync actually writes, unlike `write_index`'s round-trip-only coverage.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(INDEX_FILE),
            r#"{"syncedAt":"2024-01-01T00:00:00Z","latestRevid":42,"questFiles":3,"pages":[
                {"title":"Dragon Slayer I","path":"Dragon Slayer I.md","folder":"quests","url":"https://oldschool.runescape.wiki/w/Dragon_Slayer_I","summary":"A quest.","aliases":["DS1"],"revid":1}
            ]}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("Dragon Slayer I.md"),
            "# Dragon Slayer I\nIntro.",
        )
        .unwrap();
        let local = LocalWiki::new(dir.path(), dir.path().join("wiki.db"));

        let index = local.mirror_index().unwrap().expect("mirror present");
        assert_eq!(index.latest_revid, Some(42));
        assert_eq!(index.quest_files, Some(3));
        let data = local.read_wiki("DS1", &ReadOptions::default()).unwrap();
        assert_eq!(data["found"], json!(true));
        assert_eq!(data["title"], json!("Dragon Slayer I"));
    }

    #[test]
    fn reads_a_short_page_whole_and_resolves_by_alias() {
        let dir = tempfile::tempdir().unwrap();
        write_index(
            dir.path(),
            &[entry("Dragon Slayer I", "Dragon Slayer I.md")],
        );
        std::fs::write(
            dir.path().join("Dragon Slayer I.md"),
            "# Dragon Slayer I\nShort intro.",
        )
        .unwrap();
        let local = LocalWiki::new(dir.path(), dir.path().join("wiki.db"));

        let data = local.read_wiki("DS1", &ReadOptions::default()).unwrap();
        assert_eq!(data["found"], json!(true));
        assert_eq!(data["title"], json!("Dragon Slayer I"));
        assert_eq!(data["redirectedFrom"], json!("DS1"));
        assert!(data["content"].as_str().unwrap().contains("Short intro."));
    }

    #[test]
    fn missing_page_returns_suggestions() {
        let dir = tempfile::tempdir().unwrap();
        write_index(
            dir.path(),
            &[entry("Dragon Slayer I", "Dragon Slayer I.md")],
        );
        std::fs::write(
            dir.path().join("Dragon Slayer I.md"),
            "# Dragon Slayer I\nIntro.",
        )
        .unwrap();
        let local = LocalWiki::new(dir.path(), dir.path().join("wiki.db"));

        let data = local
            .read_wiki("Dragon Slayer II", &ReadOptions::default())
            .unwrap();
        assert_eq!(data["found"], json!(false));
        let suggestions = data["suggestions"].as_array().unwrap();
        assert!(!suggestions.is_empty());
        assert_eq!(suggestions[0]["title"], json!("Dragon Slayer I"));
    }

    #[test]
    fn long_page_returns_intro_and_outline() {
        let dir = tempfile::tempdir().unwrap();
        write_index(dir.path(), &[entry("Long Quest", "Long Quest.md")]);
        let body = "x".repeat(SHORT_PAGE_CHARS + 500);
        let text = format!("# Long Quest\n{body}\n## Rewards\nSome reward text.\n");
        std::fs::write(dir.path().join("Long Quest.md"), &text).unwrap();
        let local = LocalWiki::new(dir.path(), dir.path().join("wiki.db"));

        let data = local
            .read_wiki("Long Quest", &ReadOptions::default())
            .unwrap();
        assert_eq!(data["found"], json!(true));
        assert!(data.get("intro").is_some());
        let sections = data["sections"].as_array().unwrap();
        assert!(
            sections
                .iter()
                .any(|s| s.as_str().unwrap().contains("Rewards"))
        );
    }

    #[test]
    fn section_request_reads_just_that_section() {
        let dir = tempfile::tempdir().unwrap();
        write_index(dir.path(), &[entry("Long Quest", "Long Quest.md")]);
        let text = "# Long Quest\nIntro text.\n## Rewards\nReward text here.\n## Requirements\nNeeds nothing.\n";
        std::fs::write(dir.path().join("Long Quest.md"), text).unwrap();
        let local = LocalWiki::new(dir.path(), dir.path().join("wiki.db"));

        let opts = ReadOptions {
            section: vec!["Rewards".to_string()],
            ..Default::default()
        };
        let data = local.read_wiki("Long Quest", &opts).unwrap();
        let parts = data["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 1);
        assert!(
            parts[0]["content"]
                .as_str()
                .unwrap()
                .contains("Reward text here.")
        );
    }

    #[test]
    fn header_only_returns_header_and_outline_without_content() {
        let dir = tempfile::tempdir().unwrap();
        write_index(
            dir.path(),
            &[entry("Dragon Slayer I", "Dragon Slayer I.md")],
        );
        let text = "---\nfoo: bar\n---\n# Dragon Slayer I\nIntro.\n## Rewards\nStuff.\n";
        std::fs::write(dir.path().join("Dragon Slayer I.md"), text).unwrap();
        let local = LocalWiki::new(dir.path(), dir.path().join("wiki.db"));

        let opts = ReadOptions {
            header_only: true,
            ..Default::default()
        };
        let data = local.read_wiki("Dragon Slayer I", &opts).unwrap();
        assert!(data.get("content").is_none());
        assert!(data["header"].as_str().unwrap().contains("foo: bar"));
    }
}
