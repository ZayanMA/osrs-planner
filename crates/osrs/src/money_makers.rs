//! Port of `backend/src/osrs/moneyMakers.ts`: the money making guide data pulled from the wiki's
//! `money_making_guide` bucket, plus `requirementsText` and `missingFor`.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::OsrsError;
use crate::http::get_json;
use crate::player::Player;

#[derive(Debug, Clone, Deserialize, Default)]
struct GuideJson {
    activity: String,
    category: String,
    members: bool,
    intensity: Option<String>,
    skill: Option<String>,
    quest: Option<String>,
    other: Option<String>,
    #[serde(default)]
    inputs: Vec<GuideInput>,
    #[serde(default)]
    prices: serde_json::Map<String, serde_json::Value>,
    /// Recurring guides only: minutes per run, as a number or a numeric string.
    time: Option<serde_json::Value>,
    recurrence: Option<String>,
}

/// The wiki writes `value` and `qty` as a number or a numeric string ("0.16666666666667").
#[derive(Debug, Clone, Deserialize)]
struct GuideInput {
    #[serde(default)]
    value: serde_json::Value,
    #[serde(default)]
    qty: serde_json::Value,
}

impl GuideInput {
    /// What the input costs per guide unit, or 0 when either part isn't a number.
    fn cost(&self) -> f64 {
        value_as_f64(&self.value).unwrap_or(0.0) * value_as_f64(&self.qty).unwrap_or(0.0)
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Requirement {
    pub name: String,
    pub level: Option<i64>,
    pub optional: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MoneyMaker {
    pub page: String,
    pub activity: String,
    pub category: String,
    pub members: bool,
    pub intensity: Option<String>,
    /// `null` for recurring guides (farm runs, birdhouses...), whose profit is per run.
    pub profit_per_hour: Option<i64>,
    pub recurring: bool,
    pub profit_per_run: Option<i64>,
    pub run_minutes: Option<f64>,
    /// How often a recurring guide can be done, as the wiki writes it ("90 minutes").
    pub recurrence: Option<String>,
    /// Why the wiki counts the guide as obsolete, or `None` if it's worthwhile.
    pub obsolete: Option<String>,
    pub skills: Vec<Requirement>,
    pub quests: Vec<Requirement>,
    pub other_requirements: Option<String>,
}

/// Dedupes while keeping first-occurrence order, like `[...new Set(items)]`.
fn dedupe_ordered(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

fn skill_span_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r#"<span class="scp" data-skill="([^"]+)"(?: data-level="([^"]*)")?[^>]*>.*?</span>"#,
        )
        .unwrap()
    })
}

fn optional_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?i)optional|recommended").unwrap())
}

fn parenthesised_number_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"^\s*\(\s*\d").unwrap())
}

fn wiki_link_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\[\[(?:[^|\]]*\|)?([^\]]+)\]\]").unwrap())
}

fn quest_link_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\[\[([^|\]]+)(?:\|[^\]]*)?\]\]").unwrap())
}

fn br_tag_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"<br\s*/?>").unwrap())
}

fn any_tag_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"<[^>]+>").unwrap())
}

fn leading_bullet_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?m)^\s*\*\s*").unwrap())
}

fn collapse_spaces_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"[ \t]+").unwrap())
}

/// Wikitext/HTML fragment -> readable plain text.
fn plain(text: &str) -> String {
    let text = skill_span_regex().replace_all(text, |caps: &regex::Captures| {
        let skill = &caps[1];
        match caps.get(2) {
            Some(level) if !level.as_str().is_empty() => format!("{skill} {}", level.as_str()),
            _ => skill.to_string(),
        }
    });
    let text = br_tag_regex().replace_all(&text, "");
    let text = any_tag_regex().replace_all(&text, "");
    let text = wiki_link_regex().replace_all(&text, "$1");
    let text = leading_bullet_regex().replace_all(&text, "");
    let text = collapse_spaces_regex().replace_all(&text, " ");
    text.trim().to_string()
}

