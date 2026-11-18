//! Behaviour tests for the 7 tools `planner-state` made possible (#87): `quest_progress`,
//! `quest_steps`, `track_quest`, `create_plan`, `list_plans`, `get_plan`, `update_plan`. Unlike
//! `tools_parity.rs` (which only checks the tool definitions sent to the model), these actually
//! run tools against a small wiki copy and a real `StateContext`, the way the cross-language
//! parity harness `#86`'s brief calls for would — this crate's own stand-in for it, since the
//! full `parity/` TS+Rust harness (mock server, shared fixture builder) wasn't built in the time
//! available; see this agent's final report for what's left there.

use std::path::Path;
use std::sync::Arc;

use planner_agent::tool_api::ToolRunner;
use planner_agent::tools::{ToolContext, ToolRegistry};
use planner_core::config::{Config, ExternalApis};
use planner_osrs::OsrsContext;
use planner_wiki::{LocalWiki, PageRecord, WikiDbWriter};
use serde_json::{Value, json};

fn page(title: &str, path: &str, folder: &str) -> Value {
    json!({
        "title": title, "path": path, "folder": folder,
        "url": format!("https://oldschool.runescape.wiki/w/{}", title.replace(' ', "_")),
        "summary": "", "aliases": [], "revid": 1,
    })
}

fn guide_steps(quest: &str, n: usize) -> Value {
    let steps: Vec<Value> = (1..=n)
        .map(|i| json!({ "id": i.to_string(), "text": format!("Step {i} of {quest}.") }))
        .collect();
    json!({
        "quest": quest, "guide": format!("{quest}/Quick guide"),
        "url": format!("https://oldschool.runescape.wiki/w/{}/Quick_guide", quest.replace(' ', "_")),
        "stages": [{ "heading": "Start", "path": "Walkthrough > Start", "steps": steps }],
    })
}

/// A wiki copy with one quest ("Quest A") and a 3-step quick guide.
fn wiki(dir: &Path) {
    let wiki = dir.join("wiki");
    std::fs::create_dir_all(&wiki).unwrap();
    let mut writer = WikiDbWriter::create(&wiki).unwrap();
    let mut pages = Vec::new();
    let folder = wiki.join("quests").join("Quest A");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("overview.md"), "# Quest A\n\nA quest.\n").unwrap();
    std::fs::write(folder.join("guide.md"), "# Quest A/Quick guide\n").unwrap();
    std::fs::write(
        folder.join("steps.json"),
        guide_steps("Quest A", 3).to_string(),
    )
    .unwrap();
    pages.push(page("Quest A", "quests/Quest A/overview.md", "quests"));
    pages.push(page(
        "Quest A/Quick guide",
        "quests/Quest A/guide.md",
        "guides/quick-guides",
    ));
    for (title, folder) in [
        ("Quest A".to_string(), "quests"),
        ("Quest A/Quick guide".to_string(), "guides/quick-guides"),
    ] {
        writer
            .write(&PageRecord {
                title,
                folder: folder.into(),
                ..Default::default()
            })
            .unwrap();
    }
    writer.commit().unwrap();
    writer.close().unwrap();
    std::fs::write(
        wiki.join("index.json"),
        json!({ "syncedAt": "2026-01-01T00:00:00.000Z", "pages": pages }).to_string(),
    )
    .unwrap();
}

fn test_config(dir: &Path) -> Config {
    let nowhere = "http://127.0.0.1:9".to_string();
    Config {
        external_apis: ExternalApis {
            hiscores_base_url: nowhere.clone(),
            wiki_sync_base_url: nowhere.clone(),
            prices_base_url: nowhere.clone(),
            wiki_base_url: nowhere,
        },
        ..Config::for_tests(dir)
    }
}

fn registry(dir: &Path, context: ToolContext) -> ToolRegistry {
    let cfg = test_config(dir);
    let osrs = Arc::new(OsrsContext::new(&cfg));
    let wiki_dir = dir.join("wiki");
    let local_wiki = Arc::new(LocalWiki::new(&wiki_dir, planner_wiki::db_path(&wiki_dir)));
    let state = Arc::new(planner_state::StateContext::new(dir, osrs.clone()));
    ToolRegistry::new(
        osrs,
        local_wiki,
        planner_wiki::db_path(&wiki_dir),
        cfg.external_apis.hiscores_base_url.clone(),
        cfg.external_apis.wiki_base_url.clone(),
        state,
        context,
    )
    .unwrap()
}

#[tokio::test]
async fn quest_progress_with_no_username_is_an_error_not_a_panic() {
    let dir = tempfile::tempdir().unwrap();
    wiki(dir.path());
    let reg = registry(dir.path(), ToolContext::default());
    let result = reg.run("quest_progress", json!({})).await;
    assert!(result.ok);
    let out: Value = serde_json::from_str(&result.output).unwrap();
    assert_eq!(out["error"], "No username: ask the player for their RSN.");
}

