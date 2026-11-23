//! What the old TS backend's `golden.ts` (`buildRecord`) did for one page, in Rust: the same
//! calls, with the same arguments, only where sync.ts/db.ts made them. Shared by the golden test
//! and the benchmark (examples/bench.rs). `golden.ts` itself was retired with the rest of the TS
//! backend (#95) — see `tests/golden-sample/` below, now a frozen, committed fixture.

#![allow(dead_code)]

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexSet;
use planner_wikitext::facts::PageFacts;
use planner_wikitext::mirror::wiki_url;
use planner_wikitext::sections::{QuestStep as OptimalQuestStep, TrainingMethod};
use planner_wikitext::{
    self as w, ConvertOptions, ConvertedPage, QuestDetails, QuestSteps, Section,
};
use serde_json::{Map, Value, json};

const QUEST_ORDER_PAGE: &str = "Optimal quest guide";

/// One page's results, as buildRecord records them: why it was skipped, and what each call returned.
pub struct Computed {
    pub skipped: Option<String>,
    pub convert_options: ConvertOptions,
    pub converted: Option<ConvertedPage>,
    pub classified: Option<Classified>,
}

/// The calls made on a page that classify gave a folder.
pub struct Classified {
    pub folder: String,
    pub page_path: String,
    pub facts: PageFacts,
    pub page_text: String,
    pub sections: Vec<Section>,
    pub notice: Vec<usize>,
    pub out_of_date: BTreeSet<usize>,
    pub own_text: Vec<String>,
    pub guide_skill: Option<Option<String>>,
    pub training_methods: Option<Vec<TrainingMethod>>,
    pub quest_order: Option<Vec<OptimalQuestStep>>,
    pub quest_steps: Option<QuestSteps>,
    pub quest_details: Option<Option<QuestDetails>>,
    pub walkthrough_steps: Option<Option<QuestSteps>>,
}

pub fn compute(title: &str, input: &Value) -> Computed {
    let flag = |k: &str| input.get(k).and_then(Value::as_bool).unwrap_or(false);
    let wikitext = input.get("wikitext").and_then(Value::as_str);
    let has_pageid = input.get("pageid").is_some_and(|p| !p.is_null());
    let skipped = |reason: &str| Computed {
        skipped: Some(reason.into()),
        convert_options: ConvertOptions::default(),
        converted: None,
        classified: None,
    };
    let Some(content) = wikitext.filter(|_| !flag("missing") && !flag("redirect") && has_pageid)
    else {
        return skipped(if flag("missing") {
            "missing"
        } else if flag("redirect") {
            "redirect"
        } else {
            "no revisions"
        });
    };

    // new Set(categories.map(strip "Category:")): insertion order, for the header.
    let categories: IndexSet<String> = input["categories"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|c| c.strip_prefix("Category:").unwrap_or(c).to_string())
                .collect()
        })
        .unwrap_or_default();
    let category_set: HashSet<String> = categories.iter().cloned().collect();
    let guide = title.ends_with("/Quick guide");
    let convert_options = if guide {
        ConvertOptions {
            links: Some(true),
            images: Some(true),
        }
    } else {
        ConvertOptions::default()
    };
    let converted = w::convert_wikitext(content, Some(title), convert_options);
    let Some(folder) = w::classify(title, &category_set, converted.infobox_type.as_deref()) else {
        return Computed {
            skipped: Some("not classified (classify returned null)".into()),
            convert_options,
            converted: Some(converted),
            classified: None,
        };
    };

    let url = wiki_url(title);
    let mut header = vec![
        "---".to_string(),
        format!("title: {title}"),
        format!("url: {url}"),
        format!(
            "categories: {}",
            categories.iter().cloned().collect::<Vec<_>>().join(", ")
        ),
    ];
    if let Some(t) = converted.infobox_type.as_deref().filter(|t| !t.is_empty()) {
        header.push(format!("infobox: {t}"));
        for (k, v) in converted.infobox.entries() {
            header.push(format!(
                "{k}: {}",
                planner_wikitext::re!(r"\s*\n\s*", "g").replace_all(v, "; ")
            ));
        }
    }
    header.push("---".into());
    let page_text = format!(
        "{}\n\n# {title}\n\n{}\n",
        header.join("\n"),
        converted.markdown
    );

    let sections = w::sections_of(&page_text);
    let training = folder == "guides/training";
    let guide_skill = training.then(|| w::guide_skill(title));
    let classified = Classified {
        page_path: w::page_path(title, &folder),
        facts: w::extract_facts(content),
        notice: w::notice_sections(&page_text, &sections)
            .iter()
            .map(|s| s.index)
            .collect(),
        out_of_date: w::out_of_date_sections(&page_text, &sections),
        own_text: sections
            .iter()
            .map(|s| w::own_text(&page_text, s).to_string())
            .collect(),
        training_methods: guide_skill
            .as_ref()
            .and_then(|s| s.as_ref())
            .filter(|s| !s.is_empty())
            .map(|_| w::training_methods(&page_text)),
        guide_skill,
        quest_order: (title == QUEST_ORDER_PAGE).then(|| w::quest_order(&page_text)),
        quest_steps: w::is_quick_guide(&folder).then(|| w::quest_steps(content, title, &url)),
        quest_details: w::is_quest_folder(&folder).then(|| w::quest_details(content, title)),
        walkthrough_steps: w::is_quest_folder(&folder)
            .then(|| w::walkthrough_steps(content, title, &url)),
        folder,
        sections,
        page_text,
    };
    Computed {
        skipped: None,
        convert_options,
        converted: Some(converted),
        classified: Some(classified),
    }
}