fn parse_skills(html: Option<&str>) -> Vec<Requirement> {
    let Some(html) = html else { return Vec::new() };
    let mut reqs = Vec::new();
    for line in html.split('\n') {
        let spans: Vec<regex::Captures> = skill_span_regex().captures_iter(line).collect();
        for (i, m) in spans.iter().enumerate() {
            let level_str = m.get(2).map(|g| g.as_str());
            // Most guides write levels as "80+", so read the leading digits as `parseInt` did.
            let level: Option<i64> = level_str.and_then(|s| {
                let digits: String = s.trim().chars().take_while(char::is_ascii_digit).collect();
                digits.parse::<i64>().ok()
            });
            let Some(level) = level else { continue };
            let whole = m.get(0).unwrap();
            let after_start = whole.end();
            let after_end = spans
                .get(i + 1)
                .map(|n| n.get(0).unwrap().start())
                .unwrap_or(line.len());
            let after = &line[after_start..after_end];
            // "44 (91 recommended)" means 44 is required and 91 is the recommendation, so a
            // parenthesised number right after the badge doesn't make this level optional.
            let optional =
                optional_regex().is_match(after) && !parenthesised_number_regex().is_match(after);
            reqs.push(Requirement {
                name: m[1].to_string(),
                level: Some(level),
                optional,
            });
        }
    }
    reqs
}

fn parse_quests(text: Option<&str>) -> Vec<Requirement> {
    let Some(text) = text else { return Vec::new() };
    if regex::Regex::new(r"(?i)^\s*none\s*$")
        .unwrap()
        .is_match(&plain(text))
    {
        return Vec::new();
    }
    let mut reqs = Vec::new();
    for line in text.split('\n') {
        let optional = optional_regex().is_match(line);
        for m in quest_link_regex().captures_iter(line) {
            reqs.push(Requirement {
                name: m[1].trim().to_string(),
                level: None,
                optional,
            });
        }
    }
    reqs
}

const OBSOLETE_CATEGORY: &str = "Category:Obsolete money making guides";

pub struct ObsoleteFlags {
    pub members: bool,
    pub recurring: bool,
    pub profit: i64,
    pub has_inputs: bool,
}

/// Why the wiki counts a guide as obsolete, or `None`. Obsolete guides still write bucket rows,
/// so this applies the thresholds `Module:Mmgtable` uses to put a guide in
/// `Category:Obsolete money making guides` to the profit we have, then falls back on the
/// category itself, which also covers an editor's `|Exclude = yes`.
/// Worded to make sense on its own, since the AI may read it in a misaligned UNION column.
pub fn obsolete_reason(g: &ObsoleteFlags, in_category: bool) -> Option<String> {
    let low = "low profit: under the wiki's minimum";
    if g.recurring && g.profit <= 0 {
        return Some("low profit: no profit per run".to_string());
    }
    if !g.recurring && g.members && g.profit <= 100_000 {
        return Some(format!("{low} of 100k/h for members guides"));
    }
    if !g.recurring && g.has_inputs && g.profit <= 20_000 {
        return Some(format!("{low} of 20k/h for guides with costs"));
    }
    if !g.recurring && g.profit <= 15_000 {
        return Some(format!("{low} of 15k/h"));
    }
    if in_category {
        Some("marked obsolete by the wiki's editors".to_string())
    } else {
        None
    }
}

fn positive(v: &serde_json::Value) -> bool {
    value_as_f64(v).map(|n| n > 0.0).unwrap_or(false)
}

