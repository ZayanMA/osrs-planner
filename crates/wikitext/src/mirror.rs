//! Which folder of the local mirror a page goes in, and where it's written: the pure parts of
//! backend/src/wiki/mirror.ts (its index reading stays with the I/O, in the wiki crate).

use std::collections::HashSet;

use crate::js;
use crate::re;

/// Equipment slots, by the wiki's "<Slot> slot items" categories.
pub const SLOTS: [&str; 12] = [
    "Head",
    "Cape",
    "Neck",
    "Ammunition",
    "Weapon",
    "Two-handed",
    "Body",
    "Shield",
    "Legs",
    "Hands",
    "Feet",
    "Ring",
];

/// Skills whose category marks an item as one of its resources or products.
pub const ITEM_SKILLS: [&str; 19] = [
    "Cooking",
    "Crafting",
    "Smithing",
    "Farming",
    "Herblore",
    "Fletching",
    "Construction",
    "Mining",
    "Fishing",
    "Woodcutting",
    "Firemaking",
    "Hunter",
    "Runecraft",
    "Prayer",
    "Magic",
    "Thieving",
    "Agility",
    "Slayer",
    "Sailing",
];

/// Hub and mechanics pages with no infobox of their own, by category.
const CONCEPT_CATEGORIES: [&str; 15] = [
    "Mechanics",
    "Game modes",
    "Ironman Mode",
    "Slayer",
    "Slayer task",
    "Slayer Masters",
    "Quests",
    "Guides",
    "Interface",
    "Status effects",
    "Combat",
    "Transportation",
    "Economy",
    "Community",
    "Prayer",
];
/// Hub pages worth keeping whose categories don't say so.
const CONCEPT_TITLES: [&str; 3] = ["Combat Achievements", "Optimal quest guide", "Quest points"];

fn item_folder(categories: &HashSet<String>, b: &str) -> String {
    let has = |c: &str| categories.contains(c);
    if let Some(slot) = SLOTS.iter().find(|s| has(&format!("{s} slot items"))) {
        return format!("items/equipment/{}", slot.to_lowercase());
    }
    let folder = if b == "construction" || has("Furniture") {
        "items/construction"
    } else if has("Clue scrolls") || has("Treasure Trails") {
        "items/clue-scrolls"
    } else if has("Potions") || has("Barbarian mixes") {
        "items/consumables/potions"
    } else if has("Edible items") || has("Food") {
        "items/consumables/food"
    } else if has("Runes") || has("Ammunition") {
        "items/runes"
    } else if has("Discontinued content")
        || has("Unobtainable items")
        || has("Deadman seasonal items")
    {
        "items/discontinued"
    } else if has("Interface items") {
        "items/interface"
    } else if has("Quest items") {
        "items/quest"
    } else {
        return match ITEM_SKILLS.iter().find(|s| has(s)) {
            Some(skill) => format!("items/skilling/{}", skill.to_lowercase()),
            None => "items/other".into(),
        };
    };
    folder.into()
}

fn npc_folder(categories: &HashSet<String>) -> &'static str {
    let has = |c: &str| categories.contains(c);
    if has("Discontinued content") {
        "npcs/discontinued"
    } else if has("Merchants") || has("Bankers") {
        "npcs/merchants"
    } else if has("Quest NPCs") {
        "npcs/quest"
    } else if has("Non-interactive characters") {
        "npcs/non-interactive"
    } else {
        "npcs/other"
    }
}

