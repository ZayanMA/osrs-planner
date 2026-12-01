//! The 6 ported tools' descriptions and `wiki_query`'s help text, copied byte-for-byte from the
//! TS backend's `z.toJSONSchema`/`description` output (`backend/src/tools.ts`), via
//! `backend/src/toolsDump.ts` — see `crates/agent/tests/tools_parity.rs`, which diffs this crate's
//! `tool_specs()` against a fresh dump of that script to prove it stays byte-for-byte. Kept in
//! their own file (rather than inline in `tools.rs`) so the long, mostly-prose strings don't
//! swamp the registry/execution logic that actually changes when these tools are touched.
//!
//! `wiki_query`'s description isn't fully static, the way the others are: `tools.ts` builds part
//! of it at module load from `SCHEMA` (`COMPACT_SCHEMA`), so a future schema change changes the
//! description without anyone editing `tools.ts` by hand. [`wiki_query_description`] does the
//! same here, from `planner_wiki::SCHEMA`, rather than baking the already-rendered text in as a
//! literal (which would go stale the moment the schema changed); `wiki_query_description_matches_the_recorded_dump`
//! below locks the *current* output to the exact string the TS backend produced when it was
//! captured, so a schema change that breaks parity shows up as a failing test instead of silently
//! drifting.

use std::sync::OnceLock;

/// Shown to the model only this much of an MCP tool's description (Claude Code cuts the rest), so
/// every description must fit (`tools.ts`'s `MAX_DESCRIPTION_CHARS`).
pub const MAX_DESCRIPTION_CHARS: usize = 4096;

pub const GET_PLAYER_DESCRIPTION: &str = "Get a player's skill levels, combat level, completed/in-progress quests, achievement diaries and boss/minigame counts. Quests come from the Quest State Exporter RuneLite plugin's local file (live) or WikiSync, whichever is newer; diaries from WikiSync. Either is null without that data.";

const WIKI_QUERY_PREFIX: &str = "Run one read-only SQLite SELECT against a database built from the local OSRS Wiki copy. Returns at most 200 rows / ~10k characters ('more' if cut). Covers quests, items, monsters, drops, page text, training methods, the optimal quest order and money makers; with username, the player's account. Pages are nodes and links typed edges, so chains can be followed WITH RECURSIVE. Comparisons on titles and names ignore case. Select pages.url for any page you cite. sections_fts MATCH finds which section of which page covers something, without reading whole pages. help: true (no sql) returns more notes and example queries.\n";

/// `tools.ts`'s `QUERY_EXTRA_TABLES`: tables `wiki_query` adds to each query, besides `SCHEMA`.
const QUERY_EXTRA_TABLES: &str = "With username: player (username, combat_level, total_level, quest_data: 0 if there is no quest data), player_skills (skill, level), player_quests (quest, status: 'completed' | 'in progress' | 'not started'), player_diaries (area, tier) for completed tiers.\nAlways: money_makers (page, url, activity, category, members, intensity, profit_per_hour, requirements: e.g. 'Hunter 57, Magic 54 (optional)', other_requirements, missing: with username, the levels and quests the player lacks, null if none; more in help), obsolete_money_makers (same columns; obsolete_reason says why).";

