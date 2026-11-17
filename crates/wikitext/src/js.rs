//! The bits of JavaScript semantics the TS parsers lean on, so the port can say what it means once
//! instead of at every call: JS regexes (translated to the `regex`/`fancy-regex` crates), `trim`,
//! `Number()`, number printing, UTF-16 lengths and object key order.
//!
//! Strings stay UTF-8 here and offsets are byte offsets; wherever the TS code's result depends on
//! a UTF-16 length (a cutoff such as `.slice(0, 300)`, or an offset it returns), the port counts
//! UTF-16 units explicitly with the helpers below.

use std::sync::OnceLock;

use indexmap::IndexMap;
use serde::ser::{Serialize, SerializeMap, Serializer};

// --- Whitespace ------------------------------------------------------------------------------

/// JS's `\s` and what `trim()` removes: WhiteSpace and LineTerminator. Unlike Rust's
/// `char::is_whitespace` (Unicode White_Space) it includes U+FEFF and excludes U+0085.
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// `String.prototype.trim`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `String.prototype.trimEnd`.
pub fn trim_end(s: &str) -> &str {
    s.trim_end_matches(is_space)
}

/// `s.replace(/\s+/g, " ")`, which the parsers run on nearly every fragment; by hand it's several
/// times faster than through the regex engine.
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

/// `String.prototype.trimStart`.
pub fn trim_start(s: &str) -> &str {
    s.trim_start_matches(is_space)
}

// --- UTF-16 ----------------------------------------------------------------------------------

/// `.length`: UTF-16 code units, not bytes or chars.
pub fn len16(s: &str) -> usize {
    if s.is_ascii() {
        return s.len();
    }
    s.chars().map(char::len_utf16).sum()
}

/// The byte offset of UTF-16 offset `n` (clamped to the end). An offset inside a surrogate pair,
/// where JS would split the pair and keep a lone surrogate, rounds down to the char's start: a Rust
/// string can't hold half a char.
pub fn byte16(s: &str, n: usize) -> usize {
    if s.is_ascii() {
        return n.min(s.len());
    }
    let mut units = 0;
    for (i, c) in s.char_indices() {
        if units + c.len_utf16() > n {
            return i;
        }
        units += c.len_utf16();
    }
    s.len()
}

/// `s.slice(0, n)` with `n` in UTF-16 units.
pub fn slice16_to(s: &str, n: usize) -> &str {
    &s[..byte16(s, n)]
}

/// The UTF-16 offset of byte offset `byte`, for offsets the TS functions return.
pub fn offset16(s: &str, byte: usize) -> usize {
    if s.is_ascii() {
        byte
    } else {
        len16(&s[..byte])
    }
}

/// `s.charAt(0).toUpperCase() + s.slice(1)`. `charAt(0)` is one UTF-16 unit, so a first char outside
/// the BMP is half a surrogate pair, which toUpperCase leaves alone.
pub fn upper_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.len_utf16() == 1 => {
            let mut out: String = c.to_uppercase().collect();
            out.push_str(chars.as_str());
            out
        }
        _ => s.to_string(),
    }
}

/// `toLowerCase()`. Rust's `str::to_lowercase` applies the same full mappings, final sigma included.
pub fn lower(s: &str) -> String {
    s.to_lowercase()
}

// --- Numbers ---------------------------------------------------------------------------------

