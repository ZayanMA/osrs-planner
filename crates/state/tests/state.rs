//! planner-state against a small wiki copy: older tracking files migrating, the plan <-> guide
//! sync both ways, group conditions, and a plan tracked as a group with stages.

use planner_osrs::OsrsContext;
use planner_osrs::player::{Player, PlayerSources, QuestLists};
use planner_state::quests::{self, GroupInput};
use planner_state::{StateContext, js, plans};
use planner_wiki::{PageRecord, WikiDbWriter};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

const USER: &str = "Some Player";

fn page(title: &str, path: &str, folder: &str) -> Value {
    json!({
        "title": title, "path": path, "folder": folder,
        "url": format!("https://oldschool.runescape.wiki/w/{}", title.replace(' ', "_")),
        "summary": "", "aliases": [], "revid": 1,
    })
}

fn guide_steps(quest: &str, n: usize) -> Value {
    let steps: Vec<Value> = (1..=n)
        .map(|i| json!({ "id": i.to_string(), "text": format!("Step {i} of {quest}."), "links": ["Bob"], "chat": [], "images": [], "details": [] }))
        .collect();
    json!({
        "quest": quest, "guide": format!("{quest}/Quick guide"),
        "url": format!("https://oldschool.runescape.wiki/w/{}/Quick_guide", quest.replace(' ', "_")),
        "stages": [{ "heading": "Start", "path": "Walkthrough > Start", "itemsRequired": ["3 planks"], "recommended": [], "itemLinks": [], "notes": [], "images": [], "pins": [], "steps": steps }],
    })
}

/// A wiki copy with two quests, each with a three-step quick guide, and an NPC on the map.
fn wiki(dir: &Path) {
    let wiki = dir.join("wiki");
    let mut pages = Vec::new();
    std::fs::create_dir_all(&wiki).unwrap();
    let mut writer = WikiDbWriter::create(&wiki).unwrap();
    for quest in ["Quest A", "Quest B"] {
        let folder = wiki.join("quests").join(quest);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("overview.md"),
            format!("# {quest}\n\nA quest.\n"),
        )
        .unwrap();
        std::fs::write(folder.join("guide.md"), format!("# {quest}/Quick guide\n")).unwrap();
        std::fs::write(folder.join("steps.json"), guide_steps(quest, 3).to_string()).unwrap();
        pages.push(page(
            quest,
            &format!("quests/{quest}/overview.md"),
            "quests",
        ));
        pages.push(page(
            &format!("{quest}/Quick guide"),
            &format!("quests/{quest}/guide.md"),
            "guides/quick-guides",
        ));
        for (title, folder) in [
            (quest.to_string(), "quests"),
            (format!("{quest}/Quick guide"), "guides/quick-guides"),
        ] {
            writer
                .write(&PageRecord {
                    title,
                    folder: folder.into(),
                    ..Default::default()
                })
                .unwrap();
        }
    }
    pages.push(page("Bob", "npcs/quest/Bob.md", "npcs/quest"));
    writer
        .write(&PageRecord {
            title: "Bob".into(),
            folder: "npcs/quest".into(),
            ..Default::default()
        })
        .unwrap();
    writer.commit().unwrap();
    writer.close().unwrap();
    std::fs::write(
        wiki.join("index.json"),
        json!({ "syncedAt": "2026-01-01T00:00:00.000Z", "pages": pages }).to_string(),
    )
    .unwrap();
    std::fs::write(
        wiki.join("places.json"),
        json!({ "Bob": { "x": 3200, "y": 3200, "plane": 0 } }).to_string(),
    )
    .unwrap();
}

fn context(dir: &Path) -> StateContext {
    let nowhere = "http://127.0.0.1:9".to_string();
    let config = planner_core::config::Config {
        settings_location: "backend/.env".into(),
        host: "127.0.0.1".into(),
        port: 0,
        data_dir: dir.to_path_buf(),
        runelite_dir: dir.join(".runelite"),
        user_agent: "test".into(),
        default_provider: "anthropic-api".into(),
        claude_code_model: "m".into(),
        anthropic_api_key: None,
        anthropic_model: "m".into(),
        ollama_url: nowhere.clone(),
        ollama_model: "m".into(),
        external_apis: planner_core::config::ExternalApis {
            hiscores_base_url: nowhere.clone(),
            wiki_sync_base_url: nowhere.clone(),
            prices_base_url: nowhere.clone(),
            wiki_base_url: nowhere,
        },
    };
    StateContext::new(dir, Arc::new(OsrsContext::new(&config)))
}

