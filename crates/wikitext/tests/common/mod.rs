//! What backend/src/wiki/golden.ts's buildRecord does for one page, in Rust: the same calls, with
//! the same arguments, only where sync.ts/db.ts make them. Shared by the golden test and the
//! benchmark (examples/bench.rs).

#![allow(dead_code)]

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexSet;
use planner_wikitext::mirror::wiki_url;
use planner_wikitext::{self as w, ConvertOptions};
use serde_json::{Map, Value, json};

const QUEST_ORDER_PAGE: &str = "Optimal quest guide";

/// One page's outputs, or why it was skipped, as buildRecord records them.
pub struct Outputs {
    pub skipped: Option<String>,
    pub outputs: Option<Map<String, Value>>,
}

fn to_value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("serialisable")
}

pub fn build(title: &str, input: &Value) -> Outputs {
    let flag = |k: &str| input.get(k).and_then(Value::as_bool).unwrap_or(false);
    let wikitext = input.get("wikitext").and_then(Value::as_str);
    let has_pageid = input.get("pageid").is_some_and(|p| !p.is_null());
    let Some(content) = wikitext.filter(|_| !flag("missing") && !flag("redirect") && has_pageid) else {
        let reason = if flag("missing") {
            "missing"
        } else if flag("redirect") {
            "redirect"
        } else {
            "no revisions"
        };
        return Outputs { skipped: Some(reason.into()), outputs: None };
    };

    // new Set(categories.map(strip "Category:")): insertion order, for the header.
    let categories: IndexSet<String> = input["categories"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).map(|c| c.strip_prefix("Category:").unwrap_or(c).to_string()).collect())
        .unwrap_or_default();
    let category_set: HashSet<String> = categories.iter().cloned().collect();
    let guide = title.ends_with("/Quick guide");
    let opts = if guide { ConvertOptions { links: Some(true), images: Some(true) } } else { ConvertOptions::default() };
    let converted = w::convert_wikitext(content, Some(title), opts);
    let folder = w::classify(title, &category_set, converted.infobox_type.as_deref());
    let mut out = Map::new();
    out.insert("convertOptions".into(), to_value(&opts));
    out.insert("convertWikitext".into(), to_value(&converted));
    let Some(folder) = folder else {
        out.insert("classify".into(), Value::Null);
        return Outputs { skipped: Some("not classified (classify returned null)".into()), outputs: Some(out) };
    };

    let url = wiki_url(title);
    let mut header = vec![
        "---".to_string(),
        format!("title: {title}"),
        format!("url: {url}"),
        format!("categories: {}", categories.iter().cloned().collect::<Vec<_>>().join(", ")),
    ];
    if let Some(t) = converted.infobox_type.as_deref().filter(|t| !t.is_empty()) {
        header.push(format!("infobox: {t}"));
        for (k, v) in converted.infobox.entries() {
            header.push(format!("{k}: {}", w::js::Re::new(r"\s*\n\s*", "g").unwrap().replace_all(v, "; ")));
        }
    }
    header.push("---".into());
    let page_text = format!("{}\n\n# {title}\n\n{}\n", header.join("\n"), converted.markdown);

    out.insert("classify".into(), json!(folder));
    out.insert("pagePath".into(), json!(w::page_path(title, &folder)));
    out.insert("extractFacts".into(), to_value(&w::extract_facts(content)));
    let sections = w::sections_of(&page_text);
    out.insert("pageText".into(), json!(page_text));
    out.insert("sectionsOf".into(), to_value(&sections));
    out.insert("noticeSectionIndexes".into(), to_value(&w::notice_sections(&page_text, &sections).iter().map(|s| s.index).collect::<Vec<_>>()));
    out.insert("outOfDateSectionIndexes".into(), to_value(&w::out_of_date_sections(&page_text, &sections)));
    out.insert("ownText".into(), to_value(&sections.iter().map(|s| w::own_text(&page_text, s)).collect::<Vec<_>>()));

    if folder == "guides/training" {
        let skill = w::guide_skill(title);
        out.insert("guideSkill".into(), to_value(&skill));
        if skill.as_deref().is_some_and(|s| !s.is_empty()) {
            out.insert("trainingMethods".into(), to_value(&w::training_methods(&page_text)));
        }
    }
    if title == QUEST_ORDER_PAGE {
        out.insert("questOrder".into(), to_value(&w::quest_order(&page_text)));
    }
    if w::is_quick_guide(&folder) {
        out.insert("questSteps".into(), to_value(&w::quest_steps(content, title, &url)));
    }
    if w::is_quest_folder(&folder) {
        // questDetails returning undefined leaves the key out of the JSON.
        if let Some(d) = w::quest_details(content, title) {
            out.insert("questDetails".into(), to_value(&d));
        }
        out.insert("walkthroughSteps".into(), to_value(&w::walkthrough_steps(content, title, &url)));
    }
    Outputs { skipped: None, outputs: Some(out) }
}

/// The committed sample, or the dump in GOLDEN_DIR.
pub fn golden_dir() -> PathBuf {
    match std::env::var_os("GOLDEN_DIR") {
        Some(d) => PathBuf::from(d),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../backend/src/wiki/golden-sample"),
    }
}

/// Every record in a dump's shards, in order.
pub fn records(dir: &Path) -> Vec<Value> {
    let mut shards: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("pages-") && n.ends_with(".jsonl")))
        .collect();
    shards.sort();
    let mut out = Vec::new();
    for shard in shards {
        for line in fs::read_to_string(&shard).unwrap().lines().filter(|l| !l.is_empty()) {
            out.push(serde_json::from_str(line).unwrap_or_else(|e| panic!("{}: {e}", shard.display())));
        }
    }
    out
}
