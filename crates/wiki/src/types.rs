//! Plain-data types that mirror the TS types in `backend/src/wiki/wikitext.ts`,
//! `backend/src/wiki/facts.ts`, `backend/src/wiki/sections.ts`, `backend/src/osrs/player.ts` and
//! `backend/src/osrs/moneyMakers.ts`. The parsers crate (`wikitext`, #84) and the OSRS crate
//! (`osrs`, #85) don't exist yet, so `WikiDbWriter` and `wiki_query` take these plain structs as
//! input instead of depending on those crates. When those crates land, they build these structs
//! and hand them to `planner-wiki` — this crate never parses wikitext or computes player/money-maker
//! business logic itself.

use serde::{Deserialize, Serialize};

/// Mirrors `FieldRow` in `backend/src/wiki/wikitext.ts`: one infobox field value, with the version
/// it belongs to on a multi-version page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldRow {
    pub field: String,
    pub version: Option<String>,
    pub value: String,
}

/// Mirrors `Place` (which extends `MapPoint`) in `backend/src/wiki/wikitext.ts`: one infobox map
/// point, the first of each version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    // JS numbers, as the parser reads them: bound as SQLite does a JS number, so an integer column
    // stores whole ones as integers and anything else as it is.
    pub x: f64,
    pub y: f64,
    pub plane: f64,
    pub map_id: Option<f64>,
    pub version: Option<String>,
}

/// Mirrors `LinkKind` in `backend/src/wiki/facts.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    Requires,
    RequiredFor,
    Alternative,
    Location,
    Mentions,
}

impl LinkKind {
    /// The text stored in the `links.kind` column, exactly as the TS `LinkKind` string values are.
    pub fn as_str(self) -> &'static str {
        match self {
            LinkKind::Requires => "requires",
            LinkKind::RequiredFor => "required_for",
            LinkKind::Alternative => "alternative",
            LinkKind::Location => "location",
            LinkKind::Mentions => "mentions",
        }
    }
}

/// One `PageFacts.links` entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkFact {
    pub target: String,
    pub kind: LinkKind,
    pub depth: Option<i64>,
}

/// One `PageFacts.drops` entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DropFact {
    pub version: Option<String>,
    pub item: String,
    pub quantity: Option<String>,
    pub rarity: Option<String>,
    pub rate: Option<f64>,
}

/// Mirrors `PageFacts.requirements`' `type` union.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequirementKind {
    Skill,
    QuestPoints,
    Combat,
}

impl RequirementKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RequirementKind::Skill => "skill",
            RequirementKind::QuestPoints => "quest_points",
            RequirementKind::Combat => "combat",
        }
    }
}

/// One `PageFacts.requirements` entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequirementFact {
    pub kind: RequirementKind,
    pub name: String,
    pub level: f64,
    pub boostable: Option<bool>,
}

/// One `PageFacts.fields` entry: fields found in raw wikitext rather than the infobox (e.g. a
/// quest's quest point reward). No `version`, unlike `FieldRow`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SimpleField {
    pub field: String,
    pub value: String,
}

/// Mirrors `PageFacts` in `backend/src/wiki/facts.ts`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PageFacts {
    pub links: Vec<LinkFact>,
    pub drops: Vec<DropFact>,
    pub requirements: Vec<RequirementFact>,
    pub fields: Vec<SimpleField>,
}

/// One row to write into `sections` (and, via the trigger, `sections_fts`): already reduced to its
/// "own text" by the parser (TS's `write()` skips headings with nothing of their own under them —
/// see `ownText`/ `sectionsOf` in `backend/src/wiki/sections.ts` — so a row here is always written).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SectionRow {
    pub idx: i64,
    pub heading: Option<String>,
    pub path: String,
    pub level: i64,
    pub text: String,
    pub out_of_date: bool,
}

/// One row to write into `training_methods`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrainingMethodRow {
    pub section: String,
    pub method: String,
    pub levels: String,
    pub min_level: f64,
    /// None (NULL) for an open-ended range such as "Level 99".
    pub max_level: Option<f64>,
    pub xp_per_hour: Option<String>,
    pub xp_rate: Option<f64>,
    pub details: String,
    pub out_of_date: bool,
}

