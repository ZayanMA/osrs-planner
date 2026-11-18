//! The bits of JavaScript behaviour the TS modules lean on without saying so: objects that keep
//! their keys in the order they were set, `JSON.stringify(x, null, 2)`, `trim()` and `.length` in
//! UTF-16 units, `toISOString()`, `randomUUID()`, Node's sorted `readdir`, and `localeCompare`.
//! Kept in one place so chats, plans and quests can be read side by side with their TS originals.

use serde_json::{Map, Value};
use std::cmp::Ordering;
use std::path::Path;

/// A JSON object as a JavaScript object holds it: keys in the order they were first set.
pub type Obj = Map<String, Value>;

/// `new Date().toISOString()`: UTC, milliseconds, a `Z` on the end.
pub fn now_iso() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// `randomUUID()`.
pub fn random_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// What `String.prototype.trim` strips: ECMAScript's WhiteSpace and LineTerminator. Not quite
/// Rust's `char::is_whitespace` (that has U+0085 and lacks U+FEFF).
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{A}' | '\u{B}' | '\u{C}' | '\u{D}' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

pub fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

pub fn trim_end(s: &str) -> &str {
    s.trim_end_matches(is_space)
}

/// `s.length`: UTF-16 code units.
pub fn len16(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `s.slice(0, n)` in UTF-16 units. Stops short rather than splitting a surrogate pair.
pub fn slice16(s: &str, n: usize) -> &str {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > n {
            return &s[..i];
        }
    }
    s
}

/// `s.replace(/\s+/g, " ")`.
pub fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_space = false;
    for c in s.chars() {
        if is_space(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// Whether a value is truthy, as `if (value)` sees it.
pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// A string field, when it is one.
pub fn get_str<'a>(o: &'a Obj, key: &str) -> Option<&'a str> {
    o.get(key).and_then(Value::as_str)
}

/// `delete o[key]`, leaving the other keys in order.
pub fn delete(o: &mut Obj, key: &str) {
    o.shift_remove(key);
}

/// `o[key] = value` where `value` may be `undefined`: an undefined value isn't written out by
/// `JSON.stringify`, so it's dropped here.
pub fn set_opt(o: &mut Obj, key: &str, value: Option<Value>) {
    match value {
        Some(v) => {
            o.insert(key.to_string(), v);
        }
        None => delete(o, key),
    }
}

/// A JSON number as JavaScript prints it: whole numbers without a ".0".
pub fn number(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 9_007_199_254_740_992.0 {
        Value::from(x as i64)
    } else {
        serde_json::Number::from_f64(x)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    }
}

/// `Number(v)` for the comparisons the checks make (`current >= check.level`).
pub fn to_f64(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::String(s)) => {
            let t = trim(s);
            if t.is_empty() {
                0.0
            } else {
                t.parse().unwrap_or(f64::NAN)
            }
        }
        _ => f64::NAN,
    }
}

/// A number as a template literal prints it.
pub fn num_str(x: f64) -> String {
    match number(x) {
        Value::Null if x.is_nan() => "NaN".into(),
        Value::Null if x > 0.0 => "Infinity".into(),
        Value::Null => "-Infinity".into(),
        v => v.to_string(),
    }
}

/// A value as a template literal prints it: `${v}`.
pub fn template(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::Null) => "null".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => num_str(n.as_f64().unwrap_or(f64::NAN)),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| match x {
                Value::Null => String::new(),
                other => template(Some(other)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".into(),
    }
}

/// Whole numbers that came back from serde as floats are written as JavaScript would.
fn normalise_numbers(v: &mut Value) {
    match v {
        Value::Number(n) if n.is_f64() => {
            let x = n.as_f64().unwrap_or(0.0);
            *v = number(x);
        }
        Value::Array(a) => a.iter_mut().for_each(normalise_numbers),
        Value::Object(o) => o.values_mut().for_each(normalise_numbers),
        _ => {}
    }
}

/// `JSON.stringify(value, null, 2)`.
pub fn stringify_pretty(value: &Value) -> String {
    let mut v = value.clone();
    normalise_numbers(&mut v);
    serde_json::to_string_pretty(&v).expect("a JSON value always serializes")
}

/// `JSON.stringify(value)`.
pub fn stringify(value: &Value) -> String {
    let mut v = value.clone();
    normalise_numbers(&mut v);
    serde_json::to_string(&v).expect("a JSON value always serializes")
}

/// `writeFile(file + ".tmp", JSON.stringify(value, null, 2)); rename(file + ".tmp", file)`, after
/// making the folder: a crash mid-write can't leave half a file.
pub fn write_json_atomic(file: &Path, value: &Value) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, stringify_pretty(value))?;
    std::fs::rename(&tmp, file)
}

