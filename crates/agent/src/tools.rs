//! Port of `backend/src/tools.ts`: the tool registry (issue #86), finished with the 7 tools
//! that needed #87's `planner-state` crate (chats/plans/quest tracking) — `quest_progress`,
//! `quest_steps`, `track_quest`, `create_plan`, `list_plans`, `get_plan`, `update_plan` — now that
//! it's in `rust-integration`. Together with `get_player`, `wiki_query`, `wiki_read`,
//! `wiki_search`, `wiki_page` and `ge_price`, that's all 13.
//!
//! The 7 plan/quest tools share `planner-state`'s own JSON shapes (a `Plan`, a `GuideView`, a
//! `QuestTracking` entry) rather than typed Rust structs of their own: their handlers read and
//! write `serde_json::Value`s the way `plans.rs`/`quests.ts` do, since that's what
//! `planner_state::plans`/`planner_state::quests`'s functions take and return, and it's the
//! only way a saved plan or tracking file comes out byte-for-byte what the TS backend would
//! write. Their *input* schemas, though, are hand-authored JSON (`tool_schemas.rs`) rather than
//! `schemars`-derived: `Check`'s discriminated union and `StepEdit`'s nullable-and-optional
//! fields aren't shapes `schemars`'s own attributes reproduce byte for byte against zod's
//! `toJSONSchema` output (see that module's doc comment), so parsing and JSON-Schema generation
//! are kept apart for these 7 — a plain `Deserialize` struct (or raw `Value`s, for the plan/step
//! bodies `planner_state` itself takes as JSON) plus a hand-written `validate()`, rather than the
//! `schemars`-schema-doubles-as-parser approach the other 6 use.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use planner_osrs::OsrsContext;
use planner_osrs::js_url::encode_uri_component;
use planner_osrs::money_makers::{MoneyMaker, missing_for, requirements_text};
use planner_osrs::player::{Player, QuestsSource};
use planner_osrs::wiki::wiki_url;
use planner_state::js::Obj;
use planner_state::{StateContext, StateError, js, plans, quests};
use planner_wiki::{
    LocalWiki, MoneyMakerRequirement, MoneyMakerRow, PlayerQuests as WikiPlayerQuests, QueryJob,
    QueryPlayer, QueryResult, ReadOptions, database_available, mentions_money_makers,
    query_wiki_db,
};

use crate::f2p::{self, FREE_TO_PLAY_QUERY_NOTE, MembersFlag, members_flags, members_note};
use crate::tool_api::{Source, StepPlan, ToolResult, ToolRunner, ToolSpec, ToolStep};
use crate::tool_schemas;
use crate::tool_text::{
    CREATE_PLAN_DESCRIPTION, GE_PRICE_DESCRIPTION, GET_PLAN_DESCRIPTION, GET_PLAYER_DESCRIPTION,
    LIST_PLANS_DESCRIPTION, MAX_DESCRIPTION_CHARS, QUEST_PROGRESS_DESCRIPTION,
    QUEST_STEPS_DESCRIPTION, TRACK_QUEST_DESCRIPTION, UPDATE_PLAN_DESCRIPTION,
    WIKI_PAGE_DESCRIPTION, WIKI_QUERY_HELP, WIKI_READ_DESCRIPTION, WIKI_SEARCH_DESCRIPTION,
    wiki_query_description,
};

/// What the conversation a tool runs in knows: the player's account and the chat (`tools.ts`'s
/// `ToolContext`), bound into the registry once per conversation (see [`ToolRegistry::new`]) —
/// unlike the TS version, which threads it through every `runTool` call, since `ToolRunner::run`
/// (`tool_api.rs`) doesn't take one. The single definition for the whole crate: `server::chat`
/// uses this one (rather than keeping a duplicate of its own) to build it per message.
#[derive(Debug, Clone, Default)]
pub struct ToolContext {
    pub username: Option<String>,
    /// Which chat a tool call happens in, for `create_plan`/`update_plan`'s `chatId`.
    pub chat_id: Option<String>,
    /// Free-to-play mode (Settings): tools hide or flag members content.
    pub free_to_play: bool,
}

/// One tool's registry-time metadata: everything `tool_specs()` and the `local`/help dispatch in
/// `run()` need, without the execution logic itself (that's a match arm in
/// [`ToolRegistry::run`], since each tool's input type and handler differ). Mirrors the
/// `PlannerTool` fields in `tools.ts` other than `schema`/`run`.
struct ToolMeta {
    name: &'static str,
    description: fn() -> String,
    help: Option<&'static str>,
    /// Needs the local wiki copy; hidden until a sync has made one.
    local: bool,
    /// Saves something; every other tool only reads. None of the 6 here write.
    writes: bool,
    schema: fn() -> Value,
}

static TOOLS: &[ToolMeta] = &[
    ToolMeta {
        name: "get_player",
        description: || GET_PLAYER_DESCRIPTION.to_string(),
        help: None,
        local: false,
        writes: false,
        schema: || tool_input_schema::<GetPlayerInput>(),
    },
    ToolMeta {
        name: "wiki_query",
        description: wiki_query_description,
        help: Some(WIKI_QUERY_HELP),
        local: true,
        writes: false,
        schema: || tool_input_schema::<WikiQueryInput>(),
    },
    ToolMeta {
        name: "wiki_read",
        description: || WIKI_READ_DESCRIPTION.to_string(),
        help: None,
        local: true,
        writes: false,
        schema: || tool_input_schema::<WikiReadInput>(),
    },
    ToolMeta {
        name: "wiki_search",
        description: || WIKI_SEARCH_DESCRIPTION.to_string(),
        help: None,
        local: false,
        writes: false,
        schema: || tool_input_schema::<WikiSearchInput>(),
    },
    ToolMeta {
        name: "wiki_page",
        description: || WIKI_PAGE_DESCRIPTION.to_string(),
        help: None,
        local: false,
        writes: false,
        schema: || tool_input_schema::<WikiPageInput>(),
    },
    ToolMeta {
        name: "ge_price",
        description: || GE_PRICE_DESCRIPTION.to_string(),
        help: None,
        local: false,
        writes: false,
        schema: || tool_input_schema::<GePriceInput>(),
    },
    ToolMeta {
        name: "quest_progress",
        description: || QUEST_PROGRESS_DESCRIPTION.to_string(),
        help: None,
        local: true,
        writes: false,
        schema: tool_schemas::quest_progress_schema,
    },
    ToolMeta {
        name: "quest_steps",
        description: || QUEST_STEPS_DESCRIPTION.to_string(),
        help: None,
        local: true,
        writes: false,
        schema: tool_schemas::quest_steps_schema,
    },
    ToolMeta {
        name: "track_quest",
        description: || TRACK_QUEST_DESCRIPTION.to_string(),
        help: None,
        local: true,
        writes: true,
        schema: tool_schemas::track_quest_schema,
    },
    ToolMeta {
        name: "create_plan",
        description: || CREATE_PLAN_DESCRIPTION.to_string(),
        help: None,
        local: false,
        writes: true,
        schema: tool_schemas::create_plan_schema,
    },
    ToolMeta {
        name: "list_plans",
        description: || LIST_PLANS_DESCRIPTION.to_string(),
        help: None,
        local: false,
        writes: false,
        schema: tool_schemas::list_plans_schema,
    },
    ToolMeta {
        name: "get_plan",
        description: || GET_PLAN_DESCRIPTION.to_string(),
        help: None,
        local: false,
        writes: false,
        schema: tool_schemas::get_plan_schema,
    },
    ToolMeta {
        name: "update_plan",
        description: || UPDATE_PLAN_DESCRIPTION.to_string(),
        help: None,
        local: false,
        writes: true,
        schema: tool_schemas::update_plan_schema,
    },
];

// --- Input structs: JSON Schema comes from these via schemars, matching what z.toJSONSchema
// produces for tools.ts's zod schemas as closely as the providers need (crates/agent/tests/
// tools_parity.rs diffs the two). `#[serde(deny_unknown_fields)]` matches a bare `z.object({...})`'s
// `additionalProperties: false`; every optional field needs `skip_serializing_if` (even though
// these types are never serialized) because schemars' required-field detection keys off that serde
// attribute, not the field's type alone.

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct GetPlayerInput {
    #[schemars(length(min = 1, max = 12))]
    #[schemars(description = "The player's OSRS username (RSN)")]
    username: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WikiQueryInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1))]
    sql: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 12))]
    #[schemars(description = "Adds the player_* tables for this player")]
    username: Option<String>,
    // Never read: the generic `help: true` short-circuit in `ToolRunner::run` checks the raw
    // `args` JSON directly (so it works the same way for every tool with help text, not just this
    // one), rather than this parsed field. It's still part of the struct so the JSON Schema has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[allow(dead_code)]
    help: Option<bool>,
}