/// One row to write into `quest_order`, only ever supplied for the "Optimal quest guide" page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestOrderRow {
    pub position: i64,
    pub quest: String,
    pub quest_points: Option<f64>,
    pub notes: String,
    pub location: String,
}

/// Mirrors the inputs `WikiDbWriter.write()` takes in `backend/src/wiki/db.ts`: `IndexEntry` plus
/// the parsed facts, section rows and map points for one page. Unlike the TS version, this doesn't
/// carry the page's raw markdown `text` — the parser crate (#84) has already reduced it to the
/// section/training/quest-order rows below, since this crate never parses wikitext.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PageRecord {
    pub title: String,
    pub folder: String,
    pub url: String,
    pub summary: String,
    pub infobox: Option<String>,
    /// Other titles that redirect here (`IndexEntry.aliases`).
    pub aliases: Vec<String>,
    pub categories: Vec<String>,
    /// `pages.out_of_date`: "whole page", a "; "-joined list of stale section paths, or None.
    /// Computed by the parser from `noticeSections`/`outOfDateSections`, mirrored here as the
    /// already-reduced value since this crate doesn't read page text.
    pub out_of_date: Option<String>,
    /// The page's infobox fields (`IndexEntry`-adjacent `fields` parameter in the TS `write()`).
    pub fields: Vec<FieldRow>,
    pub facts: PageFacts,
    pub sections: Vec<SectionRow>,
    /// Non-empty only when the page is a training guide (TS: `entry.folder === "guides/training"`),
    /// paired with the skill name `guideSkill(title)` would have returned.
    pub training_skill: Option<String>,
    pub training_methods: Vec<TrainingMethodRow>,
    /// Non-empty only for the "Optimal quest guide" page.
    pub quest_order: Vec<QuestOrderRow>,
    pub places: Vec<Place>,
}

// --- Query-time inputs: the player and money-maker tables (see query.rs) ---

/// Mirrors the subset of `backend/src/osrs/player.ts`'s `Player` that `queryWorker.ts` reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryPlayer {
    pub username: String,
    pub combat_level: i64,
    pub total_level: i64,
    /// `player_skills`: skill name -> level.
    pub levels: Vec<(String, i64)>,
    /// None when there's no quest data from either WikiSync or the Quest State Exporter
    /// (`player.quests === null`); `player.quest_data` in the `player` temp table is `has_quests`.
    pub quests: Option<PlayerQuests>,
    /// `player_diaries`: area -> completed tier names.
    pub diaries: Vec<(String, Vec<String>)>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerQuests {
    pub completed: Vec<String>,
    pub in_progress: Vec<String>,
    pub not_started: Vec<String>,
}

/// One `money_maker_requirements` row's skill/quest, mirroring `moneyMakers.ts`'s `Requirement`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MoneyMakerRequirement {
    pub name: String,
    /// Only set for skill requirements.
    pub level: Option<i64>,
    pub optional: bool,
}

/// Mirrors one `backend/src/osrs/moneyMakers.ts` `MoneyMaker`, already reduced to what
/// `queryWorker.ts` writes into `money_makers`/`obsolete_money_makers`/`members_money_makers`:
/// `requirements` is `requirementsText(m)` and `missing` is `missingFor(m, player)` (or `None`
/// without a player), both computed by the OSRS crate, which has the rich `MoneyMaker`/`Player`
/// types this crate intentionally doesn't depend on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MoneyMakerRow {
    pub page: String,
    pub url: String,
    pub activity: String,
    pub category: String,
    pub members: bool,
    pub intensity: Option<String>,
    pub profit_per_hour: Option<i64>,
    pub recurring: bool,
    pub profit_per_run: Option<i64>,
    pub run_minutes: Option<f64>,
    pub recurrence: Option<String>,
    pub requirements: Option<String>,
    pub other_requirements: Option<String>,
    pub missing: Option<String>,
    /// `MoneyMaker.obsolete`: why the guide is obsolete, or `None` if it's worthwhile.
    pub obsolete: Option<String>,
    pub skills: Vec<MoneyMakerRequirement>,
    pub quests: Vec<MoneyMakerRequirement>,
}