const WIKI_QUERY_SUFFIX: &str = "Notes: pages.folder is e.g. 'quests', 'quests/miniquests', 'bosses', 'items/equipment/ring'. pages.members is 1, 0 or null. pages.variant is null for the normal, current in-game page; add variant IS NULL to leave out LMS, beta, Leagues and other variants. out_of_date (pages, sections, training_methods) marks what the wiki warns may be outdated: say so if you use it. Never recommend obsolete_money_makers; look a method up in both tables (UNION ALL) and say if it's obsolete and why. For a player's money makers, take money_makers WHERE missing IS NULL by profit (LIMIT 40), then weigh profit against intensity, Wilderness risk and costs; 'Combat/High' needs good combat stats and gear even if none listed. fields holds each page's infobox fields (e.g. 'combat', 'slot', 'melee strength', 'high alch'; quests also 'quest points reward', 'difficulty'), one row per version on multi-version pages; num is the first number in value. Links point from source to target ('Troll Stronghold' requires 'Death Plateau'). links.kind is 'requires' (a quest's requirements: depth 1 for its own, 2+ for ones it inherits from those; also non-quest pages, so join pages to keep quests), 'required_for' (what needs a quest: quests, diaries, other content; join pages with folder LIKE 'quests%' to count only quests), 'alternative' (an either/or, not needed: e.g. 'The Fremennik Trials' alternative 'Horror from the Deep', which Rag and Bone Man II accepts instead), 'location' (where an NPC, monster or shop is) or 'mentions' (any other link in the page text); depth is only set on links from requirements. To suggest quests for a player, rank their unfinished quests by how many quests require them at depth 1, with columns listing each one's missing skills (group_concat over requirements and player_skills) and unfinished depth 1 prerequisite quests, and only suggest quests the query checked, saying for each whether the player can start it. requirements.type is 'skill', 'quest_points' or 'combat'; boostable is 1, 0 or null. drops.rate is the drop chance as a fraction (1 = always), version is the monster variant or drop table section. aliases maps redirects (e.g. 'DS2') to titles.";