/// `z.union([z.string(), z.number(), z.array(z.union([z.string(), z.number()])).max(6)])`:
/// `zod`'s `toJSONSchema` keeps this as a real `anyOf` (rather than collapsing it into a `type`
/// array, as it does for the same union nested one level down in the array item schema), so
/// [`section_schema`] below hand-writes that exact shape instead of letting schemars derive it
/// from an enum — schemars has no equivalent "collapse to a type array only when nested" rule.
fn section_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::Schema::try_from(json!({
        "anyOf": [
            {"type": "string"},
            {"type": "number"},
            {"maxItems": 6, "type": "array", "items": {"type": ["string", "number"]}},
        ]
    }))
    .expect("static section schema is valid")
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WikiReadInput {
    #[schemars(length(min = 1))]
    #[schemars(
        description = "Title, alias or path, e.g. 'Dragon Slayer I', 'DS1', 'Dragon Slayer I/Quick guide' or 'quests/Dragon Slayer I'"
    )]
    page: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "section_schema")]
    section: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    full: Option<bool>,
    #[serde(
        rename = "headerOnly",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    header_only: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WikiSearchInput {
    #[schemars(length(min = 1))]
    query: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WikiPageInput {
    #[schemars(length(min = 1))]
    #[schemars(description = "Exact page title, e.g. 'Dragon Slayer I'")]
    title: String,
    // `z.number().int().min(0)`: zod's default JS-safe-integer upper bound, since none was given
    // — a plain comment, not a doc comment, since schemars turns `///` into a `description`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 9_007_199_254_740_991i64))]
    section: Option<i64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct GePriceInput {
    #[schemars(length(min = 1))]
    item: String,
}

// --- The 7 plan/quest tools' inputs: parsed by hand (see the module doc) rather than through
// `schemars`, so these plain structs (and the raw `Value`s `planner_state` itself takes) have no
// `JsonSchema` derive; their schemas are `tool_schemas.rs`'s hand-authored JSON instead.

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct QuestProgressInput {
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    quest: Option<String>,
}

impl ValidateInput for QuestProgressInput {
    fn validate(&self) -> Result<(), String> {
        if let Some(u) = &self.username {
            check_len("username", u, 1, 12)?;
        }
        if let Some(q) = &self.quest {
            check_len("quest", q, 1, usize::MAX)?;
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct QuestStepsInput {
    quest: String,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    count: Option<i64>,
    #[serde(default)]
    username: Option<String>,
}

impl ValidateInput for QuestStepsInput {
    fn validate(&self) -> Result<(), String> {
        check_len("quest", &self.quest, 1, usize::MAX)?;
        if let Some(c) = self.count
            && !(1..=100).contains(&c)
        {
            return Err("count must be between 1 and 100".to_string());
        }
        if let Some(u) = &self.username {
            check_len("username", u, 1, 12)?;
        }
        Ok(())
    }
}

/// `z.string().trim().min(1).max(80).nullable().optional()` (`group`): absent (not in the JSON at
/// all) parses as `None`; explicit `null` as `Some(None)` (take the quest out of its group);
/// a string as `Some(Some(s))`. Serde's nested-`Option` `Deserialize` does this for free: the
/// outer sees whether the key was there at all (`#[serde(default)]`), the inner whether its value
/// was `null`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrackQuestInput {
    #[serde(default)]
    username: Option<String>,
    quest: String,
    #[serde(default)]
    untrack: Option<bool>,
    #[serde(default)]
    done: Option<Vec<String>>,
    #[serde(default)]
    undone: Option<Vec<String>>,
    #[serde(default)]
    group: Option<Option<String>>,
    #[serde(default, rename = "parentGroup")]
    parent_group: Option<String>,
    #[serde(default, rename = "groupConditions")]
    group_conditions: Option<Vec<Value>>,
}

impl ValidateInput for TrackQuestInput {
    fn validate(&self) -> Result<(), String> {
        if let Some(u) = &self.username {
            check_len("username", u, 1, 12)?;
        }
        check_len("quest", &self.quest, 1, usize::MAX)?;
        if let Some(d) = &self.done
            && d.len() > 200
        {
            return Err("done must have at most 200 element(s)".to_string());
        }
        if let Some(d) = &self.undone
            && d.len() > 200
        {
            return Err("undone must have at most 200 element(s)".to_string());
        }
        if let Some(Some(g)) = &self.group {
            check_len("group", js::trim(g), 1, 80)?;
        }
        if let Some(p) = &self.parent_group {
            check_len("parentGroup", js::trim(p), 1, 80)?;
        }
        if let Some(c) = &self.group_conditions {
            if c.len() > 6 {
                return Err("groupConditions must have at most 6 element(s)".to_string());
            }
            for check in c {
                validate_check(check)?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreatePlanInput {
    title: String,
    goal: String,
    steps: Vec<Value>,
    #[serde(default)]
    username: Option<String>,
    #[serde(default, rename = "trackQuests")]
    track_quests: Option<bool>,
}

impl ValidateInput for CreatePlanInput {
    fn validate(&self) -> Result<(), String> {
        check_len("title", js::trim(&self.title), 1, 80)?;
        check_len("goal", js::trim(&self.goal), 1, 500)?;
        if self.steps.is_empty() || self.steps.len() > 80 {
            return Err("steps must have between 1 and 80 element(s)".to_string());
        }
        for step in &self.steps {
            validate_step_input(step, false)?;
        }
        if let Some(u) = &self.username {
            check_len("username", u, 1, 12)?;
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ListPlansInput {}

impl ValidateInput for ListPlansInput {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GetPlanInput {
    id: String,
}

impl ValidateInput for GetPlanInput {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdatePlanInput {
    id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    goal: Option<String>,
    #[serde(default)]
    add: Option<Vec<Value>>,
    #[serde(default)]
    edit: Option<Vec<Value>>,
    #[serde(default)]
    remove: Option<Vec<String>>,
    #[serde(default)]
    order: Option<Vec<String>>,
    #[serde(default, rename = "trackQuests")]
    track_quests: Option<bool>,
}

impl ValidateInput for UpdatePlanInput {
    fn validate(&self) -> Result<(), String> {
        if let Some(t) = &self.title {
            check_len("title", js::trim(t), 1, 80)?;
        }
        if let Some(g) = &self.goal {
            check_len("goal", js::trim(g), 1, 500)?;
        }
        if let Some(add) = &self.add {
            if add.len() > 40 {
                return Err("add must have at most 40 element(s)".to_string());
            }
            for step in add {
                validate_step_input(step, true)?;
            }
        }
        if let Some(edit) = &self.edit {
            if edit.len() > 40 {
                return Err("edit must have at most 40 element(s)".to_string());
            }
            for step in edit {
                validate_step_edit(step)?;
            }
        }
        if let Some(remove) = &self.remove
            && remove.len() > 40
        {
            return Err("remove must have at most 40 element(s)".to_string());
        }
        Ok(())
    }
}

/// `plans.ts`'s `Check`: validated by hand against a raw `Value`, the way `tool_schemas.rs`'s
/// `check_schema` describes it to the model — `planner_state::plans::Check` is just `Value`
/// (checks are kept exactly as the model/account data wrote them), so there's no typed Rust enum
/// to lean on for this instead.
fn validate_check(v: &Value) -> Result<(), String> {
    let Some(o) = v.as_object() else {
        return Err("check must be an object".to_string());
    };
    let Some(kind) = o.get("type").and_then(Value::as_str) else {
        return Err("check.type is required".to_string());
    };
    match kind {
        "skill" => {
            require_str(o, "skill", 1, usize::MAX)?;
            require_int(o, "level", 1, 99)?;
        }
        "quest" => require_str(o, "quest", 1, usize::MAX)?,
        "diary" => {
            require_str(o, "area", 1, usize::MAX)?;
            require_str(o, "tier", 1, usize::MAX)?;
        }
        "combat" => require_int(o, "level", 3, 126)?,
        "quest_points" => require_int(o, "points", 1, 500)?,
        _ => {
            return Err(format!(
                "check.type must be one of skill, quest, diary, combat, quest_points; got \"{kind}\""
            ));
        }
    }
    Ok(())
}

fn require_str(o: &Obj, field: &str, min: usize, max: usize) -> Result<(), String> {
    match o.get(field).and_then(Value::as_str) {
        Some(s) => check_len(field, s, min, max),
        None => Err(format!("{field} is required")),
    }
}

fn require_int(o: &Obj, field: &str, min: i64, max: i64) -> Result<(), String> {
    match o.get(field).and_then(Value::as_i64) {
        Some(n) if (min..=max).contains(&n) => Ok(()),
        Some(_) => Err(format!("{field} must be between {min} and {max}")),
        None => Err(format!("{field} is required")),
    }
}

/// `StepInput` (`plans.ts`): validated against the raw step `Value` a model sent, rather than a
/// typed struct, since `create_plan`/`update_plan` hand these straight to `planner_state::plans`
/// as JSON (see the module doc). `allow_after` is set for `update_plan`'s `add` (`StepInput`
/// extended with `after`).
fn validate_step_input(v: &Value, allow_after: bool) -> Result<(), String> {
    let Some(o) = v.as_object() else {
        return Err("a step must be an object".to_string());
    };
    if let Some(id) = o.get("id").and_then(Value::as_str) {
        static STEP_ID: OnceLock<regex::Regex> = OnceLock::new();
        let re = STEP_ID.get_or_init(|| regex::Regex::new(r"^[A-Za-z0-9_-]{1,40}$").unwrap());
        if !re.is_match(id) {
            return Err("id must match ^[A-Za-z0-9_-]{1,40}$".to_string());
        }
    }
    require_str(o, "text", 1, 200)?;
    if let Some(s) = o.get("notes").and_then(Value::as_str) {
        check_len("notes", s, 0, 2000)?;
    }
    if let Some(s) = o.get("method").and_then(Value::as_str) {
        check_len("method", js::trim(s), 0, 120)?;
    }
    if let Some(s) = o.get("group").and_then(Value::as_str) {
        check_len("group", js::trim(s), 0, 40)?;
    }
    validate_sources(o.get("sources"))?;
    if let Some(check) = o.get("check") {
        validate_check(check)?;
    }
    validate_depends_on(o.get("dependsOn"), 20)?;
    if allow_after && let Some(after) = o.get("after") {
        if !after.is_string() {
            return Err("after must be a string".to_string());
        }
    } else if !allow_after && o.contains_key("after") {
        return Err("unrecognised key: after".to_string());
    }
    Ok(())
}

/// `StepEdit` (`plans.ts`): like [`validate_step_input`], but `notes`/`method`/`group`/`check`
/// are nullable as well as optional (`null` clears them) and `text` doesn't have to be given.
fn validate_step_edit(v: &Value) -> Result<(), String> {
    let Some(o) = v.as_object() else {
        return Err("a step edit must be an object".to_string());
    };
    require_str(o, "id", 1, usize::MAX)?;
    if let Some(s) = o.get("text").and_then(Value::as_str) {
        check_len("text", js::trim(s), 1, 200)?;
    }
    for (field, max) in [("notes", 2000usize), ("method", 120), ("group", 40)] {
        match o.get(field) {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) => check_len(field, s, 0, max)?,
            Some(_) => return Err(format!("{field} must be a string or null")),
        }
    }
    validate_sources(o.get("sources"))?;
    match o.get("check") {
        None | Some(Value::Null) => {}
        Some(check) => validate_check(check)?,
    }
    validate_depends_on(o.get("dependsOn"), 20)?;
    if let Some(done) = o.get("done")
        && !done.is_boolean()
    {
        return Err("done must be a boolean".to_string());
    }
    Ok(())
}

fn validate_sources(v: Option<&Value>) -> Result<(), String> {
    let Some(v) = v else { return Ok(()) };
    let Some(arr) = v.as_array() else {
        return Err("sources must be an array".to_string());
    };
    if arr.len() > 6 {
        return Err("sources must have at most 6 element(s)".to_string());
    }
    for s in arr {
        let Some(o) = s.as_object() else {
            return Err("a source must be an object".to_string());
        };
        if !o.get("title").is_some_and(Value::is_string) {
            return Err("source.title is required".to_string());
        }
        if !o.get("url").is_some_and(Value::is_string) {
            return Err("source.url is required".to_string());
        }
    }
    Ok(())
}

fn validate_depends_on(v: Option<&Value>, max: usize) -> Result<(), String> {
    let Some(v) = v else { return Ok(()) };
    let Some(arr) = v.as_array() else {
        return Err("dependsOn must be an array".to_string());
    };
    if arr.len() > max {
        return Err(format!("dependsOn must have at most {max} element(s)"));
    }
    if arr.iter().any(|d| !d.is_string()) {
        return Err("dependsOn must be an array of strings".to_string());
    }
    Ok(())
}

/// Builds `T`'s JSON Schema with `schemars`, then strips what zod's `toJSONSchema` never adds:
/// a `title` (schemars adds one per struct/variant; zod doesn't), and `null` from a `type` array
/// on an optional field (schemars 1.x represents "not required" fields as nullable in-place;
/// zod's `.optional()` just leaves the property out of `required`, without touching `type`).
fn tool_input_schema<T: JsonSchema>() -> Value {
    let schema = schemars::schema_for!(T);
    let mut value = serde_json::to_value(schema).expect("schema serializes");
    strip_schemars_extras(&mut value);
    value
}

/// Cleans one schema node in place, then recurses into the *sub-schemas* it contains — but never
/// blindly over every key of every object: `properties` is a map from field name to sub-schema,
/// and a field can easily be named "title" (`wiki_page`'s is), so stripping schemars' metadata
/// `title` has to skip over `properties`' own keys and clean each of its *values* instead.
fn strip_schemars_extras(schema: &mut Value) {
    let Value::Object(map) = schema else { return };
    // schemars adds these; zod's `toJSONSchema` never does.
    map.remove("title");
    map.remove("format");
    if let Some(Value::Array(types)) = map.get_mut("type") {
        types.retain(|t| t != "null");
        match types.len() {
            0 => {
                map.remove("type");
            }
            1 => {
                let only = types.remove(0);
                map.insert("type".to_string(), only);
            }
            _ => {}
        }
    }
    for key in ["properties", "patternProperties"] {
        if let Some(Value::Object(props)) = map.get_mut(key) {
            for sub in props.values_mut() {
                strip_schemars_extras(sub);
            }
        }
    }
    for key in ["items", "additionalProperties", "not", "contains"] {
        if let Some(sub) = map.get_mut(key) {
            strip_schemars_extras(sub);
        }
    }
    for key in ["anyOf", "oneOf", "allOf", "prefixItems"] {
        if let Some(Value::Array(subs)) = map.get_mut(key) {
            for sub in subs {
                strip_schemars_extras(sub);
            }
        }
    }
}

/// What a tool run returned, before `ToolRegistry::run` turns it into the `ToolResult` wire shape
/// (`tools.ts`'s `ToolOutcome`).
struct ToolOutcome {
    data: Value,
    label: String,
    detail: Option<String>,
    sources: Vec<Source>,
    plan: Option<StepPlan>,
}

impl ToolOutcome {
    fn simple(data: Value, label: impl Into<String>, detail: Option<String>) -> Self {
        Self {
            data,
            label: label.into(),
            detail,
            sources: Vec::new(),
            plan: None,
        }
    }
}

/// The registry: implements [`ToolRunner`] over the 6 ported tools (`tools.ts`'s `activeTools()`
/// and `runTool()`). One instance per conversation, since [`ToolContext`] is bound at construction.
pub struct ToolRegistry {
    osrs: Arc<OsrsContext>,
    local_wiki: Arc<LocalWiki>,
    wiki_db_path: PathBuf,
    hiscores_base_url: String,
    wiki_base_url: String,
    /// Chats, plans and quest tracking (#87); the 7 tools this crate ports from `planner-state`.
    state: Arc<StateContext>,
    context: ToolContext,
}

impl ToolRegistry {
    /// Builds the registry, refusing to start if any tool's description is over
    /// [`MAX_DESCRIPTION_CHARS`] — the acceptance criterion for #86 tightens this from a warning
    /// (`tools.ts`'s `defineTool`) to a hard error.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        osrs: Arc<OsrsContext>,
        local_wiki: Arc<LocalWiki>,
        wiki_db_path: PathBuf,
        hiscores_base_url: String,
        wiki_base_url: String,
        state: Arc<StateContext>,
        context: ToolContext,
    ) -> Result<Self, String> {
        for t in TOOLS {
            let len = (t.description)().len();
            if len > MAX_DESCRIPTION_CHARS {
                return Err(format!(
                    "{}'s description is {len} characters, over the {MAX_DESCRIPTION_CHARS} Claude Code shows",
                    t.name
                ));
            }
        }
        Ok(Self {
            osrs,
            local_wiki,
            wiki_db_path,
            hiscores_base_url,
            wiki_base_url,
            state,
            context,
        })
    }

    /// The tools to offer right now: the local-wiki ones only once a copy has been synced
    /// (`tools.ts`'s `activeTools()`).
    fn active_tools(&self) -> impl Iterator<Item = &'static ToolMeta> {
        let local_ok = self.local_wiki.mirror_available();
        TOOLS.iter().filter(move |t| local_ok || !t.local)
    }

    fn hiscores_source(&self, name: &str) -> Source {
        Source {
            title: format!("{name} on the OSRS Hiscores"),
            url: format!(
                "{}/m=hiscore_oldschool/hiscorepersonal?user1={}",
                self.hiscores_base_url,
                encode_uri_component(name)
            ),
        }
    }

    fn not_found(&self, name: &str) -> ToolOutcome {
        ToolOutcome::simple(
            json!({"error": format!("No Hiscores or WikiSync data found for \"{name}\".")}),
            format!("Looked up {name}"),
            Some("Player not found".to_string()),
        )
    }

    fn to_money_maker_row(&self, m: &MoneyMaker, player: Option<&Player>) -> MoneyMakerRow {
        let req = |r: &planner_osrs::money_makers::Requirement| MoneyMakerRequirement {
            name: r.name.clone(),
            level: r.level,
            optional: r.optional,
        };
        MoneyMakerRow {
            page: m.page.clone(),
            url: wiki_url(&self.wiki_base_url, &m.page),
            activity: m.activity.clone(),
            category: m.category.clone(),
            members: m.members,
            intensity: m.intensity.clone(),
            profit_per_hour: m.profit_per_hour,
            recurring: m.recurring,
            profit_per_run: m.profit_per_run,
            run_minutes: m.run_minutes,
            recurrence: m.recurrence.clone(),
            requirements: requirements_text(m),
            other_requirements: m.other_requirements.clone(),
            missing: player.and_then(|p| missing_for(m, p)),
            obsolete: m.obsolete.clone(),
            skills: m.skills.iter().map(req).collect(),
            quests: m.quests.iter().map(req).collect(),
        }
    }

    // --- Tool bodies: one async fn per tool, each `tools.ts`'s `run` for that tool. ---

    async fn run_get_player(&self, input: GetPlayerInput) -> Result<ToolOutcome, String> {
        let player = self
            .osrs
            .get_player(&input.username)
            .await
            .map_err(|e| e.to_string())?;
        let Some(player) = player else {
            return Ok(self.not_found(&input.username));
        };
        let mut sources = vec![self.hiscores_source(&player.username)];
        if player.sources.wikisync {
            let title = if matches!(player.sources.quests, Some(QuestsSource::Wikisync)) {
                "WikiSync (quests and diaries)"
            } else {
                "WikiSync (diaries)"
            };
            sources.push(Source {
                title: title.to_string(),
                url: wiki_url(&self.wiki_base_url, "RuneScape:WikiSync"),
            });
        }
        let detail = format!(
            "Combat {}, total {}{}",
            player.combat_level,
            player.total_level,
            match &player.quests {
                Some(q) => format!(", {} quests done", q.completed.len()),
                None => ", no quest data (no WikiSync or Quest State Exporter)".to_string(),
            }
        );
        let mut data = serde_json::to_value(&player).map_err(|e| e.to_string())?;
        if let Value::Object(map) = &mut data {
            let quests_value = match &player.quests {
                Some(q) => json!({"completed": q.completed, "inProgress": q.in_progress}),
                None => Value::Null,
            };
            map.insert("quests".to_string(), quests_value);
            map.insert("hiscoresUrl".to_string(), json!(sources[0].url));
        }
        Ok(ToolOutcome {
            data,
            label: format!("Looked up {}'s account", player.username),
            detail: Some(detail),
            sources,
            plan: None,
        })
    }

    async fn run_wiki_query(&self, input: WikiQueryInput) -> Result<ToolOutcome, String> {
        let Some(sql) = input.sql else {
            return Ok(ToolOutcome::simple(
                json!({"error": "Give sql, or help: true for notes and examples."}),
                "Queried the wiki database",
                Some("No query".to_string()),
            ));
        };
        if !database_available(&self.wiki_db_path) {
            return Ok(ToolOutcome::simple(
                json!({"error": "The wiki database hasn't been built yet: run a full wiki sync."}),
                "Queried the wiki database",
                Some("No database".to_string()),
            ));
        }
        let player = match &input.username {
            Some(u) => match self.osrs.get_player(u).await.map_err(|e| e.to_string())? {
                Some(p) => Some(p),
                None => return Ok(self.not_found(u)),
            },
            None => None,
        };
        let query_player = player.as_ref().map(to_query_player);
        let money_makers = if mentions_money_makers(&sql) {
            let makers = self
                .osrs
                .load_money_makers()
                .await
                .map_err(|e| e.to_string())?;
            Some(
                makers
                    .iter()
                    .map(|m| self.to_money_maker_row(m, player.as_ref()))
                    .collect(),
            )
        } else {
            None
        };
        let job = QueryJob {
            file: self.wiki_db_path.clone(),
            sql: sql.clone(),
            player: query_player,
            money_makers,
            free_to_play: self.context.free_to_play,
            max_rows: 200,
        };
        let result = query_wiki_db(job);
        let mut data = query_result_to_json(&result);
        if self.context.free_to_play
            && matches!(result, QueryResult::Rows { .. })
            && let Value::Object(map) = &mut data
        {
            map.insert("freeToPlay".to_string(), json!(FREE_TO_PLAY_QUERY_NOTE));
        }
        let detail = match &result {
            QueryResult::Error { error } => error.clone(),
            QueryResult::Rows {
                row_count, more, ..
            } => {
                let rows_label = query_topics(&sql)
                    .first()
                    .and_then(|t| t.rows)
                    .unwrap_or("row");
                format!(
                    "{row_count}{} {rows_label}{}",
                    if *more { "+" } else { "" },
                    if *row_count == 1 { "" } else { "s" }
                )
            }
        };
        Ok(ToolOutcome {
            data,
            label: query_label(&sql, player.as_ref().map(|p| p.username.as_str())),
            detail: Some(detail),
            sources: player
                .iter()
                .map(|p| self.hiscores_source(&p.username))
                .collect(),
            plan: None,
        })
    }

    async fn run_wiki_read(&self, input: WikiReadInput) -> Result<ToolOutcome, String> {
        let opts = ReadOptions {
            section: normalize_section(input.section),
            full: input.full.unwrap_or(false),
            header_only: input.header_only.unwrap_or(false),
        };
        let data = self
            .local_wiki
            .read_wiki(&input.page, &opts)
            .map_err(|e| e.to_string())?;
        if data.get("found") == Some(&Value::Bool(false)) {
            return Ok(ToolOutcome::simple(
                json!({
                    "error": format!("No page \"{}\" in the local wiki copy.", input.page),
                    "closestTitles": data.get("suggestions").cloned().unwrap_or(json!([])),
                }),
                format!("Tried to read \"{}\"", input.page),
                Some("Not in the local copy".to_string()),
            ));
        }
        let title = data
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let url = data
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let mut out_data = data.clone();
        if self.context.free_to_play {
            let flags = members_flags(&self.wiki_db_path, std::slice::from_ref(&title));
            if let Some(entry) = flags.get(&title.to_lowercase())
                && let Some(note) = members_note("what this page covers", entry.members)
                && let Value::Object(map) = &mut out_data
            {
                map.insert("freeToPlay".to_string(), json!(note));
            }
        }
        let part = read_part(&data, input.header_only.unwrap_or(false));
        Ok(ToolOutcome {
            data: out_data,
            label: format!("Read \"{title}\"{part}"),
            detail: None,
            sources: vec![Source {
                title: format!("OSRS Wiki: {title}"),
                url,
            }],
            plan: None,
        })
    }

    async fn run_wiki_search(&self, input: WikiSearchInput) -> Result<ToolOutcome, String> {
        let results = self
            .osrs
            .search_wiki(&input.query)
            .await
            .map_err(|e| e.to_string())?;
        let detail = results
            .first()
            .map(|r| format!("Top result: {}", r.title))
            .unwrap_or_else(|| "No results".to_string());
        Ok(ToolOutcome::simple(
            serde_json::to_value(&results).map_err(|e| e.to_string())?,
            format!("Searched the wiki for \"{}\"", input.query),
            Some(detail),
        ))
    }

    async fn run_wiki_page(&self, input: WikiPageInput) -> Result<ToolOutcome, String> {
        let section = input.section.map(|s| s as u32);
        let page = self
            .osrs
            .read_wiki_page(&input.title, section)
            .await
            .map_err(|e| e.to_string())?;
        let section_name = input.section.and_then(|s| {
            let prefix = format!("{s}:");
            let strip = format!("{s}: ").len();
            page.sections
                .iter()
                .find(|line| line.starts_with(&prefix))
                .map(|line| line[strip..].to_string())
        });
        Ok(ToolOutcome {
            data: serde_json::to_value(&page).map_err(|e| e.to_string())?,
            label: format!("Read \"{}\" on the wiki", page.title),
            detail: section_name,
            sources: vec![Source {
                title: format!("OSRS Wiki: {}", page.title),
                url: page.url.clone(),
            }],
            plan: None,
        })
    }

    async fn run_ge_price(&self, input: GePriceInput) -> Result<ToolOutcome, String> {
        let price = self
            .osrs
            .lookup_price(&input.item)
            .await
            .map_err(|e| e.to_string())?;
        let Some(price) = price else {
            return Ok(ToolOutcome::simple(
                json!({"error": format!("No GE item matching \"{}\".", input.item)}),
                format!("Checked the GE price of {}", input.item),
                Some("Item not found".to_string()),
            ));
        };
        let note = self
            .context
            .free_to_play
            .then(|| {
                members_note(
                    &price.name,
                    if price.members {
                        MembersFlag::Members
                    } else {
                        MembersFlag::FreeToPlay
                    },
                )
            })
            .flatten();
        let mut data = serde_json::to_value(&price).map_err(|e| e.to_string())?;
        if let Some(n) = &note
            && let Value::Object(map) = &mut data
        {
            map.insert("freeToPlay".to_string(), json!(n));
        }
        let gp = |n: Option<u64>| match n {
            Some(v) => format!("{} gp", format_thousands(v)),
            None => "?".to_string(),
        };
        let detail = format!(
            "{} buy / {} sell, {} traded in the last hour",
            gp(price.instant_buy),
            gp(price.instant_sell),
            format_thousands(price.traded_last_hour)
        );
        Ok(ToolOutcome {
            data,
            label: format!("Checked the GE price of {}", price.name),
            detail: Some(detail),
            sources: vec![Source {
                title: format!("{} GE prices", price.name),
                url: price.url.clone(),
            }],
            plan: None,
        })
    }

    // --- The 7 plan/quest tools (#87's planner-state). ---

    async fn run_quest_progress(&self, input: QuestProgressInput) -> Result<ToolOutcome, String> {
        let Some(who) = input
            .username
            .clone()
            .or_else(|| self.context.username.clone())
        else {
            return Ok(ToolOutcome::simple(
                json!({"error": "No username: ask the player for their RSN."}),
                "Checked quest progress",
                Some("No username".to_string()),
            ));
        };
        let progress = quests::quest_progress(
            &self.state,
            &who,
            quests::ProgressOptions {
                player: None,
                upcoming: Some(3),
                quest: input.quest.clone(),
            },
        )
        .await
        .map_err(|e| e.to_string())?;
        let quests_arr: Vec<Value> = progress
            .get("quests")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let finished: Vec<Value> = progress
            .get("finished")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let first = quests_arr.first();
        let label = match (&input.quest, first) {
            (Some(_), Some(f)) => {
                format!(
                    "Checked {who}'s progress in {}",
                    js::template(f.get("quest"))
                )
            }
            _ => format!("Checked {who}'s tracked quests"),
        };
        let detail = if !quests_arr.is_empty() {
            if quests_arr.len() == 1 {
                let f = first.unwrap();
                let current = if js::truthy(f.get("current")) {
                    format!(
                        ", on step {}",
                        js::template(f.get("current").and_then(|c| c.get("id")))
                    )
                } else {
                    String::new()
                };
                let status = f
                    .get("status")
                    .filter(|s| js::truthy(Some(s)))
                    .map(|s| format!("; {} in game", js::template(Some(s))))
                    .unwrap_or_default();
                format!(
                    "{} / {} steps ticked{current}{status}",
                    js::template(f.get("done")),
                    js::template(f.get("total"))
                )
            } else {
                let finished_part = if !finished.is_empty() {
                    format!(", {} finished", finished.len())
                } else {
                    String::new()
                };
                format!("{} quests on the go{finished_part}", quests_arr.len())
            }
        } else if !finished.is_empty() {
            "Every tracked quest is finished".to_string()
        } else {
            "Not tracking a quest".to_string()
        };
        let sources = quests_arr
            .iter()
            .take(4)
            .map(|q| Source {
                title: format!("OSRS Wiki: {}", js::template(q.get("quest"))),
                url: js::template(q.get("guideUrl")),
            })
            .collect();
        Ok(ToolOutcome {
            data: Value::Object(progress),
            label,
            detail: Some(detail),
            sources,
            plan: None,
        })
    }

    async fn run_quest_steps(&self, input: QuestStepsInput) -> Result<ToolOutcome, String> {
        let first = quests::quest_guide(&self.state, &input.quest, &HashSet::new())
            .map_err(|e| e.to_string())?;
        let Some(first) = first else {
            return Ok(ToolOutcome::simple(
                json!({
                    "error": format!(
                        "There's no quick guide for \"{}\" in the local wiki copy. Try wiki_read for the quest page.",
                        input.quest
                    )
                }),
                format!("Looked for {}'s guide", input.quest),
                Some("No quick guide".to_string()),
            ));
        };
        let first_title = js::get_str(&first, "quest").unwrap_or_default().to_string();
        let done: HashSet<String> = match &input.username {
            Some(name) => quests::get_tracking(&self.state, name)
                .map_err(|e| e.to_string())?
                .done(&first_title),
            None => HashSet::new(),
        };
        let guide = quests::quest_guide(&self.state, &input.quest, &done)
            .map_err(|e| e.to_string())?
            .expect("quest_guide found the same quest a moment ago");
        let all_steps = quests::all_steps(&guide);
        let ids: Vec<String> = all_steps
            .iter()
            .map(|s| js::template(s.get("id")))
            .collect();
        let start = input
            .from
            .as_ref()
            .and_then(|f| ids.iter().position(|i| i == f))
            .unwrap_or(0);
        let end = match input.count {
            Some(c) => (start + c as usize).min(ids.len()),
            None => ids.len(),
        };
        let wanted_ids = &ids[start..end];
        let wanted: HashSet<&str> = wanted_ids.iter().map(String::as_str).collect();
        let done_count = input.username.as_ref().map(|_| {
            all_steps
                .iter()
                .filter(|s| s.get("done") == Some(&Value::Bool(true)))
                .count()
        });
        let total_stages = guide
            .get("stages")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let stages: Vec<Value> = guide
            .get("stages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|stage| {
                let mut s = stage.as_object().cloned().unwrap_or_default();
                js::delete(&mut s, "pins");
                js::delete(&mut s, "itemLinks");
                let steps: Vec<Value> = s
                    .get("steps")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|st| wanted.contains(js::template(st.get("id")).as_str()))
                    .map(|st| {
                        let mut o = st.as_object().cloned().unwrap_or_default();
                        js::delete(&mut o, "links");
                        Value::Object(o)
                    })
                    .collect();
                if steps.is_empty() {
                    return None;
                }
                s.insert("steps".into(), Value::Array(steps));
                Some(Value::Object(s))
            })
            .collect();

        let mut data = Obj::new();
        data.insert(
            "quest".into(),
            guide.get("quest").cloned().unwrap_or(Value::Null),
        );
        data.insert(
            "url".into(),
            guide.get("url").cloned().unwrap_or(Value::Null),
        );
        data.insert(
            "total".into(),
            guide.get("total").cloned().unwrap_or(Value::Null),
        );
        if let Some(n) = done_count {
            data.insert("done".into(), json!(n));
        }
        if let Some(details) = guide.get("questDetails") {
            js::set_opt(
                &mut data,
                "start",
                details.get("start").and_then(|s| s.get("text")).cloned(),
            );
            let texts = |key: &str| -> Value {
                json!(
                    details
                        .get(key)
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .map(|i| i.get("text").cloned().unwrap_or(Value::Null))
                        .collect::<Vec<_>>()
                )
            };
            data.insert("items".into(), texts("items"));
            data.insert("recommended".into(), texts("recommended"));
            data.insert("kills".into(), texts("kills"));
        }
        data.insert("stages".into(), Value::Array(stages));

        let range = if wanted_ids.len() < ids.len() {
            format!(
                " (steps {}\u{2013}{})",
                wanted_ids.first().map(String::as_str).unwrap_or_default(),
                wanted_ids.last().map(String::as_str).unwrap_or_default()
            )
        } else {
            String::new()
        };
        Ok(ToolOutcome {
            data: Value::Object(data),
            label: format!(
                "Read {}'s quick guide{range}",
                js::get_str(&guide, "quest").unwrap_or_default()
            ),
            detail: Some(format!(
                "{} steps in {total_stages} stages",
                js::template(guide.get("total"))
            )),
            sources: vec![Source {
                title: format!(
                    "OSRS Wiki: {}",
                    js::get_str(&guide, "guide").unwrap_or_default()
                ),
                url: js::get_str(&guide, "url").unwrap_or_default().to_string(),
            }],
            plan: None,
        })
    }

    /// The body of `track_quest` other than the username check and the final `quest_progress`
    /// read: everything inside `tools.ts`'s `try` block, which catches `QuestError` into a tool
    /// result rather than a hard failure (see [`run_track_quest`](Self::run_track_quest)).
    async fn track_quest_body(
        &self,
        who: &str,
        input: &TrackQuestInput,
    ) -> planner_state::Result<String> {
        let title = quests::track_quest(
            &self.state,
            who,
            &input.quest,
            quests::TrackOptions::default(),
        )
        .await?;
        match &input.group {
            Some(Some(group_name)) => {
                let group_name = js::trim(group_name);
                let tracking = quests::get_tracking(&self.state, who)?;
                let existing = tracking.groups.iter().find(|g| {
                    js::get_str(g, "name").map(str::to_lowercase) == Some(group_name.to_lowercase())
                });
                if let Some(existing) = existing {
                    let gid = js::get_str(existing, "id").unwrap_or_default().to_string();
                    quests::track_quest(
                        &self.state,
                        who,
                        &title,
                        quests::TrackOptions {
                            group: Some(Some(gid.clone())),
                            ..Default::default()
                        },
                    )
                    .await?;
                    if let Some(conditions) = &input.group_conditions {
                        quests::update_group(
                            &self.state,
                            who,
                            &gid,
                            quests::GroupChange {
                                name: None,
                                conditions: Some(Some(conditions.clone())),
                            },
                        )
                        .await?;
                    }
                } else {
                    quests::create_group(
                        &self.state,
                        who,
                        quests::GroupInput {
                            name: group_name.to_string(),
                            parent: input.parent_group.clone(),
                            conditions: input.group_conditions.clone(),
                            plan: None,
                        },
                        std::slice::from_ref(&title),
                    )
                    .await?;
                }
            }
            Some(None) => {
                quests::track_quest(
                    &self.state,
                    who,
                    &title,
                    quests::TrackOptions {
                        group: Some(None),
                        ..Default::default()
                    },
                )
                .await?;
            }
            None => {}
        }
        if let Some(done) = &input.done
            && !done.is_empty()
        {
            quests::tick_steps(&self.state, who, &title, done, true).await?;
        }
        if let Some(undone) = &input.undone
            && !undone.is_empty()
        {
            quests::tick_steps(&self.state, who, &title, undone, false).await?;
        }
        Ok(title)
    }

    async fn run_track_quest(&self, input: TrackQuestInput) -> Result<ToolOutcome, String> {
        let Some(who) = input
            .username
            .clone()
            .or_else(|| self.context.username.clone())
        else {
            return Ok(ToolOutcome::simple(
                json!({"error": "No username: ask the player for their RSN."}),
                "Tried to track a quest",
                Some("No username".to_string()),
            ));
        };

        if input.untrack == Some(true) {
            let title = quests::untrack_quest(&self.state, &who, &input.quest)
                .await
                .map_err(|e| e.to_string())?;
            self.state.notify_tracking_change(&who);
            let progress =
                quests::quest_progress(&self.state, &who, quests::ProgressOptions::default())
                    .await
                    .map_err(|e| e.to_string())?;
            let count = progress
                .get("quests")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let mut data = Obj::new();
            data.insert(
                "untracked".into(),
                title.clone().map(Value::from).unwrap_or(Value::Null),
            );
            for (k, v) in &progress {
                data.insert(k.clone(), v.clone());
            }
            return Ok(ToolOutcome {
                data: Value::Object(data),
                label: match &title {
                    Some(t) => format!("Stopped tracking {t} for {who}"),
                    None => format!("{} wasn't tracked", input.quest),
                },
                detail: Some(format!(
                    "{count} quest{} still tracked",
                    if count == 1 { "" } else { "s" }
                )),
                sources: Vec::new(),
                plan: None,
            });
        }

        let title = match self.track_quest_body(&who, &input).await {
            Ok(t) => t,
            Err(StateError::Quest(msg)) => {
                return Ok(ToolOutcome::simple(
                    json!({"error": msg}),
                    "Tried to track a quest",
                    Some(msg),
                ));
            }
            Err(e) => return Err(e.to_string()),
        };
        self.state.notify_tracking_change(&who);

        let progress = quests::quest_progress(
            &self.state,
            &who,
            quests::ProgressOptions {
                quest: Some(title.clone()),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| e.to_string())?;
        let q = progress
            .get("quests")
            .and_then(Value::as_array)
            .and_then(|a| a.first());
        let ticked = input.done.as_ref().is_some_and(|d| !d.is_empty())
            || input.undone.as_ref().is_some_and(|d| !d.is_empty());
        let data = match q {
            Some(_) => Value::Object(progress.clone()),
            None => {
                let mut d = progress.clone();
                d.insert(
                    "note".into(),
                    json!(format!(
                        "{title} is finished: every step is ticked, or the account shows it completed."
                    )),
                );
                Value::Object(d)
            }
        };
        let detail = match q {
            Some(q) => {
                let group = q
                    .get("group")
                    .filter(|g| js::truthy(Some(g)))
                    .map(|g| format!(" \u{b7} {}", js::template(Some(g))));
                format!(
                    "{} / {} steps ticked{}",
                    js::template(q.get("done")),
                    js::template(q.get("total")),
                    group.unwrap_or_default()
                )
            }
            None => "Finished".to_string(),
        };
        Ok(ToolOutcome {
            data,
            label: if ticked {
                format!("Ticked steps in {title} for {who}")
            } else {
                format!("Tracking {title} for {who}")
            },
            detail: Some(detail),
            sources: Vec::new(),
            plan: None,
        })
    }

    /// `tools.ts`'s `trackPlanQuests`: tracks a plan's quests as a group in the quest guide, for
    /// `create_plan`/`update_plan`'s `trackQuests`. `Err` only for a failure that isn't a
    /// `QuestError` (`tools.ts` rethrows those, so the tool call fails outright); a `QuestError`
    /// (no quick guide, say) comes back as `Ok({"error": ...})`, same as the TS catch block.
    async fn track_plan_quests(&self, plan: &plans::Plan) -> Result<Value, String> {
        let Some(username) = js::get_str(plan, "username").map(str::to_string) else {
            return Ok(json!({
                "error": "The plan doesn't track an account, so its quests can't be tracked."
            }));
        };
        match quests::group_from_plan(&self.state, &username, plan, None).await {
            Ok(made) => {
                self.state.notify_tracking_change(&username);
                let mut o = Obj::new();
                o.insert(
                    "group".into(),
                    made.group.get("name").cloned().unwrap_or(Value::Null),
                );
                o.insert("stages".into(), Value::Array(made.stages));
                js::set_opt(
                    &mut o,
                    "skipped",
                    (!made.skipped.is_empty()).then(|| Value::Array(made.skipped)),
                );
                o.insert("link".into(), json!("#quest"));
                Ok(Value::Object(o))
            }
            Err(StateError::Quest(msg)) => Ok(json!({"error": msg})),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn run_create_plan(&self, input: CreatePlanInput) -> Result<ToolOutcome, String> {
        let step_likes: Vec<f2p::StepLike> = input.steps.iter().map(step_like_of).collect();
        let (problems, f2p_warnings) = if self.context.free_to_play {
            f2p::members_steps(&self.wiki_db_path, &step_likes)
        } else {
            (Vec::new(), Vec::new())
        };
        if !problems.is_empty() {
            return Ok(ToolOutcome::simple(
                json!({"error": f2p::members_steps_error(&problems)}),
                format!("Didn't save plan: {}", input.title),
                Some("Needs members content".to_string()),
            ));
        }
        let username = input
            .username
            .clone()
            .or_else(|| self.context.username.clone());
        let (plan, built_warnings) = plans::create_plan(
            &self.state,
            plans::NewPlan {
                title: input.title.clone(),
                goal: input.goal.clone(),
                steps: input.steps.clone(),
                username,
                chat_id: self.context.chat_id.clone(),
            },
        )
        .await
        .map_err(|e| e.to_string())?;
        let mut warnings = built_warnings;
        warnings.extend(f2p_warnings);
        let view = plans::view_plan(&self.state, &plan, None).await;
        let Value::Object(mut data) = plan_for_model(&view) else {
            unreachable!("plan_for_model always returns an object")
        };
        js::set_opt(
            &mut data,
            "warnings",
            (!warnings.is_empty()).then(|| json!(warnings)),
        );
        if input.track_quests == Some(true) {
            let question_group = self.track_plan_quests(&plan).await?;
            data.insert("questGroup".into(), question_group);
        }
        let title = js::get_str(&plan, "title").unwrap_or_default().to_string();
        let id = js::get_str(&plan, "id").unwrap_or_default().to_string();
        Ok(ToolOutcome {
            data: Value::Object(data),
            label: format!("Saved plan: {title}"),
            detail: Some(progress_detail(&view)),
            sources: Vec::new(),
            plan: Some(StepPlan { id, title }),
        })
    }

    async fn run_list_plans(&self) -> Result<ToolOutcome, String> {
        let views = plans::list_plan_views(&self.state)
            .await
            .map_err(|e| e.to_string())?;
        let data: Vec<Value> = views
            .iter()
            .map(|p| {
                let mut o = Obj::new();
                o.insert("id".into(), p.get("id").cloned().unwrap_or(Value::Null));
                o.insert(
                    "title".into(),
                    p.get("title").cloned().unwrap_or(Value::Null),
                );
                o.insert("goal".into(), p.get("goal").cloned().unwrap_or(Value::Null));
                js::set_opt(&mut o, "username", p.get("username").cloned());
                o.insert(
                    "link".into(),
                    json!(plan_link(js::get_str(p, "id").unwrap_or_default())),
                );
                o.insert(
                    "progress".into(),
                    p.get("progress").cloned().unwrap_or(Value::Null),
                );
                Value::Object(o)
            })
            .collect();
        let n = data.len();
        Ok(ToolOutcome::simple(
            json!(data),
            "Checked your plans",
            Some(format!("{n} plan{}", if n == 1 { "" } else { "s" })),
        ))
    }

    async fn run_get_plan(&self, input: GetPlanInput) -> Result<ToolOutcome, String> {
        let plan = plans::get_plan(&self.state, &input.id).map_err(|e| e.to_string())?;
        let Some(plan) = plan else {
            return Ok(ToolOutcome::simple(
                json!({"error": format!("No plan with id {}. Use list_plans for ids.", input.id)}),
                "Tried to read a plan",
                Some("Not found".to_string()),
            ));
        };
        let view = plans::view_plan(&self.state, &plan, None).await;
        let title = js::get_str(&plan, "title").unwrap_or_default().to_string();
        let id = js::get_str(&plan, "id").unwrap_or_default().to_string();
        Ok(ToolOutcome {
            data: plan_for_model(&view),
            label: format!("Read plan: {title}"),
            detail: Some(progress_detail(&view)),
            sources: Vec::new(),
            plan: Some(StepPlan { id, title }),
        })
    }

    async fn run_update_plan(&self, input: UpdatePlanInput) -> Result<ToolOutcome, String> {
        let Some(plan) = plans::get_plan(&self.state, &input.id).map_err(|e| e.to_string())? else {
            return Ok(ToolOutcome::simple(
                json!({"error": format!("No plan with id {}. Use list_plans for ids.", input.id)}),
                "Tried to update a plan",
                Some("Not found".to_string()),
            ));
        };
        let step_likes: Vec<f2p::StepLike> = input
            .add
            .iter()
            .flatten()
            .chain(input.edit.iter().flatten())
            .map(step_like_of)
            .collect();
        let (problems, f2p_warnings) = if self.context.free_to_play {
            f2p::members_steps(&self.wiki_db_path, &step_likes)
        } else {
            (Vec::new(), Vec::new())
        };
        if !problems.is_empty() {
            let title = js::get_str(&plan, "title").unwrap_or_default().to_string();
            return Ok(ToolOutcome::simple(
                json!({"error": f2p::members_steps_error(&problems)}),
                format!("Didn't update plan: {title}"),
                Some("Needs members content".to_string()),
            ));
        }
        let mut plan = plan;
        let before = plans::done_steps(&plan);
        let edit_value = json!({
            "title": input.title, "goal": input.goal, "add": input.add, "edit": input.edit,
            "remove": input.remove, "order": input.order,
        });
        let mut warnings = plans::edit_plan(&self.state, &mut plan, &edit_value).await;
        warnings.extend(f2p_warnings);
        plans::save_plan(&self.state, &plan).map_err(|e| e.to_string())?;
        quests::plan_steps_changed(&self.state, &plan, &before)
            .await
            .map_err(|e| e.to_string())?;
        if let Some(username) = js::get_str(&plan, "username") {
            self.state.notify_tracking_change(username);
        }
        let view = plans::view_plan(&self.state, &plan, None).await;
        let Value::Object(mut data) = plan_for_model(&view) else {
            unreachable!("plan_for_model always returns an object")
        };
        js::set_opt(
            &mut data,
            "warnings",
            (!warnings.is_empty()).then(|| json!(warnings)),
        );
        if input.track_quests == Some(true) {
            let question_group = self.track_plan_quests(&plan).await?;
            data.insert("questGroup".into(), question_group);
        }
        let title = js::get_str(&plan, "title").unwrap_or_default().to_string();
        let id = js::get_str(&plan, "id").unwrap_or_default().to_string();
        Ok(ToolOutcome {
            data: Value::Object(data),
            label: format!("Updated plan: {title}"),
            detail: Some(progress_detail(&view)),
            sources: Vec::new(),
            plan: Some(StepPlan { id, title }),
        })
    }
}

/// A raw step/check `Value` (`create_plan`'s `steps`, `update_plan`'s `add`/`edit`) reduced to
/// what [`f2p::members_steps`] needs (`tools.ts` calls `membersSteps` on the model's own input,
/// before `planner_state::plans` normalises any of it).
fn step_like_of(v: &Value) -> f2p::StepLike {
    f2p::StepLike {
        id: v.get("id").and_then(Value::as_str).map(str::to_string),
        text: v.get("text").and_then(Value::as_str).map(str::to_string),
        method: v.get("method").and_then(Value::as_str).map(str::to_string),
        check: v.get("check").cloned(),
    }
}

/// Where a plan opens in the app; the UI handles these links itself (`tools.ts`'s `planLink`).
fn plan_link(id: &str) -> String {
    format!("#plan/{id}")
}

fn progress_detail(v: &plans::PlanView) -> String {
    let progress = v.get("progress");
    let done = progress
        .and_then(|p| p.get("done"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let total = progress
        .and_then(|p| p.get("total"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let username = js::get_str(v, "username").map(|u| format!(", tracking {u}"));
    format!(
        "{done} / {total} steps done{}",
        username.unwrap_or_default()
    )
}

/// `tools.ts`'s `planForModel`: what `get_plan`/`create_plan`/`update_plan` send the model,
/// dropping the plan's own `seenAutoDone` and each step's `checkStatus`/`autoDone`/`blockedBy` in
/// favour of one `status` (and `check_unknown` only when the check couldn't run).
fn plan_for_model(v: &plans::PlanView) -> Value {
    let mut o = Obj::new();
    o.insert("id".into(), v.get("id").cloned().unwrap_or(Value::Null));
    o.insert(
        "title".into(),
        v.get("title").cloned().unwrap_or(Value::Null),
    );
    o.insert("goal".into(), v.get("goal").cloned().unwrap_or(Value::Null));
    js::set_opt(&mut o, "username", v.get("username").cloned());
    o.insert(
        "link".into(),
        json!(plan_link(js::get_str(v, "id").unwrap_or_default())),
    );
    o.insert(
        "progress".into(),
        v.get("progress").cloned().unwrap_or(Value::Null),
    );
    o.insert(
        "account".into(),
        v.get("account").cloned().unwrap_or(Value::Null),
    );
    let steps: Vec<Value> = v
        .get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|s| {
            let mut so = Obj::new();
            so.insert("id".into(), s.get("id").cloned().unwrap_or(Value::Null));
            so.insert("text".into(), s.get("text").cloned().unwrap_or(Value::Null));
            js::set_opt(&mut so, "notes", s.get("notes").cloned());
            js::set_opt(&mut so, "method", s.get("method").cloned());
            js::set_opt(&mut so, "group", s.get("group").cloned());
            js::set_opt(&mut so, "check", s.get("check").cloned());
            js::set_opt(&mut so, "dependsOn", s.get("dependsOn").cloned());
            let status = if s.get("autoDone") == Some(&Value::Bool(true)) {
                "auto"
            } else if js::truthy(s.get("done")) {
                "done"
            } else if s
                .get("blockedBy")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty())
            {
                "blocked"
            } else {
                "todo"
            };
            so.insert("status".into(), json!(status));
            if s.get("checkStatus").and_then(Value::as_str) == Some("unknown") {
                js::set_opt(&mut so, "check_unknown", s.get("checkNote").cloned());
            }
            Value::Object(so)
        })
        .collect();
    o.insert("steps".into(), Value::Array(steps));
    Value::Object(o)
}

#[async_trait]
impl ToolRunner for ToolRegistry {
    fn tool_specs(&self) -> Vec<ToolSpec> {
        self.active_tools()
            .map(|t| ToolSpec {
                name: t.name.to_string(),
                description: (t.description)(),
                input_schema: (t.schema)(),
                read_only: !t.writes,
            })
            .collect()
    }

    async fn run(&self, name: &str, args: Value) -> ToolResult {
        let Some(meta) = self.active_tools().find(|t| t.name == name) else {
            return failed(name, format!("Unknown tool: {name}"));
        };
        if let Some(help) = meta.help
            && args.get("help").and_then(Value::as_bool) == Some(true)
        {
            return ToolResult {
                output: json!({"help": help}).to_string(),
                ok: true,
                step: ToolStep {
                    name: name.to_string(),
                    label: format!("Read {name}'s notes"),
                    detail: None,
                    sources: Vec::new(),
                    ok: true,
                    plan: None,
                },
            };
        }

        let outcome = match name {
            "get_player" => parse_and_run(args, |i| self.run_get_player(i)).await,
            "wiki_query" => parse_and_run(args, |i| self.run_wiki_query(i)).await,
            "wiki_read" => parse_and_run(args, |i| self.run_wiki_read(i)).await,
            "wiki_search" => parse_and_run(args, |i| self.run_wiki_search(i)).await,
            "wiki_page" => parse_and_run(args, |i| self.run_wiki_page(i)).await,
            "ge_price" => parse_and_run(args, |i| self.run_ge_price(i)).await,
            "quest_progress" => parse_and_run(args, |i| self.run_quest_progress(i)).await,
            "quest_steps" => parse_and_run(args, |i| self.run_quest_steps(i)).await,
            "track_quest" => parse_and_run(args, |i| self.run_track_quest(i)).await,
            "create_plan" => parse_and_run(args, |i| self.run_create_plan(i)).await,
            "list_plans" => parse_and_run(args, |_: ListPlansInput| self.run_list_plans()).await,
            "get_plan" => parse_and_run(args, |i| self.run_get_plan(i)).await,
            "update_plan" => parse_and_run(args, |i| self.run_update_plan(i)).await,
            _ => unreachable!("active tool {name} has no handler"),
        };

        match outcome {
            Ok(o) => ToolResult {
                output: o.data.to_string(),
                ok: true,
                step: ToolStep {
                    name: name.to_string(),
                    label: o.label,
                    detail: o.detail,
                    sources: o.sources,
                    ok: true,
                    plan: o.plan,
                },
            },
            Err(message) => failed(name, message),
        }
    }
}

/// Parses `args` into the tool's input type, then runs it; the error text's shape
/// ("Invalid input: ...") matches `tools.ts`'s `execute()`, though the message itself doesn't —
/// that's zod's `safeParse` error formatting, which `serde_json`'s isn't trying to reproduce.
async fn parse_and_run<T, F, Fut>(args: Value, run: F) -> Result<ToolOutcome, String>
where
    T: for<'de> Deserialize<'de> + ValidateInput,
    F: FnOnce(T) -> Fut,
    Fut: std::future::Future<Output = Result<ToolOutcome, String>>,
{
    let input = serde_json::from_value::<T>(args).map_err(|e| format!("Invalid input: {e}"))?;
    input
        .validate()
        .map_err(|e| format!("Invalid input: {e}"))?;
    run(input).await
}

/// `serde`/`schemars` have no runtime equivalent of zod's `.min()`/`.max()` string-length checks
/// — `#[schemars(length(...))]` only documents the constraint in the JSON Schema, it doesn't
/// enforce it — so each input struct enforces its own here, run right after deserializing
/// (`tools.ts`'s `t.schema.safeParse(rawInput)` does both at once). Message text doesn't try to
/// match zod's; see `parse_and_run`'s doc comment.
trait ValidateInput {
    fn validate(&self) -> Result<(), String> {
        Ok(())
    }
}

fn check_len(field: &str, s: &str, min: usize, max: usize) -> Result<(), String> {
    let n = s.chars().count();
    if n < min {
        Err(format!("{field} must be at least {min} character(s)"))
    } else if n > max {
        Err(format!("{field} must be at most {max} character(s)"))
    } else {
        Ok(())
    }
}

impl ValidateInput for GetPlayerInput {
    fn validate(&self) -> Result<(), String> {
        check_len("username", &self.username, 1, 12)
    }
}

impl ValidateInput for WikiQueryInput {
    fn validate(&self) -> Result<(), String> {
        if let Some(sql) = &self.sql {
            check_len("sql", sql, 1, usize::MAX)?;
        }
        if let Some(username) = &self.username {
            check_len("username", username, 1, 12)?;
        }
        Ok(())
    }
}

impl ValidateInput for WikiReadInput {
    fn validate(&self) -> Result<(), String> {
        check_len("page", &self.page, 1, usize::MAX)
    }
}

impl ValidateInput for WikiSearchInput {
    fn validate(&self) -> Result<(), String> {
        check_len("query", &self.query, 1, usize::MAX)
    }
}

impl ValidateInput for WikiPageInput {
    fn validate(&self) -> Result<(), String> {
        check_len("title", &self.title, 1, usize::MAX)
    }
}

impl ValidateInput for GePriceInput {
    fn validate(&self) -> Result<(), String> {
        check_len("item", &self.item, 1, usize::MAX)
    }
}

/// `tools.ts`'s `execute()`'s `failed` helper: `label` is always the tool name (not the message),
/// `detail`/`output` carry the message.
fn failed(name: &str, message: String) -> ToolResult {
    ToolResult {
        output: message.clone(),
        ok: false,
        step: ToolStep {
            name: name.to_string(),
            label: name.to_string(),
            detail: Some(message),
            sources: Vec::new(),
            ok: false,
            plan: None,
        },
    }
}

/// `section?: string | number | (string | number)[]` normalised to the strings `LocalWiki::read_wiki`
/// takes, matching JS's `String(want)` on whatever was passed.
fn normalize_section(section: Option<Value>) -> Vec<String> {
    fn js_string(v: Value) -> Option<String> {
        match v {
            Value::String(s) => Some(s),
            Value::Number(n) => Some(js_number_to_string(&n)),
            _ => None,
        }
    }
    match section {
        Some(Value::Array(items)) => items.into_iter().filter_map(js_string).collect(),
        Some(v) => js_string(v).into_iter().collect(),
        None => Vec::new(),
    }
}

/// JS's default `Number` -> `String` conversion for the plain finite numbers a model would send
/// (`3` -> "3", `3.5` -> "3.5"), close enough for a section number/index.
fn js_number_to_string(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        i.to_string()
    } else if let Some(f) = n.as_f64() {
        if f == f.trunc() {
            format!("{}", f as i64)
        } else {
            f.to_string()
        }
    } else {
        n.to_string()
    }
}

/// `local.ts`-adjacent `readPart` in `tools.ts`: which part of a page `wiki_read` returned, for
/// its label.
fn read_part(data: &Value, header_only: bool) -> String {
    if header_only {
        return " (header)".to_string();
    }
    if let Some(parts) = data.get("parts").and_then(Value::as_array) {
        let names: Vec<&str> = parts
            .iter()
            .filter_map(|p| p.get("section").and_then(Value::as_str))
            .collect();
        return format!(" ({})", names.join(", "));
    }
    if data.get("intro").is_some() {
        " (outline)".to_string()
    } else {
        String::new()
    }
}

/// Mirrors `osrs/player.ts`'s `Player` -> `queryWorker.ts`'s `player`/`player_skills`/
/// `player_quests`/`player_diaries` temp tables, via `planner_wiki::QueryPlayer`.
fn to_query_player(p: &Player) -> QueryPlayer {
    QueryPlayer {
        username: p.username.clone(),
        combat_level: p.combat_level,
        total_level: p.total_level,
        levels: p.levels.iter().map(|(k, v)| (k.clone(), *v)).collect(),
        quests: p.quests.as_ref().map(|q| WikiPlayerQuests {
            completed: q.completed.clone(),
            in_progress: q.in_progress.clone(),
            not_started: q.not_started.clone(),
        }),
        diaries: p
            .diaries
            .as_ref()
            .map(|d| d.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default(),
    }
}

fn query_result_to_json(result: &QueryResult) -> Value {
    match result {
        QueryResult::Error { error } => json!({"error": error}),
        QueryResult::Rows {
            columns,
            rows,
            row_count,
            more,
            truncated,
        } => {
            json!({"columns": columns, "rows": rows, "rowCount": row_count, "more": more, "truncated": truncated})
        }
    }
}

/// `tools.ts`'s "en-GB" `toLocaleString()`: thousands-grouped with commas, no decimals (every
/// number this crate formats this way is a whole gp amount).
fn format_thousands(n: u64) -> String {
    let digits = n.to_string();
    let bytes = digits.as_bytes();
    let mut out = String::with_capacity(bytes.len() + bytes.len() / 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(*b as char);
    }
    out
}

/// `tools.ts`'s `QUERY_TOPICS`: what a `wiki_query` reads, by the tables it names, most specific
/// first.
struct QueryTopic {
    tables: &'static [&'static str],
    topic: &'static str,
    rows: Option<&'static str>,
    secondary: bool,
}

static QUERY_TOPICS: &[QueryTopic] = &[
    // Before obsolete_money_makers, so a query looking a method up in both reads as money making guides.
    QueryTopic {
        tables: &[
            "money_makers",
            "money_maker_requirements",
            "members_money_makers",
        ],
        topic: "money making guides",
        rows: Some("guide"),
        secondary: false,
    },
    QueryTopic {
        tables: &["obsolete_money_makers"],
        topic: "obsolete money making guides",
        rows: Some("guide"),
        secondary: false,
    },
    QueryTopic {
        tables: &["training_methods"],
        topic: "training methods",
        rows: Some("method"),
        secondary: false,
    },
    QueryTopic {
        tables: &["quest_order"],
        topic: "the optimal quest order",
        rows: Some("quest"),
        secondary: false,
    },
    QueryTopic {
        tables: &["drops"],
        topic: "drop tables",
        rows: Some("drop"),
        secondary: false,
    },
    QueryTopic {
        tables: &["sections", "sections_fts"],
        topic: "wiki page text",
        rows: Some("section"),
        secondary: false,
    },
    QueryTopic {
        tables: &["requirements", "links"],
        topic: "quest requirements and unlocks",
        rows: None,
        secondary: false,
    },
    QueryTopic {
        tables: &["fields"],
        topic: "wiki stats",
        rows: None,
        secondary: false,
    },
    // Usually joined in for another table's sake, so only named when nothing else is.
    QueryTopic {
        tables: &["player_quests", "player_diaries"],
        topic: "quest and diary progress",
        rows: None,
        secondary: true,
    },
    QueryTopic {
        tables: &["pages", "aliases", "categories"],
        topic: "wiki pages",
        rows: Some("page"),
        secondary: true,
    },
];

fn query_tables(sql: &str) -> HashSet<String> {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(?i)\b(?:from|join)\s+(\w+)").unwrap());
    re.captures_iter(sql).map(|m| m[1].to_lowercase()).collect()
}

/// The topics of the tables a query reads (the names after `FROM`/`JOIN`), most specific first.
fn query_topics(sql: &str) -> Vec<&'static QueryTopic> {
    let tables = query_tables(sql);
    let used: Vec<&'static QueryTopic> = QUERY_TOPICS
        .iter()
        .filter(|t| t.tables.iter().any(|name| tables.contains(*name)))
        .collect();
    let main: Vec<&'static QueryTopic> = used.iter().filter(|t| !t.secondary).copied().collect();
    if !main.is_empty() {
        main
    } else {
        used.into_iter().take(1).collect()
    }
}

/// e.g. "Searched money making guides for Zezima", "Searched drop tables and wiki stats".
fn query_label(sql: &str, username: Option<&str>) -> String {
    let topics: Vec<&str> = query_topics(sql).iter().map(|t| t.topic).collect();
    // A method looked up in both money making tables is one search of the guides.
    let shown: Vec<&str> = if topics.first() == Some(&"money making guides") {
        topics
            .into_iter()
            .filter(|t| *t != "obsolete money making guides")
            .collect()
    } else {
        topics
    };
    let what = if shown.is_empty() {
        "the wiki database".to_string()
    } else {
        shown.into_iter().take(2).collect::<Vec<_>>().join(" and ")
    };
    match username {
        Some(u) => format!("Searched {what} for {u}"),
        None => format!("Searched {what}"),
    }
}
