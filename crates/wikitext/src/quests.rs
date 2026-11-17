//! Structured requirements and rewards for one quest, parsed from its wiki page at sync time.
//! Port of the parser in backend/src/wiki/quests.ts (what facts.rs needs from it).

use indexmap::{IndexMap, IndexSet};

use crate::facts::link_targets;
use crate::js;
use crate::re;
use crate::wikitext::raw_template_params;

pub struct QuestInfo {
    /// Pages linked from the requirements, which include every prerequisite quest. The wiki nests
    /// prerequisites of prerequisites under the quest needing them, so depth is 1 for the quest's own
    /// requirements and 2 or more for inherited ones. Also holds non-quest links such as monsters or
    /// places, so filter against known quest titles before use.
    pub requires: Vec<(String, usize)>,
    /// Pages offered as an either/or rather than needed: in the requirements, the links after "or"
    /// ("[[Melee]] or [[Magic]]"), with depth as for requires; under "Required for completing", what
    /// can be done instead of this quest ("completion of [[Horror from the Deep]] may be used instead").
    pub alternatives: Vec<(String, Option<usize>)>,
    pub skills: Vec<SkillRequirement>,
    /// Quest points needed to start.
    pub quest_points: Option<f64>,
    /// Combat level listed as a requirement.
    pub combat: Option<f64>,
    /// Pages listed under "Required for completing": quests, diaries and other content needing this quest.
    pub required_for: Vec<String>,
    /// Quest points rewarded.
    pub qp: Option<f64>,
    pub difficulty: Option<String>,
    pub length: Option<String>,
}

pub struct SkillRequirement {
    pub skill: String,
    pub level: f64,
    pub boostable: Option<bool>,
}

fn plain(s: Option<&String>) -> Option<String> {
    let s = s?;
    let s = re!(r"\[\[(?:[^\]|]*\|)?([^\]]*)\]\]", "g").replace_all(s, "$1");
    let s = re!(r"\{\{[^}]*\}\}", "g").replace_all(&s, "");
    let s = js::trim(&s);
    (!s.is_empty()).then(|| s.to_string())
}

fn without_refs(s: &str) -> String {
    let s = re!(r"<ref[^>/]*\/>", "gi").replace_all(s, "");
    re!(r"<ref[^>]*>[\s\S]*?<\/ref>", "gi").replace_all(&s, "")
}

/// Blanks out links and bracketed asides, keeping offsets, so the words in them aren't read as the line's own.
/// (The TS pads with one space per UTF-16 unit, keeping UTF-16 offsets; this pads one per byte, keeping the
/// byte offsets the slices below use. Only the offsets matter: the padding itself is never read.)
fn mask(s: &str) -> String {
    re!(r"\[\[[^\]]*\]\]|\([^()]*\)", "g").replace_all_fn(s, |m| " ".repeat(m.m0().len()))
}

/// Splits one list line's links into the ones it needs and the ones it offers as alternatives: links
/// in a bracketed aside saying they can be used instead, and links after an "or" outside brackets.
fn split_alternatives(line: &str) -> (Vec<String>, Vec<String>) {
    let mut alternatives = Vec::new();
    let rest = re!(r"\(([^()]*)\)", "g").replace_all_fn(line, |m| {
        let inner = m.str(1);
        if !re!(r"\b(?:instead|alternatively)\b", "i").is_match(&mask(inner)) {
            return m.m0().to_string();
        }
        alternatives.extend(link_targets(inner));
        " ".repeat(m.m0().len())
    });
    match re!(r"\b(?:or|alternatively)\b", "i").search(&mask(&rest)) {
        None => (link_targets(&rest), alternatives),
        Some(or) => {
            let mut alts = link_targets(&rest[or..]);
            alts.extend(alternatives);
            (link_targets(&rest[..or]), alts)
        }
    }
}

/// `m.charAt(0).toUpperCase() + m.slice(1).toLowerCase()`.
fn capitalise(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.len_utf16() == 1 => {
            format!("{}{}", c.to_uppercase(), js::lower(chars.as_str()))
        }
        Some(c) => format!("{c}{}", js::lower(chars.as_str())),
        None => String::new(),
    }
}

