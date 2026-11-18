//! The mirror's files: index.json, places.json and the quest folders' file names. Port of the
//! file I/O parts of `backend/src/wiki/mirror.ts` (the pure parts, `classify` and the paths, are
//! in `planner_wikitext::mirror`).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

pub use planner_wikitext::mirror::{
    GUIDE_FILE, ITEM_SKILLS, OVERVIEW_FILE, QUEST_FILES_VERSION, QUESTS_DIR, SLOTS,
    is_quest_folder, is_quick_guide,
};

/// Where the sync writes the local copy of the wiki, inside the data folder.
pub fn wiki_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("wiki")
}

pub const INDEX_FILE: &str = "index.json";
/// Coordinates of every mirrored page whose infobox has a map, at the top of the mirror.
pub const PLACES_FILE: &str = "places.json";

/// In a quest's folder: the quest's page, its quick guide, the guide's steps and the guide's images.
pub mod quest_files {
    pub const OVERVIEW: &str = super::OVERVIEW_FILE;
    pub const GUIDE: &str = super::GUIDE_FILE;
    pub const STEPS: &str = "steps.json";
    pub const IMAGES: &str = "images";
    /// From the quest page's {{Quest details}}: where to start and what to bring.
    pub const DETAILS: &str = "details.json";
    /// Steps from the quest page's own walkthrough, used when there's no quick guide.
    pub const WALKTHROUGH: &str = "walkthrough.json";
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexEntry {
    pub title: String,
    /// Relative to the mirror, with forward slashes, e.g. "quests/Dragon Slayer I/overview.md".
    pub path: String,
    pub folder: String,
    pub url: String,
    pub summary: String,
    /// Other titles that redirect here, e.g. "DS1".
    pub aliases: Vec<String>,
    pub revid: u64,
    /// Missing from mirrors synced before these were added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub categories: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub infobox: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WikiIndex {
    #[serde(rename = "syncedAt")]
    pub synced_at: String,
    /// The newest revision on the wiki when the sync started; pages edited since have higher ones.
    #[serde(
        rename = "latestRevid",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub latest_revid: Option<u64>,
    /// QUEST_FILES_VERSION when the quest files were last written; missing in older copies.
    #[serde(
        rename = "questFiles",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub quest_files: Option<u32>,
    pub pages: Vec<IndexEntry>,
}

/// The mirror's index straight from disk (or a half-built one's, given its folder), or None if there's none.
pub fn read_index(dir: &Path) -> Option<WikiIndex> {
    let text = fs::read_to_string(dir.join(INDEX_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Quest pages and quick guides whose files were written by an older version of the app, to fetch again.
pub fn quest_files_to_refresh(index: &WikiIndex) -> Vec<String> {
    if index.quest_files.unwrap_or(1) >= QUEST_FILES_VERSION {
        return Vec::new();
    }
    index
        .pages
        .iter()
        .filter(|p| is_quest_folder(&p.folder) || is_quick_guide(&p.folder))
        .map(|p| p.title.clone())
        .collect()
}

/// What each folder holds, listed after a full sync (see the `wiki sync` command).
pub fn folders() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = [
        ("quests", "Quests, a folder each: overview.md is the quest's page (requirements, items needed, rewards, walkthrough)"),
        ("quests/miniquests", "Miniquests"),
        ("achievement-diaries", "Achievement diaries and their tasks"),
        ("skills", "Skill overview pages"),
        ("concepts", "Game mechanics and hub pages: quest points, Slayer tasks and masters, Ironman Mode, Combat Achievements, prayers, the optimal quest guide, etc."),
        ("guides/training", "Skill training guides"),
        ("guides/money-making", "Money making guides"),
        ("guides/strategies", "Boss and monster strategy guides"),
        ("guides/quick-guides", "Short step-by-step quest guides, kept in each quest's folder as guide.md, with its steps as steps.json"),
        ("bosses", "Bosses: stats, mechanics and drops"),
        ("monsters", "Monsters: stats, locations and drops"),
        ("npcs/quest", "Non-combat NPCs involved in quests"),
        ("npcs/merchants", "Shopkeepers, bankers and other traders"),
        ("npcs/discontinued", "NPCs no longer in the game"),
        ("npcs/non-interactive", "Background characters that can't be talked to"),
        ("npcs/other", "Other non-combat NPCs"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    for s in SLOTS {
        out.push((
            format!("items/equipment/{}", s.to_lowercase()),
            format!("{s} slot equipment: stats, requirements and sources"),
        ));
    }
    out.extend(
        [
            ("items/consumables/food", "Food and other edible items"),
            ("items/consumables/potions", "Potions and barbarian mixes"),
            (
                "items/runes",
                "Runes and other ammunition-like items that aren't equipped",
            ),
            ("items/construction", "Construction furniture and flatpacks"),
            (
                "items/clue-scrolls",
                "Clue scrolls and Treasure Trails items",
            ),
            ("items/quest", "Quest items"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string())),
    );
    for s in ITEM_SKILLS {
        out.push((
            format!("items/skilling/{}", s.to_lowercase()),
            format!("{s} resources and products"),
        ));
    }
    out.extend(
        [
            (
                "items/discontinued",
                "Items no longer obtainable: discontinued, unobtainable and Deadman seasonal items",
            ),
            (
                "items/interface",
                "Interface items (not real inventory items)",
            ),
            ("items/other", "Other items"),
            ("shops", "Shops and their stock"),
            ("spells", "Spells"),
            ("locations", "Cities, dungeons, regions and other places"),
            ("activities", "Minigames and other activities"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string())),
    );
    out
}

/// Folders that only hold other folders.
pub const PARENT_FOLDERS: [(&str, &str); 6] = [
    (
        "guides",
        "Guides: training, money making, boss strategies and quick quest guides",
    ),
    ("npcs", "Non-combat NPCs, by role"),
    ("items", "Items, by type"),
    ("items/equipment", "Equipment, by slot"),
    ("items/consumables", "Food and potions"),
    (
        "items/skilling",
        "Skilling resources and products, by skill",
    ),
];

/// Pages per folder, counting everything below it, e.g. "items" includes "items/equipment/head".
pub fn folder_counts<'a>(folders: impl IntoIterator<Item = &'a str>) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for folder in folders {
        let parts: Vec<&str> = folder.split('/').collect();
        for i in 1..=parts.len() {
            *counts.entry(parts[..i].join("/")).or_insert(0) += 1;
        }
    }
    counts
}

static COLLATOR: LazyLock<icu_collator::CollatorBorrowed<'static>> = LazyLock::new(|| {
    icu_collator::Collator::try_new(Default::default(), Default::default())
        .expect("the compiled collation data")
});

/// `a.localeCompare(b)`: ICU's root collation, which is what Node uses for English locales.
pub fn locale_compare(a: &str, b: &str) -> Ordering {
    COLLATOR.compare(a, b)
}

/// `a < b ? -1 : 1` on JS strings: by UTF-16 code units, which differs from Rust's byte order
/// only for characters above U+FFFF against U+E000–U+FFFF.
pub fn utf16_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// `new Date().toISOString()`.
pub fn now_iso() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// `Date.parse(iso)` in milliseconds, or None where JS gives NaN.
pub fn parse_iso_ms(iso: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|d| d.timestamp_millis())
}

