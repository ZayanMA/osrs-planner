//! Mirrors the gameplay parts of the OSRS Wiki into the data folder's `wiki` as markdown files in
//! topic folders, plus an index of titles, aliases and summaries. Port of
//! `backend/src/wiki/sync.ts`.
//!
//! Syncs only fetch what the copy is missing:
//! - the first download saves its place as it goes, so an interrupted one carries on where it stopped;
//! - a recent copy asks the wiki's recent changes which pages were edited, moved or deleted since;
//! - an older copy (recent changes only go back so far) lists every page's latest revision id and
//!   compares it with the copy's, which takes a couple of minutes rather than a full download.
//!
//! Only a full resync (`full`) throws the copy away and downloads everything again.
//!
//! Run it from the app, or with `osrs-planner wiki sync` (see `cli.rs`).
//! Requests go one at a time with the app's User-Agent, as the wiki asks of API users.

pub mod changes;
pub mod cli;
pub mod images;
pub mod mirror;
pub mod record;
pub mod service;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::{StreamExt, pin_mut};
use indexmap::{IndexMap, IndexSet};
use planner_osrs::wiki_api::{self, ApiError, ApiPage, Params};
use planner_wikitext::js;
use planner_wikitext::mirror::{classify, page_path, unique_path};
use planner_wikitext::quest_guide::{all_steps, quest_details, quest_steps, walkthrough_steps};
use planner_wikitext::wikitext::{ConvertOptions, convert_wikitext};
use planner_wikitext::{extract_facts, re};
use serde::{Deserialize, Serialize};

use crate::db::{WikiDbWriter, db_is_current, places_from};
use changes::{ChangeTracker, is_pending, too_old_for_changes};
use images::{
    ImageStats, image_totals, mirror_images, prune_quest_folders, remove_dir, remove_file,
};
use mirror::{
    INDEX_FILE, IndexEntry, PLACES_FILE, QUEST_FILES_VERSION, WikiIndex, is_quest_folder,
    is_quick_guide, locale_compare, now_iso, quest_files, quest_files_to_refresh, read_index,
};

/// The wiki's API and image downloads, with the app's User-Agent.
#[derive(Clone)]
pub struct WikiClient {
    pub http: reqwest::Client,
    pub user_agent: String,
    /// e.g. "https://oldschool.runescape.wiki", without a trailing slash.
    pub base_url: String,
}

impl WikiClient {
    pub fn new(user_agent: &str, base_url: &str) -> Self {
        Self {
            http: reqwest::Client::new(),
            user_agent: user_agent.to_string(),
            base_url: base_url.trim_end_matches('/').to_string(),
        }
    }

    pub async fn api<T: for<'de> Deserialize<'de>>(
        &self,
        params: &[(&str, &str)],
    ) -> Result<T, ApiError> {
        let params: Params = params
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        wiki_api::api(&self.http, &self.user_agent, &self.base_url, &params).await
    }

    /// An image file's bytes.
    pub async fn download(&self, url: &str) -> Result<Vec<u8>, String> {
        let res = self
            .http
            .get(url)
            .header("User-Agent", &self.user_agent)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(format!("HTTP {}", res.status().as_u16()));
        }
        Ok(res.bytes().await.map_err(|e| e.to_string())?.to_vec())
    }
}

/// What a sync needs: where the data folder is, the wiki, and the recent-changes tracker it
/// shares with the app's status checks.
pub struct SyncContext {
    pub data_dir: PathBuf,
    pub wiki: WikiClient,
    pub tracker: ChangeTracker,
}

