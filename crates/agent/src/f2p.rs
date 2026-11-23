//! Port of `backend/src/f2p.ts`'s tool-facing half: free-to-play mode (Settings > freeToPlay)
//! enforcement for tools other than `wiki_query`, whose own views (`FREE_TO_PLAY_VIEWS`) already
//! live in `planner_wiki::f2p` since that crate owns the database connection they're created on.
//! This module covers everything else: per-page members flags (`wiki_read`, `ge_price`), the
//! prompt's free-to-play rule text, and the plan-step checks `create_plan`/`update_plan` will use
//! once #87's `planner-state` crate exists (TODO(#87): wire `membersSteps` into those tools when
//! they're ported — the logic is ready, just unused by the 6 tools #86 ports).

use std::collections::HashMap;
use std::path::Path;

use planner_wiki::{QueryResult, database_available, query_wiki_db, simple_job};

/// Skills a free-to-play account can't train (`f2p.ts`'s `MEMBERS_SKILLS`).
pub const MEMBERS_SKILLS: &[&str] = &[
    "Agility",
    "Herblore",
    "Thieving",
    "Fletching",
    "Slayer",
    "Hunter",
    "Construction",
    "Farming",
    "Sailing",
];

/// Sent with every `wiki_query` result in free-to-play mode, so the model knows what it's not
/// seeing (`f2p.ts`'s `FREE_TO_PLAY_QUERY_NOTE`).
pub const FREE_TO_PLAY_QUERY_NOTE: &str = "Free-to-play mode: pages, fields, sections, drops, quest_order and training_methods leave out members pages (members = 1), training_methods has only the \
    'Free-to-play ... training' guides, and money_makers and obsolete_money_makers only free-to-play guides (members ones are in members_money_makers, same columns). \
    An empty result may mean it's members-only. main.<table> reads everything: use it only to answer a direct question about members content, and say it's members-only. \
    Rows from pages with members = null aren't confirmed free-to-play: check before recommending them.";

/// A page's members flag, as `pages.members` in the wiki database: members-only, free-to-play,
/// or not flagged either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MembersFlag {
    Members,
    FreeToPlay,
    Unflagged,
}

/// One page's resolved title and members flag, as `membersFlags` returns per name (`f2p.ts`'s
/// `Map<string, { title: string; members: number | null }>` value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembersEntry {
    pub title: String,
    pub members: MembersFlag,
}

/// Whether each page is members-only, by title or alias (ignoring case): `None` when its infobox
/// doesn't say. Pages not in the database are left out of the result (`f2p.ts`'s `membersFlags`).
pub fn members_flags(wiki_db_path: &Path, names: &[String]) -> HashMap<String, MembersEntry> {
    let mut found = HashMap::new();
    if names.is_empty() || !database_available(wiki_db_path) {
        return found;
    }
    let mut seen = std::collections::HashSet::new();
    let list: Vec<String> = names
        .iter()
        .map(|n| n.trim().to_lowercase())
        .filter(|n| seen.insert(n.clone()))
        .collect();
    let quoted = list
        .iter()
        .map(|s| format!("'{}'", s.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT lower(title), title, members FROM pages WHERE title IN ({quoted}) \
         UNION ALL SELECT lower(a.alias), p.title, p.members FROM aliases a JOIN pages p ON p.title = a.title WHERE a.alias IN ({quoted})"
    );
    let result = query_wiki_db(simple_job(wiki_db_path.to_path_buf(), sql, false));
    let QueryResult::Rows { rows, .. } = result else {
        return found;
    };
    for row in rows {
        let (Some(name), Some(title)) = (row[0].as_str(), row[1].as_str()) else {
            continue;
        };
        let members = match row[2].as_i64() {
            Some(1) => MembersFlag::Members,
            Some(_) => MembersFlag::FreeToPlay,
            None => MembersFlag::Unflagged,
        };
        found.entry(name.to_string()).or_insert(MembersEntry {
            title: title.to_string(),
            members,
        });
    }
    found
}

/// A note for a tool result about one page or item in free-to-play mode, or `None` when there's
/// nothing to say (`f2p.ts`'s `membersNote`).
pub fn members_note(what: &str, members: MembersFlag) -> Option<String> {
    match members {
        MembersFlag::Members => Some(format!(
            "Members-only: a free-to-play account can't use {what}. Only mention it if the player asked about it, and say it's members-only."
        )),
        MembersFlag::Unflagged => Some(format!(
            "The wiki doesn't flag {what} as members or free-to-play: check before recommending it."
        )),
        MembersFlag::FreeToPlay => None,
    }
}

/// A members skill named with a level ("Reach 50 Agility", "Thieving 40", "Slayer level 30"), or
/// `None`. "Dragon Slayer I" isn't one (`f2p.ts`'s `membersSkillIn`).
///
/// The TS regex is one pattern with a negative lookbehind (`(?<!Dragon )`) on its second
/// alternative; Rust's `regex` crate has no lookaround, so this checks each alternative per skill
/// and, for the "skill before the number" form, rejects a match directly preceded by "Dragon "
/// (case-insensitively, matching the original's `i` flag) by hand instead.
pub fn members_skill_in(text: &str) -> Option<&'static str> {
    for &skill in MEMBERS_SKILLS {
        let before =
            regex::Regex::new(&format!(r"(?i)\b\d{{1,2}}\s+{}\b", regex::escape(skill))).unwrap();
        if before.is_match(text) {
            return Some(skill);
        }
    }
    for &skill in MEMBERS_SKILLS {
        let after = regex::Regex::new(&format!(
            r"(?i)\b{}\s+(?:level\s+)?\d{{1,2}}\b",
            regex::escape(skill)
        ))
        .unwrap();
        if let Some(m) = after.find(text) {
            let preceding = text[..m.start()].to_lowercase();
            if !preceding.ends_with("dragon ") {
                return Some(skill);
            }
        }
    }
    None
}