/// The names in a folder, sorted by bytes: Node's `readdir` (libuv sorts `scandir`'s results with
/// `strcmp`), which decides the order of files whose sort keys tie.
pub fn read_dir_sorted(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut names: Vec<String> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    Ok(names)
}

/// Where a character sorts at the first level of the Unicode collation (the root locale that
/// `localeCompare` uses): spaces, then punctuation, then symbols, then digits, then letters, the
/// letters alphabetically whatever their case or accent.
fn primary(c: char) -> (u8, u32) {
    const PUNCTUATION: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
    if is_space(c) {
        return (0, c as u32);
    }
    if let Some(i) = PUNCTUATION.find(c) {
        return (1, i as u32);
    }
    if c.is_ascii_digit() {
        return (3, c as u32);
    }
    let base = fold_accent(c).to_lowercase().next().unwrap_or(c);
    if base.is_alphabetic() {
        return (4, base as u32);
    }
    (2, c as u32)
}

/// The letter under an accent, for the common Latin ones.
fn fold_accent(c: char) -> char {
    match c {
        'à'..='å' => 'a',
        'À'..='Å' => 'A',
        'ç' => 'c',
        'Ç' => 'C',
        'è'..='ë' => 'e',
        'È'..='Ë' => 'E',
        'ì'..='ï' => 'i',
        'Ì'..='Ï' => 'I',
        'ñ' => 'n',
        'Ñ' => 'N',
        'ò'..='ö' => 'o',
        'Ò'..='Ö' => 'O',
        'ù'..='ü' => 'u',
        'Ù'..='Ü' => 'U',
        'ý' | 'ÿ' => 'y',
        'Ý' => 'Y',
        _ => c,
    }
}

/// `a.localeCompare(b)` for the titles the app sorts: compares letters first (ignoring case and
/// accents), then accents, then case (lower case first), as ICU's root collation does.
pub fn locale_compare(a: &str, b: &str) -> Ordering {
    let pa: Vec<(u8, u32)> = a.chars().map(primary).collect();
    let pb: Vec<(u8, u32)> = b.chars().map(primary).collect();
    pa.cmp(&pb)
        .then_with(|| {
            let accents = |s: &str| s.chars().map(|c| fold_accent(c) != c).collect::<Vec<_>>();
            accents(a).cmp(&accents(b))
        })
        .then_with(|| {
            let cases = |s: &str| s.chars().map(char::is_uppercase).collect::<Vec<_>>();
            cases(a).cmp(&cases(b))
        })
        .then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_json_matches_json_stringify() {
        let v: Value =
            serde_json::from_str(r#"{"b":1,"a":[],"c":{},"d":[1,"x"],"e":2.0}"#).unwrap();
        assert_eq!(
            stringify_pretty(&v),
            "{\n  \"b\": 1,\n  \"a\": [],\n  \"c\": {},\n  \"d\": [\n    1,\n    \"x\"\n  ],\n  \"e\": 2\n}"
        );
    }

    #[test]
    fn utf16_helpers() {
        assert_eq!(len16("a😀"), 3);
        assert_eq!(slice16("a😀b", 2), "a");
        assert_eq!(slice16("abc", 2), "ab");
        assert_eq!(trim("\u{FEFF} x \u{A0}"), "x");
    }

    #[test]
    fn locale_order() {
        let mut v = vec!["b", "A", "a", "'Ab'", "1x", "Ab", "a b"];
        v.sort_by(|a, b| locale_compare(a, b));
        assert_eq!(v, vec!["'Ab'", "1x", "a", "A", "a b", "Ab", "b"]);
    }

    /// Compares [`locale_compare`] with Node's `localeCompare` on a list sorted by it: set
    /// LOCALE_PROBE to a folder with `titles.txt` and Node's order in `titles.sorted`.
    #[test]
    #[ignore]
    fn matches_node_on_a_title_list() {
        let dir = std::env::var("LOCALE_PROBE").unwrap();
        let titles = std::fs::read_to_string(format!("{dir}/titles.txt")).unwrap();
        let want = std::fs::read_to_string(format!("{dir}/titles.sorted")).unwrap();
        let mut got: Vec<&str> = titles.lines().collect();
        got.sort_by(|a, b| locale_compare(a, b));
        let want: Vec<&str> = want.lines().collect();
        let diffs: Vec<String> = got
            .iter()
            .zip(&want)
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .take(15)
            .map(|(i, (a, b))| format!("{i}: got {a:?} want {b:?}"))
            .collect();
        assert!(diffs.is_empty(), "{}", diffs.join("\n"));
    }
}
