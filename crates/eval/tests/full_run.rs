//! End-to-end tests of `run_once`/`judge`/`compare` against fakes — a scripted [`Provider`] and
//! a scripted judge — rather than a real model: the brief for this port says not to spend the
//! user's Claude usage running the eval for real (and the `claude` CLI on this machine can't log
//! in anyway). Covers: a clean pass, a route failure, a judge failure, `--repeat`'s pass rate,
//! and `--compare` reading a hand-written TS-shaped result file alongside one this crate saved.

use std::collections::VecDeque;
use std::sync::Mutex;

use async_trait::async_trait;
use planner_agent::providers::{ChatEvent, ChatTurn};
use planner_agent::providers::{
    ChatResult, Emit, Provider, ProviderError, ProviderStatus, Result as ProviderResult,
};
use planner_agent::tool_api::{Source, ToolResult, ToolRunner, ToolSpec, ToolStep};
use planner_eval::judge::Judge;
use planner_eval::questions::Question;
use planner_eval::run::run_once;
use planner_state::StateContext;
use serde_json::{Value, json};

/// One scripted `chat()` call: the tool calls it makes (by name, with args) and the reply it
/// gives back.
struct ScriptedTurn {
    calls: Vec<(&'static str, Value)>,
    reply: &'static str,
}

/// A [`Provider`] that plays back a fixed script of turns, one per `chat()` call — standing in
/// for a real model so the eval's own logic (route checks, judging, saving) can be tested
/// without spending usage or needing a login.
struct FakeProvider {
    turns: Mutex<VecDeque<ScriptedTurn>>,
}

impl FakeProvider {
    fn new(turns: Vec<ScriptedTurn>) -> Self {
        FakeProvider {
            turns: Mutex::new(turns.into_iter().collect()),
        }
    }
}

#[async_trait]
impl Provider for FakeProvider {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn label(&self) -> &'static str {
        "Fake"
    }
    async fn status(&self) -> ProviderStatus {
        ProviderStatus {
            ready: true,
            detail: "fake".to_string(),
        }
    }
    async fn chat(
        &self,
        _history: &[ChatTurn],
        _system_prompt: &str,
        tools: &dyn ToolRunner,
        emit: Emit,
        _session: Option<&str>,
    ) -> ProviderResult<ChatResult> {
        let turn = self
            .turns
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| ProviderError::msg("fake provider ran out of scripted turns"))?;
        let mut steps = Vec::new();
        for (name, args) in turn.calls {
            let result = tools.run(name, args).await;
            let _ = emit.send(ChatEvent::Step {
                step: result.step.clone(),
            });
            steps.push(result.step);
        }
        Ok(ChatResult {
            reply: turn.reply.to_string(),
            steps,
            session: None,
        })
    }
}

/// A [`ToolRunner`] that answers any tool name with a fixed-size JSON blob, for route/context
/// checks that only care about which tools were called and how much output they returned.
struct StubTools {
    output_chars: usize,
}

#[async_trait]
impl ToolRunner for StubTools {
    fn tool_specs(&self) -> Vec<ToolSpec> {
        Vec::new()
    }
    async fn run(&self, name: &str, _args: Value) -> ToolResult {
        let output = "x".repeat(self.output_chars);
        ToolResult {
            output,
            ok: true,
            step: ToolStep {
                name: name.to_string(),
                label: format!("Called {name}"),
                detail: None,
                sources: Vec::<Source>::new(),
                ok: true,
                plan: None,
            },
        }
    }
}

/// A [`Judge`] that plays back one scripted verdict JSON string per call, in order.
struct FakeJudge {
    verdicts: Mutex<VecDeque<&'static str>>,
}

impl FakeJudge {
    fn new(verdicts: Vec<&'static str>) -> Self {
        FakeJudge {
            verdicts: Mutex::new(verdicts.into_iter().collect()),
        }
    }
}

#[async_trait]
impl Judge for FakeJudge {
    async fn ask(
        &self,
        _system_prompt: &str,
        _prompt: &str,
        _model: &str,
    ) -> Result<String, String> {
        Ok(self
            .verdicts
            .lock()
            .unwrap()
            .pop_front()
            .expect("fake judge ran out of scripted verdicts")
            .to_string())
    }
}

fn simple_question() -> Question {
    Question {
        id: "vorkath",
        ask: "What is Vorkath's combat level?",
        route: planner_eval::questions::Route {
            require: vec![vec!["wiki_read", "wiki_query"]],
            avoid: vec!["wiki_search", "wiki_page"],
            max_calls: Some(2),
            max_context: Some(6_000),
        },
        facts: vec![
            "States 732 for the post-quest Vorkath",
            "Mentions 392 for the version fought during Dragon Slayer II",
        ],
        ..Default::default()
    }
}