/// A plan step as `create_plan`/`update_plan` will get it once #87 lands (TODO(#87): this mirrors
/// `f2p.ts`'s `StepLike`, but `check` is a loosely-typed JSON value rather than `planner_state`'s
/// `Check` enum, since that crate doesn't exist yet — replace this with the real type when it
/// does).
#[derive(Debug, Clone, Default)]
pub struct StepLike {
    pub id: Option<String>,
    pub text: Option<String>,
    pub method: Option<String>,
    /// `{"type": "skill", "skill": "..."}`, `{"type": "diary", ...}` or `{"type": "quest",
    /// "quest": "..."}`, matching `plans.ts`'s `Check` union's JSON shape.
    pub check: Option<serde_json::Value>,
}

/// Checks plan steps for a free-to-play account. `problems` are steps that need members (a
/// members skill, quest or any achievement diary) and stop the plan being saved; `warnings` are
/// quests the wiki can't confirm either way, which are saved but flagged (`f2p.ts`'s
/// `membersSteps`).
pub fn members_steps(wiki_db_path: &Path, steps: &[StepLike]) -> (Vec<String>, Vec<String>) {
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    let quest_names: Vec<String> = steps
        .iter()
        .filter_map(|s| match &s.check {
            Some(c) if c.get("type").and_then(|t| t.as_str()) == Some("quest") => {
                c.get("quest").and_then(|q| q.as_str()).map(String::from)
            }
            _ => None,
        })
        .collect();
    let quests = members_flags(wiki_db_path, &quest_names);

    for (i, step) in steps.iter().enumerate() {
        let name = format!(
            "Step {}{}",
            step.id
                .as_ref()
                .map(|id| format!("\"{id}\""))
                .unwrap_or_else(|| (i + 1).to_string()),
            step.text
                .as_ref()
                .map(|t| format!(" (\"{t}\")"))
                .unwrap_or_default()
        );
        let check_type = step
            .check
            .as_ref()
            .and_then(|c| c.get("type"))
            .and_then(|t| t.as_str());
        let check_skill = (check_type == Some("skill"))
            .then(|| {
                step.check
                    .as_ref()
                    .and_then(|c| c.get("skill"))
                    .and_then(|s| s.as_str())
            })
            .flatten();
        let skill = check_skill.and_then(|cs| {
            MEMBERS_SKILLS
                .iter()
                .find(|s| s.to_lowercase() == cs.trim().to_lowercase())
                .copied()
        });
        let text_and_method = format!(
            "{} {}",
            step.text.as_deref().unwrap_or(""),
            step.method.as_deref().unwrap_or("")
        );
        let named = members_skill_in(&text_and_method);

        if let Some(s) = skill.or(named) {
            problems.push(format!("{name}: {s} is a members-only skill."));
        } else if check_type == Some("diary") {
            problems.push(format!("{name}: achievement diaries are members-only."));
        } else if check_type == Some("quest")
            && let Some(q) = step
                .check
                .as_ref()
                .and_then(|c| c.get("quest"))
                .and_then(|q| q.as_str())
        {
            match quests.get(&q.trim().to_lowercase()) {
                Some(entry) if entry.members == MembersFlag::Members => {
                    problems.push(format!("{name}: {} is a members quest.", entry.title));
                }
                Some(entry) if entry.members == MembersFlag::Unflagged => {
                    warnings.push(format!(
                        "{name}: couldn't confirm \"{q}\" is a free-to-play quest; check it before the player starts it."
                    ));
                }
                None => {
                    warnings.push(format!(
                        "{name}: couldn't confirm \"{q}\" is a free-to-play quest; check it before the player starts it."
                    ));
                }
                _ => {}
            }
        }
    }
    (problems, warnings)
}