/// Reads a quest page's {{Quest details}}, rewards and "Required for completing" section; None if it has no details.
pub fn parse_quest(wikitext: &str) -> Option<QuestInfo> {
    let details = raw_template_params(wikitext, "Quest details")?;

    let mut skills = Vec::new();
    let mut quest_points: Option<f64> = None;
    let mut combat: Option<f64> = None;
    let mut requires: IndexMap<String, usize> = IndexMap::new();
    let mut alternatives: IndexMap<String, Option<usize>> = IndexMap::new();
    // The list items above the current line: links nested under a linked item are its prerequisites, not this quest's own.
    let mut parents: Vec<(usize, bool)> = Vec::new();
    let requirements = without_refs(details.get("requirements").map_or("", String::as_str));
    for line in requirements.split('\n') {
        for m in re!(r"\{\{\s*scp\s*\|\s*([^|}]+?)\s*\|\s*([\d,]+)", "gi").match_all(line) {
            let skill = capitalise(m.str(1));
            let level = js::number(&m.str(2).replace(',', ""));
            if re!(r"^quests?$", "i").is_match(&skill) {
                quest_points = Some(level);
            } else if skill == "Combat" {
                combat = Some(level);
            } else {
                let boost = re!(r"\{\{\s*boostable\s*\|\s*(yes|no)", "i")
                    .exec(line)
                    .map(|b| b.str(1).to_string())
                    .or_else(|| {
                        re!(r"\[\[boostable\]\]", "i")
                            .is_match(line)
                            .then(|| "yes".to_string())
                    });
                skills.push(SkillRequirement {
                    skill,
                    level,
                    boostable: boost.map(|b| js::lower(&b) == "yes"),
                });
            }
        }
        // "250 [[quest points]]" without the SCP template.
        if let Some(qp) = re!(r"([\d,]+)\s*\[\[quest points?(?:\|[^\]]*)?\]\]", "i").exec(line)
            && quest_points.is_none()
        {
            quest_points = Some(js::number(&qp.str(1).replace(',', "")));
        }

        let indent = re!(r"^\s*([*#:]*)").exec(line).unwrap().str(1).len();
        while parents.last().is_some_and(|p| p.0 >= indent) {
            parents.pop();
        }
        let depth = 1 + parents.iter().filter(|p| p.1).count();
        let (needed, or) = split_alternatives(line);
        // A quest listed both directly and under another one is a direct requirement.
        for t in &needed {
            let d = requires.get(t).copied().unwrap_or(depth).min(depth);
            requires.insert(t.clone(), d);
        }
        for t in or {
            let d = alternatives
                .get(&t)
                .copied()
                .flatten()
                .unwrap_or(depth)
                .min(depth);
            alternatives.insert(t, Some(d));
        }
        parents.push((indent, !needed.is_empty()));
    }

    let section = re!(
        r"==\s*Required for completing\s*==([\s\S]*?)(?=\n==[^=]|$)",
        "i"
    )
    .exec(wikitext);
    let section = without_refs(section.as_ref().map_or("", |m| m.str(1)));
    let mut required_for: IndexSet<String> = IndexSet::new();
    for line in section.split('\n') {
        let (needed, or) = split_alternatives(line);
        required_for.extend(needed);
        for t in or {
            alternatives.entry(t).or_insert(None);
        }
    }
    let rewards = raw_template_params(wikitext, "Quest rewards");
    let qp = rewards
        .as_ref()
        .and_then(|r| r.get("qp"))
        .filter(|q| !q.is_empty())
        .map(|q| js::number(q));

    Some(QuestInfo {
        requires: requires.iter().map(|(t, d)| (t.clone(), *d)).collect(),
        // Something both needed and offered as an alternative elsewhere on the page is needed.
        alternatives: alternatives
            .into_iter()
            .filter(|(t, _)| !requires.contains_key(t) && !required_for.contains(t))
            .collect(),
        skills,
        quest_points,
        combat,
        required_for: required_for.into_iter().collect(),
        qp: qp.filter(|q| !q.is_nan()),
        difficulty: plain(details.get("difficulty")),
        length: plain(details.get("length")),
    })
}
