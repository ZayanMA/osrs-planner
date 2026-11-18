//! The parts of the local wiki copy the quest guides read: finding a page by title, alias or path
//! as `wiki/local.ts`'s `findPage` does, a quest page's Details section (`readWiki` with
//! `section: "Details"`, using `sections.ts`'s `sectionsOf`), `places.json`, and `wiki.db`
//! through a pool of read-only connections.
//!
//! TODO(#86/#84): `findPage`, `readWiki` and `sectionsOf` are ported in full by the wiki tools and
//! the parsers; once those land, this module should call them instead of keeping its own copies.

use crate::Result;
use crate::js;
use planner_wiki::ReadPool;
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

/// `mirror.ts`'s `QUEST_FILES` and friends.
pub const INDEX_FILE: &str = "index.json";
pub const PLACES_FILE: &str = "places.json";
pub const QUESTS_DIR: &str = "quests";
pub const STEPS_FILE: &str = "steps.json";
pub const WALKTHROUGH_FILE: &str = "walkthrough.json";
pub const DETAILS_FILE: &str = "details.json";
pub const IMAGES_DIR: &str = "images";

/// What reading sections returns at most, shared between them (`local.ts`'s MAX_SECTIONS_CHARS).
const MAX_SECTIONS_CHARS: usize = 8_000;

/// One page in the mirror's `index.json`: the fields the quest guides use.
#[derive(Debug, Clone, Deserialize)]
pub struct IndexEntry {
    pub title: String,
    /// Relative to the wiki folder, with forward slashes, e.g. "quests/Dragon Slayer I/overview.md".
    pub path: String,
    pub folder: String,
    pub url: String,
    #[serde(default)]
    pub aliases: Vec<String>,
}

#[derive(Deserialize)]
struct WikiIndex {
    pages: Vec<IndexEntry>,
}

/// The index with every title, alias and path it answers to.
struct Index {
    pages: Vec<IndexEntry>,
    by_key: HashMap<String, usize>,
}

type Cached<T> = Mutex<Option<(SystemTime, Arc<T>)>>;

pub struct LocalWiki {
    dir: PathBuf,
    index: Cached<Index>,
    places: Cached<HashMap<String, Value>>,
    guide_titles: Cached<Vec<String>>,
    pool: Cached<ReadPool>,
}

fn modified(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).and_then(|m| m.modified()).ok()
}

/// `local.ts`'s `key`: trimmed, lower case, underscores as spaces.
fn key(s: &str) -> String {
    js::trim(s).to_lowercase().replace('_', " ")
}