/// `Number(s)`: whitespace-trimmed, "" is 0, hex/octal/binary prefixes, "Infinity", and NaN for
/// anything with trailing junk (unlike parseFloat). Rust's `f64::from_str` also accepts "inf" and
/// "nan", which JS doesn't, so the decimal grammar is checked here first.
pub fn number(s: &str) -> f64 {
    let t = trim(s);
    if t.is_empty() {
        return 0.0;
    }
    let radix = |digits: &str, base: u32| -> f64 {
        if digits.is_empty() {
            return f64::NAN;
        }
        let mut v = 0f64;
        for c in digits.chars() {
            match c.to_digit(base) {
                Some(d) => v = v * base as f64 + d as f64,
                None => return f64::NAN,
            }
        }
        v
    };
    let lower_prefix = t.get(..2).map(|p| p.to_ascii_lowercase());
    match lower_prefix.as_deref() {
        Some("0x") => return radix(&t[2..], 16),
        Some("0o") => return radix(&t[2..], 8),
        Some("0b") => return radix(&t[2..], 2),
        _ => {}
    }
    let (sign, body) = match t.as_bytes()[0] {
        b'+' => (1.0, &t[1..]),
        b'-' => (-1.0, &t[1..]),
        _ => (1.0, t),
    };
    if body == "Infinity" {
        return sign * f64::INFINITY;
    }
    let b = body.as_bytes();
    let mut i = 0;
    let int_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - int_start;
    let mut frac_digits = 0;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let f = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        frac_digits = i - f;
    }
    if int_digits == 0 && frac_digits == 0 {
        return f64::NAN;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let e = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == e {
            return f64::NAN;
        }
    }
    if i != b.len() {
        return f64::NAN;
    }
    // The grammar is now a plain decimal literal, which Rust parses with correct rounding like JS.
    let normal = if body.starts_with('.') {
        format!("0{body}")
    } else {
        body.to_string()
    };
    let normal = normal.replace(".e", ".0e").replace(".E", ".0E");
    let normal = if normal.ends_with('.') {
        format!("{normal}0")
    } else {
        normal
    };
    sign * normal.parse::<f64>().unwrap_or(f64::NAN)
}

/// `Number.isInteger`.
pub fn is_integer(x: f64) -> bool {
    x.is_finite() && x.fract() == 0.0
}

/// `Math.round`: halves round up (towards +Infinity), not away from zero like `f64::round`.
pub fn math_round(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let r = x.floor();
    if x - r >= 0.5 { r + 1.0 } else { r }
}

/// `String(x)` for a number (Number::toString): shortest round-trip digits, plain notation for
/// exponents from -7 to 20, exponent notation ("1e-7", "1.5e+21") beyond.
pub fn number_to_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    if x == 0.0 {
        return "0".into(); // -0 prints as "0" too.
    }
    let neg = x < 0.0;
    // Rust's `{:e}` gives the shortest digits that round-trip, as JS does: "1.953125e-3".
    let e = format!("{:e}", x.abs());
    let (mantissa, exp) = e.split_once('e').unwrap();
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let n = exp.parse::<i32>().unwrap() + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let sign = if n - 1 < 0 { "-" } else { "+" };
        let rest = if k > 1 {
            format!(".{}", &digits[1..])
        } else {
            String::new()
        };
        format!("{}{rest}e{sign}{}", &digits[..1], (n - 1).abs())
    };
    if neg { format!("-{body}") } else { body }
}

/// A JS number in output, serialised as JSON.stringify writes it: integers without a fraction,
/// other values in JS's notation (serde_json's own float formatting differs for some exponents,
/// e.g. 5e-6, which JS writes as 0.000005), and NaN or Infinity as null.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JsNumber(pub f64);

impl Serialize for JsNumber {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let x = self.0;
        if !x.is_finite() {
            return s.serialize_none();
        }
        if x.fract() == 0.0 && x.abs() < 9.0e15 {
            return s.serialize_i64(x as i64);
        }
        let raw = serde_json::value::RawValue::from_string(number_to_string(x))
            .map_err(serde::ser::Error::custom)?;
        raw.serialize(s)
    }
}

// --- Objects ---------------------------------------------------------------------------------

/// A plain JS object used as a string map (`Record<string, string>`). Its keys iterate, and so
/// serialise, in JS's order: array-index keys ("0", "1", "12") first in ascending numeric order,
/// then the rest in insertion order. Setting "__proto__" on a plain object with a non-object value
/// does nothing, so it's dropped here too.
#[derive(Clone, Debug, PartialEq)]
pub struct JsObject<V> {
    map: IndexMap<String, V>,
}

impl<V> Default for JsObject<V> {
    fn default() -> Self {
        Self {
            map: IndexMap::new(),
        }
    }
}

/// An "array index" key, which JS orders before every other key.
fn array_index(k: &str) -> Option<u32> {
    if k == "0" {
        return Some(0);
    }
    if k.is_empty() || k.len() > 10 || !k.bytes().all(|b| b.is_ascii_digit()) || k.starts_with('0')
    {
        return None;
    }
    let v: u64 = k.parse().ok()?;
    (v < u32::MAX as u64).then_some(v as u32)
}