fn setup() -> (tempfile::TempDir, StateContext) {
    let dir = tempfile::tempdir().unwrap();
    wiki(dir.path());
    let ctx = context(dir.path());
    (dir, ctx)
}

fn player(attack: i64, completed: &[&str]) -> Player {
    Player {
        username: USER.into(),
        levels: HashMap::from([
            ("Attack".to_string(), attack),
            ("Hitpoints".to_string(), 10),
        ]),
        combat_level: 3,
        total_level: attack + 10,
        sources: PlayerSources {
            hiscores: true,
            wikisync: true,
            wikisync_updated: None,
            quest_export: false,
            quest_export_updated: None,
            quests: None,
        },
        quests: Some(QuestLists {
            completed: completed.iter().map(|s| s.to_string()).collect(),
            in_progress: Vec::new(),
            not_started: Vec::new(),
        }),
        diaries: None,
        activities: Vec::new(),
    }
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

async fn plan_with(ctx: &StateContext, steps: Value) -> plans::Plan {
    let steps = steps.as_array().unwrap().iter().map(zod_step).collect();
    let (plan, _) = plans::create_plan(
        ctx,
        plans::NewPlan {
            title: "Plan".into(),
            goal: "Goal".into(),
            steps,
            username: Some(USER.into()),
            chat_id: None,
        },
    )
    .await
    .unwrap();
    plan
}

fn zod_step(v: &Value) -> Value {
    planner_state::zod::parse(&plans::step_input_schema(), Some(v)).unwrap()
}

fn plan_step_done(ctx: &StateContext, id: &str, step: &str) -> Value {
    let plan = plans::get_plan(ctx, id).unwrap().unwrap();
    plans::steps(&plan)
        .iter()
        .find(|s| s["id"] == step)
        .unwrap()["done"]
        .clone()
}

#[tokio::test]
async fn an_older_file_with_one_active_quest_migrates() {
    let (dir, ctx) = setup();
    let file = quests::tracking_path(&ctx, USER);
    assert_eq!(
        file,
        dir.path().join("quest-tracking").join("some-player.json")
    );
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        r#"{"username":"Some Player","active":"Quest A","quests":{"Quest A":{"done":["1"],"startedAt":"2025-05-05T00:00:00.000Z","updatedAt":"2025-05-06T00:00:00.000Z"}}}"#,
    )
    .unwrap();

    let t = quests::get_tracking(&ctx, "some_player").unwrap();
    assert_eq!(t.tracked.len(), 1);
    assert_eq!(
        js::stringify(&Value::Object(t.tracked[0].clone())),
        r#"{"quest":"Quest A","addedAt":"2025-05-05T00:00:00.000Z"}"#
    );

    // The next change writes the file in the current shape.
    quests::track_quest(&ctx, USER, "Quest B", Default::default())
        .await
        .unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    let saved: Value = serde_json::from_str(&text).unwrap();
    assert!(saved.get("active").is_none());
    let keys: Vec<&String> = saved.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["username", "tracked", "groups", "quests"]);
    assert_eq!(saved["tracked"][0]["quest"], "Quest A");
    assert_eq!(saved["tracked"][1]["quest"], "Quest B");
    // JSON.stringify(t, null, 2), byte for byte.
    assert!(text.starts_with("{\n  \"username\": \"Some Player\",\n  \"tracked\": [\n    {\n      \"quest\": \"Quest A\",\n"));

    // An older file without an active quest has nothing tracked.
    let raw = json!({ "username": "x", "active": null, "quests": {} });
    assert!(quests::migrate_tracking(&raw).tracked.is_empty());
    // A newer file is kept as it is, chats included.
    let raw = json!({ "username": "x", "tracked": [], "groups": [], "quests": {}, "chats": { "quest:Quest A": "id" } });
    assert_eq!(
        js::stringify(&quests::migrate_tracking(&raw).to_value()),
        js::stringify(&raw)
    );
}

