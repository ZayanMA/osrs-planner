//! The local wiki copy as the quest guides read it: pages found and read through planner-wiki's
//! port of `wiki/local.ts` (`findPage`, `readWiki`), plus what `quests.ts` keeps itself: the
//! `places.json` cache, the guide titles cache, and `wiki.db` through a pool of read-only
//! connections (quests.ts opened a `DatabaseSync` per call).

use crate::Result;
use planner_wiki::{IndexEntry, ReadOptions, ReadPool};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// `mirror.ts`'s `PLACES_FILE`, `QUESTS_DIR` and `QUEST_FILES`.
pub const PLACES_FILE: &str = "places.json";
pub const QUESTS_DIR: &str = "quests";
pub const STEPS_FILE: &str = "steps.json";
pub const WALKTHROUGH_FILE: &str = "walkthrough.json";
pub const DETAILS_FILE: &str = "details.json";
pub const IMAGES_DIR: &str = "images";

type Cached<T> = Mutex<Option<(SystemTime, Arc<T>)>>;

pub struct LocalWiki {
    dir: PathBuf,
    pages: planner_wiki::LocalWiki,
    places: Cached<HashMap<String, Value>>,
    guide_titles: Cached<Vec<String>>,
    pool: Cached<ReadPool>,
}

fn modified(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).and_then(|m| m.modified()).ok()
}

impl LocalWiki {
    pub fn new(dir: PathBuf) -> Self {
        let db = planner_wiki::db_path(&dir);
        Self {
            pages: planner_wiki::LocalWiki::new(dir.clone(), db),
            dir,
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
        self.pages.mirror_available()
    }

    /// `findPage`: the mirror's entry for a title, alias or path.
    pub fn find_page(&self, page: &str) -> Result<Option<IndexEntry>> {
        Ok(self.pages.find_page(page)?)
    }

    /// `readWiki(page, { section })`'s first part's content, when it has one.
    pub fn read_section(&self, page: &str, section: &str) -> Result<Option<String>> {
        let read = self.pages.read_wiki(
            page,
            &ReadOptions {
                section: vec![section.to_string()],
                ..ReadOptions::default()
            },
        )?;
        if read.get("found") != Some(&Value::Bool(true)) {
            return Ok(None);
        }
        Ok(read
            .get("parts")
            .and_then(|p| p.get(0))
            .and_then(|p| p.get("content"))
            .and_then(Value::as_str)
            .map(str::to_string))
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

    pub(crate) fn cache_guide_titles(
        &self,
        mtime: SystemTime,
        titles: Vec<String>,
    ) -> Arc<Vec<String>> {
        let titles = Arc::new(titles);
        *self.guide_titles.lock().unwrap() = Some((mtime, titles.clone()));
        titles
    }

    pub(crate) fn db_mtime(&self) -> Option<SystemTime> {
        modified(&self.db_path())
    }
}
