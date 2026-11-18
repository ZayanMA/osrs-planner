//! Zod schemas for every tool's input (issue #86's parity fix): `tools.ts`'s
//! `t.schema.safeParse(rawInput)` is zod itself, so a hand-rolled Rust validator can never
//! reproduce its error text (wording, issue shape, `JSON.stringify(issues, null, 2)` layout) or
//! its "unknown keys are silently stripped, not rejected" behaviour. `crates/state/src/zod.rs`
//! already re-implements enough of zod 4 for the HTTP routes and the 7 plan/quest tools' *shapes*
//! (`planner_state::plans::{check_schema, step_input_schema, step_edit_schema,
//! plan_edit_fields}`); this module is the rest of it — one [`Z`] per tool, used by
//! [`crate::tools::ToolRegistry::run`] to parse and validate every tool's `args` before its typed
//! struct is built from the result, in place of the old per-struct `ValidateInput` impls (which
//! only checked lengths/ranges with Rust's own wording, and `#[serde(deny_unknown_fields)]`,
//! which wrongly rejected an unrecognised key that zod would have just dropped).
//!
//! Each schema is a straight transcription of the matching `z.object({...})` in `tools.ts`
//! (and, for the 7 plan/quest tools, `plans.ts`'s `StepInput`/`StepEdit`/`PlanEdit`/`Check` via
//! `planner_state::plans`), down to field order (zod reports the first failing field it reaches
//! field by field) and every `.trim()`/`.min()`/`.max()`/`.nullable()`/`.optional()`.

use planner_state::plans::{check_schema, plan_edit_fields, step_input_schema};
use planner_state::zod::{Num, Str, Z, int, object, string};

/// `tools.ts`'s `username = z.string().min(1).max(12).describe(...)`, reused by every tool that
/// takes one (the `.describe()` call doesn't affect parsing, so it's left out here).
fn username() -> Str {
    string().min(1).max(12)
}

/// `get_player`: `z.object({ username })`.
pub fn get_player() -> Z {
    object(vec![("username", username().z())])
}

/// `wiki_query`: `z.object({ sql: z.string().min(1).optional(), username: username.optional(),
/// help: z.boolean().optional() })`.
pub fn wiki_query() -> Z {
    object(vec![
        ("sql", string().min(1).z().optional()),
        ("username", username().z().optional()),
        ("help", Z::Bool.optional()),
    ])
}

/// `z.union([z.string(), z.number(), z.array(z.union([z.string(), z.number()])).max(6)])`
/// (`wiki_read`'s `section`).
fn section_union() -> Z {
    let leaf = || Z::Union(vec![string().z(), Z::Num(Num::default())]);
    Z::Union(vec![
        string().z(),
        Z::Num(Num::default()),
        leaf().array().max(6).z(),
    ])
}

/// `wiki_read`: `z.object({ page: z.string().min(1), section: <union>.optional(), full:
/// z.boolean().optional(), headerOnly: z.boolean().optional() })`.
pub fn wiki_read() -> Z {
    object(vec![
        ("page", string().min(1).z()),
        ("section", section_union().optional()),
        ("full", Z::Bool.optional()),
        ("headerOnly", Z::Bool.optional()),
    ])
}

/// `wiki_search`: `z.object({ query: z.string().min(1) })`.
pub fn wiki_search() -> Z {
    object(vec![("query", string().min(1).z())])
}

/// `wiki_page`: `z.object({ title: z.string().min(1), section: z.number().int().min(0).optional() })`.
pub fn wiki_page() -> Z {
    object(vec![
        ("title", string().min(1).z()),
        (
            "section",
            int().min(0.0).max(9_007_199_254_740_991.0).z().optional(),
        ),
    ])
}

/// `ge_price`: `z.object({ item: z.string().min(1) })`.
pub fn ge_price() -> Z {
    object(vec![("item", string().min(1).z())])
}

/// `quest_progress`: `z.object({ username: username.optional(), quest: z.string().min(1).optional() })`.
pub fn quest_progress() -> Z {
    object(vec![
        ("username", username().z().optional()),
        ("quest", string().min(1).z().optional()),
    ])
}

/// `quest_steps`: `z.object({ quest: z.string().min(1), from: z.string().optional(), count:
/// z.number().int().min(1).max(100).optional(), username: username.optional() })`.
pub fn quest_steps() -> Z {
    object(vec![
        ("quest", string().min(1).z()),
        ("from", string().z().optional()),
        ("count", int().min(1.0).max(100.0).z().optional()),
        ("username", username().z().optional()),
    ])
}

/// `track_quest`'s schema (`tools.ts`): every field but `quest` optional, `group` nullable too.
pub fn track_quest() -> Z {
    object(vec![
        ("username", username().z().optional()),
        ("quest", string().min(1).z()),
        ("untrack", Z::Bool.optional()),
        ("done", string().z().array().max(200).z().optional()),
        ("undone", string().z().array().max(200).z().optional()),
        (
            "group",
            string().trim().min(1).max(80).z().nullable().optional(),
        ),
        ("parentGroup", string().trim().min(1).max(80).z().optional()),
        (
            "groupConditions",
            check_schema().array().max(6).z().optional(),
        ),
    ])
}

/// `create_plan`: `z.object({ title, goal, steps: StepInput.array().min(1).max(80), username:
/// username.optional(), trackQuests: z.boolean().optional() })`.
pub fn create_plan() -> Z {
    object(vec![
        ("title", string().trim().min(1).max(80).z()),
        ("goal", string().trim().min(1).max(500).z()),
        ("steps", step_input_schema().array().min(1).max(80).z()),
        ("username", username().z().optional()),
        ("trackQuests", Z::Bool.optional()),
    ])
}

/// `list_plans`: `z.object({})` — strips any key, requires none.
pub fn list_plans() -> Z {
    object(vec![])
}

/// `get_plan`: `z.object({ id: z.string() })`.
pub fn get_plan() -> Z {
    object(vec![("id", string().z())])
}

/// `update_plan`: `z.object({ id: z.string(), ...PlanEdit.shape, trackQuests: z.boolean().optional() })`.
pub fn update_plan() -> Z {
    let mut fields = vec![("id", string().z())];
    fields.extend(plan_edit_fields());
    fields.push(("trackQuests", Z::Bool.optional()));
    object(fields)
}

/// The schema for a tool's input, by name — every active tool has one, so [`None`] never happens
/// for a name `ToolRegistry::active_tools()` returned.
pub fn schema_for(name: &str) -> Option<Z> {
    Some(match name {
        "get_player" => get_player(),
        "wiki_query" => wiki_query(),
        "wiki_read" => wiki_read(),
        "wiki_search" => wiki_search(),
        "wiki_page" => wiki_page(),
        "ge_price" => ge_price(),
        "quest_progress" => quest_progress(),
        "quest_steps" => quest_steps(),
        "track_quest" => track_quest(),
        "create_plan" => create_plan(),
        "list_plans" => list_plans(),
        "get_plan" => get_plan(),
        "update_plan" => update_plan(),
        _ => return None,
    })
}