#[tokio::test]
async fn finishing_a_quest_in_the_guide_ticks_its_plan_step_and_back() {
    let (_dir, ctx) = setup();
    let plan = plan_with(&ctx, json!([{ "id": "qa", "text": "Do Quest A", "check": { "type": "quest", "quest": "quest a" } }])).await;
    let id = js::get_str(&plan, "id").unwrap().to_string();
    // The check's quest name was tidied to the wiki title.
    assert_eq!(plans::steps(&plan)[0]["check"]["quest"], "Quest A");

    quests::tick_steps(&ctx, USER, "Quest A", &ids(&["1", "2"]), true)
        .await
        .unwrap();
    assert_eq!(plan_step_done(&ctx, &id, "qa"), false);
    quests::tick_steps(&ctx, USER, "Quest A", &ids(&["3"]), true)
        .await
        .unwrap();
    assert_eq!(plan_step_done(&ctx, &id, "qa"), true);
    quests::tick_steps(&ctx, USER, "Quest A", &ids(&["2"]), false)
        .await
        .unwrap();
    assert_eq!(plan_step_done(&ctx, &id, "qa"), false);

    // Unknown steps are refused, and leave the file alone.
    let err = quests::tick_steps(&ctx, USER, "Quest A", &ids(&["9"]), true)
        .await
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "Quest A's guide has no step 9; its steps are 1 to 3."
    );
}

#[tokio::test]
async fn ticking_a_plan_step_finishes_the_quest_in_the_guide_and_back() {
    let (_dir, ctx) = setup();
    let mut plan = plan_with(&ctx, json!([{ "id": "qb", "text": "Do Quest B", "check": { "type": "quest", "quest": "Quest B" } }])).await;

    let before = plans::done_steps(&plan);
    plans::steps_mut(&mut plan)[0]["done"] = json!(true);
    plans::save_plan(&ctx, &plan).unwrap();
    quests::plan_steps_changed(&ctx, &plan, &before)
        .await
        .unwrap();
    let t = quests::get_tracking(&ctx, USER).unwrap();
    assert_eq!(
        t.done("Quest B"),
        HashSet::from(["1".to_string(), "2".to_string(), "3".to_string()])
    );
    // Ticking it started tracking it.
    assert!(t.tracked.iter().any(|q| q["quest"] == "Quest B"));

    let mut plan = plans::get_plan(&ctx, js::get_str(&plan, "id").unwrap())
        .unwrap()
        .unwrap();
    let before = plans::done_steps(&plan);
    plans::steps_mut(&mut plan)[0]["done"] = json!(false);
    plans::save_plan(&ctx, &plan).unwrap();
    quests::plan_steps_changed(&ctx, &plan, &before)
        .await
        .unwrap();
    // Only the last step is unticked, so the quest isn't finished.
    assert_eq!(
        quests::get_tracking(&ctx, USER).unwrap().done("Quest B"),
        HashSet::from(["1".to_string(), "2".to_string()])
    );
}

fn group<'a>(overview: &'a Value, name: &str) -> &'a Value {
    overview["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["name"] == name)
        .unwrap()
}

