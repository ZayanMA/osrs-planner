//! Turns what the parsers (`planner-wikitext`) read from a page into the rows `WikiDbWriter`
//! writes: the part of `WikiDbWriter.write()` in `backend/src/wiki/db.ts` that reads the page's
//! markdown (its sections, out-of-date notices, training methods and the optimal quest order).

use planner_wikitext::facts as wt_facts;
use planner_wikitext::sections::{
    guide_skill, notice_sections, out_of_date_sections, own_text, quest_order, sections_of,
    training_methods,
};
use planner_wikitext::wikitext as wt;

use super::mirror::IndexEntry;
use crate::types::{
    DropFact, FieldRow, LinkFact, LinkKind, PageFacts, PageRecord, Place, QuestOrderRow,
    RequirementFact, RequirementKind, SectionRow, SimpleField, TrainingMethodRow,
};

/// The page quest_order is read from.
const QUEST_GUIDE: &str = "Optimal quest guide";

fn link_kind(kind: wt_facts::LinkKind) -> LinkKind {
    match kind {
        wt_facts::LinkKind::Requires => LinkKind::Requires,
        wt_facts::LinkKind::RequiredFor => LinkKind::RequiredFor,
        wt_facts::LinkKind::Alternative => LinkKind::Alternative,
        wt_facts::LinkKind::Location => LinkKind::Location,
        wt_facts::LinkKind::Mentions => LinkKind::Mentions,
    }
}

fn requirement_kind(kind: wt_facts::RequirementType) -> RequirementKind {
    match kind {
        wt_facts::RequirementType::Skill => RequirementKind::Skill,
        wt_facts::RequirementType::QuestPoints => RequirementKind::QuestPoints,
        wt_facts::RequirementType::Combat => RequirementKind::Combat,
    }
}

pub fn page_facts(facts: &wt_facts::PageFacts) -> PageFacts {
    PageFacts {
        links: facts
            .links
            .iter()
            .map(|l| LinkFact {
                target: l.target.clone(),
                kind: link_kind(l.kind),
                depth: l.depth.map(|d| d as i64),
            })
            .collect(),
        drops: facts
            .drops
            .iter()
            .map(|d| DropFact {
                version: d.version.clone(),
                item: d.item.clone(),
                quantity: d.quantity.clone(),
                rarity: d.rarity.clone(),
                rate: d.rate.map(|r| r.0),
            })
            .collect(),
        requirements: facts
            .requirements
            .iter()
            .map(|r| RequirementFact {
                kind: requirement_kind(r.kind),
                name: r.name.clone(),
                level: r.level.0,
                boostable: r.boostable,
            })
            .collect(),
        fields: facts
            .fields
            .iter()
            .map(|f| SimpleField {
                field: f.field.clone(),
                value: f.value.clone(),
            })
            .collect(),
    }
}

/// Everything `WikiDbWriter::write` stores for one page: its index entry, infobox fields, facts,
/// map points, and the rows read from its markdown file (`text`, header included).
pub fn page_record(
    entry: &IndexEntry,
    fields: &[wt::FieldRow],
    facts: &wt_facts::PageFacts,
    text: &str,
    places: &[wt::Place],
) -> PageRecord {
    let sections = sections_of(text);
    let notices = notice_sections(text, &sections);
    let stale = out_of_date_sections(text, &sections);
    let out_of_date = if notices.iter().any(|s| s.index == 0) {
        Some("whole page".to_string())
    } else {
        let paths: Vec<&str> = notices.iter().map(|s| s.path.as_str()).collect();
        Some(paths.join("; ")).filter(|p| !p.is_empty())
    };
    let section_rows = sections
        .iter()
        .filter_map(|s| {
            let own = own_text(text, s);
            // Headings with nothing under them but subsections would only add noise to full-text results.
            (!own.is_empty()).then(|| SectionRow {
                idx: s.index as i64,
                heading: Some(s.heading.clone()),
                path: s.path.clone(),
                level: s.level as i64,
                text: own.to_string(),
                out_of_date: stale.contains(&s.index),
            })
        })
        .collect();
    let training_skill = if entry.folder == "guides/training" {
        guide_skill(&entry.title)
    } else {
        None
    };
    let methods = if training_skill.is_some() {
        training_methods(text)
            .into_iter()
            .map(|m| TrainingMethodRow {
                section: m.section,
                method: m.method,
                levels: m.levels,
                min_level: m.min_level.0,
                max_level: m.max_level.map(|n| n.0),
                xp_per_hour: m.xp_per_hour,
                xp_rate: m.xp_rate.map(|n| n.0),
                details: m.details,
                out_of_date: m.out_of_date,
            })
            .collect()
    } else {
        Vec::new()
    };
    let order = if entry.title == QUEST_GUIDE {
        quest_order(text)
            .into_iter()
            .map(|q| QuestOrderRow {
                position: q.position as i64,
                quest: q.quest,
                quest_points: q.quest_points.map(|n| n.0),
                notes: q.notes,
                location: q.location,
            })
            .collect()
    } else {
        Vec::new()
    };
    PageRecord {
        title: entry.title.clone(),
        folder: entry.folder.clone(),
        url: entry.url.clone(),
        summary: entry.summary.clone(),
        infobox: entry.infobox.clone(),
        aliases: entry.aliases.clone(),
        categories: entry.categories.clone().unwrap_or_default(),
        out_of_date,
        fields: fields
            .iter()
            .map(|f| FieldRow {
                field: f.field.clone(),
                version: f.version.clone(),
                value: f.value.clone(),
            })
            .collect(),
        facts: page_facts(facts),
        sections: section_rows,
        training_skill,
        training_methods: methods,
        quest_order: order,
        places: places
            .iter()
            .map(|p| Place {
                x: p.x.0,
                y: p.y.0,
                plane: p.plane.0,
                map_id: p.map_id.map(|n| n.0),
                version: p.version.clone(),
            })
            .collect(),
    }
}
