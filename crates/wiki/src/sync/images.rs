//! The images quick guides show (maze maps, puzzle solutions), saved in each quest's images folder
//! so guide.md and the app's quest guide can show them offline. Each folder's images.json records
//! the wiki file's sha1, so an image is only downloaded again when the file on the wiki changes; a
//! full resync copies unchanged ones over from the old mirror. Wiki images are CC BY-NC-SA 3.0,
//! like the text. Port of `backend/src/wiki/images.ts`.
//!
//! Images wider than 800 px are saved as the wiki's own thumbnail of that width (`iiurlwidth`), as
//! the TS sync does: the wiki resizes them, so the bytes saved are the wiki's, in its format.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use planner_wikitext::js::JsObject;
use planner_wikitext::wikitext::ImageRef;
use serde::{Deserialize, Serialize};

use super::WikiClient;
use super::mirror::{QUESTS_DIR, quest_files, utf16_cmp};

const MANIFEST: &str = "images.json";
/// Images wider than this are saved as the wiki's thumbnail of this width: plenty for a guide, and far smaller.
const MAX_WIDTH: u32 = 800;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    /// The wiki file's sha1, which changes whenever a new version is uploaded.
    pub sha1: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ImageStats {
    pub downloaded: u64,
    pub bytes: u64,
}

struct ImageInfo {
    sha1: String,
    url: String,
}

fn read_manifest(dir: &Path) -> IndexMap<String, Saved> {
    fs::read_to_string(dir.join(MANIFEST))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn exists(file: &Path) -> bool {
    fs::metadata(file).is_ok()
}

#[derive(Deserialize)]
struct InfoResponse {
    query: Option<InfoQuery>,
}

#[derive(Deserialize)]
struct InfoQuery {
    #[serde(default)]
    normalized: Vec<Normalized>,
    #[serde(default)]
    pages: Vec<InfoPage>,
}

#[derive(Deserialize)]
struct Normalized {
    from: String,
    to: String,
}

#[derive(Deserialize)]
struct InfoPage {
    title: String,
    #[serde(default)]
    missing: bool,
    imageinfo: Option<Vec<InfoEntry>>,
}

#[derive(Deserialize)]
struct InfoEntry {
    url: String,
    thumburl: Option<String>,
    sha1: String,
}

/// The current version of each file on the wiki, by file name; files the wiki doesn't have are left out.
async fn image_info(
    wiki: &WikiClient,
    files: &[String],
) -> Result<HashMap<String, ImageInfo>, String> {
    let mut out = HashMap::new();
    for chunk in files.chunks(50) {
        let titles: Vec<String> = chunk.iter().map(|f| format!("File:{f}")).collect();
        let res: InfoResponse = wiki
            .api(&[
                ("prop", "imageinfo"),
                ("iiprop", "url|sha1"),
                ("iiurlwidth", &MAX_WIDTH.to_string()),
                ("titles", &titles.join("|")),
            ])
            .await
            .map_err(|e| e.to_string())?;
        let Some(query) = res.query else { continue };
        let asked: HashMap<String, String> = query
            .normalized
            .into_iter()
            .map(|n| (n.to, n.from))
            .collect();
        for page in query.pages {
            let Some(info) = page.imageinfo.and_then(|i| i.into_iter().next()) else {
                continue;
            };
            if page.missing {
                continue;
            }
            let title = asked.get(&page.title).unwrap_or(&page.title);
            let name = title.strip_prefix("File:").unwrap_or(title).to_string();
            out.insert(
                name,
                ImageInfo {
                    sha1: info.sha1,
                    url: info.thumburl.unwrap_or(info.url),
                },
            );
        }
    }
    Ok(out)
}

/// Brings a quest folder's images in line with its guide: keeps or copies the ones whose wiki file
/// hasn't changed (from this folder, or the same folder under `reuse`, e.g. the old mirror during a
/// full resync), downloads the rest and removes ones the guide no longer shows. If the wiki can't
/// be reached the folder is left as it was, so a failed check never loses images.
pub async fn mirror_images(
    wiki: &WikiClient,
    dir: &Path,
    quest_dir: &str,
    images: &[ImageRef],
    stats: &mut ImageStats,
    reuse: &[PathBuf],
) -> std::io::Result<()> {
    let target = dir.join(quest_dir).join(quest_files::IMAGES);
    // A Map by name: a later image of the same name replaces an earlier one's value.
    let mut wanted: IndexMap<&str, &ImageRef> = IndexMap::new();
    for img in images {
        wanted.insert(img.name.as_str(), img);
    }
    if wanted.is_empty() {
        remove_dir(&target)?;
        return Ok(());
    }
    let mut files: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for img in images {
        if seen.insert(img.file.as_str()) {
            files.push(img.file.clone());
        }
    }
    let info = match image_info(wiki, &files).await {
        Ok(info) => info,
        Err(err) => {
            tracing::warn!("[wiki images] couldn't check {quest_dir}'s images: {err}");
            return Ok(());
        }
    };
    let mut sources: Vec<(PathBuf, IndexMap<String, Saved>)> =
        vec![(target.clone(), read_manifest(&target))];
    for r in reuse {
        let folder = r.join(quest_dir).join(quest_files::IMAGES);
        let saved = read_manifest(&folder);
        sources.push((folder, saved));
    }

    fs::create_dir_all(&target)?;
    let mut manifest: JsObject<Saved> = JsObject::new();
    let mut names: Vec<(&str, &ImageRef)> = wanted.into_iter().collect();
    names.sort_by(|a, b| utf16_cmp(a.0, b.0));
    for (name, img) in names {
        let Some(current) = info.get(&img.file) else {
            continue;
        };
        let have = sources
            .iter()
            .find(|(_, saved)| saved.get(name).is_some_and(|s| s.sha1 == current.sha1));
        if let Some((folder, saved)) = have
            && exists(&folder.join(name))
        {
            if *folder != target {
                fs::copy(folder.join(name), target.join(name))?;
            }
            manifest.set(name, saved[name].clone());
            continue;
        }
        match wiki.download(&current.url).await {
            Ok(bytes) => {
                fs::write(target.join(name), &bytes)?;
                manifest.set(
                    name,
                    Saved {
                        sha1: current.sha1.clone(),
                        bytes: bytes.len() as u64,
                    },
                );
                stats.downloaded += 1;
                stats.bytes += bytes.len() as u64;
            }
            Err(err) => tracing::warn!("[wiki images] couldn't download {}: {err}", img.file),
        }
    }
    for f in fs::read_dir(&target)? {
        let f = f?;
        let name = f.file_name().to_string_lossy().into_owned();
        if name != MANIFEST && !manifest.contains_key(&name) {
            // rm with force: a folder in there stays, as it does in the TS version (rm fails on it).
            let _ = fs::remove_file(f.path());
        }
    }
    if !manifest.is_empty() {
        fs::write(
            target.join(MANIFEST),
            serde_json::to_string_pretty(&manifest).expect("manifest serialises"),
        )?;
    } else {
        remove_dir(&target)?;
    }
    Ok(())
}

/// `rm(dir, { recursive: true, force: true })`.
pub(crate) fn remove_dir(dir: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => remove_file(dir),
        other => other,
    }
}

