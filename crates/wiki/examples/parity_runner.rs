//! Rust side of the #83 parity harness: runs crates/wiki/parity/queries.json against the same
//! wiki.db copy the TS side (`parity/ts_run.ts`) runs against, through `query_wiki_db`, and writes
//! `rust-results.json`/`rust-timings.json` in the same shape for `compare.mjs` to diff.
//!
//! Usage: `cargo run -p planner-wiki --example parity_runner -- <db-dir> [runs]`

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use planner_wiki::{
    MoneyMakerRequirement, MoneyMakerRow, PlayerQuests, QueryJob, QueryPlayer, QueryResult,
    db_path, query_wiki_db, query_wiki_db_with_timeout,
};

#[derive(Deserialize)]
struct QuerySpec {
    id: String,
    sql: String,
    #[serde(default)]
    uses_player: bool,
    #[serde(default)]
    uses_money_makers: bool,
    #[serde(default)]
    free_to_play: bool,
    #[serde(default)]
    expect_timeout: bool,
}

// serde's default rename doesn't apply automatically for camelCase JSON keys from queries.json;
// map them explicitly.
#[derive(Deserialize)]
struct QuerySpecRaw {
    id: String,
    sql: String,
    #[serde(default, rename = "usesPlayer")]
    uses_player: bool,
    #[serde(default, rename = "usesMoneyMakers")]
    uses_money_makers: bool,
    #[serde(default, rename = "freeToPlay")]
    free_to_play: bool,
    #[serde(default, rename = "expectTimeout")]
    expect_timeout: bool,
}

impl From<QuerySpecRaw> for QuerySpec {
    fn from(r: QuerySpecRaw) -> Self {
        QuerySpec {
            id: r.id,
            sql: r.sql,
            uses_player: r.uses_player,
            uses_money_makers: r.uses_money_makers,
            free_to_play: r.free_to_play,
            expect_timeout: r.expect_timeout,
        }
    }
}

#[derive(Deserialize)]
struct GeneratedMoneyMaker {
    page: String,
    url: String,
    activity: String,
    category: String,
    members: bool,
    intensity: Option<String>,
    profit_per_hour: Option<i64>,
    recurring: bool,
    profit_per_run: Option<i64>,
    run_minutes: Option<f64>,
    recurrence: Option<String>,
    requirements: Option<String>,
    other_requirements: Option<String>,
    missing: Option<String>,
    obsolete: Option<String>,
    skills: Vec<GeneratedRequirement>,
    quests: Vec<GeneratedRequirement>,
}

#[derive(Deserialize)]
struct GeneratedRequirement {
    name: String,
    level: Option<i64>,
    optional: bool,
}

impl From<GeneratedMoneyMaker> for MoneyMakerRow {
    fn from(g: GeneratedMoneyMaker) -> Self {
        MoneyMakerRow {
            page: g.page,
            url: g.url,
            activity: g.activity,
            category: g.category,
            members: g.members,
            intensity: g.intensity,
            profit_per_hour: g.profit_per_hour,
            recurring: g.recurring,
            profit_per_run: g.profit_per_run,
            run_minutes: g.run_minutes,
            recurrence: g.recurrence,
            requirements: g.requirements,
            other_requirements: g.other_requirements,
            missing: g.missing,
            obsolete: g.obsolete,
            skills: g
                .skills
                .into_iter()
                .map(|r| MoneyMakerRequirement {
                    name: r.name,
                    level: r.level,
                    optional: r.optional,
                })
                .collect(),
            quests: g
                .quests
                .into_iter()
                .map(|r| MoneyMakerRequirement {
                    name: r.name,
                    level: r.level,
                    optional: r.optional,
                })
                .collect(),
        }
    }
}

#[derive(Deserialize)]
struct GeneratedPlayer {
    username: String,
    combat_level: i64,
    total_level: i64,
    levels: Vec<(String, i64)>,
    quests: Option<GeneratedPlayerQuests>,
    diaries: Vec<(String, Vec<String>)>,
}