impl<V> JsObject<V> {
    pub fn new() -> Self {
        Self::default()
    }

    /// `obj[k] = v`: a new key goes last (among non-index keys), an existing one keeps its place.
    pub fn set(&mut self, k: impl Into<String>, v: V) {
        let k = k.into();
        if k == "__proto__" {
            return;
        }
        self.map.insert(k, v);
    }

    /// `obj[k] ??= v`.
    pub fn set_default(&mut self, k: impl Into<String>, v: V) {
        let k = k.into();
        if k == "__proto__" || self.map.contains_key(&k) {
            return;
        }
        self.map.insert(k, v);
    }

    pub fn get(&self, k: &str) -> Option<&V> {
        self.map.get(k)
    }

    pub fn get_mut(&mut self, k: &str) -> Option<&mut V> {
        self.map.get_mut(k)
    }

    pub fn contains_key(&self, k: &str) -> bool {
        self.map.contains_key(k)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// `Object.entries(obj)`, in JS key order.
    pub fn entries(&self) -> Vec<(&String, &V)> {
        let mut index: Vec<(u32, (&String, &V))> = Vec::new();
        let mut rest = Vec::with_capacity(self.map.len());
        for (k, v) in &self.map {
            match array_index(k) {
                Some(n) => index.push((n, (k, v))),
                None => rest.push((k, v)),
            }
        }
        if index.is_empty() {
            return rest;
        }
        index.sort_by_key(|(n, _)| *n);
        index.into_iter().map(|(_, e)| e).chain(rest).collect()
    }
}

impl<V: Serialize> Serialize for JsObject<V> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let entries = self.entries();
        let mut m = s.serialize_map(Some(entries.len()))?;
        for (k, v) in entries {
            m.serialize_entry(k, v)?;
        }
        m.end()
    }
}

/// `[...new Set(xs)]`: the first of each, in order.
pub fn unique(xs: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::with_capacity(xs.len());
    xs.into_iter().filter(|x| seen.insert(x.clone())).collect()
}

// --- Regexes ---------------------------------------------------------------------------------

/// JS's `\s` as the inside of a character class.
const SPACE: &str =
    r"\t\n\x0B\x0C\r \xA0\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";
/// JS line terminators other than "\n", which the fast multiline translation ignores.
const OTHER_TERMINATORS: [char; 3] = ['\r', '\u{2028}', '\u{2029}'];

enum Engine {
    Plain(regex::Regex),
    Fancy(fancy_regex::Regex),
}

impl Engine {
    fn build(pattern: &str, fancy: bool) -> Result<Engine, String> {
        if fancy {
            fancy_regex::RegexBuilder::new(pattern)
                .backtrack_limit(usize::MAX)
                .build()
                .map(Engine::Fancy)
                .map_err(|e| e.to_string())
        } else {
            regex::RegexBuilder::new(pattern)
                .size_limit(1 << 28)
                .build()
                .map(Engine::Plain)
                .map_err(|e| e.to_string())
        }
    }

    fn captures_at(&self, hay: &str, at: usize) -> Option<Vec<Option<(usize, usize)>>> {
        match self {
            Engine::Plain(r) => r.captures_at(hay, at).map(|c| {
                (0..c.len())
                    .map(|i| c.get(i).map(|m| (m.start(), m.end())))
                    .collect()
            }),
            Engine::Fancy(r) => r.captures_from_pos(hay, at).ok().flatten().map(|c| {
                (0..c.len())
                    .map(|i| c.get(i).map(|m| (m.start(), m.end())))
                    .collect()
            }),
        }
    }

    fn find_at(&self, hay: &str, at: usize) -> Option<(usize, usize)> {
        match self {
            Engine::Plain(r) => r.find_at(hay, at).map(|m| (m.start(), m.end())),
            Engine::Fancy(r) => r
                .find_from_pos(hay, at)
                .ok()
                .flatten()
                .map(|m| (m.start(), m.end())),
        }
    }
}