fn to_value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("serialisable")
}

/// The outputs as golden.ts writes them, keys in its order.
pub fn outputs(c: &Computed) -> Option<Map<String, Value>> {
    let converted = c.converted.as_ref()?;
    let mut out = Map::new();
    out.insert("convertOptions".into(), to_value(&c.convert_options));
    out.insert("convertWikitext".into(), to_value(converted));
    let Some(p) = &c.classified else {
        out.insert("classify".into(), Value::Null);
        return Some(out);
    };
    out.insert("classify".into(), json!(p.folder));
    out.insert("pagePath".into(), json!(p.page_path));
    out.insert("extractFacts".into(), to_value(&p.facts));
    out.insert("pageText".into(), json!(p.page_text));
    out.insert("sectionsOf".into(), to_value(&p.sections));
    out.insert("noticeSectionIndexes".into(), to_value(&p.notice));
    out.insert("outOfDateSectionIndexes".into(), to_value(&p.out_of_date));
    out.insert("ownText".into(), to_value(&p.own_text));
    if let Some(s) = &p.guide_skill {
        out.insert("guideSkill".into(), to_value(s));
    }
    if let Some(t) = &p.training_methods {
        out.insert("trainingMethods".into(), to_value(t));
    }
    if let Some(q) = &p.quest_order {
        out.insert("questOrder".into(), to_value(q));
    }
    if let Some(q) = &p.quest_steps {
        out.insert("questSteps".into(), to_value(q));
    }
    // questDetails returning undefined leaves the key out of the JSON; walkthroughSteps' null stays.
    if let Some(Some(d)) = &p.quest_details {
        out.insert("questDetails".into(), to_value(d));
    }
    if let Some(wt) = &p.walkthrough_steps {
        out.insert("walkthroughSteps".into(), to_value(wt));
    }
    Some(out)
}

/// The committed sample, or the dump in GOLDEN_DIR. A full dump can no longer be built with
/// `--fake` from this repo (that was `golden.ts`, retired with the TS backend in #95); the
/// committed sample is now a frozen fixture, like `crates/agent/tests/fixtures/ts_tools_dump.json`.
pub fn golden_dir() -> PathBuf {
    match std::env::var_os("GOLDEN_DIR") {
        Some(d) => PathBuf::from(d),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden-sample"),
    }
}

/// Every record in a dump's shards, in order.
pub fn records(dir: &Path) -> Vec<Value> {
    let mut shards: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("pages-") && n.ends_with(".jsonl"))
        })
        .collect();
    shards.sort();
    let mut out = Vec::new();
    for shard in shards {
        for line in fs::read_to_string(&shard)
            .unwrap()
            .lines()
            .filter(|l| !l.is_empty())
        {
            out.push(
                serde_json::from_str(line).unwrap_or_else(|e| panic!("{}: {e}", shard.display())),
            );
        }
    }
    out
}