#[derive(Deserialize)]
struct GeneratedPlayerQuests {
    completed: Vec<String>,
    in_progress: Vec<String>,
    not_started: Vec<String>,
}

impl From<GeneratedPlayer> for QueryPlayer {
    fn from(g: GeneratedPlayer) -> Self {
        QueryPlayer {
            username: g.username,
            combat_level: g.combat_level,
            total_level: g.total_level,
            levels: g.levels,
            quests: g.quests.map(|q| PlayerQuests {
                completed: q.completed,
                in_progress: q.in_progress,
                not_started: q.not_started,
            }),
            diaries: g.diaries,
        }
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum OutRow {
    Ok {
        columns: Vec<String>,
        rows: Vec<Vec<Json>>,
        #[serde(rename = "rowCount")]
        row_count: usize,
        more: bool,
        truncated: bool,
    },
    Err {
        error: String,
    },
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().expect("usage: parity_runner <db-dir> [runs]"));
    let runs: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(1);

    let parity_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("parity");
    let queries: Vec<QuerySpec> = serde_json::from_str::<Vec<QuerySpecRaw>>(
        &std::fs::read_to_string(parity_dir.join("queries.json")).unwrap(),
    )
    .unwrap()
    .into_iter()
    .map(QuerySpec::from)
    .collect();
    let money_makers: Vec<MoneyMakerRow> = serde_json::from_str::<Vec<GeneratedMoneyMaker>>(
        &std::fs::read_to_string(parity_dir.join("money-makers.generated.json")).unwrap(),
    )
    .unwrap()
    .into_iter()
    .map(MoneyMakerRow::from)
    .collect();
    let player: QueryPlayer = serde_json::from_str::<GeneratedPlayer>(
        &std::fs::read_to_string(parity_dir.join("query-player.generated.json")).unwrap(),
    )
    .unwrap()
    .into();

    let file = db_path(&dir);
    let mut results: BTreeMap<String, OutRow> = BTreeMap::new();
    let mut timings: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for q in &queries {
        timings.insert(q.id.clone(), Vec::with_capacity(runs));
    }

    for run in 0..runs {
        for q in &queries {
            let job = QueryJob {
                file: file.clone(),
                sql: q.sql.clone(),
                player: if q.uses_player {
                    Some(player.clone())
                } else {
                    None
                },
                money_makers: if q.uses_money_makers {
                    Some(money_makers.clone())
                } else {
                    None
                },
                free_to_play: q.free_to_play,
                max_rows: 200,
            };
            let start = Instant::now();
            // Mirrors ts_run.ts: the one deliberately-slow query gets a shorter timeout so the
            // suite doesn't take 5s on every run; everything else goes through the real
            // `query_wiki_db` with the production 5s timeout.
            let result = if q.expect_timeout {
                query_wiki_db_with_timeout(job, std::time::Duration::from_secs(2))
            } else {
                query_wiki_db(job)
            };
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            timings.get_mut(&q.id).unwrap().push(ms);
            if run == 0 {
                let out = match result {
                    QueryResult::Rows {
                        columns,
                        rows,
                        row_count,
                        more,
                        truncated,
                    } => OutRow::Ok {
                        columns,
                        rows,
                        row_count,
                        more,
                        truncated,
                    },
                    QueryResult::Error { error } => OutRow::Err { error },
                };
                results.insert(q.id.clone(), out);
            }
        }
    }

    std::fs::write(
        parity_dir.join("rust-results.json"),
        serde_json::to_string_pretty(&results).unwrap(),
    )
    .unwrap();
    std::fs::write(
        parity_dir.join("rust-timings.json"),
        serde_json::to_string_pretty(&timings).unwrap(),
    )
    .unwrap();
    println!(
        "Ran {} queries x {} run(s). Wrote rust-results.json and rust-timings.json.",
        queries.len(),
        runs
    );
}