/// A JS regex, matched with JS semantics as far as the TS code's patterns need:
/// - `\d`, `\w` and `\b` are ASCII (Rust's are Unicode), `\s` is JS's set (see [`is_space`]);
/// - `.` doesn't match any JS line terminator ("\r", U+2028, U+2029 as well as "\n");
/// - without the m flag `^`/`$` are the very start/end; with it they're line starts/ends, where a
///   line also ends at "\r", U+2028 or U+2029. Those are rare (the wiki normalises "\r\n"), so the
///   pattern is compiled for "\n" only, plus a slower lookaround version used only on text holding
///   one of the others;
/// - lookarounds and backreferences go to fancy-regex, everything else to the regex crate. Both
///   are leftmost-first (backtracking-style) like JS, so lazy quantifiers and alternations pick the
///   same match.
///
/// Not reproduced: JS case-insensitive matching without the u flag compares by toUpperCase,
/// while Rust uses Unicode simple case folding, so with the i flag Rust also matches "k" against
/// U+212A KELVIN SIGN and "s" against U+017F LONG S (and puts them in `\w`). Neither occurs in the
/// wiki dumps checked.
pub struct Re {
    fast: Engine,
    /// Compiled on first use, when the m flag's `^`/`$` meet a line terminator other than "\n".
    slow: Option<(String, OnceLock<Engine>)>,
}

/// One match: byte ranges of each group, `None` for a group that didn't take part.
pub struct Caps<'h> {
    hay: &'h str,
    locs: Vec<Option<(usize, usize)>>,
}

impl<'h> Caps<'h> {
    /// Group `i`'s text; `None` when it didn't match (JS's undefined).
    pub fn get(&self, i: usize) -> Option<&'h str> {
        self.locs
            .get(i)
            .copied()
            .flatten()
            .map(|(a, b)| &self.hay[a..b])
    }

    /// Group `i`'s text, or "" (JS's `m[i] ?? ""`).
    pub fn str(&self, i: usize) -> &'h str {
        self.get(i).unwrap_or("")
    }

    pub fn range(&self, i: usize) -> Option<(usize, usize)> {
        self.locs.get(i).copied().flatten()
    }

    /// The whole match.
    pub fn m0(&self) -> &'h str {
        self.str(0)
    }

    /// Where the match starts (`m.index`, as a byte offset).
    pub fn start(&self) -> usize {
        self.locs[0].unwrap().0
    }

    pub fn end(&self) -> usize {
        self.locs[0].unwrap().1
    }

    fn groups(&self) -> usize {
        self.locs.len() - 1
    }
}

fn escape_class_char(c: char, out: &mut String) {
    // Rust classes nest ("[a[b]]") and have set operators ("&&", "--", "~~"); JS's don't.
    if matches!(c, '[' | ']' | '\\' | '&' | '~' | '^' | '-') {
        out.push('\\');
    }
    out.push(c);
}

/// Reads `\uXXXX` / `\xHH` hex after the letter at `i`; returns the char and the index after it.
fn hex_escape(chars: &[char], i: usize, len: usize) -> Option<(char, usize)> {
    let hex: String = chars.get(i + 1..i + 1 + len)?.iter().collect();
    let v = u32::from_str_radix(&hex, 16).ok()?;
    Some((char::from_u32(v)?, i + 1 + len))
}

fn push_literal(c: char, out: &mut String) {
    if c.is_ascii_punctuation() || c == ' ' {
        if regex_syntax_meta(c) {
            out.push('\\');
        }
        out.push(c);
    } else {
        out.push_str(&format!("\\x{{{:X}}}", c as u32));
    }
}

fn regex_syntax_meta(c: char) -> bool {
    matches!(
        c,
        '\\' | '.'
            | '+'
            | '*'
            | '?'
            | '('
            | ')'
            | '|'
            | '['
            | ']'
            | '{'
            | '}'
            | '^'
            | '$'
            | '#'
            | '&'
            | '-'
            | '~'
    )
}

