//! Port of `eval.ts`'s `main()`'s summary object and the file it saves to `data/wiki-eval/`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::run::EvalResult;

/// `eval.ts`'s inline summary object, field for field (names and order match the TS JSON).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub questions: usize,
    pub runs: usize,
    pub pass_rate: String,
    pub always_passed: String,
    pub route_ok: usize,
    pub answer_ok: usize,
    pub off_topic: usize,
    pub avg_calls: f64,
    pub avg_context_chars: usize,
    pub live_calls: usize,
    pub failed_reads: usize,
    pub full_reads: usize,
    pub errors: usize,
    pub avg_seconds: f64,
}

/// JS's `+(x).toFixed(n)`: round to `n` decimal places (as a number, not a string).
fn round_to(x: f64, decimals: i32) -> f64 {
    let factor = 10f64.powi(decimals);
    (x * factor).round() / factor
}

/// `num_questions` is how many questions were actually run (after `--only`/skips), not
/// `results.len()`, which also counts `--repeat`.
pub fn summarize(results: &[EvalResult], num_questions: usize, repeat: usize) -> Summary {
    let n = results.len().max(1) as f64;
    let sum = |f: &dyn Fn(&EvalResult) -> f64| results.iter().map(f).sum::<f64>();
    let mut pass_counts: HashMap<&str, usize> = HashMap::new();
    for r in results {
        *pass_counts.entry(r.id.as_str()).or_insert(0) += usize::from(r.pass);
    }
    let passed = results.iter().filter(|r| r.pass).count();
    Summary {
        questions: num_questions,
        runs: results.len(),
        pass_rate: format!(
            "{passed}/{} ({}%)",
            results.len(),
            (100.0 * passed as f64 / n).round() as i64
        ),
        always_passed: format!(
            "{}/{num_questions}",
            pass_counts.values().filter(|&&p| p == repeat).count()
        ),
        route_ok: results.iter().filter(|r| r.route_ok).count(),
        answer_ok: results.iter().filter(|r| r.answer_ok).count(),
        off_topic: results
            .iter()
            .filter(|r| r.verdict.as_ref().is_some_and(|v| !v.on_topic))
            .count(),
        avg_calls: round_to(sum(&|r| r.calls as f64) / n, 2),
        avg_context_chars: (sum(&|r| r.context as f64) / n).round() as usize,
        live_calls: sum(&|r| r.live as f64) as usize,
        failed_reads: sum(&|r| r.failed_reads as f64) as usize,
        full_reads: sum(&|r| r.full_reads as f64) as usize,
        errors: results.iter().filter(|r| r.error.is_some()).count(),
        avg_seconds: round_to(sum(&|r| r.seconds) / n, 1),
    }
}

/// `eval.ts`'s saved run file: `{ ranAt, provider, model, judgeModel, repeat, summary, results }`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedRun {
    pub ran_at: String,
    pub provider: String,
    pub model: String,
    pub judge_model: String,
    /// Missing in runs saved before `--repeat` existed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat: Option<usize>,
    pub summary: Summary,
    pub results: Vec<EvalResult>,
}

/// `data/wiki-eval` under the data dir.
pub fn eval_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("wiki-eval")
}

/// JS's `new Date().toISOString().replace(/[:.]/g, "-")`.
fn timestamp_for_filename() -> String {
    planner_state::js::now_iso().replace([':', '.'], "-")
}

/// Saves a run to `data/wiki-eval/<timestamp>.json`, returning the path (`eval.ts`'s closing
/// `writeFile` in `main()`).
pub fn save(data_dir: &Path, run: &SavedRun) -> std::io::Result<PathBuf> {
    let dir = eval_dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(format!("{}.json", timestamp_for_filename()));
    let json = serde_json::to_string_pretty(run).expect("SavedRun always serializes");
    std::fs::write(&file, json)?;
    Ok(file)
}

/// Reads a saved run by path, or by file name in `data/wiki-eval` (`eval.ts`'s `loadRun`).
pub fn load_run(data_dir: &Path, file: &str) -> Result<SavedRun, String> {
    let dir = eval_dir(data_dir);
    let candidates = [
        PathBuf::from(file),
        dir.join(file),
        dir.join(format!("{file}.json")),
    ];
    for candidate in &candidates {
        match std::fs::read_to_string(candidate) {
            Ok(text) => {
                return serde_json::from_str(&text)
                    .map_err(|e| format!("{}: {e}", candidate.display()));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{}: {e}", candidate.display())),
        }
    }
    Err(format!(
        "No saved run at {file} (also looked in {})",
        dir.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::EvalResult;

    fn result(id: &str, pass: bool) -> EvalResult {
        EvalResult {
            id: id.to_string(),
            run: Some(1),
            pass,
            route_ok: true,
            route_problems: vec![],
            answer_ok: pass,
            verdict: None,
            calls: 2,
            live: 0,
            failed_reads: 0,
            full_reads: 0,
            context: 1000,
            seconds: 1.5,
            tool_calls: vec![],
            reply: Some("ok".to_string()),
            error: None,
        }
    }

    #[test]
    fn summarizes_pass_rate_and_averages() {
        let results = vec![result("a", true), result("b", false)];
        let summary = summarize(&results, 2, 1);
        assert_eq!(summary.pass_rate, "1/2 (50%)");
        assert_eq!(summary.always_passed, "1/2");
        assert_eq!(summary.avg_calls, 2.0);
        assert_eq!(summary.avg_context_chars, 1000);
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let run = SavedRun {
            ran_at: "2024-01-01T00:00:00.000Z".to_string(),
            provider: "claude-code".to_string(),
            model: "claude-sonnet-5-5".to_string(),
            judge_model: "claude-haiku-5-5".to_string(),
            repeat: Some(1),
            summary: summarize(&[result("a", true)], 1, 1),
            results: vec![result("a", true)],
        };
        let file = save(dir.path(), &run).unwrap();
        assert!(file.exists());
        let name = file.file_name().unwrap().to_str().unwrap();
        // No `:` or `.` left apart from the `.json` extension.
        assert!(!name[..name.len() - 5].contains(':'));
        assert!(!name[..name.len() - 5].contains('.'));

        let loaded = load_run(dir.path(), file.file_name().unwrap().to_str().unwrap()).unwrap();
        assert_eq!(loaded.results.len(), 1);
        assert_eq!(loaded.provider, "claude-code");

        // Looked up by bare timestamp (no .json) too.
        let stem = file.file_stem().unwrap().to_str().unwrap();
        let loaded2 = load_run(dir.path(), stem).unwrap();
        assert_eq!(loaded2.provider, "claude-code");
    }
}
