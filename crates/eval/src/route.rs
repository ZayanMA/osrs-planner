//! Port of `eval.ts`'s `checkRoute`.

use crate::questions::Route;
use crate::tool_call::ToolCall;
use std::collections::HashSet;

/// Checks the tools a question's answer called against its [`Route`], returning one problem
/// string per thing that's wrong (empty: the route is fine).
pub fn check_route(route: &Route, calls: &[ToolCall]) -> Vec<String> {
    let mut problems = Vec::new();
    let used: HashSet<&str> = calls.iter().map(|c| c.name.as_str()).collect();
    for group in &route.require {
        if !group.iter().any(|t| used.contains(*t)) {
            problems.push(format!("didn't use {}", group.join(" or ")));
        }
    }
    for t in &route.avoid {
        if used.contains(*t) {
            problems.push(format!("used {t}"));
        }
    }
    if let Some(max_calls) = route.max_calls
        && calls.len() > max_calls
    {
        problems.push(format!("{} calls (max {max_calls})", calls.len()));
    }
    let context: usize = calls.iter().map(|c| c.output_chars).sum();
    if let Some(max_context) = route.max_context
        && context > max_context
    {
        problems.push(format!("{context} chars of context (max {max_context})"));
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, output_chars: usize) -> ToolCall {
        ToolCall {
            name: name.to_string(),
            input: serde_json::Value::Null,
            output_chars,
            output: String::new(),
            ok: true,
        }
    }

    #[test]
    fn require_group_satisfied_by_either_tool() {
        let route = Route {
            require: vec![vec!["a", "b"]],
            ..Default::default()
        };
        assert!(check_route(&route, &[call("b", 0)]).is_empty());
        assert_eq!(
            check_route(&route, &[call("c", 0)]),
            vec!["didn't use a or b"]
        );
    }

    #[test]
    fn avoid_and_budgets() {
        let route = Route {
            avoid: vec!["wiki_search"],
            max_calls: Some(1),
            max_context: Some(10),
            ..Default::default()
        };
        let problems = check_route(&route, &[call("wiki_search", 6), call("wiki_read", 6)]);
        assert_eq!(
            problems,
            vec![
                "used wiki_search".to_string(),
                "2 calls (max 1)".to_string(),
                "12 chars of context (max 10)".to_string()
            ]
        );
    }
}