impl LocalWiki {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            index: Mutex::new(None),
            places: Mutex::new(None),
            guide_titles: Mutex::new(None),
            pool: Mutex::new(None),
        }
    }

    /// The wiki folder (`WIKI_DIR`).
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `wiki.db`.
    pub fn db_path(&self) -> PathBuf {
        planner_wiki::db_path(&self.dir)
    }

    /// `existsSync(dbPath())`.
    pub fn db_available(&self) -> bool {
        self.db_path().exists()
    }

    /// `mirrorAvailable()`: whether there's a local copy at all.
    pub fn mirror_available(&self) -> bool {
        self.dir.join(INDEX_FILE).exists()
    }

    /// A read-only connection pool for `wiki.db`, made again when the file is replaced (a full
    /// sync renames a new copy over it, and open connections would keep reading the old one).
    pub fn pool(&self) -> Arc<ReadPool> {
        let path = self.db_path();
        let mtime = modified(&path).unwrap_or(SystemTime::UNIX_EPOCH);
        let mut cached = self.pool.lock().unwrap();
        if let Some((at, pool)) = cached.as_ref()
            && *at == mtime
        {
            return pool.clone();
        }
        let pool = Arc::new(ReadPool::new(path, 4));
        *cached = Some((mtime, pool.clone()));
        pool
    }

    /// The index, reloaded whenever a sync rewrites it.
    fn load(&self) -> Result<Arc<Index>> {
        let file = self.dir.join(INDEX_FILE);
        let mtime = modified(&file).unwrap_or(SystemTime::UNIX_EPOCH);
        let mut cached = self.index.lock().unwrap();
        if let Some((at, index)) = cached.as_ref()
            && *at == mtime
        {
            return Ok(index.clone());
        }
        let parsed: WikiIndex = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
        let index = Arc::new(build_index(parsed.pages));
        *cached = Some((mtime, index.clone()));
        Ok(index)
    }

    /// `findPage`: the mirror's entry for a title, alias or path; None without a mirror or page.
    pub fn find_page(&self, page: &str) -> Result<Option<IndexEntry>> {
        if !self.mirror_available() {
            return Ok(None);
        }
        let index = self.load()?;
        Ok(resolve(&index, page).map(|i| index.pages[i].clone()))
    }

    /// `readWiki(page, { section })`'s first part, for a page the mirror has: the section's text,
    /// cut to the limit, or None when the page has no such section.
    pub fn read_section(&self, page: &str, section: &str) -> Result<Option<String>> {
        let index = self.load()?;
        let Some(i) = resolve(&index, page) else {
            return Ok(None);
        };
        let text = std::fs::read_to_string(self.dir.join(&index.pages[i].path))?;
        let sections = sections_of(&text);
        let w = js::trim(&section.to_lowercase()).to_string();
        let found = sections
            .iter()
            .find(|x| x.index.to_string() == w)
            .or_else(|| sections.iter().find(|x| x.heading.to_lowercase() == w))
            .or_else(|| sections.iter().find(|x| x.heading.to_lowercase().contains(&w)))
            .or_else(|| sections.iter().find(|x| x.path.to_lowercase().contains(&w)));
        Ok(found.map(|s| js::slice16(js::trim(&text[s.start..s.end]), MAX_SECTIONS_CHARS).to_string()))
    }

    /// `places.json`: where each mapped page is, by title; reread when a sync rewrites it.
    pub fn places(&self) -> Result<Arc<HashMap<String, Value>>> {
        let file = self.dir.join(PLACES_FILE);
        let Some(mtime) = modified(&file) else {
            return Ok(Arc::new(HashMap::new()));
        };
        let mut cached = self.places.lock().unwrap();
        if let Some((at, places)) = cached.as_ref()
            && *at == mtime
        {
            return Ok(places.clone());
        }
        let places: Arc<HashMap<String, Value>> =
            Arc::new(serde_json::from_str(&std::fs::read_to_string(&file)?)?);
        *cached = Some((mtime, places.clone()));
        Ok(places)
    }

    /// The cached guide titles, if `wiki.db` hasn't changed since they were worked out.
    pub(crate) fn cached_guide_titles(&self, mtime: SystemTime) -> Option<Arc<Vec<String>>> {
        let cached = self.guide_titles.lock().unwrap();
        cached
            .as_ref()
            .filter(|(at, _)| *at == mtime)
            .map(|(_, t)| t.clone())
    }

    pub(crate) fn cache_guide_titles(&self, mtime: SystemTime, titles: Vec<String>) -> Arc<Vec<String>> {
        let titles = Arc::new(titles);
        *self.guide_titles.lock().unwrap() = Some((mtime, titles.clone()));
        titles
    }

    pub(crate) fn db_mtime(&self) -> Option<SystemTime> {
        modified(&self.db_path())
    }
}

fn build_index(pages: Vec<IndexEntry>) -> Index {
    static IN_FOLDER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^quests/([^/]+)/(overview|guide)\.md$").unwrap());
    let mut by_key = HashMap::new();
    for (i, page) in pages.iter().enumerate() {
        for k in &page.aliases {
            by_key.insert(key(k), i);
        }
    }
    // Real titles and paths win over aliases that happen to match them.
    for (i, page) in pages.iter().enumerate() {
        // A quest's folder and the paths quest pages and quick guides had before they got one: "quests/Dragon Slayer I",
        // "guides/quick-guides/Dragon Slayer I". Set first, so a page whose path is one of these keeps it.
        if let Some(m) = IN_FOLDER.captures(&page.path) {
            by_key.insert(key(&format!("{}/{}", page.folder, &m[1])), i);
            if &m[2] == "overview" {
                by_key.insert(key(&format!("quests/{}", &m[1])), i);
            }
        }
    }
    for (i, page) in pages.iter().enumerate() {
        by_key.insert(key(&page.title), i);
        by_key.insert(key(&page.path), i);
    }
    Index { pages, by_key }
}