#[tokio::test]
async fn track_quest_then_quest_progress_and_quest_steps_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    wiki(dir.path());
    let reg = registry(
        dir.path(),
        ToolContext {
            username: Some("Zezima".into()),
            ..Default::default()
        },
    );

    // Starts tracking "Quest A" and ticks its first step.
    let tracked = reg
        .run("track_quest", json!({"quest": "Quest A", "done": ["1"]}))
        .await;
    assert!(tracked.ok, "{}", tracked.output);
    let tracked_out: Value = serde_json::from_str(&tracked.output).unwrap();
    assert_eq!(tracked_out["quests"][0]["quest"], "Quest A");
    assert_eq!(tracked_out["quests"][0]["done"], 1);
    assert_eq!(tracked.step.label, "Ticked steps in Quest A for Zezima");

    // quest_progress now shows it tracked, with step 2 current.
    let progress = reg.run("quest_progress", json!({})).await;
    assert!(progress.ok);
    let progress_out: Value = serde_json::from_str(&progress.output).unwrap();
    assert_eq!(progress_out["quests"][0]["current"]["id"], "2");

    // quest_steps shows the done flag from tracking.
    let steps = reg
        .run(
            "quest_steps",
            json!({"quest": "Quest A", "username": "Zezima"}),
        )
        .await;
    assert!(steps.ok, "{}", steps.output);
    let steps_out: Value = serde_json::from_str(&steps.output).unwrap();
    assert_eq!(steps_out["done"], 1);
    assert_eq!(steps_out["total"], 3);

    // untrack: true stops tracking, keeping the ticks (quest_progress no longer lists it).
    let untracked = reg
        .run("track_quest", json!({"quest": "Quest A", "untrack": true}))
        .await;
    assert!(untracked.ok, "{}", untracked.output);
    let untracked_out: Value = serde_json::from_str(&untracked.output).unwrap();
    assert_eq!(untracked_out["untracked"], "Quest A");
    assert_eq!(untracked_out["quests"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn create_plan_then_get_plan_then_update_plan_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    wiki(dir.path());
    let reg = registry(dir.path(), ToolContext::default());

    let created = reg
        .run(
            "create_plan",
            json!({
                "title": "Get stronger",
                "goal": "Train combat",
                "steps": [
                    {"id": "s1", "text": "Reach 60 Attack", "check": {"type": "skill", "skill": "Attack", "level": 60}},
                    {"id": "s2", "text": "Buy a whip", "dependsOn": ["s1"]},
                ],
            }),
        )
        .await;
    assert!(created.ok, "{}", created.output);
    let created_out: Value = serde_json::from_str(&created.output).unwrap();
    let id = created_out["id"].as_str().unwrap().to_string();
    assert_eq!(created_out["steps"][0]["status"], "todo");
    assert_eq!(created_out["steps"][1]["status"], "blocked");
    assert_eq!(created.step.plan.as_ref().unwrap().title, "Get stronger");

    // list_plans sees it.
    let listed = reg.run("list_plans", json!({})).await;
    assert!(listed.ok);
    let listed_out: Value = serde_json::from_str(&listed.output).unwrap();
    assert_eq!(listed_out[0]["id"], id);

    // get_plan reads it back the same way.
    let got = reg.run("get_plan", json!({"id": id})).await;
    assert!(got.ok, "{}", got.output);
    let got_out: Value = serde_json::from_str(&got.output).unwrap();
    assert_eq!(
        got_out, created_out,
        "get_plan should match create_plan's view"
    );

    // update_plan ticks s1 by hand, unblocking s2.
    let updated = reg
        .run(
            "update_plan",
            json!({"id": id, "edit": [{"id": "s1", "done": true}]}),
        )
        .await;
    assert!(updated.ok, "{}", updated.output);
    let updated_out: Value = serde_json::from_str(&updated.output).unwrap();
    assert_eq!(updated_out["steps"][0]["status"], "done");
    assert_eq!(updated_out["steps"][1]["status"], "todo");

    // A missing plan id is an error, not a panic.
    let missing = reg
        .run(
            "get_plan",
            json!({"id": "00000000-0000-0000-0000-000000000000"}),
        )
        .await;
    assert!(missing.ok);
    let missing_out: Value = serde_json::from_str(&missing.output).unwrap();
    assert!(
        missing_out["error"]
            .as_str()
            .unwrap()
            .starts_with("No plan with id")
    );
}

#[tokio::test]
async fn create_plan_in_free_to_play_mode_blocks_a_members_skill_step() {
    let dir = tempfile::tempdir().unwrap();
    wiki(dir.path());
    let reg = registry(
        dir.path(),
        ToolContext {
            free_to_play: true,
            ..Default::default()
        },
    );
    let result = reg
        .run(
            "create_plan",
            json!({
                "title": "Train Agility",
                "goal": "Get 50 Agility",
                "steps": [{"text": "Reach 50 Agility", "check": {"type": "skill", "skill": "Agility", "level": 50}}],
            }),
        )
        .await;
    assert!(result.ok);
    let out: Value = serde_json::from_str(&result.output).unwrap();
    assert!(
        out["error"]
            .as_str()
            .unwrap()
            .contains("Agility is a members-only skill")
    );
    assert_eq!(result.step.detail.as_deref(), Some("Needs members content"));
}