/// Translates a JS regex source to Rust syntax. Returns the pattern and whether it needs fancy-regex.
fn translate(src: &str, flags: &str, slow: bool) -> (String, bool) {
    let multiline = flags.contains('m');
    let dotall = flags.contains('s');
    let mut out = String::with_capacity(src.len() * 2);
    let mut fancy = slow && multiline;
    if flags.contains('i') {
        out.push_str("(?i)");
    }
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                let Some(&d) = chars.get(i + 1) else {
                    out.push_str(r"\\");
                    break;
                };
                i += 2;
                match d {
                    'd' => out.push_str("[0-9]"),
                    'D' => out.push_str("[^0-9]"),
                    'w' => out.push_str("[0-9A-Za-z_]"),
                    'W' => out.push_str("[^0-9A-Za-z_]"),
                    's' => out.push_str(&format!("[{SPACE}]")),
                    'S' => out.push_str(&format!("[^{SPACE}]")),
                    'b' => out.push_str(r"(?-u:\b)"),
                    'B' => out.push_str(r"(?-u:\B)"),
                    '1'..='9' => {
                        let mut n = d.to_string();
                        while i < chars.len() && chars[i].is_ascii_digit() {
                            n.push(chars[i]);
                            i += 1;
                        }
                        out.push_str(&format!("\\{n}"));
                        fancy = true;
                    }
                    'n' => out.push_str(r"\n"),
                    't' => out.push_str(r"\t"),
                    'r' => out.push_str(r"\r"),
                    'f' => out.push_str(r"\x0C"),
                    'v' => out.push_str(r"\x0B"),
                    '0' => out.push_str(r"\x00"),
                    'u' | 'x' => match hex_escape(&chars, i - 1, if d == 'u' { 4 } else { 2 }) {
                        Some((ch, next)) => {
                            push_literal(ch, &mut out);
                            i = next;
                        }
                        None => push_literal(d, &mut out),
                    },
                    other => push_literal(other, &mut out),
                }
                continue;
            }
            '[' => {
                let mut j = i + 1;
                let negated = chars.get(j) == Some(&'^');
                if negated {
                    j += 1;
                }
                // In JS "[]" matches nothing and "[^]" matches anything.
                if chars.get(j) == Some(&']') {
                    out.push_str(if negated { r"[\s\S]" } else { r"[^\s\S]" });
                    i = j + 1;
                    continue;
                }
                let mut class = String::from(if negated { "[^" } else { "[" });
                while j < chars.len() && chars[j] != ']' {
                    let e = chars[j];
                    if e == '\\' && j + 1 < chars.len() {
                        let d = chars[j + 1];
                        j += 2;
                        match d {
                            'd' => class.push_str("0-9"),
                            'w' => class.push_str("0-9A-Za-z_"),
                            's' => class.push_str(SPACE),
                            'D' => class.push_str("[^0-9]"),
                            'W' => class.push_str("[^0-9A-Za-z_]"),
                            'S' => class.push_str(&format!("[^{SPACE}]")),
                            'b' => class.push_str(r"\x08"),
                            'n' => class.push_str(r"\n"),
                            't' => class.push_str(r"\t"),
                            'r' => class.push_str(r"\r"),
                            'f' => class.push_str(r"\x0C"),
                            'v' => class.push_str(r"\x0B"),
                            '0' => class.push_str(r"\x00"),
                            'u' | 'x' => {
                                match hex_escape(&chars, j - 1, if d == 'u' { 4 } else { 2 }) {
                                    Some((ch, next)) => {
                                        escape_class_char(ch, &mut class);
                                        j = next;
                                    }
                                    None => escape_class_char(d, &mut class),
                                }
                            }
                            other => escape_class_char(other, &mut class),
                        }
                        continue;
                    }
                    // A "-" between two members is a range in both; anywhere else escape it.
                    if e == '-'
                        && j > i + 1 + negated as usize
                        && chars.get(j + 1).is_some_and(|n| *n != ']')
                    {
                        class.push('-');
                    } else {
                        escape_class_char(e, &mut class);
                    }
                    j += 1;
                }
                class.push(']');
                out.push_str(&class);
                i = j + 1;
                continue;
            }
            '.' => out.push_str(if dotall {
                r"(?s:.)"
            } else {
                r"[^\n\r\x{2028}\x{2029}]"
            }),
            '^' => out.push_str(match (multiline, slow) {
                (false, _) => r"\A",
                (true, false) => r"(?m:^)",
                (true, true) => r"(?:(?m:^)|(?<=\r)|(?<=\x{2028})|(?<=\x{2029}))",
            }),
            '$' => out.push_str(match (multiline, slow) {
                (false, _) => r"\z",
                (true, false) => r"(?m:$)",
                (true, true) => r"(?:(?m:$)|(?=[\r\x{2028}\x{2029}]))",
            }),
            '(' => {
                let rest: String = chars[i + 1..chars.len().min(i + 4)].iter().collect();
                if rest.starts_with("?=")
                    || rest.starts_with("?!")
                    || rest.starts_with("?<=")
                    || rest.starts_with("?<!")
                {
                    fancy = true;
                }
                out.push('(');
            }
            '{' => {
                // A quantifier "{n}", "{n,}" or "{n,m}"; any other "{" is a literal in JS.
                let rest: String = chars[i..].iter().take(24).collect();
                let q = rest.find('}').map(|e| &rest[..=e]).filter(|q| {
                    let inner = &q[1..q.len() - 1];
                    let (a, b) = inner.split_once(',').unwrap_or((inner, ""));
                    !a.is_empty()
                        && a.bytes().all(|x| x.is_ascii_digit())
                        && b.bytes().all(|x| x.is_ascii_digit())
                });
                match q {
                    Some(q) => {
                        out.push_str(q);
                        i += q.chars().count();
                        continue;
                    }
                    None => out.push_str(r"\{"),
                }
            }
            '}' => out.push_str(r"\}"),
            '#' | '&' | '~' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
        i += 1;
    }
    if fancy {
        // fancy-regex can't turn Unicode off for ASCII word boundaries, so spell them out.
        let w = "[0-9A-Za-z_]";
        out = out
            .replace(r"(?-u:\b)", &format!("(?:(?<={w})(?!{w})|(?<!{w})(?={w}))"))
            .replace(r"(?-u:\B)", &format!("(?:(?<={w})(?={w})|(?<!{w})(?!{w}))"));
    }
    (out, fancy)
}