/// A [`StateContext`] over a fresh temp dir: `run_once`'s `create_plan` cleanup needs one, even
/// though none of these tests call `create_plan`. Leaks the `TempDir` on purpose (it only needs
/// to outlive this short-lived test process) so the returned `StateContext` can own a plain
/// `PathBuf` without a lifetime tying it to a guard the caller would have to keep alive too.
fn temp_state() -> StateContext {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    std::mem::forget(dir);
    let config = planner_core::config::Config {
        settings_location: "test".into(),
        host: "127.0.0.1".into(),
        port: 0,
        data_dir: path.clone(),
        runelite_dir: path.join(".runelite"),
        user_agent: "test".into(),
        default_provider: "fake".into(),
        claude_code_model: "m".into(),
        claude_code_path: None,
        anthropic_api_key: None,
        anthropic_model: "m".into(),
        ollama_url: "http://127.0.0.1:1".into(),
        ollama_model: "m".into(),
        external_apis: planner_core::config::ExternalApis {
            hiscores_base_url: "http://127.0.0.1:1".into(),
            wiki_sync_base_url: "http://127.0.0.1:1".into(),
            prices_base_url: "http://127.0.0.1:1".into(),
            wiki_base_url: "http://127.0.0.1:1".into(),
        },
    };
    let osrs = std::sync::Arc::new(planner_osrs::OsrsContext::new(&config));
    StateContext::new(path, osrs)
}

const ALL_TRUE_VERDICT: &str = r#"{"facts":[true,true],"onTopic":true,"notes":""}"#;
const MISSING_FACT_VERDICT: &str =
    r#"{"facts":[true,false],"onTopic":true,"notes":"missing the DS2 combat level"}"#;

#[tokio::test]
async fn passes_when_route_and_facts_are_satisfied() {
    let q = simple_question();
    let provider = FakeProvider::new(vec![ScriptedTurn {
        calls: vec![("wiki_read", json!({"page": "Vorkath"}))],
        reply: "Vorkath is 732, or 392 during Dragon Slayer II.",
    }]);
    let judge = FakeJudge::new(vec![ALL_TRUE_VERDICT]);
    let tools = StubTools { output_chars: 100 };
    let state = temp_state();

    let result = run_once(
        &q,
        &provider,
        "system prompt",
        &tools,
        "judge-model",
        &judge,
        &state,
    )
    .await;

    assert!(result.pass, "{result:?}");
    assert!(result.route_ok);
    assert!(result.answer_ok);
    assert_eq!(result.calls, 1);
    assert_eq!(result.context, 100);
    assert!(result.error.is_none());
    assert_eq!(result.verdict.unwrap().facts, vec![true, true]);
}

#[tokio::test]
async fn fails_on_route_even_when_the_judge_approves() {
    let q = simple_question();
    // Uses neither wiki_read nor wiki_query (the route's `require` group), and calls a live
    // tool the route says to avoid.
    let provider = FakeProvider::new(vec![ScriptedTurn {
        calls: vec![("wiki_search", json!({"query": "Vorkath"}))],
        reply: "Vorkath is 732, or 392 during Dragon Slayer II.",
    }]);
    let judge = FakeJudge::new(vec![ALL_TRUE_VERDICT]);
    let tools = StubTools { output_chars: 100 };
    let state = temp_state();

    let result = run_once(
        &q,
        &provider,
        "system prompt",
        &tools,
        "judge-model",
        &judge,
        &state,
    )
    .await;

    assert!(!result.pass);
    assert!(!result.route_ok);
    assert!(result.answer_ok, "the judge side should still have passed");
    assert!(
        result
            .route_problems
            .iter()
            .any(|p| p.contains("didn't use wiki_read or wiki_query"))
    );
    assert!(
        result
            .route_problems
            .iter()
            .any(|p| p.contains("used wiki_search"))
    );
}

#[tokio::test]
async fn fails_on_judge_even_when_the_route_is_clean() {
    let q = simple_question();
    let provider = FakeProvider::new(vec![ScriptedTurn {
        calls: vec![("wiki_read", json!({"page": "Vorkath"}))],
        reply: "Vorkath is 732.",
    }]);
    let judge = FakeJudge::new(vec![MISSING_FACT_VERDICT]);
    let tools = StubTools { output_chars: 100 };
    let state = temp_state();

    let result = run_once(
        &q,
        &provider,
        "system prompt",
        &tools,
        "judge-model",
        &judge,
        &state,
    )
    .await;

    assert!(!result.pass);
    assert!(result.route_ok, "route itself is fine");
    assert!(!result.answer_ok);
    let verdict = result.verdict.unwrap();
    assert_eq!(verdict.facts, vec![true, false]);
    assert_eq!(verdict.notes, "missing the DS2 combat level");
}

