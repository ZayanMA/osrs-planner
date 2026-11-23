//! Just enough of zod 4 to check request bodies and tool input the way `index.ts`, `plans.ts`
//! and `quests.ts` declare them, with zod's own issues: some routes answer with the first issue's
//! message, and `POST /api/chats/:id/messages` with the whole list (`error.message`, the issues
//! as pretty JSON), so the issue objects are built key for key as zod builds them.
//!
//! Parsing works like zod's: unknown object keys are dropped, `.trim()` strings come out trimmed,
//! keys come out in the schema's order, and every failing field is reported, not just the first.

use crate::js::{self, Obj};
use regex::Regex;
use serde_json::{Value, json};

#[derive(Clone)]
pub enum Z {
    Str(Str),
    Num(Num),
    Bool,
    /// `z.enum([...])`.
    Enum(Vec<String>),
    /// `z.literal(value)`.
    Literal(Value),
    /// `z.union([...])`: the first option that parses wins.
    Union(Vec<Z>),
    /// `z.discriminatedUnion(key, [...])`; each option is an object with `key` as a literal.
    Tagged(&'static str, Vec<(&'static str, Z)>),
    Array(Box<Z>, Option<usize>, Option<usize>),
    Object(Vec<(&'static str, Z)>),
    Optional(Box<Z>),
    Nullable(Box<Z>),
}

#[derive(Clone, Default)]
pub struct Str {
    pub trim: bool,
    pub min: Option<usize>,
    pub max: Option<usize>,
    /// The regex, and its source as JavaScript prints it (`/^[\w-]{1,40}$/`).
    pub regex: Option<(Regex, &'static str)>,
    pub url: bool,
}

#[derive(Clone, Default)]
pub struct Num {
    pub int: bool,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

// Builders, named after zod's.
pub fn string() -> Str {
    Str::default()
}

impl Str {
    pub fn trim(mut self) -> Self {
        self.trim = true;
        self
    }
    pub fn min(mut self, n: usize) -> Self {
        self.min = Some(n);
        self
    }
    pub fn max(mut self, n: usize) -> Self {
        self.max = Some(n);
        self
    }
    pub fn regex(mut self, re: &str, source: &'static str) -> Self {
        self.regex = Some((Regex::new(re).expect("valid regex"), source));
        self
    }
    pub fn url(mut self) -> Self {
        self.url = true;
        self
    }
    pub fn z(self) -> Z {
        Z::Str(self)
    }
}

pub fn int() -> Num {
    Num {
        int: true,
        ..Num::default()
    }
}

impl Num {
    pub fn min(mut self, n: f64) -> Self {
        self.min = Some(n);
        self
    }
    pub fn max(mut self, n: f64) -> Self {
        self.max = Some(n);
        self
    }
    pub fn z(self) -> Z {
        Z::Num(self)
    }
}

impl Z {
    pub fn optional(self) -> Z {
        Z::Optional(Box::new(self))
    }
    pub fn nullable(self) -> Z {
        Z::Nullable(Box::new(self))
    }
    pub fn array(self) -> Arr {
        Arr(self, None, None)
    }
}

pub struct Arr(Z, Option<usize>, Option<usize>);

impl Arr {
    pub fn min(mut self, n: usize) -> Self {
        self.1 = Some(n);
        self
    }
    pub fn max(mut self, n: usize) -> Self {
        self.2 = Some(n);
        self
    }
    pub fn z(self) -> Z {
        Z::Array(Box::new(self.0), self.1, self.2)
    }
}

pub fn object(fields: Vec<(&'static str, Z)>) -> Z {
    Z::Object(fields)
}

/// One zod issue, as the JSON object zod makes (key order included).
pub type Issue = Obj;

/// The result of a failed parse.
#[derive(Debug, Clone)]
pub struct ZodError {
    pub issues: Vec<Issue>,
}

impl ZodError {
    /// `error.message`: the issues as `JSON.stringify(issues, null, 2)`.
    pub fn message(&self) -> String {
        js::stringify_pretty(&Value::Array(
            self.issues.iter().cloned().map(Value::Object).collect(),
        ))
    }

    /// `error.issues[0]?.message`.
    pub fn first_message(&self) -> Option<String> {
        self.issues
            .first()
            .and_then(|i| js::get_str(i, "message"))
            .map(str::to_string)
    }
}

/// `typeof`-ish name zod puts in "received ...".
fn received(v: Option<&Value>) -> &'static str {
    match v {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

fn path_value(path: &[Value]) -> Value {
    Value::Array(path.to_vec())
}

fn issue(pairs: Vec<(&str, Value)>) -> Issue {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

fn invalid_type(expected: &str, v: Option<&Value>, path: &[Value]) -> Issue {
    issue(vec![
        ("expected", json!(expected)),
        ("code", json!("invalid_type")),
        ("path", path_value(path)),
        (
            "message",
            json!(format!(
                "Invalid input: expected {expected}, received {}",
                received(v)
            )),
        ),
    ])
}

fn size_issue(origin: &str, big: bool, limit: f64, path: &[Value]) -> Issue {
    let (code, key, word, op) = if big {
        ("too_big", "maximum", "Too big", "<=")
    } else {
        ("too_small", "minimum", "Too small", ">=")
    };
    let n = js::num_str(limit);
    let message = match origin {
        "string" => format!("{word}: expected string to have {op}{n} characters"),
        "array" => format!("{word}: expected array to have {op}{n} items"),
        _ => format!("{word}: expected {origin} to be {op}{n}"),
    };
    issue(vec![
        ("origin", json!(origin)),
        ("code", json!(code)),
        (key, js::number(limit)),
        ("inclusive", json!(true)),
        ("path", path_value(path)),
        ("message", json!(message)),
    ])
}

/// Parses `v` (None for a missing key) against `schema`.
pub fn parse(schema: &Z, v: Option<&Value>) -> Result<Value, ZodError> {
    let mut issues = Vec::new();
    let out = run(schema, v, &mut Vec::new(), &mut issues);
    if issues.is_empty() {
        Ok(out.unwrap_or(Value::Null))
    } else {
        Err(ZodError { issues })
    }
}

/// Parses and returns the output, or None when absent (an optional key that wasn't given).
fn run(
    schema: &Z,
    v: Option<&Value>,
    path: &mut Vec<Value>,
    issues: &mut Vec<Issue>,
) -> Option<Value> {
    match schema {
        Z::Optional(inner) => match v {
            None => None,
            Some(_) => run(inner, v, path, issues),
        },
        Z::Nullable(inner) => match v {
            Some(Value::Null) => Some(Value::Null),
            _ => run(inner, v, path, issues),
        },
        Z::Str(rule) => {
            let Some(Value::String(s)) = v else {
                issues.push(invalid_type("string", v, path));
                return None;
            };
            let mut s = if rule.trim {
                js::trim(s).to_string()
            } else {
                s.clone()
            };
            let len = js::len16(&s) as f64;
            if let Some((re, source)) = &rule.regex
                && !re.is_match(&s)
            {
                issues.push(issue(vec![
                    ("origin", json!("string")),
                    ("code", json!("invalid_format")),
                    ("format", json!("regex")),
                    ("pattern", json!(source)),
                    ("path", path_value(path)),
                    (
                        "message",
                        json!(format!("Invalid string: must match pattern {source}")),
                    ),
                ]));
            }
            if let Some(min) = rule.min
                && len < min as f64
            {
                issues.push(size_issue("string", false, min as f64, path));
            }
            if let Some(max) = rule.max
                && len > max as f64
            {
                issues.push(size_issue("string", true, max as f64, path));
            }
            if rule.url {
                // zod checks the trimmed text with `new URL()`, and keeps it trimmed.
                let trimmed = js::trim(&s).to_string();
                if url::Url::parse(&trimmed).is_ok() {
                    s = trimmed;
                } else {
                    issues.push(issue(vec![
                        ("code", json!("invalid_format")),
                        ("format", json!("url")),
                        ("path", path_value(path)),
                        ("message", json!("Invalid URL")),
                    ]));
                }
            }
            Some(Value::String(s))
        }
        Z::Num(rule) => {
            let Some(Value::Number(n)) = v else {
                issues.push(invalid_type("number", v, path));
                return None;
            };
            let x = n.as_f64().unwrap_or(f64::NAN);
            if rule.int {
                if x.fract() != 0.0 {
                    issues.push(issue(vec![
                        ("expected", json!("int")),
                        ("format", json!("safeint")),
                        ("code", json!("invalid_type")),
                        ("path", path_value(path)),
                        (
                            "message",
                            json!("Invalid input: expected int, received number"),
                        ),
                    ]));
                    return None;
                }
                const SAFE: f64 = 9_007_199_254_740_991.0;
                if x.abs() > SAFE {
                    let big = x > 0.0;
                    let limit = if big { SAFE } else { -SAFE };
                    let (code, key, word, op) = if big {
                        ("too_big", "maximum", "Too big", "<=")
                    } else {
                        ("too_small", "minimum", "Too small", ">=")
                    };
                    issues.push(issue(vec![
                        ("code", json!(code)),
                        (key, js::number(limit)),
                        (
                            "note",
                            json!("Integers must be within the safe integer range."),
                        ),
                        ("origin", json!("int")),
                        ("inclusive", json!(true)),
                        ("path", path_value(path)),
                        (
                            "message",
                            json!(format!(
                                "{word}: expected int to be {op}{}",
                                js::num_str(limit)
                            )),
                        ),
                    ]));
                }
            }
            if let Some(min) = rule.min
                && x < min
            {
                issues.push(size_issue("number", false, min, path));
            }
            if let Some(max) = rule.max
                && x > max
            {
                issues.push(size_issue("number", true, max, path));
            }
            Some(Value::Number(n.clone()))
        }
        Z::Bool => match v {
            Some(Value::Bool(b)) => Some(Value::Bool(*b)),
            _ => {
                issues.push(invalid_type("boolean", v, path));
                None
            }
        },
        Z::Enum(values) => match v {
            Some(Value::String(s)) if values.contains(s) => Some(Value::String(s.clone())),
            _ => {
                let list = values
                    .iter()
                    .map(|x| format!("\"{x}\""))
                    .collect::<Vec<_>>()
                    .join("|");
                issues.push(issue(vec![
                    ("code", json!("invalid_value")),
                    ("values", json!(values)),
                    ("path", path_value(path)),
                    (
                        "message",
                        json!(format!("Invalid option: expected one of {list}")),
                    ),
                ]));
                None
            }
        },
        Z::Literal(want) => {
            if v == Some(want) {
                Some(want.clone())
            } else {
                issues.push(issue(vec![
                    ("code", json!("invalid_value")),
                    ("values", json!([want])),
                    ("path", path_value(path)),
                    (
                        "message",
                        json!(format!("Invalid input: expected {}", js::stringify(want))),
                    ),
                ]));
                None
            }
        }
        Z::Union(options) => {
            // zod's own `handleUnionResults`: a branch's issues are "continuable" (`.min()`/
            // `.max()`'s own too_small/too_big) or not (everything else here — a type mismatch,
            // a nested invalid_union, ...). Any branch succeeds outright if it raised no issues
            // at all; failing that, when exactly one branch raised *only* continuable issues,
            // zod reports that branch's issues directly (relocated onto this union's own path)
            // instead of wrapping every branch's issues in an `invalid_union` — it's unambiguously
            // the branch the value was meant for, just one that failed a refinement, not its type.
            let mut results: Vec<Vec<Issue>> = Vec::with_capacity(options.len());
            let mut outs: Vec<Option<Value>> = Vec::with_capacity(options.len());
            for option in options {
                let mut own = Vec::new();
                outs.push(run(option, v, &mut Vec::new(), &mut own));
                if own.is_empty() {
                    return outs.pop().unwrap();
                }
                results.push(own);
            }
            let continuable = |iss: &Issue| {
                matches!(
                    js::get_str(iss, "code"),
                    Some("too_big") | Some("too_small")
                )
            };
            let nonaborted: Vec<usize> = results
                .iter()
                .enumerate()
                .filter(|(_, own)| own.iter().all(continuable))
                .map(|(i, _)| i)
                .collect();
            if let [only] = nonaborted[..] {
                for mut iss in results.into_iter().nth(only).unwrap() {
                    let mut full_path = path.clone();
                    if let Some(Value::Array(rel)) = iss.get("path") {
                        full_path.extend(rel.clone());
                    }
                    iss.insert("path".to_string(), path_value(&full_path));
                    issues.push(iss);
                }
                return outs.into_iter().nth(only).unwrap();
            }
            let errors: Vec<Value> = results
                .into_iter()
                .map(|own| Value::Array(own.into_iter().map(Value::Object).collect()))
                .collect();
            issues.push(issue(vec![
                ("code", json!("invalid_union")),
                ("errors", Value::Array(errors)),
                ("path", path_value(path)),
                ("message", json!("Invalid input")),
            ]));
            None
        }
        Z::Tagged(key, options) => {
            let Some(Value::Object(o)) = v else {
                issues.push(issue(vec![
                    ("code", json!("invalid_type")),
                    ("expected", json!("object")),
                    ("path", path_value(path)),
                    (
                        "message",
                        json!(format!(
                            "Invalid input: expected object, received {}",
                            received(v)
                        )),
                    ),
                ]));
                return None;
            };
            let tag = o.get(*key).and_then(Value::as_str);
            match options.iter().find(|(name, _)| Some(*name) == tag) {
                Some((_, schema)) => run(schema, v, path, issues),
                None => {
                    let names: Vec<&str> = options.iter().map(|(n, _)| *n).collect();
                    let mut at = path.clone();
                    at.push(json!(key));
                    issues.push(issue(vec![
                        ("code", json!("invalid_union")),
                        ("errors", json!([])),
                        ("note", json!("No matching discriminator")),
                        ("discriminator", json!(key)),
                        ("options", json!(names)),
                        ("path", path_value(&at)),
                        (
                            "message",
                            json!(format!(
                                "Invalid discriminator value. Expected {}",
                                names
                                    .iter()
                                    .map(|n| format!("'{n}'"))
                                    .collect::<Vec<_>>()
                                    .join(" | ")
                            )),
                        ),
                    ]));
                    None
                }
            }
        }
        Z::Array(item, min, max) => {
            let Some(Value::Array(items)) = v else {
                issues.push(invalid_type("array", v, path));
                return None;
            };
            let mut out = Vec::with_capacity(items.len());
            for (i, x) in items.iter().enumerate() {
                path.push(json!(i));
                out.push(run(item, Some(x), path, issues).unwrap_or(Value::Null));
                path.pop();
            }
            if let Some(min) = min
                && items.len() < *min
            {
                issues.push(size_issue("array", false, *min as f64, path));
            }
            if let Some(max) = max
                && items.len() > *max
            {
                issues.push(size_issue("array", true, *max as f64, path));
            }
            Some(Value::Array(out))
        }
        Z::Object(fields) => {
            let Some(Value::Object(o)) = v else {
                issues.push(invalid_type("object", v, path));
                return None;
            };
            let mut out = Obj::new();
            for (key, schema) in fields {
                path.push(json!(key));
                if let Some(x) = run(schema, o.get(*key), path, issues) {
                    out.insert(key.to_string(), x);
                }
                path.pop();
            }
            Some(Value::Object(out))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issues_match_zod() {
        let schema = object(vec![
            ("provider", Z::Enum(vec!["a".into(), "b".into()])),
            ("content", string().trim().min(1).max(5).z()),
            ("n", int().min(1.0).max(99.0).z().optional()),
        ]);
        let err = parse(&schema, Some(&json!({ "content": "  ", "n": 1.5 }))).unwrap_err();
        assert_eq!(
            js::stringify(&Value::Array(
                err.issues.into_iter().map(Value::Object).collect()
            )),
            r#"[{"code":"invalid_value","values":["a","b"],"path":["provider"],"message":"Invalid option: expected one of \"a\"|\"b\""},{"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["content"],"message":"Too small: expected string to have >=1 characters"},{"expected":"int","format":"safeint","code":"invalid_type","path":["n"],"message":"Invalid input: expected int, received number"}]"#
        );
    }

    #[test]
    fn output_is_trimmed_and_stripped_in_schema_order() {
        let schema = object(vec![
            ("a", string().trim().z()),
            ("b", string().z().optional()),
        ]);
        let out = parse(&schema, Some(&json!({ "x": 1, "b": "y", "a": " x " }))).unwrap();
        assert_eq!(js::stringify(&out), r#"{"a":"x","b":"y"}"#);
    }
}