/// Which folder a page belongs in, or None to leave it out of the mirror.
/// The infobox a page uses is the most reliable signal; categories cover the rest.
pub fn classify(
    title: &str,
    categories: &HashSet<String>,
    infobox_type: Option<&str>,
) -> Option<String> {
    let b = infobox_type.unwrap_or("");
    let has = |c: &str| categories.contains(c);
    let folder = if title.starts_with("Money making guide/") {
        "guides/money-making"
    } else if title.ends_with("/Strategies") {
        "guides/strategies"
    } else if title.ends_with("/Quick guide") {
        "guides/quick-guides"
    } else if title.contains('/') {
        return None; // Other subpages are mostly history, tables and transcripts.
    } else if has("Disambiguation") {
        return None;
    } else if has("Training guides") {
        "guides/training"
    } else if has("Achievement diaries") || title.ends_with(" Diary") {
        "achievement-diaries"
    } else if b == "miniquest" || (b == "quest" && has("Miniquests")) {
        "quests/miniquests"
    } else if b == "quest" {
        "quests"
    } else if has("Bosses") {
        "bosses"
    } else if b == "monster" {
        "monsters"
    } else if b == "item" || b == "bonuses" || b == "construction" {
        return Some(item_folder(categories, b));
    } else if b == "npc" {
        npc_folder(categories)
    } else if b == "shop" {
        "shops"
    } else if b == "spell" {
        "spells"
    } else if b == "location" || has("Dungeons") {
        "locations"
    } else if b == "activity" || b == "minigame" || has("Minigames") {
        "activities"
    } else if b == "skill" || has("Skills") {
        "skills"
    } else if CONCEPT_TITLES.contains(&title)
        || (b.is_empty() && CONCEPT_CATEGORIES.iter().any(|c| has(c)))
    {
        "concepts"
    } else {
        return None;
    };
    Some(folder.into())
}

/// File name for a page inside its folder, safe on Windows.
pub fn file_name(title: &str, folder: &str) -> String {
    let mut name = title.to_string();
    if folder == "guides/money-making" {
        name = re!(r"^Money making guide\/").replace(&name, "");
    }
    name = re!(r"\/(Strategies|Quick guide)$").replace(&name, "");
    name = name
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '-'
            } else {
                c
            }
        })
        .collect();
    name = re!(r"[. ]+$").replace(&name, "");
    // .slice(0, 150) counts UTF-16 units. (Cutting a surrogate pair in half would leave JS a lone
    // surrogate; this keeps the whole char out instead. No title is that long.)
    format!("{}.md", js::slice16_to(&name, 150))
}

/// Every quest has a folder of its own, holding its page and quick guide; miniquests too, so a guide always finds its quest's.
pub const QUESTS_DIR: &str = "quests";
/// In a quest's folder: the quest's page and its quick guide.
pub const OVERVIEW_FILE: &str = "overview.md";
pub const GUIDE_FILE: &str = "guide.md";

/// Bumped when what's read from quest pages and quick guides changes, so the next sync fetches
/// those pages again (a few hundred) instead of the whole wiki.
pub const QUEST_FILES_VERSION: u32 = 2;

pub fn is_quest_folder(folder: &str) -> bool {
    folder == "quests" || folder == "quests/miniquests"
}

pub fn is_quick_guide(folder: &str) -> bool {
    folder == "guides/quick-guides"
}

/// Where a page is written, relative to the mirror: "quests/Dragon Slayer I/overview.md" for a quest,
/// "quests/Dragon Slayer I/guide.md" for its quick guide, "<folder>/<name>.md" for everything else.
/// The folder stays what the page is (wiki_list and wiki_query's pages.folder), even where the path differs.
pub fn page_path(title: &str, folder: &str) -> String {
    let file = file_name(title, folder);
    let name = &file[..file.len() - 3];
    if is_quest_folder(folder) {
        format!("{QUESTS_DIR}/{name}/{OVERVIEW_FILE}")
    } else if is_quick_guide(folder) {
        format!("{QUESTS_DIR}/{name}/{GUIDE_FILE}")
    } else {
        format!("{folder}/{name}.md")
    }
}

/// The same path made unique with the page's id, for a title that only differs from another's in case.
pub fn unique_path(file: &str, pageid: u64) -> String {
    match re!(r"^(quests\/[^/]+)\/(overview\.md|guide\.md)$").exec(file) {
        Some(m) => format!("{} ({pageid})/{}", m.str(1), m.str(2)),
        None => re!(r"\.md$").replace(file, &format!(" ({pageid}).md")),
    }
}

/// The page's URL on the wiki, as backend/src/osrs/wiki.ts's wikiUrl builds it (encodeURI of the
/// title with underscores), for the page header and steps.json.
pub fn wiki_url(title: &str) -> String {
    let mut out = String::from("https://oldschool.runescape.wiki/w/");
    for b in title.replace(' ', "_").bytes() {
        // encodeURI leaves A-Z a-z 0-9 and ;,/?:@&=+$-_.!~*'()# as they are.
        if b.is_ascii_alphanumeric() || b";,/?:@&=+$-_.!~*'()#".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