#[tokio::test]
async fn repeat_reports_a_flaky_pass_rate() {
    let q = simple_question();
    // Three repeats: pass, fail (judge), pass.
    let provider = FakeProvider::new(vec![
        ScriptedTurn {
            calls: vec![("wiki_read", json!({}))],
            reply: "a",
        },
        ScriptedTurn {
            calls: vec![("wiki_read", json!({}))],
            reply: "b",
        },
        ScriptedTurn {
            calls: vec![("wiki_read", json!({}))],
            reply: "c",
        },
    ]);
    let judge = FakeJudge::new(vec![
        ALL_TRUE_VERDICT,
        MISSING_FACT_VERDICT,
        ALL_TRUE_VERDICT,
    ]);
    let tools = StubTools { output_chars: 10 };
    let state = temp_state();

    let mut results = Vec::new();
    for run in 1..=3 {
        let mut r = run_once(
            &q,
            &provider,
            "system prompt",
            &tools,
            "judge-model",
            &judge,
            &state,
        )
        .await;
        r.run = Some(run);
        results.push(r);
    }

    let passes = results.iter().filter(|r| r.pass).count();
    assert_eq!(passes, 2, "{results:?}");
    let summary = planner_eval::save::summarize(&results, 1, 3);
    assert_eq!(summary.pass_rate, "2/3 (67%)");
    assert_eq!(summary.always_passed, "0/1"); // not every repeat of the one question passed
}

/// A hand-written result file in exactly eval.ts's `Result`/saved-run JSON shape (field names
/// and order, camelCase), standing in for a run the TS backend actually produced — the brief
/// asks for `--compare` to be checked across a TS-written file and a Rust-written one, and a
/// real TS run isn't available in this sandbox, so this is the cheapest faithful substitute:
/// it's exactly what `JSON.stringify(savedRun, null, 2)` would write for one passing
/// `vorkath` result.
fn ts_shaped_result_file() -> String {
    r#"{
  "ranAt": "2026-01-01T00:00:00.000Z",
  "provider": "claude-code",
  "model": "claude-sonnet-5-5",
  "judgeModel": "claude-haiku-5-5",
  "repeat": 1,
  "summary": {
    "questions": 1,
    "runs": 1,
    "passRate": "1/1 (100%)",
    "alwaysPassed": "1/1",
    "routeOk": 1,
    "answerOk": 1,
    "offTopic": 0,
    "avgCalls": 1,
    "avgContextChars": 120,
    "liveCalls": 0,
    "failedReads": 0,
    "fullReads": 0,
    "errors": 0,
    "avgSeconds": 2.3
  },
  "results": [
    {
      "id": "vorkath",
      "run": 1,
      "pass": true,
      "routeOk": true,
      "routeProblems": [],
      "answerOk": true,
      "verdict": { "facts": [true, true], "onTopic": true, "notes": "" },
      "calls": 1,
      "live": 0,
      "failedReads": 0,
      "fullReads": 0,
      "context": 120,
      "seconds": 2.3,
      "toolCalls": [
        { "name": "wiki_read", "input": { "page": "Vorkath" }, "outputChars": 120, "output": "{\"title\":\"Vorkath\"}", "ok": true }
      ],
      "reply": "Vorkath is 732, or 392 during Dragon Slayer II."
    }
  ]
}
"#
    .to_string()
}

#[tokio::test]
async fn compare_reads_a_ts_shaped_file_alongside_one_this_crate_saved() {
    let dir = tempfile::tempdir().unwrap();
    let eval_dir = dir.path().join("wiki-eval");
    std::fs::create_dir_all(&eval_dir).unwrap();
    let ts_file = eval_dir.join("ts-run.json");
    std::fs::write(&ts_file, ts_shaped_result_file()).unwrap();

    // The Rust side: the same question, this time also passing, saved through this crate's own
    // `save::save` (so the two files were produced by different code paths, as the brief asks).
    let rust_result = planner_eval::run::EvalResult {
        id: "vorkath".to_string(),
        run: Some(1),
        pass: true,
        route_ok: true,
        route_problems: vec![],
        answer_ok: true,
        verdict: Some(planner_eval::judge::Verdict {
            facts: vec![true, true],
            on_topic: true,
            notes: String::new(),
        }),
        calls: 1,
        live: 0,
        failed_reads: 0,
        full_reads: 0,
        context: 100,
        seconds: 1.1,
        tool_calls: vec![planner_eval::tool_call::ToolCall {
            name: "wiki_read".to_string(),
            input: json!({"page": "Vorkath"}),
            output_chars: 100,
            output: "{\"title\":\"Vorkath\"}".to_string(),
            ok: true,
        }],
        reply: Some("Vorkath is 732, or 392 during Dragon Slayer II.".to_string()),
        error: None,
    };
    let saved = planner_eval::save::SavedRun {
        ran_at: "2026-01-02T00:00:00.000Z".to_string(),
        provider: "claude-code".to_string(),
        model: "claude-sonnet-5-5".to_string(),
        judge_model: "claude-haiku-5-5".to_string(),
        repeat: Some(1),
        summary: planner_eval::save::summarize(std::slice::from_ref(&rust_result), 1, 1),
        results: vec![rust_result],
    };
    planner_eval::save::save(dir.path(), &saved).unwrap();
    let rust_file_name = std::fs::read_dir(&eval_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().into_string().unwrap())
        .find(|n| n != "ts-run.json")
        .unwrap();

    let table = planner_eval::compare::compare(dir.path(), "ts-run.json", &rust_file_name).unwrap();
    assert!(
        table.contains("| vorkath | 1/1 → 1/1 | 1.0 → 1.0 | 0.1k → 0.1k |"),
        "table was:\n{table}"
    );
    assert!(table.contains("All 1 in both"));
}