impl Re {
    /// Compiles JS regex source `src` with JS `flags` ("g" and "y" don't change what's matched here;
    /// global behaviour is chosen by the method used).
    pub fn new(src: &str, flags: &str) -> Result<Re, String> {
        let (fast, fancy) = translate(src, flags, false);
        let (slow, _) = translate(src, flags, true);
        let engine = Engine::build(&fast, fancy)?;
        let slow = (flags.contains('m') && slow != fast).then(|| (slow, OnceLock::new()));
        Ok(Re { fast: engine, slow })
    }

    fn engine(&self, hay: &str) -> &Engine {
        match &self.slow {
            Some((pattern, cell)) if hay.contains(OTHER_TERMINATORS) => cell.get_or_init(|| {
                Engine::build(pattern, true).expect("the slow form of a valid regex compiles")
            }),
            _ => &self.fast,
        }
    }

    /// `re.test(hay)` for a regex without the g flag.
    pub fn is_match(&self, hay: &str) -> bool {
        self.engine(hay).find_at(hay, 0).is_some()
    }

    /// `hay.search(re)`, as a byte offset.
    pub fn search(&self, hay: &str) -> Option<usize> {
        self.engine(hay).find_at(hay, 0).map(|m| m.0)
    }

    /// The first match's range.
    pub fn find(&self, hay: &str) -> Option<(usize, usize)> {
        self.engine(hay).find_at(hay, 0)
    }

