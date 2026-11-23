//! The relationships on a page, read from its raw wikitext at sync time for the wiki database:
//! which pages it links to and why, what it drops, and what it requires.
//! Port of backend/src/wiki/facts.ts.

use std::collections::HashSet;

use serde::Serialize;

use crate::js::{self, JsNumber};
use crate::quests::parse_quest;
use crate::re;
use crate::wikitext::raw_template_params;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    Requires,
    RequiredFor,
    Alternative,
    Location,
    Mentions,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Link {
    pub target: String,
    pub kind: LinkKind,
    /// For links from a quest's requirements, 1 for its own and 2 or more for inherited ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Drop {
    /// `version: version ?? heading` is always present in the TS object, so undefined drops the key
    /// in JSON; None is skipped the same way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub item: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rarity: Option<String>,
    /// Present (possibly undefined, so absent in JSON) whenever rarity is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate: Option<JsNumber>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RequirementType {
    Skill,
    QuestPoints,
    Combat,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Requirement {
    #[serde(rename = "type")]
    pub kind: RequirementType,
    pub name: String,
    pub level: JsNumber,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boostable: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Field {
    pub field: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PageFacts {
    pub links: Vec<Link>,
    pub drops: Vec<Drop>,
    pub requirements: Vec<Requirement>,
    /// Fields that aren't in the infobox, e.g. a quest's quest point reward, difficulty and length.
    pub fields: Vec<Field>,
}

/// Link targets in raw wikitext, as page titles: no anchors, files or categories.
pub fn link_targets(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for m in re!(r"\[\[([^\]|#]+)(?:#[^\]|]*)?(?:\|[^\]]*)?\]\]", "g").match_all(text) {
        let target = js::trim(m.str(1)).replace('_', " ");
        let target = target.strip_prefix(':').unwrap_or(&target);
        if !target.is_empty()
            && !re!(r"^(file|image|category|media|[a-z]{2,3}):", "i").is_match(target)
        {
            out.push(js::upper_first(target));
        }
    }
    out
}

/// "1/512" -> 0.00195, "Always" -> 1, "2/150" -> 0.0133; None when it isn't a plain rate.
fn rate_of(rarity: &str) -> Option<f64> {
    if re!(r"^always$", "i").is_match(js::trim(rarity)) {
        return Some(1.0);
    }
    let m = re!(r"([\d,.]+)\s*\/\s*([\d,.]+)").exec(rarity)?;
    // Number(), not parseFloat: "1.2.3" is NaN, and NaN / x isn't finite, so no rate.
    let rate = js::number(&m.str(1).replace(',', "")) / js::number(&m.str(2).replace(',', ""));
    rate.is_finite().then_some(rate)
}

pub fn extract_facts(wikitext: &str) -> PageFacts {
    let text = re!(r"<!--[\s\S]*?-->", "g").replace_all(wikitext, "");
    let mut links = Vec::new();
    let mut typed: HashSet<String> = HashSet::new();
    let mut add = |links: &mut Vec<Link>, targets: Vec<(String, Option<usize>)>, kind: LinkKind| {
        for (target, depth) in targets {
            if !typed.insert(target.clone()) {
                continue;
            }
            links.push(Link {
                target,
                kind,
                depth,
            });
        }
    };

    let mut requirements = Vec::new();
    let mut fields = Vec::new();
    if let Some(quest) = parse_quest(&text) {
        add(
            &mut links,
            quest
                .requires
                .iter()
                .map(|(t, d)| (t.clone(), Some(*d)))
                .collect(),
            LinkKind::Requires,
        );
        add(
            &mut links,
            quest
                .required_for
                .iter()
                .map(|t| (t.clone(), None))
                .collect(),
            LinkKind::RequiredFor,
        );
        add(
            &mut links,
            quest.alternatives.clone(),
            LinkKind::Alternative,
        );
        for s in &quest.skills {
            requirements.push(Requirement {
                kind: RequirementType::Skill,
                name: s.skill.clone(),
                level: JsNumber(s.level),
                boostable: s.boostable,
            });
        }
        // `if (quest.questPoints)`: 0 and NaN are falsy.
        let truthy = |v: Option<f64>| v.filter(|v| *v != 0.0 && !v.is_nan());
        if let Some(qp) = truthy(quest.quest_points) {
            requirements.push(Requirement {
                kind: RequirementType::QuestPoints,
                name: "Quest points".into(),
                level: JsNumber(qp),
                boostable: None,
            });
        }
        if let Some(c) = truthy(quest.combat) {
            requirements.push(Requirement {
                kind: RequirementType::Combat,
                name: "Combat".into(),
                level: JsNumber(c),
                boostable: None,
            });
        }
        if let Some(qp) = quest.qp {
            fields.push(Field {
                field: "quest points reward".into(),
                value: js::number_to_string(qp),
            });
        }
        if let Some(d) = &quest.difficulty {
            fields.push(Field {
                field: "difficulty".into(),
                value: d.clone(),
            });
        }
        if let Some(l) = &quest.length {
            fields.push(Field {
                field: "length".into(),
                value: l.clone(),
            });
        }
    }

    // Where an NPC, monster or shop is, from its infobox.
    if let Some(b) = re!(r"\{\{\s*infobox\s+([^|\n}]+)", "i").exec(&text)
        && let Some(params) = raw_template_params(&text, &format!("infobox {}", js::trim(b.str(1))))
        && let Some(location) = params.get("location").filter(|l| !l.is_empty())
    {
        add(
            &mut links,
            link_targets(location)
                .into_iter()
                .map(|t| (t, None))
                .collect(),
            LinkKind::Location,
        );
    }

    // Drop tables: {{DropsLine}} rows, labelled with the version (section heading or dropversion) they're under.
    let mut drops = Vec::new();
    let mut heading: Option<String> = None;
    let mut version: Option<String> = None;
    for line in text.split('\n') {
        // Only a line starting "==" can be a heading; checking first skips the slow backreference regex.
        if let Some(h) = line
            .starts_with("==")
            .then(|| re!(r"^(={2,6})\s*(.+?)\s*\1\s*$").exec(line))
            .flatten()
        {
            heading = Some(re!(r"\[\[(?:[^\]|]*\|)?([^\]]*)\]\]", "g").replace_all(h.str(2), "$1"));
            version = None;
            continue;
        }
        // Cheap pre-checks for the two templates: rawTemplateParams finds nothing on a line without "{{".
        if !line.contains("{{") {
            continue;
        }
        if let Some(head) = raw_template_params(line, "DropsTableHead")
            && let Some(v) = head.get("dropversion").filter(|v| !v.is_empty())
        {
            version = Some(v.clone());
        }
        if !re!(r"\{\{\s*dropsline\b", "i").is_match(line) {
            continue;
        }
        let Some(p) = raw_template_params(line, "DropsLine") else {
            continue;
        };
        let Some(name) = p.get("name").filter(|n| !n.is_empty()) else {
            continue;
        };
        let rarity = p
            .get("rarity")
            .map(|r| js::trim(&re!(r"\{\{[^}]*\}\}", "g").replace_all(r, "")).to_string());
        let rarity = rarity.filter(|r| !r.is_empty());
        drops.push(Drop {
            version: version.clone().or_else(|| heading.clone()),
            item: name.clone(),
            quantity: p.get("quantity").filter(|q| !q.is_empty()).cloned(),
            rate: rarity.as_deref().and_then(rate_of).map(JsNumber),
            rarity,
        });
    }

    add(
        &mut links,
        link_targets(&text).into_iter().map(|t| (t, None)).collect(),
        LinkKind::Mentions,
    );
    PageFacts {
        links,
        drops,
        requirements,
        fields,
    }
}