#[tokio::test]
async fn groups_wait_for_their_conditions() {
    let (_dir, ctx) = setup();
    let attack60 = json!({ "type": "skill", "skill": "Attack", "level": 60 });
    let unknown = json!({ "type": "diary", "area": "Varrock", "tier": "Hard" });
    quests::create_group(
        &ctx,
        USER,
        GroupInput {
            name: "Later".into(),
            conditions: Some(vec![attack60, unknown]),
            ..Default::default()
        },
        &ids(&["Quest A"]),
    )
    .await
    .unwrap();
    quests::create_group(
        &ctx,
        USER,
        GroupInput {
            name: "Sub".into(),
            parent: Some("later".into()),
            ..Default::default()
        },
        &ids(&["Quest B"]),
    )
    .await
    .unwrap();

    let low = Value::Object(
        quests::tracking_overview(&ctx, USER, Some(Some(player(52, &[]))))
            .await
            .unwrap(),
    );
    // The level is unmet (with the account's level in brackets); the diary can't be checked
    // without diary data, so it doesn't hold the group back.
    assert_eq!(group(&low, "Later")["state"], "waiting");
    assert_eq!(
        group(&low, "Later")["waitingFor"],
        json!(["60 Attack (52)"])
    );
    // A sub-group waits while its parent does.
    assert_eq!(group(&low, "Sub")["state"], "waiting");
    assert_eq!(group(&low, "Sub")["waitingFor"], json!([]));

    let high = Value::Object(
        quests::tracking_overview(&ctx, USER, Some(Some(player(70, &[]))))
            .await
            .unwrap(),
    );
    assert_eq!(group(&high, "Later")["state"], "open");
    assert_eq!(group(&high, "Sub")["state"], "open");

    // Every quest in it (sub-groups included) finished: done.
    let done = Value::Object(
        quests::tracking_overview(&ctx, USER, Some(Some(player(70, &["Quest A", "Quest B"]))))
            .await
            .unwrap(),
    );
    assert_eq!(group(&done, "Later")["state"], "done");

    // A sub-group of a sub-group is refused; groups go one level deep.
    let err = quests::create_group(
        &ctx,
        USER,
        GroupInput {
            name: "Deeper".into(),
            parent: Some("Sub".into()),
            ..Default::default()
        },
        &[],
    )
    .await
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        "\"Sub\" is already a sub-group; groups only go one level deep."
    );

    // The waiting group's quest comes after the open ones in quest_progress, with what it waits for.
    let progress = quests::quest_progress(
        &ctx,
        USER,
        quests::ProgressOptions {
            player: Some(Some(player(52, &[]))),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let first = &progress["quests"][0];
    assert_eq!(first["group"], "Later");
    assert_eq!(first["waitingFor"], json!(["60 Attack (52)"]));
    assert_eq!(
        first["current"],
        json!({ "id": "1", "text": "Step 1 of Quest A." })
    );
}

#[tokio::test]
async fn a_plan_becomes_a_group_with_a_stage_per_level() {
    let (_dir, ctx) = setup();
    let plan = plan_with(
        &ctx,
        json!([
            { "id": "qa", "text": "Do Quest A", "check": { "type": "quest", "quest": "Quest A" } },
            { "id": "att", "text": "Reach 60 Attack", "check": { "type": "skill", "skill": "attack", "level": 60 } },
            { "id": "qb", "text": "Do Quest B", "check": { "type": "quest", "quest": "Quest B" } },
        ]),
    )
    .await;
    let made = quests::group_from_plan(&ctx, USER, &plan, Some(Some(player(40, &[]))))
        .await
        .unwrap();
    assert_eq!(
        js::stringify(&json!(made.stages)),
        r#"[{"name":"First","conditions":[],"quests":["Quest A"]},{"name":"After 60 Attack","conditions":["60 Attack"],"quests":["Quest B"]}]"#
    );
    let t = quests::get_tracking(&ctx, USER).unwrap();
    assert_eq!(t.groups.len(), 3);
    let sub = t
        .groups
        .iter()
        .find(|g| g["name"] == "After 60 Attack")
        .unwrap();
    assert_eq!(
        sub["conditions"],
        json!([{ "type": "skill", "skill": "Attack", "level": 60 }])
    );
    let b = t.tracked.iter().find(|q| q["quest"] == "Quest B").unwrap();
    assert_eq!(b["group"], sub["id"]);
    assert_eq!(b["plan"]["step"], "qb");

    // Making it again replaces the earlier group; the account meeting the level leaves one stage.
    let made = quests::group_from_plan(&ctx, USER, &plan, Some(Some(player(70, &["Quest A"]))))
        .await
        .unwrap();
    assert_eq!(
        made.skipped,
        vec![json!({ "quest": "Quest A", "reason": "completed on the account" })]
    );
    assert_eq!(quests::get_tracking(&ctx, USER).unwrap().groups.len(), 1);
}

#[tokio::test]
async fn guides_sort_links_and_find_locations() {
    let (_dir, ctx) = setup();
    let guide = quests::quest_guide(
        &ctx,
        "quest a/quick guide",
        &HashSet::from(["2".to_string()]),
    )
    .unwrap()
    .unwrap();
    assert_eq!(guide["quest"], "Quest A");
    assert_eq!(guide["total"], 3);
    let step = &guide["stages"][0]["steps"][1];
    assert_eq!(step["done"], true);
    assert_eq!(step["npcs"], json!(["Bob"]));
    assert_eq!(
        step["location"],
        json!({ "title": "Bob", "x": 3200, "y": 3200, "plane": 0 })
    );
    assert_eq!(
        *quests::guide_titles(&ctx).unwrap(),
        vec!["Quest A".to_string(), "Quest B".to_string()]
    );
    assert!(
        quests::quest_guide(&ctx, "Nope", &HashSet::new())
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn tracking_changes_are_heard_by_anyone_on_the_same_file() {
    let (_dir, ctx) = setup();
    let mut rx = ctx.on_tracking_change("some_player");
    quests::track_quest(&ctx, USER, "Quest A", Default::default())
        .await
        .unwrap();
    rx.try_recv().unwrap();
    // A failed change saves nothing, so nobody hears about it.
    assert!(quests::move_quest(&ctx, USER, "Nope", 1).await.is_err());
    assert!(rx.try_recv().is_err());
}