/// The error a plan tool returns instead of saving steps that need members (`f2p.ts`'s
/// `membersStepsError`).
pub fn members_steps_error(problems: &[String]) -> String {
    format!(
        "Free-to-play mode is on, so nothing was saved: these steps need members. Replace them with free-to-play ones or leave them out, then try again.\n{}",
        problems.join("\n")
    )
}

/// The free-to-play rule, for the prompt. The tools enforce it too; see this module (`prompt.ts`'s
/// `FREE_TO_PLAY_RULES`).
pub fn free_to_play_rules() -> String {
    format!(
        "The player is on a free-to-play account, and has turned on free-to-play mode, so they don't need to say so. Everything you recommend, mention as an option or put in a plan must be something a free-to-play account can do or use: no members quests, skills, items, areas, monsters, money makers or training methods. The members-only skills ({}) are never training goals or plan steps.\n\
The tools help: in wiki_query, pages, fields, sections, drops, quest_order and training_methods leave out members pages, and money_makers holds only free-to-play guides; other tools flag members content. Pages with members = null have no members flag on the wiki: check them (wiki_read the page) before recommending them rather than assuming they're free-to-play.\n\
If the player asks about members content directly, answer it (wiki_query main.<table> reads the unfiltered tables), but say it's members-only and don't suggest doing it.",
        MEMBERS_SKILLS.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn members_skill_in_matches_level_before_or_after() {
        assert_eq!(members_skill_in("Reach 50 Agility"), Some("Agility"));
        assert_eq!(members_skill_in("Thieving 40"), Some("Thieving"));
        assert_eq!(members_skill_in("Slayer level 30"), Some("Slayer"));
        assert_eq!(members_skill_in("Dragon Slayer I"), None);
    }

    #[test]
    fn members_note_covers_all_three_flags() {
        assert!(
            members_note("this", MembersFlag::Members)
                .unwrap()
                .contains("Members-only")
        );
        assert!(
            members_note("this", MembersFlag::Unflagged)
                .unwrap()
                .contains("doesn't flag")
        );
        assert_eq!(members_note("this", MembersFlag::FreeToPlay), None);
    }

    #[test]
    fn members_steps_flags_members_skill_steps_as_problems() {
        let dir = tempfile::tempdir().unwrap();
        let steps = vec![StepLike {
            id: Some("s1".to_string()),
            text: Some("Reach 50 Agility".to_string()),
            method: None,
            check: Some(serde_json::json!({"type": "skill", "skill": "Agility", "level": 50})),
        }];
        let (problems, warnings) = members_steps(&dir.path().join("wiki.db"), &steps);
        assert_eq!(
            problems,
            vec!["Step \"s1\" (\"Reach 50 Agility\"): Agility is a members-only skill."]
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn members_steps_flags_diaries_as_problems() {
        let dir = tempfile::tempdir().unwrap();
        let steps = vec![StepLike {
            id: None,
            text: Some("Finish Varrock hard diary".to_string()),
            method: None,
            check: Some(serde_json::json!({"type": "diary", "area": "Varrock", "tier": "hard"})),
        }];
        let (problems, _) = members_steps(&dir.path().join("wiki.db"), &steps);
        assert_eq!(
            problems,
            vec!["Step 1 (\"Finish Varrock hard diary\"): achievement diaries are members-only."]
        );
    }

    #[test]
    fn members_steps_without_a_database_warns_rather_than_blocks_quest_steps() {
        let dir = tempfile::tempdir().unwrap();
        let steps = vec![StepLike {
            id: None,
            text: Some("Do Cook's Assistant".to_string()),
            method: None,
            check: Some(serde_json::json!({"type": "quest", "quest": "Cook's Assistant"})),
        }];
        let (problems, warnings) = members_steps(&dir.path().join("wiki.db"), &steps);
        assert!(problems.is_empty());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("couldn't confirm"));
    }
}
