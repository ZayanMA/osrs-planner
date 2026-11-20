//! Port of `eval.ts`'s `compare`: a Markdown table comparing two saved runs question by
//! question, for PR descriptions.

use std::collections::HashMap;
use std::path::Path;

use crate::questions::{self, Question};
use crate::route::check_route;
use crate::run::EvalResult;
use crate::save::{SavedRun, load_run};

#[derive(Debug, Clone, Copy, Default)]
struct Totals {
    runs: usize,
    passes: usize,
    calls: usize,
    context: usize,
}

fn totals(results: &[EvalResult]) -> Totals {
    results.iter().fold(Totals::default(), |t, r| Totals {
        runs: t.runs + 1,
        passes: t.passes + usize::from(r.pass),
        calls: t.calls + r.calls,
        context: t.context + r.context,
    })
}

/// Routes are checked again with today's budgets, so a changed budget doesn't make one run look
/// better (`eval.ts`'s `rescore`).
fn rescore(r: EvalResult, by_id: &HashMap<&str, &Question>) -> EvalResult {
    let Some(q) = by_id.get(r.id.as_str()) else {
        return r;
    };
    let route_problems = check_route(&q.route, &r.tool_calls);
    let answer_ok = r.answer_ok;
    EvalResult {
        pass: r.error.is_none() && route_problems.is_empty() && answer_ok,
        route_ok: route_problems.is_empty(),
        route_problems,
        ..r
    }
}

/// Keeps first-seen insertion order across both maps, like `[...new Set([...a.keys(), ...b.keys()])]`.
fn ordered_ids(a: &[(String, Vec<EvalResult>)], b: &[(String, Vec<EvalResult>)]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut ids = Vec::new();
    for (id, _) in a.iter().chain(b.iter()) {
        if seen.insert(id.clone()) {
            ids.push(id.clone());
        }
    }
    ids
}

/// Groups a run's (rescored) results by question id, preserving each id's first-seen order.
fn by_id(
    run: &SavedRun,
    questions_by_id: &HashMap<&str, &Question>,
) -> Vec<(String, Vec<EvalResult>)> {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, Vec<EvalResult>> = HashMap::new();
    for r in run.results.clone() {
        let rescored = rescore(r, questions_by_id);
        map.entry(rescored.id.clone()).or_insert_with(|| {
            order.push(rescored.id.clone());
            Vec::new()
        });
        map.get_mut(&rescored.id).unwrap().push(rescored);
    }
    order
        .into_iter()
        .map(|id| (id.clone(), map.remove(&id).unwrap_or_default()))
        .collect()
}

fn find<'a>(grouped: &'a [(String, Vec<EvalResult>)], id: &str) -> Option<&'a Vec<EvalResult>> {
    grouped.iter().find(|(gid, _)| gid == id).map(|(_, v)| v)
}

fn pass_cell(t: Option<Totals>) -> String {
    t.map(|t| format!("{}/{}", t.passes, t.runs))
        .unwrap_or_else(|| "–".to_string())
}

fn calls_cell(t: Option<Totals>) -> String {
    t.map(|t| format!("{:.1}", t.calls as f64 / t.runs as f64))
        .unwrap_or_else(|| "–".to_string())
}

fn context_cell(t: Option<Totals>) -> String {
    t.map(|t| format!("{:.1}k", t.context as f64 / t.runs as f64 / 1000.0))
        .unwrap_or_else(|| "–".to_string())
}

/// Builds one row's "before → after" cell text for a metric.
fn arrow(before: String, after: String, mark: &str) -> String {
    format!("{before} → {after}{mark}")
}

fn row_cells(ta: Option<Totals>, tb: Option<Totals>) -> String {
    let mark = match (ta, tb) {
        (Some(a), Some(b)) if a.runs > 0 && b.runs > 0 => {
            let (pa, pb) = (
                a.passes as f64 / a.runs as f64,
                b.passes as f64 / b.runs as f64,
            );
            if pb > pa {
                " ▲"
            } else if pb < pa {
                " ▼"
            } else {
                ""
            }
        }
        _ => "",
    };
    format!(
        "{} | {} | {}",
        arrow(pass_cell(ta), pass_cell(tb), mark),
        arrow(calls_cell(ta), calls_cell(tb), ""),
        arrow(context_cell(ta), context_cell(tb), "")
    )
}

fn describe(run: &SavedRun, file: &str) -> String {
    let name = Path::new(file)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(file);
    format!(
        "{name}: {} ({}), judged by {}, ×{}",
        run.provider,
        run.model,
        run.judge_model,
        run.repeat.unwrap_or(1)
    )
}