pub const WIKI_QUERY_HELP: &str = "sections holds every page's text split at its headings: idx is the wiki_read section number (0 is the introduction), path the headings above it and its own ('Rewards > Experience'), text the section's own text without its subsections, chars its length. sections_fts is a full-text index of it (words are stemmed): find which section of which page talks about something with sections_fts MATCH, rank by rank, and use snippet(sections_fts, 2, '', '', '…', 30) for a short excerpt instead of reading whole pages; then wiki_read that section, or select its text when it's short.\ntraining_methods holds each training guide's methods (guide is the page, skill e.g. 'Agility', 'Melee', 'Cooking'; free-to-play guides are titled 'Free-to-play ... training'): levels as written, min_level and max_level (null when open-ended), xp_per_hour as written and xp_rate (its highest number), details (other columns or the start of the section's text). quest_order is the wiki's Optimal quest guide in order (position from 1, quest, quest_points, notes, location); it has about 240 rows and long notes, so select only the rows and columns you need; cite the url of the page 'Optimal quest guide'.\nWith username, the query can also use temporary tables for that player: player (username, combat_level, total_level, quest_data: 0 if there is no quest data), player_skills (skill, level), player_quests (quest, status: 'completed' | 'in progress' | 'not started'), player_diaries (area, tier) for completed tiers.\nMoney making guides are tables too, with profit per hour calculated by the wiki from current prices, assuming efficient play: money_makers (page, url, activity, category, members, intensity, profit_per_hour, recurring, profit_per_run, run_minutes, recurrence, requirements: skill levels and quests as one line, other_requirements: free text such as items or diaries, missing: with username, the required levels and quests the player doesn't have, null if they meet them all; quests are only checked with quest data, otherwise listed as 'quest progress unknown') and money_maker_requirements (page, type: 'skill' | 'quest', name: a skill, 'Combat level' or a quest, level, optional: 1 if only recommended), the same requirements a row each. A guide's quest field sometimes links items or places too, which appear as quest requirements; missing leaves out names that aren't quests. Recurring guides (farm runs, birdhouses: recurring = 1) have profit_per_run, run_minutes per run and recurrence (how often, e.g. '90 minutes') instead of profit_per_hour. money_makers holds only guides the wiki counts as worthwhile; the ones it counts as obsolete are in obsolete_money_makers, which has the same columns (so SELECT * from both UNION ALL lines up), with obsolete_reason: 'low profit: ...' (below the wiki's thresholds at current prices) or 'marked obsolete by the wiki's editors'. Look a method up in both when the player asks about it by name.\nout_of_date: sections.out_of_date and training_methods.out_of_date are 1 under a notice the wiki puts on parts of pages an update may have made wrong (the notice is in the text, starting 'Out of date:'); pages.out_of_date is 'whole page', the paths of the sections with a notice, or null.\nplaces has where each NPC, monster, shop or location is on the game map, from its infobox: x and y in game tiles, plane 0 for the ground floor, map_id set for dungeons and instances that have a map of their own.\nExamples:\nSELECT f.title, f.value FROM fields f JOIN pages p USING (title) WHERE p.folder = 'items/equipment/ring' AND p.variant IS NULL AND f.field = 'melee strength' ORDER BY f.num DESC LIMIT 10\nSELECT monster, version, quantity, rarity FROM drops WHERE item = 'Abyssal whip' ORDER BY rate DESC\nSELECT s.title, s.idx, s.path, s.chars, snippet(sections_fts, 2, '', '', '…', 30) AS excerpt FROM sections_fts JOIN sections s ON s.id = sections_fts.rowid WHERE sections_fts MATCH 'slayer points' ORDER BY rank LIMIT 8\nSELECT method, levels, xp_per_hour FROM training_methods WHERE guide = 'Agility training' AND min_level < 70 AND coalesce(max_level, 99) > 50 ORDER BY xp_rate DESC\nSELECT r.name, r.level, s.level AS have FROM requirements r LEFT JOIN player_skills s ON s.skill = r.name WHERE r.title = 'Dragon Slayer II' AND r.type = 'skill'\n-- Direct quest prerequisites the player hasn't completed (leave out depth = 1 for the whole tree):\nSELECT l.target FROM links l JOIN pages p ON p.title = l.target AND p.folder LIKE 'quests%' WHERE l.source = 'Lunar Diplomacy' AND l.kind = 'requires' AND l.depth = 1 AND l.target NOT IN (SELECT quest FROM player_quests WHERE status = 'completed')\n-- Which quests unlock the most for a player: unfinished quests ranked by how many quests need them directly, with the skills and quests the player is still missing for each (null: none), so every suggestion can say whether they can start it:\nSELECT q.title, q.url, (SELECT COUNT(*) FROM links u JOIN pages up ON up.title = u.source AND up.folder LIKE 'quests%' WHERE u.target = q.title AND u.kind = 'requires' AND u.depth = 1) AS unlocks, (SELECT group_concat(r.name || ' ' || r.level) FROM requirements r LEFT JOIN player_skills s ON s.skill = r.name WHERE r.title = q.title AND r.type = 'skill' AND coalesce(s.level, 1) < r.level) AS missing_skills, (SELECT group_concat(l.target) FROM links l JOIN pages lp ON lp.title = l.target AND lp.folder LIKE 'quests%' WHERE l.source = q.title AND l.kind = 'requires' AND l.depth = 1 AND l.target NOT IN (SELECT quest FROM player_quests WHERE status = 'completed')) AS missing_quests FROM pages q WHERE q.folder LIKE 'quests%' AND q.title NOT IN (SELECT quest FROM player_quests WHERE status = 'completed') ORDER BY unlocks DESC LIMIT 15\n-- Every quest a quest leads to, down the chain (UNION stops cycles):\nWITH RECURSIVE leads_to(quest) AS (SELECT target FROM links WHERE source = 'Death Plateau' AND kind = 'required_for' UNION SELECT l.target FROM links l JOIN leads_to ON l.source = leads_to.quest WHERE l.kind = 'required_for') SELECT quest FROM leads_to JOIN pages p ON p.title = quest WHERE p.folder LIKE 'quests%'";

pub const WIKI_READ_DESCRIPTION: &str = "Read a page from the local OSRS Wiki copy by title, alias (abbreviations and common misspellings too) or path; case and folder don't need to be exact, and a miss returns the closest titles. Short pages come back whole. Longer ones return their header (url, categories, infobox fields), introduction and an outline with each section's size; the introduction often answers an overview question by itself. Otherwise pass section (a number or heading, or a list, e.g. [3, 'Rewards']) to read just those; a section includes its subsections, so pick the smallest ones that answer the question. full: true returns the whole page (up to 14,000 characters); only use it when the question needs all of it. headerOnly returns just the header and outline.";

pub const WIKI_SEARCH_DESCRIPTION: &str = "Search the live Old School RuneScape Wiki (every page, always current). Returns page titles, urls and snippets. The local copy holds the same gameplay pages, converted to markdown: wiki_read finds them by title, alias or misspelling, and wiki_query's pages, aliases and sections_fts search them.";