fn value_as_f64(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
struct CategoryMembersResponse {
    query: CategoryMembersQuery,
    #[serde(rename = "continue")]
    continue_: Option<crate::wiki_api::Params>,
}
#[derive(Debug, Deserialize)]
struct CategoryMembersQuery {
    categorymembers: Vec<CategoryMember>,
}
#[derive(Debug, Deserialize)]
struct CategoryMember {
    title: String,
}

#[derive(Debug, Deserialize)]
struct BucketResponse {
    bucket: Vec<BucketRow>,
}

#[derive(Debug, Deserialize)]
struct BucketRow {
    page_name: String,
    value: String,
    recurring: Option<serde_json::Value>,
    json: String,
}

impl crate::OsrsContext {
    fn wiki_api_php_url(&self, params: &[(&str, String)]) -> String {
        let mut url = reqwest::Url::parse(&format!("{}/api.php", self.wiki_base_url)).unwrap();
        {
            let mut q = url.query_pairs_mut();
            for (k, v) in params {
                q.append_pair(k, v);
            }
        }
        url.to_string()
    }

    /// Titles in the wiki's obsolete money making guides category.
    async fn obsolete_guides(&self) -> Result<HashSet<String>, OsrsError> {
        let mut titles = HashSet::new();
        let mut cont: crate::wiki_api::Params = crate::wiki_api::Params::new();
        loop {
            let mut params = vec![
                ("action".to_string(), "query".to_string()),
                ("format".to_string(), "json".to_string()),
                ("list".to_string(), "categorymembers".to_string()),
                ("cmtitle".to_string(), OBSOLETE_CATEGORY.to_string()),
                ("cmnamespace".to_string(), "0".to_string()),
                ("cmlimit".to_string(), "max".to_string()),
            ];
            for (k, v) in &cont {
                params.push((k.clone(), v.clone()));
            }
            let pairs: Vec<(&str, String)> = params
                .iter()
                .map(|(k, v)| (k.as_str(), v.clone()))
                .collect();
            let url = self.wiki_api_php_url(&pairs);
            let data: CategoryMembersResponse = get_json(&self.http, &self.user_agent, &url)
                .await
                .map_err(OsrsError::from)?;
            for m in data.query.categorymembers {
                titles.insert(m.title);
            }
            match data.continue_ {
                None => return Ok(titles),
                Some(next) => cont = next,
            }
        }
    }

    /// Port of `loadMoneyMakers`: every money making guide on the wiki, with its profit
    /// (calculated by the wiki from current prices), requirements, and whether the wiki counts
    /// it as obsolete.
    pub async fn load_money_makers(&self) -> Result<std::sync::Arc<Vec<MoneyMaker>>, OsrsError> {
        self.money_makers_cache
            .get_or_try_init((), || async {
                let query = "bucket('money_making_guide').select('page_name','value','recurring','json').limit(5000).run()";
                let url = self.wiki_api_php_url(&[
                    ("action", "bucket".to_string()),
                    ("format", "json".to_string()),
                    ("query", query.to_string()),
                ]);
                let (data, obsolete): (BucketResponse, HashSet<String>) =
                    tokio::try_join!(
                        async { get_json(&self.http, &self.user_agent, &url).await.map_err(OsrsError::from) },
                        self.obsolete_guides(),
                    )?;

                let guides = data
                    .bucket
                    .into_iter()
                    .map(|row| {
                        let j: GuideJson = serde_json::from_str(&row.json)
                            .map_err(|e| OsrsError::Message(e.to_string()))?;
                        let profit = value_as_f64(&serde_json::Value::String(row.value.clone()))
                            .unwrap_or(0.0)
                            .round() as i64;
                        // The bucket API returns true as "" and leaves false out.
                        let recurring = row.recurring.is_some();
                        let has_inputs = ["input", "input_perhour", "input_perkill"]
                            .iter()
                            .any(|k| j.prices.get(*k).map(positive).unwrap_or(false))
                            || j.inputs.iter().any(|i| i.cost() > 0.0);
                        let run_minutes = if recurring {
                            j.time.as_ref().and_then(value_as_f64).filter(|n| *n > 0.0)
                        } else {
                            None
                        };
                        Ok(MoneyMaker {
                            page: row.page_name.clone(),
                            activity: plain(&j.activity),
                            category: j.category,
                            members: j.members,
                            intensity: j.intensity,
                            profit_per_hour: if recurring { None } else { Some(profit) },
                            recurring,
                            profit_per_run: if recurring { Some(profit) } else { None },
                            run_minutes,
                            recurrence: if recurring { j.recurrence } else { None },
                            obsolete: obsolete_reason(
                                &ObsoleteFlags {
                                    members: j.members,
                                    recurring,
                                    profit,
                                    has_inputs,
                                },
                                obsolete.contains(&row.page_name),
                            ),
                            skills: parse_skills(j.skill.as_deref()),
                            quests: parse_quests(j.quest.as_deref()),
                            other_requirements: j.other.as_deref().map(plain),
                        })
                    })
                    .collect::<Result<Vec<_>, OsrsError>>()?;
                Ok(std::sync::Arc::new(guides))
            })
            .await
    }
}

/// The base quest name of a requirement link: `"Rfd#Sir Amik Varze"` -> `"Rfd"`.
fn quest_name(name: &str) -> String {
    name.split('#').next().unwrap_or("").trim().to_lowercase()
}

/// A guide's requirements as one line, e.g. "Hunter 57, Magic 54 (optional), Children of the
/// sun", or `None` if it has none.
pub fn requirements_text(m: &MoneyMaker) -> Option<String> {
    let mut parts: Vec<String> = m
        .skills
        .iter()
        .map(|s| {
            format!(
                "{}{}{}",
                s.name,
                s.level.map(|l| format!(" {l}")).unwrap_or_default(),
                if s.optional { " (optional)" } else { "" }
            )
        })
        .collect();
    parts.extend(m.quests.iter().map(|q| {
        format!(
            "{}{}",
            q.name.split('#').next().unwrap_or("").trim(),
            if q.optional { " (optional)" } else { "" }
        )
    }));
    let parts = dedupe_ordered(parts);
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

/// The guide's required skill levels and quests the player doesn't have, as one line, or `None`
/// if they meet them all. The guides' quest field also links items and places, so only names in
/// the player's WikiSync quest list count as quests; without WikiSync data, any quest-like
/// requirement is reported as unknown rather than guessed.
pub fn missing_for(m: &MoneyMaker, player: &Player) -> Option<String> {
    let mut missing: Vec<String> = Vec::new();
    for s in &m.skills {
        let Some(level) = s.level else { continue };
        if s.optional {
            continue;
        }
        let have = if s.name == "Combat level" {
            Some(player.combat_level)
        } else {
            player.levels.get(&s.name).copied()
        };
        if let Some(have) = have
            && have < level
        {
            missing.push(format!("{} {level} (has {have})", s.name));
        }
    }

    let quests = player.quests.as_ref();
    let known: Option<HashSet<String>> = quests.map(|q| {
        q.completed
            .iter()
            .chain(q.in_progress.iter())
            .chain(q.not_started.iter())
            .map(|s| s.to_lowercase())
            .collect()
    });
    let done: Option<HashSet<String>> =
        quests.map(|q| q.completed.iter().map(|s| s.to_lowercase()).collect());

    for q in &m.quests {
        if q.optional {
            continue;
        }
        let name = quest_name(&q.name);
        let short = q.name.split('#').next().unwrap_or("").trim().to_string();
        match &known {
            None => missing.push(format!("{short} (quest progress unknown)")),
            Some(known) => {
                // Guides use the wiki's short names ("Desert Treasure II") where RuneLite has the
                // full one ("Desert Treasure II - The Fallen Empire").
                let subtitled = format!("{name} - ");
                let has = |set: &HashSet<String>| {
                    set.contains(&name) || set.iter().any(|q| q.starts_with(&subtitled))
                };
                if has(known) && !has(done.as_ref().unwrap()) {
                    missing.push(short);
                }
            }
        }
    }

    let missing = dedupe_ordered(missing);
    if missing.is_empty() {
        None
    } else {
        Some(missing.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_inputs_accept_numeric_strings() {
        let j: GuideJson = serde_json::from_str(
            r#"{"activity":"a","category":"c","members":true,"inputs":[
                {"name":"Amulet of glory","value":10912,"qty":"0.16666666666667"},
                {"name":"Zulrah's scales","value":"446","qty":"4.35"},
                {"name":"Nothing","value":"","qty":1}
            ]}"#,
        )
        .unwrap();
        let costs: Vec<f64> = j.inputs.iter().map(GuideInput::cost).collect();
        assert!((costs[0] - 10912.0 / 6.0).abs() < 0.01);
        assert!((costs[1] - 446.0 * 4.35).abs() < 0.01);
        assert_eq!(costs[2], 0.0);
    }

    #[test]
    fn plain_strips_skill_spans_tags_and_links() {
        let input = "<span class=\"scp\" data-skill=\"Hunter\" data-level=\"57\">57 Hunter</span> and [[Children of the Sun|the quest]]<br>\n* bullet";
        assert_eq!(plain(input), "Hunter 57 and the quest\nbullet");
    }

    #[test]
    fn parse_skills_marks_optional_from_trailing_text() {
        let line = r#"<span class="scp" data-skill="Magic" data-level="54">54</span> (optional)"#;
        let reqs = parse_skills(Some(line));
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].name, "Magic");
        assert_eq!(reqs[0].level, Some(54));
        assert!(reqs[0].optional);
    }

    #[test]
    fn parse_skills_parenthesised_number_after_badge_is_not_optional() {
        let line =
            r#"<span class="scp" data-skill="Hunter" data-level="44">44</span> (91 recommended)"#;
        let reqs = parse_skills(Some(line));
        assert_eq!(reqs[0].level, Some(44));
        assert!(!reqs[0].optional);
    }

    #[test]
    fn parse_skills_reads_levels_written_with_a_plus() {
        let line = r#"<span class="scp" data-skill="Hunter" data-level="80+">80+ </span>"#;
        let reqs = parse_skills(Some(line));
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].level, Some(80));
        assert!(!reqs[0].optional);
    }

    #[test]
    fn parse_quests_returns_empty_for_none() {
        assert_eq!(parse_quests(Some("None")), Vec::new());
    }

    #[test]
    fn parse_quests_extracts_links_and_optionality() {
        let reqs = parse_quests(Some(
            "[[Dragon Slayer I]]\n[[Recipe for Disaster|RFD]] (optional)",
        ));
        assert_eq!(reqs[0].name, "Dragon Slayer I");
        assert!(!reqs[0].optional);
        assert_eq!(reqs[1].name, "Recipe for Disaster");
        assert!(reqs[1].optional);
    }

    #[test]
    fn obsolete_reason_profit_thresholds() {
        let base = ObsoleteFlags {
            members: false,
            recurring: false,
            profit: 10_000,
            has_inputs: false,
        };
        assert_eq!(
            obsolete_reason(&base, false),
            Some("low profit: under the wiki's minimum of 15k/h".to_string())
        );
        let ok = ObsoleteFlags {
            members: false,
            recurring: false,
            profit: 20_000,
            has_inputs: false,
        };
        assert_eq!(obsolete_reason(&ok, false), None);
        let recurring_zero = ObsoleteFlags {
            members: false,
            recurring: true,
            profit: 0,
            has_inputs: false,
        };
        assert_eq!(
            obsolete_reason(&recurring_zero, false),
            Some("low profit: no profit per run".to_string())
        );
    }

    #[test]
    fn requirements_text_formats_and_dedupes() {
        let m = MoneyMaker {
            page: "p".into(),
            activity: "a".into(),
            category: "c".into(),
            members: false,
            intensity: None,
            profit_per_hour: Some(1),
            recurring: false,
            profit_per_run: None,
            run_minutes: None,
            recurrence: None,
            obsolete: None,
            skills: vec![
                Requirement {
                    name: "Hunter".into(),
                    level: Some(57),
                    optional: false,
                },
                Requirement {
                    name: "Magic".into(),
                    level: Some(54),
                    optional: true,
                },
            ],
            quests: vec![Requirement {
                name: "Children of the Sun".into(),
                level: None,
                optional: false,
            }],
            other_requirements: None,
        };
        assert_eq!(
            requirements_text(&m),
            Some("Hunter 57, Magic 54 (optional), Children of the Sun".to_string())
        );
    }

    #[test]
    fn missing_for_reports_low_levels_and_unknown_quest_progress() {
        let m = MoneyMaker {
            page: "p".into(),
            activity: "a".into(),
            category: "c".into(),
            members: false,
            intensity: None,
            profit_per_hour: Some(1),
            recurring: false,
            profit_per_run: None,
            run_minutes: None,
            recurrence: None,
            obsolete: None,
            skills: vec![Requirement {
                name: "Hunter".into(),
                level: Some(57),
                optional: false,
            }],
            quests: vec![Requirement {
                name: "Children of the Sun".into(),
                level: None,
                optional: false,
            }],
            other_requirements: None,
        };
        let mut levels = indexmap::IndexMap::new();
        levels.insert("Hunter".to_string(), 40);
        let player = Player {
            username: "x".into(),
            levels,
            combat_level: 3,
            total_level: 40,
            sources: crate::player::PlayerSources {
                hiscores: true,
                wikisync: false,
                wikisync_updated: None,
                quest_export: false,
                quest_export_updated: None,
                quests: None,
            },
            quests: None,
            diaries: None,
            activities: vec![],
        };
        assert_eq!(
            missing_for(&m, &player),
            Some("Hunter 57 (has 40), Children of the Sun (quest progress unknown)".to_string())
        );

        // A guide's short quest name matches RuneLite's subtitled one.
        let m = MoneyMaker {
            skills: vec![],
            quests: vec![Requirement {
                name: "Desert Treasure II".into(),
                level: None,
                optional: false,
            }],
            ..m
        };
        let mut player = Player {
            quests: Some(crate::player::QuestLists {
                completed: vec![],
                in_progress: vec![],
                not_started: vec!["Desert Treasure II - The Fallen Empire".into()],
            }),
            ..player
        };
        assert_eq!(
            missing_for(&m, &player),
            Some("Desert Treasure II".to_string())
        );
        player.quests.as_mut().unwrap().completed =
            player.quests.as_ref().unwrap().not_started.clone();
        assert_eq!(missing_for(&m, &player), None);
    }
}