/// A title, alias or path; tolerates a missing ".md" and wrong or made-up folders like "Quests/Dragon Slayer I".
fn resolve(index: &Index, page: &str) -> Option<usize> {
    static MD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\.md$").unwrap());
    let bare = MD.replace(js::trim(page), "").into_owned();
    let parts: Vec<&str> = bare.split('/').collect();
    let mut tries = vec![page.to_string(), format!("{bare}.md"), bare.clone()];
    for i in 1..parts.len() {
        tries.push(parts[i..].join("/"));
    }
    tries.iter().find_map(|t| index.by_key.get(&key(t)).copied())
}

/// One section of a mirrored page (`sections.ts`'s `Section`), by byte offsets.
#[derive(Debug, Clone)]
pub struct Section {
    pub index: usize,
    pub heading: String,
    pub level: usize,
    pub path: String,
    pub start: usize,
    pub end: usize,
    pub own_end: usize,
}

fn floor_boundary(text: &str, mut at: usize) -> usize {
    at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Where the page text starts: after the "---" header block and the "# Title" line.
fn body_start(text: &str) -> usize {
    static TITLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*# .*$").unwrap());
    let mut at = if text.starts_with("---") {
        text[3..].find("\n---").map_or(0, |i| i + 3) + 4
    } else {
        0
    };
    at = floor_boundary(text, at);
    if let Some(m) = TITLE.find(&text[at..])
        && js::trim(&text[at..at + m.start()]).is_empty()
    {
        at += m.end();
    }
    at
}

/// `sectionsOf`: the introduction, then a section per "##".."######" heading.
pub fn sections_of(text: &str) -> Vec<Section> {
    static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^(#{2,6}) (.+)$").unwrap());
    let start = body_start(text);
    let mut sections = vec![Section {
        index: 0,
        heading: "Introduction".into(),
        level: 1,
        path: String::new(),
        start,
        end: text.len(),
        own_end: text.len(),
    }];
    let mut at = start;
    while let Some(m) = HEADING.captures_at(text, at) {
        let whole = m.get(0).unwrap();
        sections.push(Section {
            index: sections.len(),
            heading: js::trim(&m[2]).to_string(),
            level: m[1].len(),
            path: String::new(),
            start: whole.start(),
            end: text.len(),
            own_end: text.len(),
        });
        // An empty match can't happen (a heading has text), so this always moves on.
        at = whole.end().max(whole.start() + 1);
        if at > text.len() {
            break;
        }
        at = floor_boundary(text, at);
    }
    let mut stack: Vec<(usize, String)> = Vec::new();
    for i in 1..sections.len() {
        let level = sections[i].level;
        // A section runs until the next heading at the same level or above.
        if let Some(next) = sections[i + 1..].iter().find(|o| o.level <= level) {
            sections[i].end = next.start;
        }
        sections[i].own_end = sections.get(i + 1).map_or(text.len(), |s| s.start);
        while stack.last().is_some_and(|(l, _)| *l >= level) {
            stack.pop();
        }
        stack.push((level, sections[i].heading.clone()));
        sections[i].path = stack.iter().map(|(_, h)| h.as_str()).collect::<Vec<_>>().join(" > ");
    }
    let intro_end = sections.get(1).map_or(text.len(), |s| s.start);
    sections[0].end = intro_end;
    sections[0].own_end = intro_end;
    sections
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_follow_headings() {
        let text = "---\ntitle: X\n---\n# X\n\nIntro.\n\n## Details\nNeeds stuff.\n### Items\nA rope.\n## Walkthrough\nGo.\n";
        let s = sections_of(text);
        assert_eq!(s.len(), 4);
        assert_eq!(s[1].heading, "Details");
        assert_eq!(&text[s[1].start..s[1].end], "## Details\nNeeds stuff.\n### Items\nA rope.\n");
        assert_eq!(s[2].path, "Details > Items");
        assert_eq!(js::trim(&text[s[0].start..s[0].end]), "Intro.");
    }
}