pub const WIKI_PAGE_DESCRIPTION: &str = "Read a page from the live OSRS Wiki as raw wikitext (truncated to ~15k chars); pages in the local copy hold the same text, converted to markdown. Also returns the page's section list; pass a section index to read just that section.";

pub const GE_PRICE_DESCRIPTION: &str = "Live Grand Exchange price for an item from the OSRS Wiki real-time prices API: instant buy/sell price, items traded in the last hour, and the 4-hour buy limit.";

// --- The 7 tools #87's planner-state crate made possible (quest tracking and goal plans). ---

pub const QUEST_PROGRESS_DESCRIPTION: &str = r#"The player's tracked quests (they can do several at once; tracked in the app's quest guide or with track_quest), in order: the ones they can do now first, each with its current step (the first one not ticked off) in full for the first few: dialogue options in order, location (coordinates; plane 0 is the ground floor), NPCs, items, its stage's items required and the next steps; then quests whose group is waiting, with what it waits for (e.g. a level). Also each quest's group, how many steps are ticked, whether the account shows it started or completed (Quest State Exporter or WikiSync), and which are finished. Use it first for "what do I do next?": pick across quests, not only within one. quest narrows it to one quest. Cite guideUrl. If quests is empty they aren't tracking any: ask which one, or use quest_steps."#;

pub const QUEST_STEPS_DESCRIPTION: &str = r#"A quest's quick guide from the local wiki copy as numbered steps under its stages (headings): each step's text, dialogue options in order (key is what to press), location (coordinates of the NPC or place), NPCs, items and images, each stage's items required and recommended, and the quest's start, items, recommended and kills. from and count pick a range of steps (default: all of them, which can be long); with username, steps the player has ticked are marked done. Quicker and more structured than wiki_read of the quick guide."#;

pub const TRACK_QUEST_DESCRIPTION: &str = r#"Change the player's quest tracking when they ask ("I'm doing DS1", "track Monkey Madness too", "I've done the map pieces", "skip to the boat"): start tracking a quest (they can track several), stop (untrack: true; ticks are kept), or tick steps off as done (or not done) by their ids from quest_progress or quest_steps; ticking also starts tracking. group puts the quest in a group by name (made if it doesn't exist, as a sub-group of parentGroup if given; null takes it out); groupConditions sets what the account needs before that group opens, as plan checks (e.g. [{"type":"skill","skill":"Attack","level":60}]). Only use groups when the player asks for them or a plan orders quests. Returns that quest's progress as quest_progress does."#;

pub const CREATE_PLAN_DESCRIPTION: &str = r#"Save a goal plan to the player's My Plans: a checklist of everything still needed to reach a goal (a quest, boss, money maker, item, unlock). Build the steps from the wiki first: wiki_query with username over requirements, money_maker_requirements and the recursive links kind = 'requires' quest tree, so you can leave out what the account already has. One step per thing to do: a quest, one skill level target ('Reach 70 Ranged', with a training method in notes), a diary tier, an item to get. Give a step a check when the account can show it's done (skill, quest, diary, combat, quest_points): those steps tick themselves. Leave check out for items, POH setup and other things only the player can tick. Use exact wiki quest titles in quest checks. Order steps so prerequisites come first (quest_order helps for quests) and set dependsOn to the ids of steps that must be done first. Check list_plans first so you don't make a duplicate. When the plan is mostly quests, trackQuests: true also tracks them in the app's quest guide as a group named after the plan, split into sub-groups where a level step comes first (by dependsOn, or listed before them). Returns the plan with each step's status and a link to it in the app; link to the plan in your reply."#;

pub const LIST_PLANS_DESCRIPTION: &str = r#"List the player's saved plans (My Plans): id, title, tracked username and progress. Use before making a plan, or when the player mentions one."#;

pub const GET_PLAN_DESCRIPTION: &str = r#"Read one saved plan with every step's status against its tracked account: done (ticked by hand), auto (the account shows it's done), blocked (waiting on dependsOn), or todo; check_unknown says when a check couldn't run (no quest or diary data). Use it for "what's next on my plan?"."#;

