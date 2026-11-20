//! `osrs-planner wiki eval`, in place of `npm run wiki:eval` (port of `eval.ts`'s `main()` and
//! its `arg()` flag parsing):
//!
//!   osrs-planner wiki eval                                every question, the configured provider/model
//!   osrs-planner wiki eval --username "Zezima"             include the questions about a player's account
//!   osrs-planner wiki eval --provider anthropic-api        another provider
//!   osrs-planner wiki eval --model claude-haiku-5-5        another model (not saved to settings)
//!   osrs-planner wiki eval --judge-model claude-sonnet-5-5
//!   osrs-planner wiki eval --only quests-unlock,vorkath     just these questions
//!   osrs-planner wiki eval --repeat 3                       ask each question 3 times, report pass rates
//!   osrs-planner wiki eval --unsynced-username "Name"       the account for questions without WikiSync data
//!   osrs-planner wiki eval --compare <a.json> <b.json>      a Markdown table comparing two saved runs

use std::io::Write;
use std::sync::Arc;

use planner_agent::tools::ToolContext;
use planner_core::config::Config;
use planner_core::settings::{Settings, SettingsStore};
use planner_osrs::OsrsContext;
use planner_state::StateContext;

use crate::judge::ClaudeCodeJudge;
use crate::questions::{Account, DEFAULT_UNSYNCED_USERNAME, questions};
use crate::save::{SavedRun, save, summarize};
use crate::setup;

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let flag = format!("--{name}");
    let i = args.iter().position(|a| a == &flag)?;
    args.get(i + 1).map(String::as_str)
}

const USAGE: &str = "Usage: osrs-planner wiki eval [options]

  --username <name>            include the questions about a player's account
  --unsynced-username <name>   the account for questions without WikiSync data
  --provider <id>              claude-code, anthropic-api or ollama (default: the configured one)
  --model <id>                 another model (not saved to settings)
  --judge-model <id>           the model that grades answers (default claude-haiku-5-5)
  --only <id,id,...>           just these questions
  --repeat <n>                 ask each question n times and report pass rates
  --compare <a.json> <b.json>  a Markdown table comparing two saved runs (no model calls)

Each run asks a real model, using your Claude usage or API credit.
";

/// Flags that take a value; `--compare` takes two and is handled on its own.
const VALUE_FLAGS: [&str; 7] = [
    "--username",
    "--unsynced-username",
    "--provider",
    "--model",
    "--judge-model",
    "--only",
    "--repeat",
];

/// The first argument that isn't a known flag or a flag's value, if any.
fn unknown_arg(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--compare" => i += 3,
            a if VALUE_FLAGS.contains(&a) => i += 2,
            other => return Some(other),
        }
    }
    None
}

/// Runs `osrs-planner wiki eval ...`, returning the process's exit code.
pub async fn run(
    args: &[String],
    config: &Config,
    settings: Arc<SettingsStore>,
    osrs: Arc<OsrsContext>,
    state: Arc<StateContext>,
) -> i32 {
    // An eval spends real model usage, so --help, a typo or a stray argument prints the usage
    // instead of starting one.
    if let Some(other) = unknown_arg(args) {
        let help = other == "--help" || other == "-h";
        if !help {
            eprintln!("Unknown option: {other}");
        }
        eprint!("{USAGE}");
        return if help { 0 } else { 2 };
    }
    if let Some(at) = args.iter().position(|a| a == "--compare") {
        let (a, b) = (args.get(at + 1), args.get(at + 2));
        let (Some(a), Some(b)) = (a, b) else {
            eprintln!("Usage: osrs-planner wiki eval --compare <before.json> <after.json>");
            return 2;
        };
        return match crate::compare::compare(&config.data_dir, a, b) {
            Ok(table) => {
                print!("{table}");
                0
            }
            Err(err) => {
                eprintln!("{err}");
                1
            }
        };
    }

    match run_eval(args, config, settings, osrs, state).await {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("{err}");
            1
        }
    }
}

struct Usernames {
    synced: Option<String>,
    unsynced: String,
}

