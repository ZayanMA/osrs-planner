//! Times the whole parser pipeline (everything golden.ts recorded for a page) over a golden dump:
//!   cargo run -p planner-wikitext --release --example bench -- <dump dir> [runs]
//! The TS counterpart is bench/ts-bench.ts (needs a separate TS backend checkout since #95; see
//! its own doc comment). Reading and parsing the JSONL isn't timed.

#[path = "../tests/common/mod.rs"]
mod common;

use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(common::golden_dir);
    let runs: usize = args.next().and_then(|r| r.parse().ok()).unwrap_or(5);
    let records = common::records(&dir);
    let inputs: Vec<(&str, &serde_json::Value)> = records
        .iter()
        .map(|r| (r["title"].as_str().unwrap(), &r["input"]))
        .collect();
    let mut times = Vec::new();
    for run in 0..runs {
        let t = Instant::now();
        let mut written = 0;
        for (title, input) in &inputs {
            if common::compute(title, input).skipped.is_none() {
                written += 1;
            }
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        println!(
            "run {}: {} pages ({written} written) in {ms:.0} ms",
            run + 1,
            inputs.len()
        );
        times.push(ms);
    }
    times.sort_by(f64::total_cmp);
    println!(
        "median {:.0} ms, best {:.0} ms",
        times[times.len() / 2],
        times[0]
    );
}