pub const UPDATE_PLAN_DESCRIPTION: &str = r#"Change a saved plan when the player asks: rename it, add steps (after a step id, or at the end), edit steps (text, notes, method, group, sources, check, dependsOn, done), remove steps, or reorder them (order: every step id). Steps are as in create_plan. Read the plan with get_plan first so you have its step ids. Ticking a quest step done also finishes the quest in the quest guide. trackQuests: true tracks the plan's quests in the quest guide as a group, as in create_plan."#;

/// `tools.ts`'s `COMPACT_SCHEMA`: `planner_wiki::SCHEMA` without column types, which take room and
/// say little ("Text comparisons ... ignore case" covers the collations).
///
/// Ported from JS regexes word for word, except the type-removal step: the TS pattern uses a
/// lookahead (`(?=[,)])`) to strip a column type only when it's immediately followed by `,` or
/// `)`, without consuming that delimiter; Rust's `regex` crate has no lookaround, so this instead
/// captures the delimiter and puts it back (`"$3"`) — same net effect, since nothing here ever
/// needs to match across that delimiter again.
pub fn compact_schema() -> String {
    static TABLE_PREFIX: OnceLock<regex::Regex> = OnceLock::new();
    static COLUMN_TYPE: OnceLock<regex::Regex> = OnceLock::new();
    static TRAILING_SEMICOLON: OnceLock<regex::Regex> = OnceLock::new();
    static FTS5: OnceLock<regex::Regex> = OnceLock::new();

    let table_prefix =
        TABLE_PREFIX.get_or_init(|| regex::Regex::new(r"(?m)^CREATE (VIRTUAL )?TABLE ").unwrap());
    let column_type = COLUMN_TYPE.get_or_init(|| {
        regex::Regex::new(r" (TEXT|INTEGER|REAL)( COLLATE NOCASE| PRIMARY KEY)?([,)])").unwrap()
    });
    let trailing_semicolon =
        TRAILING_SEMICOLON.get_or_init(|| regex::Regex::new(r"(?m);$").unwrap());
    let fts5 = FTS5.get_or_init(|| {
        regex::Regex::new(
            r"(?m) USING fts5\(((?:\w+, )*\w+), content='(\w+)', content_rowid='(\w+)'.*$",
        )
        .unwrap()
    });

    let s = table_prefix.replace_all(planner_wiki::SCHEMA, "");
    let s = column_type.replace_all(&s, "$3");
    let s = trailing_semicolon.replace_all(&s, "");
    let s = fts5.replace_all(
        &s,
        " ($1): full-text index of $2 (rowid = $2.$3), words stemmed",
    );
    s.into_owned()
}