    /// `re.exec(hay)` for a regex without the g flag.
    pub fn exec<'h>(&self, hay: &'h str) -> Option<Caps<'h>> {
        self.exec_at(hay, 0)
    }

    /// `re.exec(hay)` with `lastIndex = at` (a byte offset): `^` and `\b` still see what's before it.
    pub fn exec_at<'h>(&self, hay: &'h str, at: usize) -> Option<Caps<'h>> {
        self.engine(hay)
            .captures_at(hay, at)
            .map(|locs| Caps { hay, locs })
    }

    /// `[...hay.matchAll(re)]`: after an empty match the search moves on one char (JS moves one
    /// UTF-16 unit, which only differs for an empty match before a char outside the BMP).
    pub fn match_all<'h>(&self, hay: &'h str) -> Vec<Caps<'h>> {
        let engine = self.engine(hay);
        let mut out = Vec::new();
        let mut at = 0;
        while at <= hay.len() {
            let Some(locs) = engine.captures_at(hay, at) else {
                break;
            };
            let (s, e) = locs[0].unwrap();
            at = if e == s {
                e + hay[e..].chars().next().map_or(1, char::len_utf8)
            } else {
                e
            };
            out.push(Caps { hay, locs });
        }
        out
    }

    /// The ranges `match_all` would return, without the groups (much cheaper to find).
    pub fn find_all(&self, hay: &str) -> Vec<(usize, usize)> {
        let engine = self.engine(hay);
        let mut out = Vec::new();
        let mut at = 0;
        while at <= hay.len() {
            let Some((s, e)) = engine.find_at(hay, at) else {
                break;
            };
            at = if e == s {
                e + hay[e..].chars().next().map_or(1, char::len_utf8)
            } else {
                e
            };
            out.push((s, e));
        }
        out
    }

    /// `hay.replace(/…/g, literal)` for a replacement without any `$`.
    fn replace_all_literal(&self, hay: &str, with: &str) -> String {
        let matches = self.find_all(hay);
        if matches.is_empty() {
            return hay.to_string();
        }
        let mut out = String::with_capacity(hay.len());
        let mut last = 0;
        for (s, e) in matches {
            out.push_str(&hay[last..s]);
            out.push_str(with);
            last = e;
        }
        out.push_str(&hay[last..]);
        out
    }

    /// `hay.replace(re, f)` (first match only) or, with `all`, `hay.replace(/…/g, f)`.
    fn replace_with(&self, hay: &str, all: bool, mut f: impl FnMut(&Caps) -> String) -> String {
        let matches = if all {
            self.match_all(hay)
        } else {
            self.exec(hay).into_iter().collect()
        };
        if matches.is_empty() {
            return hay.to_string();
        }
        let mut out = String::with_capacity(hay.len());
        let mut last = 0;
        for m in &matches {
            out.push_str(&hay[last..m.start()]);
            out.push_str(&f(m));
            last = m.end();
        }
        out.push_str(&hay[last..]);
        out
    }

    /// `hay.replace(re, f)`, first match only.
    pub fn replace_fn(&self, hay: &str, f: impl FnMut(&Caps) -> String) -> String {
        self.replace_with(hay, false, f)
    }

    /// `hay.replace(/…/g, f)`.
    pub fn replace_all_fn(&self, hay: &str, f: impl FnMut(&Caps) -> String) -> String {
        self.replace_with(hay, true, f)
    }

    /// `hay.replace(re, "…")`, first match only, with JS's `$1`, `$&`, `$$`… in the replacement.
    pub fn replace(&self, hay: &str, template: &str) -> String {
        self.replace_with(hay, false, |m| expand(template, m))
    }

    /// `hay.replace(/…/g, "…")`.
    pub fn replace_all(&self, hay: &str, template: &str) -> String {
        if !template.contains('$') {
            return self.replace_all_literal(hay, template);
        }
        self.replace_with(hay, true, |m| expand(template, m))
    }

    /// `hay.split(re)` for a regex without capture groups that can't match "".
    pub fn split<'h>(&self, hay: &'h str) -> Vec<&'h str> {
        let mut out = Vec::new();
        let mut last = 0;
        for (s, e) in self.find_all(hay) {
            if s == e {
                continue;
            }
            out.push(&hay[last..s]);
            last = e;
        }
        out.push(&hay[last..]);
        out
    }
}