async fn run_eval(
    args: &[String],
    config: &Config,
    settings: Arc<SettingsStore>,
    osrs: Arc<OsrsContext>,
    state: Arc<StateContext>,
) -> Result<(), String> {
    let provider_id = arg(args, "provider")
        .unwrap_or(&config.default_provider)
        .to_string();
    let model_override = arg(args, "model").map(str::to_string);
    let judge_model = arg(args, "judge-model")
        .unwrap_or("claude-haiku-5-5")
        .to_string();
    let repeat = arg(args, "repeat")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let usernames = Usernames {
        synced: arg(args, "username")
            .map(str::to_string)
            .or_else(|| std::env::var("EVAL_USERNAME").ok()),
        unsynced: arg(args, "unsynced-username")
            .map(str::to_string)
            .unwrap_or_else(|| DEFAULT_UNSYNCED_USERNAME.to_string()),
    };
    let only: Option<Vec<&str>> = arg(args, "only").map(|s| s.split(',').collect());

    let all = questions();
    let selected: Vec<_> = all
        .into_iter()
        .filter(|q| only.as_ref().is_none_or(|o| o.contains(&q.id)))
        .collect();

    // The unsynced questions only test anything if the account really has no WikiSync data.
    let mut unsynced_problem: Option<&'static str> = None;
    if selected
        .iter()
        .any(|q| q.account == Some(Account::Unsynced))
    {
        match osrs.get_player(&usernames.unsynced).await {
            Ok(Some(player)) => {
                if player.sources.wikisync {
                    unsynced_problem = Some("has WikiSync data");
                }
            }
            Ok(None) => unsynced_problem = Some("isn't on the Hiscores"),
            Err(err) => {
                return Err(format!(
                    "Couldn't look up \"{}\": {err}",
                    usernames.unsynced
                ));
            }
        }
    }

    let mut to_run = Vec::new();
    for q in selected {
        if q.account == Some(Account::Synced) && usernames.synced.is_none() {
            println!(
                "Skipping {}: pass --username to include questions about your account.",
                q.id
            );
        } else if q.account == Some(Account::Unsynced) {
            if let Some(problem) = unsynced_problem {
                println!(
                    "Skipping {}: \"{}\" {problem}; pass --unsynced-username with an account that has Hiscores but no WikiSync data.",
                    q.id, usernames.unsynced
                );
            } else {
                to_run.push(q);
            }
        } else {
            to_run.push(q);
        }
    }

    // A model override changes just this run's providers, never settings.json: a fresh
    // in-memory-only store (`load_from_disk` finds nothing at this made-up path, so its
    // `with_defaults` values are what `settings.get()` returns) stands in for the real one,
    // the same way `eval.ts`'s `Object.assign(settings, { claudeCodeModel, anthropicModel })`
    // mutates only its in-memory copy of the settings.
    let settings_for_run = match &model_override {
        Some(model) => Arc::new(SettingsStore::with_defaults(
            &config.data_dir.join(".wiki-eval-model-override-scratch"),
            Settings {
                claude_code_model: model.clone(),
                anthropic_model: model.clone(),
                free_to_play: false,
            },
        )),
        None => settings,
    };

    let built = setup::standard(config, settings_for_run.clone(), osrs, state.clone());
    let provider = built
        .provider(&provider_id)
        .ok_or_else(|| {
            format!(
                "Unknown provider \"{provider_id}\". Use one of: {}",
                built
                    .providers
                    .iter()
                    .map(|p| p.id())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?
        .clone();
    // Matches `eval.ts`: an `--model` override only ever reaches the Claude Code/Anthropic API
    // settings fields; Ollama always runs (and is reported as running) `config.ollama.model`.
    let model_name = match provider_id.as_str() {
        "claude-code" => {
            settings_for_run
                .get()
                .map_err(|e| e.to_string())?
                .claude_code_model
        }
        "anthropic-api" => {
            settings_for_run
                .get()
                .map_err(|e| e.to_string())?
                .anthropic_model
        }
        _ => config.ollama_model.clone(),
    };

    println!(
        "Running {} questions with {provider_id} ({model_name}), judged by {judge_model}…\n",
        to_run.len()
    );

    let driver = ClaudeCodeJudge::new(
        crate::judge::judge_dir(&config.data_dir),
        config.claude_code_path.clone(),
    );

    let mut results = Vec::new();
    for q in &to_run {
        for run_idx in 1..=repeat {
            let label = if repeat > 1 {
                format!("{} #{run_idx}", q.id)
            } else {
                q.id.to_string()
            };
            print!("{label:<26} ");
            std::io::stdout().flush().ok();

            let username = match q.account {
                Some(Account::Synced) => usernames.synced.clone(),
                Some(Account::Unsynced) => Some(usernames.unsynced.clone()),
                None => None,
            };
            let ctx = ToolContext {
                username,
                chat_id: None,
                free_to_play: q.free_to_play,
            };
            let tools = (built.tools_for)(&ctx);
            let prompt = (built.system_prompt_for)(&ctx);

            let mut result = crate::run::run_once(
                q,
                provider.as_ref(),
                &prompt,
                tools.as_ref(),
                &judge_model,
                &driver,
                &state,
            )
            .await;
            result.run = Some(run_idx);

            let facts = match &result.verdict {
                Some(v) => format!(
                    "{}/{} facts{}",
                    v.facts.iter().filter(|f| **f).count(),
                    v.facts.len(),
                    if v.on_topic { "" } else { ", OFF TOPIC" }
                ),
                None => "not judged".to_string(),
            };
            let route_msg = if result.route_problems.is_empty() {
                String::new()
            } else {
                format!("; route: {}", result.route_problems.join(", "))
            };
            let judge_msg = match (&result.verdict, result.answer_ok) {
                (Some(v), false) if !v.notes.is_empty() => format!("; judge: {}", v.notes),
                _ => String::new(),
            };
            let err_msg = result
                .error
                .as_deref()
                .map(|e| format!("; ERROR: {e}"))
                .unwrap_or_default();
            println!(
                "{}  {:>2} calls, {:>3}k context, {facts}{route_msg}{judge_msg}{err_msg}",
                if result.pass { "PASS" } else { "FAIL" },
                result.calls,
                result.context / 1000,
            );
            results.push(result);
        }
    }

    let summary = summarize(&results, to_run.len(), repeat);
    println!("\nSummary:");
    println!("  {:<16} {}", "questions", summary.questions);
    println!("  {:<16} {}", "runs", summary.runs);
    println!("  {:<16} {}", "passRate", summary.pass_rate);
    println!("  {:<16} {}", "alwaysPassed", summary.always_passed);
    println!("  {:<16} {}", "routeOk", summary.route_ok);
    println!("  {:<16} {}", "answerOk", summary.answer_ok);
    println!("  {:<16} {}", "offTopic", summary.off_topic);
    println!("  {:<16} {}", "avgCalls", summary.avg_calls);
    println!("  {:<16} {}", "avgContextChars", summary.avg_context_chars);
    println!("  {:<16} {}", "liveCalls", summary.live_calls);
    println!("  {:<16} {}", "failedReads", summary.failed_reads);
    println!("  {:<16} {}", "fullReads", summary.full_reads);
    println!("  {:<16} {}", "errors", summary.errors);
    println!("  {:<16} {}", "avgSeconds", summary.avg_seconds);
    if repeat > 1 {
        let mut pass_counts: std::collections::HashMap<&str, usize> =
            std::collections::HashMap::new();
        for r in &results {
            *pass_counts.entry(r.id.as_str()).or_insert(0) += usize::from(r.pass);
        }
        let flaky: Vec<String> = to_run
            .iter()
            .filter_map(|q| {
                pass_counts
                    .get(q.id)
                    .filter(|&&p| p < repeat)
                    .map(|p| format!("{} {p}/{repeat}", q.id))
            })
            .collect();
        if !flaky.is_empty() {
            println!("  not always passed: {}", flaky.join(", "));
        }
    }

    let saved = SavedRun {
        ran_at: planner_state::js::now_iso(),
        provider: provider_id,
        model: model_name,
        judge_model,
        repeat: Some(repeat),
        summary,
        results,
    };
    let file = save(&config.data_dir, &saved).map_err(|e| e.to_string())?;
    println!("\nSaved to {}", file.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::unknown_arg;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn known_flags_pass_and_anything_else_is_caught() {
        assert_eq!(
            unknown_arg(&args(&["--repeat", "3", "--only", "a,b"])),
            None
        );
        assert_eq!(unknown_arg(&args(&["--compare", "a.json", "b.json"])), None);
        assert_eq!(unknown_arg(&args(&["--help"])), Some("--help"));
        assert_eq!(
            unknown_arg(&args(&["--repeat", "3", "--repeats", "2"])),
            Some("--repeats")
        );
    }
}