/// `new Date(ms).toISOString()`.
pub fn iso_from_ms(ms: i64) -> Option<String> {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_sort_as_locale_compare_does() {
        // Sorted by Node's `localeCompare` (ICU 78, en-GB).
        let want = [
            "_a",
            "10",
            "9",
            "a (2).md",
            "a b",
            "A b",
            "a-b",
            "a.md",
            "a(b",
            "a/b",
            "ab",
            "Ab",
            "e",
            "é",
            "éa",
            "f",
            "quests/X (1)/guide.md",
            "quests/X/overview.md",
        ];
        let mut got = want.to_vec();
        got.reverse();
        got.sort_by(|a, b| locale_compare(a, b));
        assert_eq!(got, want);
    }

    /// A real copy's index.json, sorted by the TS sync, comes out in the same order here:
    ///   REAL_WIKI_DIR=backend/data/wiki cargo test -p planner-wiki -- --ignored real_index_order
    #[test]
    #[ignore]
    fn real_index_order() {
        let dir = std::env::var("REAL_WIKI_DIR").expect("REAL_WIKI_DIR");
        let index = read_index(Path::new(&dir)).expect("an index.json");
        let paths: Vec<&str> = index.pages.iter().map(|p| p.path.as_str()).collect();
        let mut sorted = paths.clone();
        sorted.sort_by(|a, b| locale_compare(a, b));
        let first = paths.iter().zip(&sorted).position(|(a, b)| a != b);
        assert_eq!(
            first,
            None,
            "{} paths; first out of order at {first:?}",
            paths.len()
        );
    }

    #[test]
    fn folder_counts_include_parents() {
        let c = folder_counts(["items/equipment/head", "items/other", "quests"]);
        assert_eq!(c["items"], 2);
        assert_eq!(c["items/equipment"], 1);
        assert_eq!(c["quests"], 1);
    }
}