impl SyncContext {
    pub fn new(data_dir: &Path, user_agent: &str, wiki_base_url: &str) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            wiki: WikiClient::new(user_agent, wiki_base_url),
            tracker: ChangeTracker::new(),
        }
    }

    pub fn from_config(cfg: &planner_core::config::Config) -> Self {
        Self::new(
            &cfg.data_dir,
            &cfg.user_agent,
            &cfg.external_apis.wiki_base_url,
        )
    }

    /// Where the sync writes the local copy of the wiki.
    pub fn wiki_dir(&self) -> PathBuf {
        mirror::wiki_dir(&self.data_dir)
    }

    /// Where a full download is built before being swapped in.
    pub fn new_dir(&self) -> PathBuf {
        self.data_dir.join("wiki.new")
    }

    fn checkpoint_file(&self) -> PathBuf {
        self.new_dir().join("progress.json")
    }

    fn lock_file(&self) -> PathBuf {
        self.data_dir.join("wiki-sync.lock")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncMode {
    Full,
    Incremental,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SyncProgress {
    pub mode: SyncMode,
    pub phase: String,
    pub done: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// The total is the wiki's own rough page count, not an exact one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated: Option<bool>,
    /// Where a resumed download picked up, so rates and ETAs only count this run.
    #[serde(rename = "resumedFrom", skip_serializing_if = "Option::is_none")]
    pub resumed_from: Option<u64>,
    /// Full downloads: pages kept in the copy so far (most of the wiki isn't gameplay).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept: Option<u64>,
}

impl SyncProgress {
    fn incremental(phase: &str, done: u64, total: Option<u64>) -> Self {
        Self {
            mode: SyncMode::Incremental,
            phase: phase.to_string(),
            done,
            total,
            estimated: None,
            resumed_from: None,
            kept: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImageSummary {
    pub downloaded: u64,
    pub downloaded_bytes: u64,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SyncResult {
    pub mode: SyncMode,
    /// Pages in the mirror afterwards.
    pub pages: usize,
    /// Incremental only: pages re-fetched.
    pub fetched: Option<usize>,
    /// Full only: carried on from an interrupted download.
    pub resumed: Option<bool>,
    /// Incremental only: too old for recent changes, so every page's revision was compared.
    pub compared: Option<bool>,
    /// Quick guide images: downloaded by this sync, and what the mirror holds afterwards.
    pub images: ImageSummary,
    /// Quick guides this sync wrote whose steps couldn't be read (their steps.json has no steps).
    pub guides_without_steps: Vec<String>,
}

/// Why a sync stopped.
#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("{0}")]
    Message(String),
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error(transparent)]
    Db(#[from] crate::error::WikiDbError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Progress<'a> = &'a (dyn Fn(SyncProgress) + Send + Sync);

/// What writing pages keeps track of during one sync.
struct WriteContext {
    images: ImageStats,
    /// Mirrors to copy unchanged images from, besides the folder being written.
    reuse: Vec<PathBuf>,
    guides_without_steps: Vec<String>,
}

impl WriteContext {
    fn new(reuse: Vec<PathBuf>) -> Self {
        Self {
            images: ImageStats::default(),
            reuse,
            guides_without_steps: Vec::new(),
        }
    }

    fn summarise(mut self, dir: &Path) -> (ImageSummary, Vec<String>) {
        let (files, bytes) = image_totals(dir);
        self.guides_without_steps
            .sort_by(|a, b| mirror::utf16_cmp(a, b));
        (
            ImageSummary {
                downloaded: self.images.downloaded,
                downloaded_bytes: self.images.bytes,
                files,
                bytes,
            },
            self.guides_without_steps,
        )
    }
}

/// `JSON.stringify(value, null, 2)`.
fn pretty<T: Serialize>(value: &T) -> String {
    serde_json::to_string_pretty(value).expect("plain data serialises")
}

/// Writes places.json from the database, a line per page: where every mirrored page with a map field is.
fn write_places(dir: &Path) -> Result<(), SyncError> {
    let num = |x: f64| serde_json::to_string(&js::JsNumber(x)).expect("a number serialises");
    let lines: Vec<String> = places_from(dir)?
        .into_iter()
        .map(|(title, p)| {
            let map_id = p
                .map_id
                .map(|m| format!(",\"mapId\":{}", num(m)))
                .unwrap_or_default();
            format!(
                "  {}: {{\"x\":{},\"y\":{},\"plane\":{}{map_id}}}",
                serde_json::to_string(&title).expect("a string serialises"),
                num(p.x),
                num(p.y),
                num(p.plane)
            )
        })
        .collect();
    let file = dir.join(PLACES_FILE);
    let tmp = dir.join(format!("{PLACES_FILE}.tmp"));
    fs::write(&tmp, format!("{{\n{}\n}}\n", lines.join(",\n")))?;
    fs::rename(&tmp, &file)?;
    Ok(())
}

/// Save progress every this many batches of 50 pages.
const SAVE_EVERY: usize = 10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Checkpoint {
    #[serde(rename = "startedAt")]
    pub started_at: String,
    #[serde(rename = "latestRevid")]
    pub latest_revid: u64,
    /// Pages read and kept so far.
    pub seen: u64,
    pub kept: u64,
    /// The query continuation to carry on from.
    pub next: Params,
}

/// The saved place of an interrupted full download, or None if there isn't one.
pub fn read_checkpoint(ctx: &SyncContext) -> Option<Checkpoint> {
    let text = fs::read_to_string(ctx.checkpoint_file()).ok()?;
    serde_json::from_str(&text).ok()
}

const PAGE_PROPS: [(&str, &str); 8] = [
    ("prop", "revisions|categories|info|redirects"),
    ("rvprop", "content|ids"),
    ("rvslots", "main"),
    ("clshow", "!hidden"),
    ("cllimit", "max"),
    ("rdprop", "title"),
    ("rdnamespace", "0"),
    ("rdlimit", "max"),
];

fn params(extra: &[(&str, &str)], page_props: bool) -> Params {
    let mut p: Params = extra
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    if page_props {
        for (k, v) in PAGE_PROPS {
            p.insert(k.to_string(), v.to_string());
        }
    }
    p
}

/// `path.posix.dirname(file)`.
fn dirname(file: &str) -> &str {
    file.rsplit_once('/').map_or(".", |(d, _)| d)
}

/// Writes one page (file and database rows) if it belongs in the mirror; returns its index entry, or None if skipped.
async fn write_page(
    sync: &SyncContext,
    dir: &Path,
    page: &ApiPage,
    taken: &mut HashSet<String>,
    db: &mut WikiDbWriter,
    ctx: &mut WriteContext,
) -> Result<Option<IndexEntry>, SyncError> {
    let rev = page.revisions.as_ref().and_then(|r| r.first());
    let (Some(rev), Some(pageid)) = (rev, page.pageid) else {
        return Ok(None);
    };
    if page.missing.unwrap_or(false) || page.redirect.unwrap_or(false) {
        return Ok(None);
    }
    let content = rev.slots.main.content.as_str();
    let categories: IndexSet<String> = page
        .categories
        .iter()
        .flatten()
        .map(|c| {
            c.title
                .strip_prefix("Category:")
                .unwrap_or(&c.title)
                .to_string()
        })
        .collect();
    // Quick guides keep their links and images: they're what a step is about and what it shows.
    let guide = page.title.ends_with("/Quick guide");
    let opts = if guide {
        ConvertOptions {
            links: Some(true),
            images: Some(true),
        }
    } else {
        ConvertOptions::default()
    };
    let converted = convert_wikitext(content, Some(&page.title), opts);
    let category_set: HashSet<String> = categories.iter().cloned().collect();
    let Some(folder) = classify(
        &page.title,
        &category_set,
        converted.infobox_type.as_deref(),
    ) else {
        return Ok(None);
    };

    let mut file = page_path(&page.title, &folder);
    // Windows paths ignore case, so "Rune pouch" and "Rune Pouch" would collide.
    if taken.contains(&js::lower(&file)) {
        file = unique_path(&file, pageid);
    }
    taken.insert(js::lower(&file));

    // The configured wiki's address, as osrs/wiki.ts's wikiUrl builds it.
    let url = planner_osrs::wiki::wiki_url(&sync.wiki.base_url, &page.title);
    let mut header = vec![
        "---".to_string(),
        format!("title: {}", page.title),
        format!("url: {url}"),
        format!(
            "categories: {}",
            categories.iter().cloned().collect::<Vec<_>>().join(", ")
        ),
    ];
    if let Some(box_type) = converted.infobox_type.as_deref().filter(|t| !t.is_empty()) {
        header.push(format!("infobox: {box_type}"));
        for (k, v) in converted.infobox.entries() {
            header.push(format!(
                "{k}: {}",
                re!(r"\s*\n\s*", "g").replace_all(v, "; ")
            ));
        }
    }
    header.push("---".to_string());
    let path = dir.join(&file);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = format!(
        "{}\n\n# {}\n\n{}\n",
        header.join("\n"),
        page.title,
        converted.markdown
    );
    fs::write(&path, &text)?;
    if is_quick_guide(&folder) {
        let quest_dir = dirname(&file);
        let steps = quest_steps(content, &page.title, &url);
        // Reported rather than fatal: the guide itself is still there to read.
        if all_steps(&steps).is_empty() {
            ctx.guides_without_steps.push(page.title.clone());
        }
        fs::write(
            dir.join(quest_dir).join(quest_files::STEPS),
            format!("{}\n", pretty(&steps)),
        )?;
        mirror_images(
            &sync.wiki,
            dir,
            quest_dir,
            &converted.images,
            &mut ctx.images,
            &ctx.reuse,
        )
        .await?;
    }
    if is_quest_folder(&folder) {
        let quest_dir = dir.join(dirname(&file));
        match quest_details(content, &page.title) {
            Some(details) => fs::write(
                quest_dir.join(quest_files::DETAILS),
                format!("{}\n", pretty(&details)),
            )?,
            None => remove_file(&quest_dir.join(quest_files::DETAILS))?,
        }
        // Only read when there's no quick guide, but kept up to date in case the guide goes.
        match walkthrough_steps(content, &page.title, &url) {
            Some(steps) => fs::write(
                quest_dir.join(quest_files::WALKTHROUGH),
                format!("{}\n", pretty(&steps)),
            )?,
            None => remove_file(&quest_dir.join(quest_files::WALKTHROUGH))?,
        }
    }
    let entry = IndexEntry {
        title: page.title.clone(),
        path: file,
        folder,
        url,
        summary: converted.summary.clone(),
        aliases: page
            .redirects
            .iter()
            .flatten()
            .map(|r| r.title.clone())
            .collect(),
        revid: rev.revid,
        categories: Some(categories.into_iter().collect()),
        infobox: converted.infobox_type.clone(),
    };
    let facts = extract_facts(content);
    db.write(&record::page_record(
        &entry,
        &converted.fields,
        &facts,
        &text,
        &converted.places,
    ))?;
    Ok(Some(entry))
}

/// The index as JSON.stringify writes it, pages sorted by path with localeCompare.
fn index_json(index: &WikiIndex) -> String {
    serde_json::to_string(index).expect("the index serialises")
}

/// quest_files: the version the quest files are now written at; a save part way through a sync passes the old one.
fn save_index(
    dir: &Path,
    entries: &IndexMap<String, IndexEntry>,
    synced_at: &str,
    latest_revid: Option<u64>,
    quest_files: Option<u32>,
) -> Result<(), SyncError> {
    let mut pages: Vec<IndexEntry> = entries.values().cloned().collect();
    pages.sort_by(|a, b| locale_compare(&a.path, &b.path));
    let index = WikiIndex {
        synced_at: synced_at.to_string(),
        latest_revid,
        quest_files,
        pages,
    };
    // Write then rename, so the app never reads a half-written index.
    let file = dir.join(INDEX_FILE);
    let tmp = dir.join(format!("{INDEX_FILE}.tmp"));
    fs::write(&tmp, index_json(&index))?;
    fs::rename(&tmp, &file)?;
    Ok(())
}

/// Downloads every page, carrying on from an interrupted download unless told to restart.
async fn full_sync(
    sync: &SyncContext,
    progress: Progress<'_>,
    restart: bool,
) -> Result<SyncResult, SyncError> {
    let new_dir = sync.new_dir();
    let wiki_dir = sync.wiki_dir();
    // Build into a separate folder and swap it in at the end, so a failed run leaves the old mirror intact.
    let saved = if restart { None } else { read_checkpoint(sync) };
    // A download from before a database change can't be carried on; start it again.
    let partial = if saved.is_some() && db_is_current(&new_dir) {
        read_index(&new_dir)
    } else {
        None
    };
    let resumed = saved.as_ref().filter(|_| partial.is_some());
    if resumed.is_none() {
        remove_dir(&new_dir)?;
        fs::create_dir_all(&new_dir)?;
    }
    let mut db = if resumed.is_some() {
        WikiDbWriter::open(&new_dir)?
    } else {
        WikiDbWriter::create(&new_dir)?
    };

    // A resumed download keeps its original start, so the next sync also picks up edits made meanwhile.
    let started_at = match resumed {
        Some(s) => s.started_at.clone(),
        None => now_iso(),
    };
    let latest = match resumed {
        Some(s) => s.latest_revid,
        None => {
            wiki_api::latest_revid(&sync.wiki.http, &sync.wiki.user_agent, &sync.wiki.base_url)
                .await?
        }
    };
    let mut entries: IndexMap<String, IndexEntry> = partial
        .map(|p| p.pages)
        .unwrap_or_default()
        .into_iter()
        .map(|e| (e.title.clone(), e))
        .collect();
    let mut taken: HashSet<String> = entries.values().map(|e| js::lower(&e.path)).collect();
    let mut seen = resumed.map_or(0, |s| s.seen);
    let resumed_from = seen;
    let estimate =
        wiki_api::article_count(&sync.wiki.http, &sync.wiki.user_agent, &sync.wiki.base_url).await;
    let report = |phase: &str, seen: u64, kept: usize| {
        progress(SyncProgress {
            mode: SyncMode::Full,
            phase: phase.to_string(),
            done: seen,
            // `estimate && Math.max(estimate, seen)`: a count of 0 stays 0.
            total: estimate.map(|e| if e == 0 { 0 } else { e.max(seen) }),
            estimated: Some(true),
            resumed_from: Some(resumed_from),
            kept: Some(kept as u64),
        })
    };

    // Unchanged guide images are copied over from the current mirror rather than downloaded again.
    let mut ctx = WriteContext::new(vec![wiki_dir.clone()]);
    let query = params(
        &[
            ("generator", "allpages"),
            ("gapnamespace", "0"),
            ("gapfilterredir", "nonredirects"),
            ("gaplimit", "50"),
        ],
        true,
    );
    report(
        if resumed.is_some() {
            "Resuming the download"
        } else {
            "Downloading pages"
        },
        seen,
        entries.len(),
    );
    let mut batches = 0usize;
    let from = resumed.map(|s| s.next.clone()).unwrap_or_default();
    let run: Result<(), SyncError> = async {
        let stream = wiki_api::query_pages(
            &sync.wiki.http,
            &sync.wiki.user_agent,
            &sync.wiki.base_url,
            query,
            from,
        );
        pin_mut!(stream);
        while let Some(batch) = stream.next().await {
            let batch = batch?;
            for page in &batch.pages {
                seen += 1;
                // A resumed run may re-read a few pages saved just before it stopped; clear their rows first.
                if resumed.is_some() {
                    db.remove(&page.title)?;
                }
                if let Some(entry) =
                    write_page(sync, &new_dir, page, &mut taken, &mut db, &mut ctx).await?
                {
                    entries.insert(entry.title.clone(), entry);
                }
            }
            if let Some(next) = &batch.next {
                batches += 1;
                if batches.is_multiple_of(SAVE_EVERY) {
                    // Database and index first: if we stop before the checkpoint, the older one just re-reads a few pages.
                    db.commit()?;
                    save_index(&new_dir, &entries, &started_at, Some(latest), None)?;
                    let checkpoint = Checkpoint {
                        started_at: started_at.clone(),
                        latest_revid: latest,
                        seen,
                        kept: entries.len() as u64,
                        next: next.clone(),
                    };
                    fs::write(
                        sync.checkpoint_file(),
                        serde_json::to_string(&checkpoint).expect("the checkpoint serialises"),
                    )?;
                }
            }
            report("Downloading pages", seen, entries.len());
        }
        Ok(())
    }
    .await;
    if let Err(err) = run {
        // Only the pages since the last checkpoint are lost; the next sync carries on from it.
        let _ = db.abort();
        return Err(err);
    }

    report("Building the database", seen, entries.len());
    db.close()?;
    write_places(&new_dir)?;
    save_index(
        &new_dir,
        &entries,
        &started_at,
        Some(latest),
        Some(QUEST_FILES_VERSION),
    )?;
    remove_file(&sync.checkpoint_file())?;
    let (images, guides_without_steps) = ctx.summarise(&new_dir);
    report("Swapping in the new copy", seen, entries.len());
    remove_dir(&wiki_dir)?;
    // Windows refuses to rename a folder something has open (a terminal, antivirus); wait and retry.
    let mut attempt = 1;
    loop {
        match fs::rename(&new_dir, &wiki_dir) {
            Ok(()) => break,
            Err(err) if is_busy(&err) => {
                if attempt == 10 {
                    return Err(SyncError::Message(format!(
                        "Couldn't rename {} to {}: is a terminal or program using that folder? Close it and rename it yourself.",
                        new_dir.display(),
                        wiki_dir.display()
                    )));
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
                attempt += 1;
            }
            Err(err) => return Err(err.into()),
        }
    }
    Ok(SyncResult {
        mode: SyncMode::Full,
        pages: entries.len(),
        fetched: None,
        resumed: Some(resumed.is_some()),
        compared: None,
        images,
        guides_without_steps,
    })
}

/// EBUSY or EPERM, as Node reports a folder Windows won't rename while something has it open.
fn is_busy(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::PermissionDenied
        || err.kind() == std::io::ErrorKind::ResourceBusy
    {
        return true;
    }
    // ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION, which Node maps to EBUSY.
    cfg!(windows) && matches!(err.raw_os_error(), Some(32 | 33))
}

/// The newest revision on the wiki when the copy was synced; older copies didn't record it, and their newest page is a close stand-in.
fn revid_at_sync(index: &WikiIndex) -> u64 {
    index
        .latest_revid
        .unwrap_or_else(|| index.pages.iter().map(|p| p.revid).max().unwrap_or(0))
}

/// The pages of one refetch, kept in step as pages are dropped and written.
struct Refetch<'a> {
    sync: &'a SyncContext,
    dir: PathBuf,
    entries: IndexMap<String, IndexEntry>,
    taken: HashSet<String>,
    /// Which page each redirect in the copy points to.
    alias_of: HashMap<String, String>,
    db: WikiDbWriter,
}

impl Refetch<'_> {
    fn drop_page(&mut self, title: &str) -> Result<(), SyncError> {
        self.db.remove(title)?;
        let Some(old) = self.entries.get(title).cloned() else {
            return Ok(());
        };
        remove_file(&self.dir.join(&old.path))?;
        // A guide's images stay until the end, in case it's written again straight away (see prune_quest_folders).
        if is_quick_guide(&old.folder) {
            remove_file(&self.dir.join(dirname(&old.path)).join(quest_files::STEPS))?;
        }
        self.taken.remove(&js::lower(&old.path));
        self.entries.shift_remove(title);
        for a in &old.aliases {
            if self.alias_of.get(a).is_some_and(|t| t == title) {
                self.alias_of.remove(a);
            }
        }
        Ok(())
    }

    async fn write(&mut self, page: &ApiPage, ctx: &mut WriteContext) -> Result<(), SyncError> {
        let dir = self.dir.clone();
        let Some(entry) =
            write_page(self.sync, &dir, page, &mut self.taken, &mut self.db, ctx).await?
        else {
            return Ok(());
        };
        for a in &entry.aliases {
            self.alias_of.insert(a.clone(), entry.title.clone());
        }
        self.entries.insert(entry.title.clone(), entry);
        Ok(())
    }

    /// A redirect that was deleted, now points elsewhere or became a page is no longer the old page's alias.
    fn unalias(&mut self, title: &str, owner: Option<&str>) -> Result<(), SyncError> {
        self.db.remove_alias(title, owner)?;
        let Some(held) = self.alias_of.get(title).cloned() else {
            return Ok(());
        };
        if Some(held.as_str()) == owner {
            return Ok(());
        }
        self.alias_of.remove(title);
        if let Some(entry) = self.entries.get_mut(&held) {
            entry.aliases.retain(|a| a != title);
        }
        Ok(())
    }
}

/// Re-fetches the given titles into the mirror and drops the gone ones. Saves as it goes under the
/// old sync time, so if it's interrupted the next sync skips what's already been fetched.
async fn refetch(
    sync: &SyncContext,
    index: &WikiIndex,
    titles: &[String],
    gone: &[String],
    progress: Progress<'_>,
    ctx: &mut WriteContext,
) -> Result<IndexMap<String, IndexEntry>, SyncError> {
    let dir = sync.wiki_dir();
    let entries: IndexMap<String, IndexEntry> = index
        .pages
        .iter()
        .map(|e| (e.title.clone(), e.clone()))
        .collect();
    let taken = index.pages.iter().map(|e| js::lower(&e.path)).collect();
    let mut alias_of = HashMap::new();
    for e in entries.values() {
        for a in &e.aliases {
            alias_of.insert(a.clone(), e.title.clone());
        }
    }
    let db = WikiDbWriter::open(&dir)?;
    let mut r = Refetch {
        sync,
        dir: dir.clone(),
        entries,
        taken,
        alias_of,
        db,
    };

    let run: Result<(), SyncError> = async {
        for title in gone {
            r.drop_page(title)?;
            r.unalias(title, None)?;
        }
        let total = Some(titles.len() as u64);
        progress(SyncProgress::incremental(
            "Updating changed pages",
            0,
            total,
        ));
        for (n, batch) in titles.chunks(50).enumerate() {
            let i = n * 50;
            // redirects=1 swaps each redirect for the page it points to, so a new alias refreshes that page.
            let mut fetched: Vec<ApiPage> = Vec::new();
            let joined = batch.join("|");
            let stream = wiki_api::query_pages(
                &sync.wiki.http,
                &sync.wiki.user_agent,
                &sync.wiki.base_url,
                params(&[("titles", &joined), ("redirects", "1")], true),
                Params::new(),
            );
            pin_mut!(stream);
            while let Some(b) = stream.next().await {
                fetched.extend(b?.pages);
            }

            // A mirrored page that came back as something else has become a redirect. Drop it before writing
            // the batch: if only the case of its title changed, the new file has the same name on Windows.
            let returned: HashSet<&str> = fetched.iter().map(|p| p.title.as_str()).collect();
            for title in batch {
                if !returned.contains(title.as_str()) {
                    r.drop_page(title)?;
                }
            }
            let mut owners: HashMap<String, String> = HashMap::new();
            for page in &fetched {
                if !page.missing.unwrap_or(false) {
                    owners.insert(page.title.clone(), page.title.clone());
                }
                for rd in page.redirects.iter().flatten() {
                    owners.insert(rd.title.clone(), page.title.clone());
                }
            }
            for title in batch {
                r.unalias(title, owners.get(title).map(String::as_str))?;
            }
            for page in &fetched {
                // Rewrite from scratch: the page may have moved folder or been deleted.
                r.drop_page(&page.title)?;
                r.write(page, ctx).await?;
            }
            let done = (i + 50).min(titles.len());
            if done < titles.len() && n % SAVE_EVERY == SAVE_EVERY - 1 {
                r.db.commit()?;
                save_index(
                    &dir,
                    &r.entries,
                    &index.synced_at,
                    Some(revid_at_sync(index)),
                    index.quest_files,
                )?;
            }
            progress(SyncProgress::incremental(
                "Updating changed pages",
                done as u64,
                total,
            ));
        }
        Ok(())
    }
    .await;
    let Refetch { entries, db, .. } = r;
    if let Err(err) = run {
        let _ = db.abort();
        return Err(err);
    }
    db.close()?;
    prune_quest_folders(&dir)?;
    write_places(&dir)?;
    Ok(entries)
}

/// Fetches what the wiki's recent changes say was edited, moved or deleted since the last sync.
async fn incremental_sync(
    sync: &SyncContext,
    index: &WikiIndex,
    progress: Progress<'_>,
) -> Result<SyncResult, SyncError> {
    let started = now_iso();
    progress(SyncProgress::incremental("Checking what changed", 0, None));
    let latest =
        wiki_api::latest_revid(&sync.wiki.http, &sync.wiki.user_agent, &sync.wiki.base_url).await?;
    // Always ask the wiki again (max age 0); only changes since the last check are fetched.
    let (changes, _) = sync
        .tracker
        .changes_since(&sync.wiki, index, 0)
        .await
        .map_err(SyncError::Message)?;

    let by_title: HashMap<&str, &IndexEntry> =
        index.pages.iter().map(|e| (e.title.as_str(), e)).collect();
    // Pages the mirror already has at their newest revision are skipped.
    let mut titles: Vec<String> = changes
        .iter()
        .filter(|(title, change)| is_pending(change, by_title.get(title.as_str()).copied()))
        .map(|(title, _)| title.clone())
        .collect();
    add_quest_files(&mut titles, index);
    let mut ctx = WriteContext::new(Vec::new());
    let entries = refetch(sync, index, &titles, &[], progress, &mut ctx).await?;
    let dir = sync.wiki_dir();
    save_index(
        &dir,
        &entries,
        &started,
        Some(latest),
        Some(QUEST_FILES_VERSION),
    )?;
    let (images, guides_without_steps) = ctx.summarise(&dir);
    Ok(SyncResult {
        mode: SyncMode::Incremental,
        pages: entries.len(),
        fetched: Some(titles.len()),
        resumed: None,
        compared: None,
        images,
        guides_without_steps,
    })
}

/// Adds the quest pages and quick guides an older version wrote, if not already there.
fn add_quest_files(titles: &mut Vec<String>, index: &WikiIndex) {
    let have: HashSet<String> = titles.iter().cloned().collect();
    titles.extend(
        quest_files_to_refresh(index)
            .into_iter()
            .filter(|t| !have.contains(t)),
    );
}

/// For a copy too old for recent changes: lists every page's latest revision (500 to a request)
/// and fetches only those newer than the copy's.
async fn compare_sync(
    sync: &SyncContext,
    index: &WikiIndex,
    progress: Progress<'_>,
) -> Result<SyncResult, SyncError> {
    let started = now_iso();
    let latest =
        wiki_api::latest_revid(&sync.wiki.http, &sync.wiki.user_agent, &sync.wiki.base_url).await?;
    // Pages edited after the last sync have higher revisions than this.
    let since = revid_at_sync(index);
    let by_title: HashMap<&str, &IndexEntry> =
        index.pages.iter().map(|e| (e.title.as_str(), e)).collect();

    let mut titles: Vec<String> = Vec::new();
    let mut listed: HashSet<String> = HashSet::new();
    let mut seen = 0u64;
    let phase = "Comparing every page with the wiki";
    progress(SyncProgress::incremental(phase, 0, None));
    let stream = wiki_api::query_pages(
        &sync.wiki.http,
        &sync.wiki.user_agent,
        &sync.wiki.base_url,
        params(
            &[
                ("generator", "allpages"),
                ("gapnamespace", "0"),
                ("gaplimit", "max"),
                ("prop", "info"),
            ],
            false,
        ),
        Params::new(),
    );
    pin_mut!(stream);
    while let Some(batch) = stream.next().await {
        for page in batch?.pages {
            seen += 1;
            listed.insert(page.title.clone());
            let entry = if page.redirect.unwrap_or(false) {
                None
            } else {
                by_title.get(page.title.as_str())
            };
            // A changed redirect is fetched too: it resolves to its target, refreshing that page's aliases.
            if page.lastrevid.unwrap_or(0) > entry.map_or(since, |e| e.revid) {
                titles.push(page.title);
            }
        }
        progress(SyncProgress::incremental(phase, seen, None));
    }

    // Mirrored pages the wiki no longer has have been deleted.
    let mut gone: Vec<String> = index
        .pages
        .iter()
        .filter(|p| !listed.contains(&p.title))
        .map(|p| p.title.clone())
        .collect();
    // So have redirects to them, which would otherwise stay aliases of their old pages.
    gone.extend(
        index
            .pages
            .iter()
            .flat_map(|p| p.aliases.iter())
            .filter(|a| !listed.contains(*a))
            .cloned(),
    );
    add_quest_files(&mut titles, index);
    let mut ctx = WriteContext::new(Vec::new());
    let entries = refetch(sync, index, &titles, &gone, progress, &mut ctx).await?;
    let dir = sync.wiki_dir();
    save_index(
        &dir,
        &entries,
        &started,
        Some(latest),
        Some(QUEST_FILES_VERSION),
    )?;
    let (images, guides_without_steps) = ctx.summarise(&dir);
    Ok(SyncResult {
        mode: SyncMode::Incremental,
        pages: entries.len(),
        fetched: Some(titles.len()),
        resumed: None,
        compared: Some(true),
        images,
        guides_without_steps,
    })
}

/// Whether a process is still running.
fn alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: kill with signal 0 only checks whether the process exists.
        if unsafe { libc::kill(pid as libc::pid_t, 0) } == 0 {
            return true;
        }
        // EPERM: it exists but belongs to someone else.
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()))
            .unwrap_or(false)
    }
}

/// Removes the sync lock when the sync finishes, however it finishes.
struct Lock(PathBuf);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = remove_file(&self.0);
    }
}