/// A JS replacement string: `$$`, `$&`, `` $` ``, `$'`, and `$n`/`$nn` for groups that exist
/// (two digits when that group exists, else one); anything else stays as written.
fn expand(template: &str, m: &Caps) -> String {
    if !template.contains('$') {
        return template.to_string();
    }
    let b = template.as_bytes();
    let mut out = String::with_capacity(template.len());
    let mut i = 0;
    let mut lit = 0;
    while i < b.len() {
        if b[i] != b'$' || i + 1 >= b.len() {
            i += 1;
            continue;
        }
        let next = b[i + 1];
        let (rep, len): (Option<&str>, usize) = match next {
            b'$' => (Some("$"), 2),
            b'&' => (Some(m.m0()), 2),
            b'`' => (Some(&m.hay[..m.start()]), 2),
            b'\'' => (Some(&m.hay[m.end()..]), 2),
            b'0'..=b'9' => {
                let one = (next - b'0') as usize;
                let two = b
                    .get(i + 2)
                    .filter(|d| d.is_ascii_digit())
                    .map(|d| one * 10 + (d - b'0') as usize);
                match two {
                    Some(n) if n >= 1 && n <= m.groups() => (Some(m.str(n)), 3),
                    _ if one >= 1 && one <= m.groups() => (Some(m.str(one)), 2),
                    _ => (None, 0),
                }
            }
            _ => (None, 0),
        };
        match rep {
            Some(r) => {
                out.push_str(&template[lit..i]);
                out.push_str(r);
                i += len;
                lit = i;
            }
            None => i += 1,
        }
    }
    out.push_str(&template[lit..]);
    out
}

/// A lazily compiled JS regex in a static: `re!(r"src", "flags")`.
#[macro_export]
macro_rules! re {
    ($src:expr) => {
        $crate::re!($src, "")
    };
    ($src:expr, $flags:expr) => {{
        static RE: ::std::sync::OnceLock<$crate::js::Re> = ::std::sync::OnceLock::new();
        RE.get_or_init(|| $crate::js::Re::new($src, $flags).expect("valid regex"))
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_parse_like_js() {
        assert_eq!(number(""), 0.0);
        assert_eq!(number("  12 "), 12.0);
        assert_eq!(number("0x10"), 16.0);
        assert_eq!(number("1e3"), 1000.0);
        assert_eq!(number(".5"), 0.5);
        assert_eq!(number("5."), 5.0);
        assert!(number("1,000").is_nan());
        assert!(number("inf").is_nan());
        assert!(number("12abc").is_nan());
        assert_eq!(number("-Infinity"), f64::NEG_INFINITY);
    }

    #[test]
    fn numbers_print_like_js() {
        assert_eq!(number_to_string(1.0), "1");
        assert_eq!(number_to_string(0.5), "0.5");
        assert_eq!(number_to_string(5e-6), "0.000005");
        assert_eq!(number_to_string(1e-7), "1e-7");
        assert_eq!(number_to_string(1.5e21), "1.5e+21");
        assert_eq!(number_to_string(123456.789), "123456.789");
        assert_eq!(math_round(2.5), 3.0);
        assert_eq!(math_round(-2.5), -2.0);
    }

    #[test]
    fn keys_order_like_js() {
        let mut o = JsObject::new();
        o.set("b", 1);
        o.set("2", 2);
        o.set("a", 3);
        o.set("1", 4);
        o.set("b", 5);
        let keys: Vec<_> = o
            .entries()
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        assert_eq!(keys, ["1=4", "2=2", "b=5", "a=3"]);
    }

    #[test]
    fn regexes_match_like_js() {
        assert!(Re::new(r"^a$", "m").unwrap().is_match("x\na\ny"));
        assert!(Re::new(r"^a$", "m").unwrap().is_match("x\ra\ry"));
        assert!(!Re::new(r"a.b", "").unwrap().is_match("a\rb"));
        assert!(Re::new(r"a\b", "").unwrap().is_match("aé"));
        assert!(Re::new(r"(?=a)a\b", "").unwrap().is_match("aé"));
        assert!(Re::new(r"\s", "").unwrap().is_match("\u{feff}"));
        assert!(!Re::new(r"\s", "").unwrap().is_match("\u{85}"));
        assert!(Re::new(r"(?=a)a\b", "").unwrap().is_match("a"));
        assert_eq!(
            Re::new(r"(\w)(\w)", "g")
                .unwrap()
                .replace_all("abcd", "$2$1$$"),
            "ba$dc$"
        );
        assert_eq!(
            Re::new(r"[[\]]", "g").unwrap().replace_all("a[b]c", ""),
            "abc"
        );
        assert_eq!(Re::new(r"{{x}}", "").unwrap().replace("a{{x}}", "-"), "a-");
        assert_eq!(Re::new(r"[^]*", "").unwrap().find("a\nb"), Some((0, 3)));
    }
}