/// `tools.ts`'s `wiki_query` description: the static prefix, `COMPACT_SCHEMA` and
/// `QUERY_EXTRA_TABLES` computed fresh from `planner_wiki::SCHEMA`, then the static suffix — see
/// the module doc for why this is built rather than stored as one literal.
pub fn wiki_query_description() -> String {
    format!(
        "{WIKI_QUERY_PREFIX}Tables:\n{}\n{QUERY_EXTRA_TABLES}\n{WIKI_QUERY_SUFFIX}",
        compact_schema()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exactly what `backend/src/toolsDump.ts` printed for `wiki_query`'s description when this
    /// was ported (`parity/dump_tools` output, `description` field) — captured as a literal so a
    /// schema change that breaks parity with the TS backend fails loudly here, rather than only
    /// in the cross-backend parity test (which needs Node and the TS source checked out).
    const EXPECTED_WIKI_QUERY_DESCRIPTION: &str = "Run one read-only SQLite SELECT against a database built from the local OSRS Wiki copy. Returns at most 200 rows / ~10k characters ('more' if cut). Covers quests, items, monsters, drops, page text, training methods, the optimal quest order and money makers; with username, the player's account. Pages are nodes and links typed edges, so chains can be followed WITH RECURSIVE. Comparisons on titles and names ignore case. Select pages.url for any page you cite. sections_fts MATCH finds which section of which page covers something, without reading whole pages. help: true (no sql) returns more notes and example queries.\nTables:\npages (title, folder, url, summary, infobox, members, variant, out_of_date)\naliases (alias, title)\nfields (title, field, version, value, num)\ncategories (title, category)\nlinks (source, target, kind, depth)\ndrops (monster, version, item, quantity, rarity, rate)\nrequirements (title, type, name, level, boostable)\nsections (id, title, idx, heading, path, level, chars, text, out_of_date)\nsections_fts (title, path, text): full-text index of sections (rowid = sections.id), words stemmed\ntraining_methods (guide, skill, section, method, levels, min_level, max_level, xp_per_hour, xp_rate, details, out_of_date)\nquest_order (position, quest, quest_points, notes, location)\nplaces (title, version, x, y, plane, map_id)\nWith username: player (username, combat_level, total_level, quest_data: 0 if there is no quest data), player_skills (skill, level), player_quests (quest, status: 'completed' | 'in progress' | 'not started'), player_diaries (area, tier) for completed tiers.\nAlways: money_makers (page, url, activity, category, members, intensity, profit_per_hour, requirements: e.g. 'Hunter 57, Magic 54 (optional)', other_requirements, missing: with username, the levels and quests the player lacks, null if none; more in help), obsolete_money_makers (same columns; obsolete_reason says why).\nNotes: pages.folder is e.g. 'quests', 'quests/miniquests', 'bosses', 'items/equipment/ring'. pages.members is 1, 0 or null. pages.variant is null for the normal, current in-game page; add variant IS NULL to leave out LMS, beta, Leagues and other variants. out_of_date (pages, sections, training_methods) marks what the wiki warns may be outdated: say so if you use it. Never recommend obsolete_money_makers; look a method up in both tables (UNION ALL) and say if it's obsolete and why. For a player's money makers, take money_makers WHERE missing IS NULL by profit (LIMIT 40), then weigh profit against intensity, Wilderness risk and costs; 'Combat/High' needs good combat stats and gear even if none listed. fields holds each page's infobox fields (e.g. 'combat', 'slot', 'melee strength', 'high alch'; quests also 'quest points reward', 'difficulty'), one row per version on multi-version pages; num is the first number in value. Links point from source to target ('Troll Stronghold' requires 'Death Plateau'). links.kind is 'requires' (a quest's requirements: depth 1 for its own, 2+ for ones it inherits from those; also non-quest pages, so join pages to keep quests), 'required_for' (what needs a quest: quests, diaries, other content; join pages with folder LIKE 'quests%' to count only quests), 'alternative' (an either/or, not needed: e.g. 'The Fremennik Trials' alternative 'Horror from the Deep', which Rag and Bone Man II accepts instead), 'location' (where an NPC, monster or shop is) or 'mentions' (any other link in the page text); depth is only set on links from requirements. To suggest quests for a player, rank their unfinished quests by how many quests require them at depth 1, with columns listing each one's missing skills (group_concat over requirements and player_skills) and unfinished depth 1 prerequisite quests, and only suggest quests the query checked, saying for each whether the player can start it. requirements.type is 'skill', 'quest_points' or 'combat'; boostable is 1, 0 or null. drops.rate is the drop chance as a fraction (1 = always), version is the monster variant or drop table section. aliases maps redirects (e.g. 'DS2') to titles.";

    #[test]
    fn wiki_query_description_matches_the_recorded_dump() {
        assert_eq!(wiki_query_description(), EXPECTED_WIKI_QUERY_DESCRIPTION);
    }

    #[test]
    fn descriptions_fit_under_the_claude_code_cutoff() {
        assert!(wiki_query_description().len() <= MAX_DESCRIPTION_CHARS);
        for d in [
            GET_PLAYER_DESCRIPTION,
            WIKI_READ_DESCRIPTION,
            WIKI_SEARCH_DESCRIPTION,
            WIKI_PAGE_DESCRIPTION,
            GE_PRICE_DESCRIPTION,
            QUEST_PROGRESS_DESCRIPTION,
            QUEST_STEPS_DESCRIPTION,
            TRACK_QUEST_DESCRIPTION,
            CREATE_PLAN_DESCRIPTION,
            LIST_PLANS_DESCRIPTION,
            GET_PLAN_DESCRIPTION,
            UPDATE_PLAN_DESCRIPTION,
        ] {
            assert!(d.len() <= MAX_DESCRIPTION_CHARS, "{d} is over the limit");
        }
    }
}