/// Stops the app and `osrs-planner wiki sync` from syncing at the same time.
fn lock(sync: &SyncContext) -> Result<Lock, SyncError> {
    fs::create_dir_all(&sync.data_dir)?;
    let file = sync.lock_file();
    // Number(text): a file that isn't just a number counts as no lock.
    let pid = fs::read_to_string(&file)
        .ok()
        .map(|t| js::number(&t))
        .filter(|n| n.is_finite() && *n > 0.0 && n.fract() == 0.0 && *n <= u32::MAX as f64)
        .map(|n| n as u32);
    if let Some(pid) = pid
        && pid != std::process::id()
        && alive(pid)
    {
        return Err(SyncError::Message(format!(
            "A wiki sync is already running (process {pid})."
        )));
    }
    // No lock, or a stale one left by a process that died mid-sync.
    fs::write(&file, std::process::id().to_string())?;
    Ok(Lock(file))
}

/// Brings the mirror up to date, fetching only what it's missing: finishes an interrupted
/// download, otherwise updates the copy in place. With `full`, throws everything away and
/// downloads it again.
pub async fn sync_wiki(
    sync: &SyncContext,
    full: bool,
    progress: Progress<'_>,
) -> Result<SyncResult, SyncError> {
    let _lock = lock(sync)?;
    if full {
        return full_sync(sync, progress, true).await;
    }
    let index = read_index(&sync.wiki_dir());
    // A mirror without a database, or with one from an older version of this app, needs a full sync to build it.
    let Some(index) =
        index.filter(|_| db_is_current(&sync.wiki_dir()) && read_checkpoint(sync).is_none())
    else {
        return full_sync(sync, progress, false).await;
    };
    if too_old_for_changes(&index) {
        compare_sync(sync, &index, progress).await
    } else {
        incremental_sync(sync, &index, progress).await
    }
}