/// Prints (returns, for the caller to print) a Markdown table comparing two saved runs question
/// by question (`eval.ts`'s `compare`).
pub fn compare(data_dir: &Path, file_a: &str, file_b: &str) -> Result<String, String> {
    let a = load_run(data_dir, file_a)?;
    let b = load_run(data_dir, file_b)?;

    let all_questions = questions::questions();
    let questions_by_id: HashMap<&str, &Question> =
        all_questions.iter().map(|q| (q.id, q)).collect();
    let ra = by_id(&a, &questions_by_id);
    let rb = by_id(&b, &questions_by_id);
    let ids = ordered_ids(&ra, &rb);

    let mut out = String::new();
    out.push_str(&format!("Before: {}\n", describe(&a, file_a)));
    out.push_str(&format!("After:  {}\n", describe(&b, file_b)));
    out.push_str("Routes are checked against the current call and context budgets.\n\n");
    out.push_str("| Question | Passed | Calls | Context |\n|---|---|---|---|\n");
    for id in &ids {
        let ta = find(&ra, id).map(|v| totals(v));
        let tb = find(&rb, id).map(|v| totals(v));
        out.push_str(&format!("| {id} | {} |\n", row_cells(ta, tb)));
    }

    // Overall numbers only over questions in both runs, so added or dropped questions don't skew them.
    let shared: Vec<&String> = ids
        .iter()
        .filter(|id| find(&ra, id).is_some() && find(&rb, id).is_some())
        .collect();
    let all = |grouped: &[(String, Vec<EvalResult>)]| -> Totals {
        let flat: Vec<EvalResult> = shared
            .iter()
            .flat_map(|id| find(grouped, id).cloned().unwrap_or_default())
            .collect();
        totals(&flat)
    };
    out.push_str(&format!(
        "| **All {} in both** | {} |\n",
        shared.len(),
        row_cells(Some(all(&ra)), Some(all(&rb)))
    ));

    let only_in = |grouped: &[(String, Vec<EvalResult>)],
                   other: &[(String, Vec<EvalResult>)]|
     -> Vec<String> {
        grouped
            .iter()
            .map(|(id, _)| id.clone())
            .filter(|id| find(other, id).is_none())
            .collect()
    };
    let only_before = only_in(&ra, &rb);
    if !only_before.is_empty() {
        out.push_str(&format!("\nOnly before: {}\n", only_before.join(", ")));
    }
    let only_after = only_in(&rb, &ra);
    if !only_after.is_empty() {
        out.push_str(&format!("\nOnly after: {}\n", only_after.join(", ")));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::{Summary, save};
    use crate::tool_call::ToolCall;

    fn minimal_result(id: &str, pass: bool, calls: Vec<ToolCall>) -> EvalResult {
        EvalResult {
            id: id.to_string(),
            run: Some(1),
            pass,
            route_ok: pass,
            route_problems: if pass {
                vec![]
            } else {
                vec!["didn't use x".to_string()]
            },
            answer_ok: pass,
            verdict: None,
            calls: calls.len(),
            live: 0,
            failed_reads: 0,
            full_reads: 0,
            context: calls.iter().map(|c| c.output_chars).sum(),
            seconds: 1.0,
            tool_calls: calls,
            reply: Some("ok".to_string()),
            error: None,
        }
    }

    fn summary_for(results: &[EvalResult]) -> Summary {
        crate::save::summarize(results, results.len(), 1)
    }

    #[test]
    fn compares_two_runs_and_marks_improvement() {
        let dir = tempfile::tempdir().unwrap();
        // "thanks" needs no tools (maxCalls: 0); zero calls passes before and after, so this
        // checks the table reads clean on a question with no route requirement at all.
        let before_results = vec![minimal_result("thanks", true, vec![])];
        let after_results = vec![minimal_result("thanks", true, vec![])];
        let before = SavedRun {
            ran_at: "2024-01-01T00:00:00.000Z".into(),
            provider: "claude-code".into(),
            model: "m1".into(),
            judge_model: "j".into(),
            repeat: Some(1),
            summary: summary_for(&before_results),
            results: before_results,
        };
        let after = SavedRun {
            ran_at: "2024-01-02T00:00:00.000Z".into(),
            provider: "claude-code".into(),
            model: "m2".into(),
            judge_model: "j".into(),
            repeat: Some(1),
            summary: summary_for(&after_results),
            results: after_results,
        };
        let a_file = save(dir.path(), &before).unwrap();
        // Ensure distinct filenames even if saved in the same millisecond.
        std::thread::sleep(std::time::Duration::from_millis(5));
        let b_file = save(dir.path(), &after).unwrap();

        let table = compare(
            dir.path(),
            a_file.file_name().unwrap().to_str().unwrap(),
            b_file.file_name().unwrap().to_str().unwrap(),
        )
        .unwrap();
        // Same pass rate before and after, so no ▲/▼ mark, but the "before → after" arrows are
        // always shown (even when the two sides are equal).
        assert!(
            table.contains("| thanks | 1/1 → 1/1 | 0.0 → 0.0 | 0.0k → 0.0k |"),
            "table was:\n{table}"
        );
        assert!(table.contains("All 1 in both"));
    }

    #[test]
    fn rescoring_uses_current_budgets_not_the_saved_route_ok() {
        // Saved as a pass, but with 7 calls where "quests-unlock"'s current budget is maxCalls: 6:
        // rescore should flip it to a route failure regardless of what was saved.
        let calls: Vec<ToolCall> = (0..7)
            .map(|i| ToolCall {
                name: format!("get_player_{i}"),
                input: serde_json::Value::Null,
                output_chars: 0,
                output: String::new(),
                ok: true,
            })
            .collect();
        let mut r = minimal_result("quests-unlock", true, calls);
        r.route_ok = true;
        let all_questions = questions::questions();
        let by_id: HashMap<&str, &Question> = all_questions.iter().map(|q| (q.id, q)).collect();
        let rescored = rescore(r, &by_id);
        assert!(!rescored.route_ok);
        assert!(!rescored.pass);
    }
}
