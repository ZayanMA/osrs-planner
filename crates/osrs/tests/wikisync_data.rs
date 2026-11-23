//! Loading an account from WikiSync data that isn't as tidy as its shape suggests (#98), and from
//! whichever of the Hiscores and WikiSync answers when the other is down.
//!
//! `fixtures/wikisync-null-diary-tiers.json` is a real WikiSync response (trimmed to the fields
//! the planner reads) whose Western Provinces diary tiers have `"complete": null`. Before #98 that
//! failed the whole account with "invalid type: null, expected a boolean".

use planner_core::config::{Config, ExternalApis};
use planner_osrs::OsrsContext;
use serde_json::{Value, json};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

const NULL_DIARY_TIERS: &str = include_str!("fixtures/wikisync-null-diary-tiers.json");

fn hiscores(name: &str) -> Value {
    json!({
        "name": name,
        "skills": [
            {"id": 0, "name": "Overall", "rank": 1, "level": 1000, "xp": 1},
            {"id": 1, "name": "Attack", "rank": 1, "level": 60, "xp": 1},
            {"id": 4, "name": "Hitpoints", "rank": 1, "level": 55, "xp": 1}
        ],
        "activities": []
    })
}

/// A context pointed at `server` for both services, with no Quest State Exporter file.
fn context(server: &MockServer, runelite: &tempfile::TempDir) -> OsrsContext {
    let base = server.uri();
    let config = Config {
        runelite_dir: runelite.path().to_path_buf(),
        external_apis: ExternalApis {
            hiscores_base_url: base.clone(),
            wiki_sync_base_url: base.clone(),
            prices_base_url: base.clone(),
            wiki_base_url: base,
        },
        ..Config::for_tests(runelite.path())
    };
    OsrsContext::new(&config)
}

async fn serve(server: &MockServer, hiscores: ResponseTemplate, wikisync: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path("/m=hiscore_oldschool/index_lite.json"))
        .respond_with(hiscores)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path_regex(r"^/runelite/player/.*/STANDARD$"))
        .respond_with(wikisync)
        .mount(server)
        .await;
}

#[tokio::test]
async fn null_diary_tiers_count_as_not_complete() {
    let server = MockServer::start().await;
    let runelite = tempfile::tempdir().unwrap();
    let wikisync: Value = serde_json::from_str(NULL_DIARY_TIERS).unwrap();
    let name = wikisync["username"].as_str().unwrap().to_string();
    serve(
        &server,
        ResponseTemplate::new(200).set_body_json(hiscores(&name)),
        ResponseTemplate::new(200).set_body_json(&wikisync),
    )
    .await;

    let player = context(&server, &runelite)
        .get_player(&name)
        .await
        .expect("the account loads")
        .expect("the account exists");
    let player = serde_json::to_value(&player).unwrap();

    assert_eq!(player["sources"]["wikisync"], json!(true));
    assert_eq!(player["diaries"]["Western Provinces"], json!([]));
    // Every other area is still read, with the tiers WikiSync marks complete.
    let areas = player["diaries"].as_object().unwrap();
    assert_eq!(
        areas.len(),
        wikisync["achievement_diaries"].as_object().unwrap().len()
    );
    for (area, tiers) in wikisync["achievement_diaries"].as_object().unwrap() {
        let complete: Vec<&str> = tiers
            .as_object()
            .unwrap()
            .iter()
            .filter(|(_, t)| t["complete"] == json!(true))
            .map(|(tier, _)| tier.as_str())
            .collect();
        assert_eq!(player["diaries"][area], json!(complete), "{area}");
    }
    let quests = &player["quests"];
    let listed = ["completed", "inProgress", "notStarted"]
        .iter()
        .map(|k| quests[k].as_array().unwrap().len())
        .sum::<usize>();
    let synced = wikisync["quests"].as_object().unwrap();
    assert_eq!(listed, synced.keys().filter(|q| q.as_str() != ".").count());
}

