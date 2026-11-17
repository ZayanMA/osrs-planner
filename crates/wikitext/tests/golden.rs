//! Checks the Rust parsers against the TS ones, page by page: for every record of a golden dump
//! (backend/src/wiki/golden.ts), reproduces each recorded call and compares the result as JSON,
//! key order and number formatting included. Runs the committed sample (built from the fake wiki)
//! by default; set GOLDEN_DIR to a dump's folder to run a full one, e.g.
//!   GOLDEN_DIR=/path/to/dump cargo test -p planner-wikitext --release --test golden -- --nocapture

mod common;

use std::collections::BTreeMap;

use serde_json::Value;

/// The first place two JSON values differ, as a path and the two sides.
// Comparing the printed forms is deliberate (cmp_owned): numbers count as different when written differently.
#[allow(clippy::cmp_owned)]
fn first_difference(path: &str, want: &Value, got: &Value) -> Option<String> {
    match (want, got) {
        (Value::Object(a), Value::Object(b)) => {
            let (ka, kb): (Vec<_>, Vec<_>) = (a.keys().collect(), b.keys().collect());
            for k in &ka {
                match b.get(*k) {
                    None => return Some(format!("{path}.{k}: missing (want {})", short(&a[*k]))),
                    Some(v) => {
                        if let Some(d) = first_difference(&format!("{path}.{k}"), &a[*k], v) {
                            return Some(d);
                        }
                    }
                }
            }
            if let Some(k) = kb.iter().find(|k| !a.contains_key(**k)) {
                return Some(format!("{path}.{k}: unexpected (got {})", short(&b[*k])));
            }
            (ka != kb)
                .then(|| format!("{path}: key order differs\n    want {ka:?}\n    got  {kb:?}"))
        }
        (Value::Array(a), Value::Array(b)) => {
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                if let Some(d) = first_difference(&format!("{path}[{i}]"), x, y) {
                    return Some(d);
                }
            }
            (a.len() != b.len())
                .then(|| format!("{path}: length {} wanted, got {}", a.len(), b.len()))
        }
        (Value::String(a), Value::String(b)) if a != b => {
            Some(format!("{path}: strings differ\n{}", string_diff(a, b)))
        }
        // Numbers compare as written, so 1 and 1.0 differ as they would in the JSON files.
        _ if want.to_string() != got.to_string() => {
            Some(format!("{path}: want {}, got {}", short(want), short(got)))
        }
        _ => None,
    }
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 200 {
        format!("{}…", s.chars().take(200).collect::<String>())
    } else {
        s
    }
}

/// The two strings around where they start to differ, with the line it's on.
fn string_diff(a: &str, b: &str) -> String {
    let at = a
        .char_indices()
        .zip(b.chars())
        .find(|((_, x), y)| x != y)
        .map(|((i, _), _)| i)
        .unwrap_or(a.len().min(b.len()));
    let at = (0..=at)
        .rev()
        .find(|i| a.is_char_boundary(*i) && b.is_char_boundary(*i))
        .unwrap_or(0);
    let line = a[..at].matches('\n').count() + 1;
    let window = |s: &str| {
        let from = (0..=at.saturating_sub(80))
            .rev()
            .find(|i| s.is_char_boundary(*i))
            .unwrap_or(0);
        let to = (at + 120).min(s.len());
        let to = (to..=s.len())
            .find(|i| s.is_char_boundary(*i))
            .unwrap_or(s.len());
        format!("{:?}", &s[from..to])
    };
    format!(
        "    at line {line}, byte {at}\n    want …{}…\n    got  …{}…",
        window(a),
        window(b)
    )
}

#[test]
fn reports_differences_down_to_key_order_and_number_format() {
    let v = |s: &str| serde_json::from_str::<Value>(s).unwrap();
    assert!(
        first_difference(
            "f",
            &v(r#"{"a":1,"b":[1,"x"]}"#),
            &v(r#"{"a":1,"b":[1,"x"]}"#)
        )
        .is_none()
    );
    assert!(
        first_difference("f", &v(r#"{"a":1,"b":2}"#), &v(r#"{"b":2,"a":1}"#))
            .unwrap()
            .contains("key order")
    );
    assert!(first_difference("f", &v(r#"{"a":1}"#), &v(r#"{"a":1.0}"#)).is_some());
    assert!(
        first_difference("f", &v(r#"{"a":"x"}"#), &v(r#"{}"#))
            .unwrap()
            .contains("missing")
    );
    assert!(
        first_difference("f", &v(r#"["a\nb"]"#), &v(r#"["a\nc"]"#))
            .unwrap()
            .contains("line 2")
    );
}

#[test]
fn matches_the_ts_parsers_on_every_page() {
    let dir = common::golden_dir();
    let records = common::records(&dir);
    assert!(!records.is_empty(), "no records in {}", dir.display());

    // Per function: pages checked, pages differing, and the first difference.
    let mut checked: BTreeMap<String, usize> = BTreeMap::new();
    let mut failed: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut fail = |f: &str, title: &str, diff: String| {
        let e = failed
            .entry(f.to_string())
            .or_insert((0, format!("{title}: {diff}")));
        e.0 += 1;
    };

    for r in &records {
        let title = r["title"].as_str().unwrap();
        let computed = common::compute(title, &r["input"]);
        let got_outputs = common::outputs(&computed);
        *checked.entry("skipped".into()).or_default() += 1;
        let want_skip = r.get("skipped").and_then(Value::as_str);
        if want_skip != computed.skipped.as_deref() {
            fail(
                "skipped",
                title,
                format!("want {want_skip:?}, got {:?}", computed.skipped),
            );
        }
        let want = r.get("outputs").and_then(Value::as_object);
        let (Some(want), Some(got)) = (want, got_outputs.as_ref()) else {
            if want.is_some() != got_outputs.is_some() {
                fail(
                    "outputs",
                    title,
                    format!(
                        "want outputs: {}, got outputs: {}",
                        want.is_some(),
                        got_outputs.is_some()
                    ),
                );
            }
            continue;
        };
        for (f, w) in want {
            *checked.entry(f.clone()).or_default() += 1;
            match got.get(f) {
                None => fail(f, title, "not produced".into()),
                Some(g) => {
                    if let Some(d) = first_difference(f, w, g) {
                        fail(f, title, d);
                    }
                }
            }
        }
        for f in got.keys().filter(|k| !want.contains_key(*k)) {
            fail(
                f,
                title,
                "produced, but the TS output has no such key".into(),
            );
        }
    }

    println!("Golden dump {}: {} records", dir.display(), records.len());
    for (f, n) in &checked {
        let bad = failed.get(f).map_or(0, |e| e.0);
        println!("  {f:<24} {:>6} pages, {bad} differ", n);
    }
    if !failed.is_empty() {
        let report: Vec<String> = failed
            .iter()
            .map(|(f, (n, first))| format!("{f} ({n} pages differ), first:\n  {first}"))
            .collect();
        panic!("differences from the TS output:\n\n{}", report.join("\n\n"));
    }
}