/// `rm(file, { force: true })`.
pub(crate) fn remove_file(file: &Path) -> std::io::Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn quest_folders(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir.join(QUESTS_DIR)) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect()
}

/// How many images the mirror's quest folders hold, and their total size.
pub fn image_totals(dir: &Path) -> (u64, u64) {
    let mut files = 0;
    let mut bytes = 0;
    for (_, folder) in quest_folders(dir) {
        for saved in read_manifest(&folder.join(quest_files::IMAGES)).values() {
            files += 1;
            bytes += saved.bytes;
        }
    }
    (files, bytes)
}

/// Tidies the quest folders after pages were dropped: images and steps go with a removed quick
/// guide, details and walkthrough steps with a removed quest page, and a folder left with nothing
/// in it goes too.
pub fn prune_quest_folders(dir: &Path) -> std::io::Result<()> {
    for (name, folder) in quest_folders(dir) {
        if name == "miniquests" {
            continue;
        }
        if !exists(&folder.join(quest_files::GUIDE)) {
            remove_dir(&folder.join(quest_files::IMAGES))?;
            remove_file(&folder.join(quest_files::STEPS))?;
        }
        // Read from the quest's own page, so they go with it.
        if !exists(&folder.join(quest_files::OVERVIEW)) {
            remove_file(&folder.join(quest_files::DETAILS))?;
            remove_file(&folder.join(quest_files::WALKTHROUGH))?;
        }
        if fs::read_dir(&folder)?.next().is_none() {
            remove_dir(&folder)?;
        }
    }
    Ok(())
}