#[tokio::test]
async fn odd_values_are_skipped_rather_than_failing_the_account() {
    let server = MockServer::start().await;
    let runelite = tempfile::tempdir().unwrap();
    let wikisync = json!({
        "username": "Odd Values",
        "timestamp": null,
        "quests": {"Cook's Assistant": 2, "Dragon Slayer I": 1, "Future Quest": 7, "Broken": null, "Text": "2"},
        "achievement_diaries": {
            "Ardougne": {"Easy": {"complete": true}, "Medium": {"complete": null}, "Hard": {}, "Elite": null},
            "Varrock": null,
            "Falador": {"Easy": {"complete": 1}}
        },
        "levels": {"Attack": 70, "Magic": null, "Cooking": "40"}
    });
    serve(
        &server,
        ResponseTemplate::new(404),
        ResponseTemplate::new(200).set_body_json(&wikisync),
    )
    .await;

    let player = context(&server, &runelite)
        .get_player("Odd Values")
        .await
        .expect("the account loads")
        .expect("the account exists");
    let player = serde_json::to_value(&player).unwrap();

    assert_eq!(player["quests"]["completed"], json!(["Cook's Assistant"]));
    assert_eq!(player["quests"]["inProgress"], json!(["Dragon Slayer I"]));
    assert_eq!(player["quests"]["notStarted"], json!([]));
    assert_eq!(
        player["diaries"],
        json!({"Ardougne": ["Easy"], "Falador": ["Easy"]})
    );
    assert_eq!(player["levels"]["Attack"], json!(70));
    assert!(player["levels"].get("Magic").is_none());
    assert!(player["levels"].get("Cooking").is_none());
}

#[tokio::test]
async fn wikisync_down_still_loads_the_hiscores() {
    let server = MockServer::start().await;
    let runelite = tempfile::tempdir().unwrap();
    serve(
        &server,
        ResponseTemplate::new(200).set_body_json(hiscores("Hiscores Only")),
        ResponseTemplate::new(503),
    )
    .await;

    let player = context(&server, &runelite)
        .get_player("Hiscores Only")
        .await
        .expect("the account loads")
        .expect("the account exists");
    let player = serde_json::to_value(&player).unwrap();
    assert_eq!(player["sources"]["hiscores"], json!(true));
    assert_eq!(player["sources"]["wikisync"], json!(false));
    assert_eq!(player["levels"]["Attack"], json!(60));
}

#[tokio::test]
async fn hiscores_down_still_loads_wikisync() {
    let server = MockServer::start().await;
    let runelite = tempfile::tempdir().unwrap();
    let wikisync: Value = serde_json::from_str(NULL_DIARY_TIERS).unwrap();
    serve(
        &server,
        ResponseTemplate::new(500),
        ResponseTemplate::new(200).set_body_json(&wikisync),
    )
    .await;

    let player = context(&server, &runelite)
        .get_player(wikisync["username"].as_str().unwrap())
        .await
        .expect("the account loads")
        .expect("the account exists");
    let player = serde_json::to_value(&player).unwrap();
    assert_eq!(player["sources"]["hiscores"], json!(false));
    assert_eq!(player["sources"]["wikisync"], json!(true));
}

#[tokio::test]
async fn both_down_is_a_readable_error() {
    let server = MockServer::start().await;
    let runelite = tempfile::tempdir().unwrap();
    serve(
        &server,
        ResponseTemplate::new(500),
        ResponseTemplate::new(502),
    )
    .await;

    let err = context(&server, &runelite)
        .get_player("Anyone")
        .await
        .expect_err("nothing could be asked");
    assert_eq!(
        err.to_string(),
        "Couldn't reach the OSRS Hiscores or WikiSync just now, so your account couldn't be loaded. Try again in a minute."
    );
}

#[tokio::test]
async fn an_unknown_account_is_still_not_found() {
    let server = MockServer::start().await;
    let runelite = tempfile::tempdir().unwrap();
    serve(
        &server,
        ResponseTemplate::new(404),
        ResponseTemplate::new(400),
    )
    .await;

    let player = context(&server, &runelite)
        .get_player("Nobody")
        .await
        .unwrap();
    assert!(player.is_none());
}
