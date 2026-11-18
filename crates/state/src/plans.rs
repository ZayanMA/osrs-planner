//! Port of `backend/src/plans.ts`: goal plans the AI builds from chat, checklists whose
//! account-checkable steps tick themselves. Saved one file each under `data/plans`.
//!
//! A plan is kept as the JSON object it is on disk (`id`, `title`, `goal`, `username?`, `chatId?`,
//! `createdAt`, `updatedAt`, `steps`, `seenAutoDone`), each step as `{ id, text, notes?, method?,
//! group?, sources?, check?, dependsOn?, done }`, keys in the order they were first set, so a
//! saved plan is byte for byte what the TS backend writes.

use crate::js::{self, Obj};
use crate::zod::{self, Z, int, object, string};
use crate::{Result, StateContext, StateError};
use planner_osrs::player::Player;
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{LazyLock, OnceLock};

pub const SKILLS: [&str; 24] = [
    "Attack",
    "Strength",
    "Defence",
    "Ranged",
    "Prayer",
    "Magic",
    "Runecraft",
    "Construction",
    "Hitpoints",
    "Agility",
    "Herblore",
    "Thieving",
    "Crafting",
    "Fletching",
    "Slayer",
    "Hunter",
    "Mining",
    "Smithing",
    "Fishing",
    "Cooking",
    "Firemaking",
    "Woodcutting",
    "Farming",
    "Sailing",
];

const TIERS: [&str; 4] = ["Easy", "Medium", "Hard", "Elite"];

const STEP_ID_RE: &str = r"^[A-Za-z0-9_-]{1,40}$";
const STEP_ID_SOURCE: &str = r"/^[\w-]{1,40}$/";
static STEP_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{1,40}$").unwrap());
static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9a-f-]{36}$").unwrap());

/// A plan as stored: see the module docs.
pub type Plan = Obj;
/// A plan with each check run against its account (`PlanView`).
pub type PlanView = Obj;
/// A plan view without its steps, seenAutoDone and goal (`PlanSummary`).
pub type PlanSummary = Obj;

// --- Schemas ---------------------------------------------------------------------------------

/// `Check`: what the account can show about a step.
pub fn check_schema() -> Z {
    Z::Tagged(
        "type",
        vec![
            (
                "skill",
                object(vec![
                    ("type", Z::Literal(json!("skill"))),
                    ("skill", string().min(1).z()),
                    ("level", int().min(1.0).max(99.0).z()),
                ]),
            ),
            (
                "quest",
                object(vec![
                    ("type", Z::Literal(json!("quest"))),
                    ("quest", string().min(1).z()),
                ]),
            ),
            (
                "diary",
                object(vec![
                    ("type", Z::Literal(json!("diary"))),
                    ("area", string().min(1).z()),
                    ("tier", string().min(1).z()),
                ]),
            ),
            (
                "combat",
                object(vec![
                    ("type", Z::Literal(json!("combat"))),
                    ("level", int().min(3.0).max(126.0).z()),
                ]),
            ),
            (
                "quest_points",
                object(vec![
                    ("type", Z::Literal(json!("quest_points"))),
                    ("points", int().min(1.0).max(500.0).z()),
                ]),
            ),
        ],
    )
}

fn sources_schema() -> Z {
    object(vec![("title", string().z()), ("url", string().url().z())])
        .array()
        .max(6)
        .z()
        .optional()
}

/// `StepInput`'s fields: a step as the model writes it.
pub fn step_input_fields() -> Vec<(&'static str, Z)> {
    vec![
        (
            "id",
            string().regex(STEP_ID_RE, STEP_ID_SOURCE).z().optional(),
        ),
        ("text", string().trim().min(1).max(200).z()),
        ("notes", string().max(2000).z().optional()),
        ("method", string().trim().max(120).z().optional()),
        ("group", string().trim().max(40).z().optional()),
        ("sources", sources_schema()),
        ("check", check_schema().optional()),
        ("dependsOn", string().z().array().max(20).z().optional()),
    ]
}

pub fn step_input_schema() -> Z {
    object(step_input_fields())
}

/// `StepEdit`.
pub fn step_edit_schema() -> Z {
    object(vec![
        ("id", string().z()),
        ("text", string().trim().min(1).max(200).z().optional()),
        ("notes", string().max(2000).z().nullable().optional()),
        ("method", string().trim().max(120).z().nullable().optional()),
        ("group", string().trim().max(40).z().nullable().optional()),
        ("sources", sources_schema()),
        ("check", check_schema().nullable().optional()),
        ("dependsOn", string().z().array().max(20).z().optional()),
        ("done", Z::Bool.optional()),
    ])
}

/// `PlanEdit.shape`, for tools that add fields of their own (update_plan adds id and trackQuests).
pub fn plan_edit_fields() -> Vec<(&'static str, Z)> {
    let mut add = step_input_fields();
    add.push(("after", string().z().optional()));
    vec![
        ("title", string().trim().min(1).max(80).z().optional()),
        ("goal", string().trim().min(1).max(500).z().optional()),
        ("add", object(add).array().max(40).z().optional()),
        ("edit", step_edit_schema().array().max(40).z().optional()),
        ("remove", string().z().array().max(40).z().optional()),
        ("order", string().z().array().z().optional()),
    ]
}

/// `PlanEdit`: edits to a plan, by hand in the plan view or by the model's update_plan.
pub fn plan_edit_schema() -> Z {
    object(plan_edit_fields())
}

pub fn is_step_id(id: &str) -> bool {
    STEP_ID.is_match(id)
}

// --- Files -----------------------------------------------------------------------------------

fn dir(ctx: &StateContext) -> PathBuf {
    ctx.data_dir.join("plans")
}

fn file_for(ctx: &StateContext, id: &str) -> Result<PathBuf> {
    // Ids come from URLs and the model, so only accept our own UUID format before touching the filesystem.
    if !ID.is_match(id) {
        return Err(StateError::InvalidId("Invalid plan id"));
    }
    Ok(dir(ctx).join(format!("{id}.json")))
}

fn updated_at(o: &Obj) -> &str {
    js::get_str(o, "updatedAt").unwrap_or("")
}

/// Every saved plan as stored, most recently changed first.
pub fn list_plans(ctx: &StateContext) -> Result<Vec<Plan>> {
    let dir = dir(ctx);
    std::fs::create_dir_all(&dir)?;
    let mut plans: Vec<Plan> = js::read_dir_sorted(&dir)?
        .into_iter()
        .filter(|f| f.ends_with(".json"))
        .filter_map(|f| {
            // Skip a corrupt file rather than failing the whole list.
            match serde_json::from_str::<Value>(&std::fs::read_to_string(dir.join(f)).ok()?) {
                Ok(Value::Object(plan)) => Some(plan),
                _ => None,
            }
        })
        .collect();
    plans.sort_by(|a, b| updated_at(b).cmp(updated_at(a)));
    Ok(plans)
}

pub fn get_plan(ctx: &StateContext, id: &str) -> Result<Option<Plan>> {
    let file = file_for(ctx, id)?;
    match std::fs::read_to_string(&file) {
        Ok(text) => match serde_json::from_str::<Value>(&text)? {
            Value::Object(plan) => Ok(Some(plan)),
            _ => Err(StateError::other("Plan file isn't an object")),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

pub fn save_plan(ctx: &StateContext, plan: &Plan) -> Result<()> {
    let file = file_for(ctx, js::get_str(plan, "id").unwrap_or(""))?;
    ctx.write_file(&file, &Value::Object(plan.clone()))
}

pub fn delete_plan(ctx: &StateContext, id: &str) -> Result<bool> {
    match std::fs::remove_file(file_for(ctx, id)?) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

/// A plan's steps (an empty list if it somehow has none).
pub fn steps(plan: &Plan) -> &[Value] {
    plan.get("steps")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

pub(crate) fn steps_mut(plan: &mut Plan) -> &mut Vec<Value> {
    if !plan.get("steps").is_some_and(Value::is_array) {
        plan.insert("steps".into(), json!([]));
    }
    plan.get_mut("steps").and_then(Value::as_array_mut).unwrap()
}

/// A step's id as text (`${s.id}`).
pub(crate) fn step_id(s: &Value) -> String {
    js::template(s.get("id"))
}

// --- Building and editing ----------------------------------------------------------------------

/// Wiki titles for quest names, so "DS2" or "dragon slayer 2" matches what WikiSync reports.
fn quest_titles(ctx: &StateContext, names: &[String]) -> HashMap<String, String> {
    let mut found = HashMap::new();
    if names.is_empty() || !ctx.wiki.db_available() {
        return found;
    }
    let mut list: Vec<String> = Vec::new();
    for n in names {
        let l = n.to_lowercase();
        if !list.contains(&l) {
            list.push(l);
        }
    }
    let marks = vec!["?"; list.len()].join(", ");
    let sql = format!(
        "SELECT lower(title), title FROM pages WHERE title IN ({marks}) AND folder LIKE 'quests%' \
         UNION ALL SELECT lower(a.alias), p.title FROM aliases a JOIN pages p ON p.title = a.title AND p.folder LIKE 'quests%' WHERE a.alias IN ({marks})"
    );
    let pool = ctx.wiki.pool();
    let rows: std::result::Result<Vec<(String, String)>, String> = (|| {
        let conn = pool.get().map_err(|e| e.to_string())?;
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let params: Vec<&dyn rusqlite::ToSql> = list
            .iter()
            .chain(list.iter())
            .map(|s| s as &dyn rusqlite::ToSql)
            .collect();
        let rows = stmt
            .query_map(params.as_slice(), |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    })();
    for (name, title) in rows.unwrap_or_default() {
        found.entry(name).or_insert(title);
    }
    found
}

/// Tidies checks so they match the account data: canonical skill, quest, diary area and tier
/// names. `touched` are step ids, in the order the steps were changed.
fn normalise_checks(ctx: &StateContext, steps: &mut [Value], touched: &[String]) -> Vec<String> {
    static RUNECRAFTING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^runecrafting$").unwrap());
    static DIARY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\s*(achievement\s+)?diary$").unwrap());
    let mut warnings = Vec::new();
    let at = |steps: &[Value], id: &str| steps.iter().position(|s| step_id(s) == id);
    let names: Vec<String> = touched
        .iter()
        .filter_map(|id| at(steps, id))
        .filter_map(|i| {
            let c = steps[i].get("check")?;
            (c.get("type")? == "quest").then(|| js::template(c.get("quest")))
        })
        .collect();
    let quests = quest_titles(ctx, &names);
    for id in touched {
        let Some(i) = at(steps, id) else { continue };
        let Some(step) = steps[i].as_object_mut() else {
            continue;
        };
        let Some(Value::Object(c)) = step.get_mut("check") else {
            continue;
        };
        let kind = js::template(c.get("type"));
        let mut dropped = false;
        match kind.as_str() {
            "skill" => {
                let want = js::trim(&js::template(c.get("skill"))).to_lowercase();
                let want = RUNECRAFTING.replace(&want, "runecraft").into_owned();
                match SKILLS.iter().find(|s| s.to_lowercase() == want) {
                    Some(skill) => {
                        c.insert("skill".into(), json!(skill));
                    }
                    None => {
                        warnings.push(format!(
                            "Step \"{id}\": \"{}\" isn't a skill, so its check was dropped.",
                            js::template(c.get("skill"))
                        ));
                        dropped = true;
                    }
                }
            }
            "quest" => {
                let quest = js::template(c.get("quest"));
                match quests.get(&js::trim(&quest).to_lowercase()) {
                    Some(title) => {
                        c.insert("quest".into(), json!(title));
                    }
                    None if ctx.wiki.db_available() => warnings.push(format!(
                        "Step \"{id}\": no quest called \"{quest}\" in the wiki database; it is checked as written."
                    )),
                    None => {}
                }
            }
            "diary" => {
                let area = DIARY.replace(&js::template(c.get("area")), "").into_owned();
                c.insert("area".into(), json!(js::trim(&area)));
                let want = js::trim(&js::template(c.get("tier"))).to_lowercase();
                match TIERS.iter().find(|t| t.to_lowercase() == want) {
                    Some(tier) => {
                        c.insert("tier".into(), json!(tier));
                    }
                    None => {
                        warnings.push(format!(
                            "Step \"{id}\": diary tier \"{}\" isn't one of {}, so its check was dropped.",
                            js::template(c.get("tier")),
                            TIERS.join(", ")
                        ));
                        dropped = true;
                    }
                }
            }
            _ => {}
        }
        if dropped {
            js::delete(step, "check");
        }
    }
    warnings
}

/// Turns the model's steps into stored ones: unique ids, known dependencies only.
fn build_steps(inputs: &[Value], existing: &[Value]) -> (Vec<Value>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut taken: HashSet<String> = existing.iter().map(step_id).collect();
    let mut n = existing.len();
    let steps = inputs
        .iter()
        .map(|input| {
            let given = input
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            let id = match given {
                Some(id) if !taken.contains(id) => id.to_string(),
                _ => {
                    if let Some(id) = given {
                        warnings.push(format!(
                            "Step id \"{id}\" was already used, so it was renamed."
                        ));
                    }
                    loop {
                        n += 1;
                        let id = format!("s{n}");
                        if !taken.contains(&id) {
                            break id;
                        }
                    }
                }
            };
            taken.insert(id.clone());
            let mut step = Obj::new();
            step.insert("id".into(), json!(id));
            step.insert(
                "text".into(),
                input.get("text").cloned().unwrap_or(Value::Null),
            );
            for key in ["notes", "method", "group"] {
                if js::truthy(input.get(key)) {
                    step.insert(key.into(), input[key].clone());
                }
            }
            for key in ["sources", "check", "dependsOn"] {
                if let Some(v) = input.get(key) {
                    step.insert(key.into(), v.clone());
                }
            }
            step.insert("done".into(), json!(false));
            Value::Object(step)
        })
        .collect();
    (steps, warnings)
}

fn prune_dependencies(steps: &mut [Value]) -> Vec<String> {
    let ids: HashSet<String> = steps.iter().map(step_id).collect();
    let mut warnings = Vec::new();
    for s in steps.iter_mut() {
        let id = step_id(s);
        let Some(o) = s.as_object_mut() else { continue };
        let Some(deps) = o.get("dependsOn") else {
            continue;
        };
        if !js::truthy(Some(deps)) {
            continue;
        }
        let deps: Vec<Value> = deps.as_array().cloned().unwrap_or_default();
        let ok = |d: &Value| {
            let d = js::template(Some(d));
            ids.contains(&d) && d != id
        };
        let unknown: Vec<String> = deps
            .iter()
            .filter(|d| !ok(d))
            .map(|d| format!("\"{}\"", js::template(Some(d))))
            .collect();
        if !unknown.is_empty() {
            warnings.push(format!(
                "Step \"{id}\": dropped dependsOn {} (no such step).",
                unknown.join(", ")
            ));
        }
        let kept: Vec<Value> = deps.into_iter().filter(|d| ok(d)).collect();
        if kept.is_empty() {
            js::delete(o, "dependsOn");
        } else {
            o.insert("dependsOn".into(), Value::Array(kept));
        }
    }
    warnings
}

/// What a new plan is made from: `create_plan`'s input, after parsing its steps with
/// [`step_input_schema`].
pub struct NewPlan {
    pub title: String,
    pub goal: String,
    pub steps: Vec<Value>,
    pub username: Option<String>,
    pub chat_id: Option<String>,
}

/// Saves a new plan. Returns it with the warnings about steps that were tidied up.
pub async fn create_plan(ctx: &StateContext, input: NewPlan) -> Result<(Plan, Vec<String>)> {
    let now = js::now_iso();
    let (mut built, mut warnings) = build_steps(&input.steps, &[]);
    warnings.extend(prune_dependencies(&mut built));
    let ids: Vec<String> = built.iter().map(step_id).collect();
    warnings.extend(normalise_checks(ctx, &mut built, &ids));
    let mut plan = Obj::new();
    plan.insert("id".into(), json!(js::random_uuid()));
    plan.insert("title".into(), json!(input.title));
    plan.insert("goal".into(), json!(input.goal));
    if let Some(u) = input.username {
        plan.insert("username".into(), json!(u));
    }
    if let Some(c) = input.chat_id {
        plan.insert("chatId".into(), json!(c));
    }
    plan.insert("createdAt".into(), json!(now));
    plan.insert("updatedAt".into(), json!(now));
    plan.insert("steps".into(), Value::Array(built));
    plan.insert("seenAutoDone".into(), json!([]));
    // Steps the account already meets when the plan is made aren't news, so don't announce them later.
    let view = view_plan(ctx, &plan, None).await;
    plan.insert("seenAutoDone".into(), Value::Array(auto_done_ids(&view)));
    save_plan(ctx, &plan)?;
    Ok((plan, warnings))
}

fn auto_done_ids(view: &PlanView) -> Vec<Value> {
    steps(view)
        .iter()
        .filter(|s| s.get("autoDone") == Some(&Value::Bool(true)))
        .map(|s| s.get("id").cloned().unwrap_or(Value::Null))
        .collect()
}

/// Applies an edit (parsed with [`plan_edit_schema`]) to a plan in memory. The caller saves it.
/// Returns warnings about what couldn't be done as asked.
pub async fn edit_plan(ctx: &StateContext, plan: &mut Plan, edit: &Value) -> Vec<String> {
    let mut warnings = Vec::new();
    if js::truthy(edit.get("title")) {
        plan.insert("title".into(), edit["title"].clone());
    }
    if js::truthy(edit.get("goal")) {
        plan.insert("goal".into(), edit["goal"].clone());
    }

    if let Some(remove) = edit.get("remove").and_then(Value::as_array)
        && !remove.is_empty()
    {
        let mut gone: Vec<String> = Vec::new();
        for id in remove.iter().filter_map(Value::as_str) {
            if !gone.iter().any(|g| g == id) {
                gone.push(id.to_string());
            }
        }
        for id in &gone {
            if !steps(plan).iter().any(|s| step_id(s) == *id) {
                warnings.push(format!("No step \"{id}\" to remove."));
            }
        }
        steps_mut(plan).retain(|s| !gone.contains(&step_id(s)));
    }

    let mut touched: Vec<String> = Vec::new();
    for e in edit
        .get("edit")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let id = js::template(e.get("id"));
        let Some(step) = steps_mut(plan)
            .iter_mut()
            .find(|s| step_id(s) == id)
            .and_then(Value::as_object_mut)
        else {
            warnings.push(format!("No step \"{id}\" to edit."));
            continue;
        };
        if let Some(text) = e.get("text") {
            step.insert("text".into(), text.clone());
        }
        // null or an empty string clears an optional text field.
        for key in ["notes", "method", "group"] {
            match e.get(key) {
                Some(Value::Null) => js::delete(step, key),
                Some(Value::String(s)) if s.is_empty() => js::delete(step, key),
                Some(v) => {
                    step.insert(key.into(), v.clone());
                }
                None => {}
            }
        }
        if let Some(v) = e.get("sources") {
            step.insert("sources".into(), v.clone());
        }
        match e.get("check") {
            Some(Value::Null) => js::delete(step, "check"),
            Some(v) => {
                step.insert("check".into(), v.clone());
            }
            None => {}
        }
        for key in ["dependsOn", "done"] {
            if let Some(v) = e.get(key) {
                step.insert(key.into(), v.clone());
            }
        }
        touched.push(id);
    }

    for a in edit
        .get("add")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (built, built_warnings) = build_steps(std::slice::from_ref(a), steps(plan));
        warnings.extend(built_warnings);
        let new = built.into_iter().next().unwrap();
        let new_id = step_id(&new);
        let after = a
            .get("after")
            .filter(|v| js::truthy(Some(v)))
            .map(|v| js::template(Some(v)));
        let at = after
            .as_ref()
            .and_then(|after| steps(plan).iter().position(|s| step_id(s) == *after));
        if let (Some(after), None) = (&after, at) {
            warnings.push(format!(
                "No step \"{after}\" to add after, so \"{new_id}\" went at the end."
            ));
        }
        let list = steps_mut(plan);
        let index = at.map_or(list.len(), |i| i + 1);
        list.insert(index, new);
        touched.push(new_id);
    }

    if let Some(order) = edit.get("order").and_then(Value::as_array) {
        let order: Vec<String> = order.iter().map(|v| js::template(Some(v))).collect();
        let current = steps(plan).to_vec();
        let mut by_id: HashMap<String, Value> = HashMap::new();
        for s in &current {
            by_id.insert(step_id(s), s.clone());
        }
        let mut ordered: Vec<Value> = order
            .iter()
            .filter_map(|id| by_id.get(id).cloned())
            .collect();
        let rest: Vec<Value> = current
            .into_iter()
            .filter(|s| !order.contains(&step_id(s)))
            .collect();
        if !rest.is_empty() {
            warnings.push(format!(
                "order left out {}; they were kept at the end.",
                rest.iter()
                    .map(|s| format!("\"{}\"", step_id(s)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        ordered.extend(rest);
        *steps_mut(plan) = ordered;
    }

    warnings.extend(prune_dependencies(steps_mut(plan)));
    warnings.extend(normalise_checks(ctx, steps_mut(plan), &touched));
    // Like a new plan, a step the account already meets when it's added or rechecked isn't news.
    let has_check = touched.iter().any(|id| {
        steps(plan)
            .iter()
            .find(|s| step_id(s) == *id)
            .is_some_and(|s| js::truthy(s.get("check")))
    });
    if has_check {
        let view = view_plan(ctx, plan, None).await;
        let met: Vec<Value> = steps(&view)
            .iter()
            .filter(|s| {
                s.get("autoDone") == Some(&Value::Bool(true)) && touched.contains(&step_id(s))
            })
            .map(|s| s.get("id").cloned().unwrap_or(Value::Null))
            .collect();
        let mut seen: Vec<Value> = Vec::new();
        let old = plan
            .get("seenAutoDone")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for id in old.into_iter().chain(met) {
            if !seen.contains(&id) {
                seen.push(id);
            }
        }
        plan.insert("seenAutoDone".into(), Value::Array(seen));
    }
    plan.insert("updatedAt".into(), json!(js::now_iso()));
    warnings
}

// --- Checks ------------------------------------------------------------------------------------

/// What the account says about a step's check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Met,
    Unmet,
    Unknown,
}

impl CheckStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            CheckStatus::Met => "met",
            CheckStatus::Unmet => "unmet",
            CheckStatus::Unknown => "unknown",
        }
    }
}

/// A check, as stored (`{ type: "skill", skill, level }` and the rest). Kept as its JSON so it's
/// written back exactly as it came.
pub type Check = Value;

#[derive(Debug, Clone)]
pub struct Evaluation {
    pub status: CheckStatus,
    pub note: Option<String>,
    pub current: Option<f64>,
    /// The check's own value (`check.level`, `check.points`).
    pub target: Option<Value>,
    /// For quest checks with quest data: "completed", "in_progress" or "not_started".
    pub quest_status: Option<&'static str>,
}

impl Evaluation {
    fn status(status: CheckStatus) -> Self {
        Evaluation {
            status,
            note: None,
            current: None,
            target: None,
            quest_status: None,
        }
    }
    fn unknown(note: impl Into<String>) -> Self {
        Evaluation {
            note: Some(note.into()),
            ..Self::status(CheckStatus::Unknown)
        }
    }
}

/// The account a plan's checks run against (`Account`).
pub struct Account {
    pub player: Option<Player>,
    pub error: Option<String>,
    pub checked_at: Option<String>,
    /// Quest points, counted the first time a check needs them.
    qp: OnceLock<Option<f64>>,
}

impl Account {
    pub fn of(player: Option<Player>) -> Self {
        Account {
            player,
            error: None,
            checked_at: None,
            qp: OnceLock::new(),
        }
    }
}

/// The subset of the player wiki_query's player tables need.
pub(crate) fn query_player(p: &Player) -> planner_wiki::QueryPlayer {
    planner_wiki::QueryPlayer {
        username: p.username.clone(),
        combat_level: p.combat_level,
        total_level: p.total_level,
        levels: p.levels.iter().map(|(k, v)| (k.clone(), *v)).collect(),
        quests: p.quests.as_ref().map(|q| planner_wiki::PlayerQuests {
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

/// Quest points from completed quests, worked out from the wiki's quest infoboxes (WikiSync doesn't report them).
fn quest_points(ctx: &StateContext, player: &Player) -> Option<f64> {
    if player.quests.is_none() || !ctx.wiki.db_available() {
        return None;
    }
    let result = planner_wiki::query_wiki_db(planner_wiki::QueryJob {
        player: Some(query_player(player)),
        ..planner_wiki::simple_job(
            ctx.wiki.db_path(),
            "SELECT coalesce(sum(qp), 0) FROM (SELECT max(f.num) AS qp FROM fields f JOIN player_quests q ON q.quest = f.title AND q.status = 'completed' \
             WHERE f.field = 'quest points reward' GROUP BY f.title)",
            false,
        )
    });
    match result {
        planner_wiki::QueryResult::Rows { rows, .. } => Some(
            rows.first()
                .and_then(|r| r.first())
                .map_or(0.0, |v| js::to_f64(Some(v))),
        ),
        planner_wiki::QueryResult::Error { .. } => None,
    }
}

/// `plans.ts`'s `loose`: for matching diary areas.
fn loose(s: &str) -> String {
    s.to_lowercase()
        .replace('&', "and")
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .collect()
}

fn evaluate(ctx: &StateContext, check: &Check, account: &Account) -> Option<Evaluation> {
    let Some(player) = &account.player else {
        return Some(Evaluation::unknown(
            account
                .error
                .clone()
                .unwrap_or_else(|| "No account to check against".into()),
        ));
    };
    let met = |b: bool| {
        if b {
            CheckStatus::Met
        } else {
            CheckStatus::Unmet
        }
    };
    let kind = check.get("type").and_then(Value::as_str)?;
    Some(match kind {
        "skill" => {
            let skill = check
                .get("skill")
                .and_then(Value::as_str)
                .unwrap_or("undefined");
            let current = player.levels.get(skill).copied().unwrap_or(1) as f64;
            Evaluation {
                current: Some(current),
                target: check.get("level").cloned(),
                ..Evaluation::status(met(current >= js::to_f64(check.get("level"))))
            }
        }
        "combat" => {
            let current = player.combat_level as f64;
            Evaluation {
                current: Some(current),
                target: check.get("level").cloned(),
                ..Evaluation::status(met(current >= js::to_f64(check.get("level"))))
            }
        }
        "quest" => {
            let Some(quests) = &player.quests else {
                return Some(Evaluation::unknown("No quest data: tick by hand"));
            };
            let name = js::template(check.get("quest")).to_lowercase();
            let has = |list: &[String]| list.iter().any(|q| q.to_lowercase() == name);
            if has(&quests.completed) {
                Evaluation {
                    quest_status: Some("completed"),
                    ..Evaluation::status(CheckStatus::Met)
                }
            } else {
                Evaluation {
                    quest_status: Some(if has(&quests.in_progress) {
                        "in_progress"
                    } else {
                        "not_started"
                    }),
                    ..Evaluation::status(CheckStatus::Unmet)
                }
            }
        }
        "diary" => {
            let Some(diaries) = &player.diaries else {
                return Some(Evaluation::unknown("No WikiSync diary data: tick by hand"));
            };
            let want = js::template(check.get("area"));
            let Some((_, tiers)) = diaries.iter().find(|(a, _)| loose(a) == loose(&want)) else {
                return Some(Evaluation::unknown(format!(
                    "WikiSync has no \"{want}\" diary"
                )));
            };
            let tier = js::template(check.get("tier")).to_lowercase();
            Evaluation::status(met(tiers.iter().any(|t| t.to_lowercase() == tier)))
        }
        "quest_points" => {
            if player.quests.is_none() {
                return Some(Evaluation::unknown("No quest data: tick by hand"));
            }
            let Some(qp) = *account.qp.get_or_init(|| quest_points(ctx, player)) else {
                return Some(Evaluation::unknown(
                    "Couldn't count quest points without the wiki database",
                ));
            };
            Evaluation {
                note: Some(format!("{} quest points", js::num_str(qp))),
                current: Some(qp),
                target: check.get("points").cloned(),
                ..Evaluation::status(met(qp >= js::to_f64(check.get("points"))))
            }
        }
        _ => return None,
    })
}

/// Runs one check against an account, as a plan step's is: the quest guide's group conditions
/// reuse them. None for a check of no known type.
pub fn evaluate_check(
    ctx: &StateContext,
    check: &Check,
    player: Option<&Player>,
) -> Option<Evaluation> {
    evaluate(ctx, check, &Account::of(player.cloned()))
}

/// Runs a check against an already-loaded account, reusing its quest points between checks.
pub fn evaluate_with(ctx: &StateContext, check: &Check, account: &Account) -> Option<Evaluation> {
    evaluate(ctx, check, account)
}

/// A check in a few words: "60 Attack", "Waterfall Quest", "combat level 70", "100 quest points", "Varrock Hard diary".
pub fn check_label(check: &Check) -> String {
    let t = |k: &str| js::template(check.get(k));
    match check.get("type").and_then(Value::as_str) {
        Some("skill") => format!("{} {}", t("level"), t("skill")),
        Some("quest") => t("quest"),
        Some("combat") => format!("combat level {}", t("level")),
        Some("quest_points") => format!("{} quest points", t("points")),
        Some("diary") => format!("{} {} diary", t("area"), t("tier")),
        _ => "undefined".into(),
    }
}

// --- Views -------------------------------------------------------------------------------------

/// getPlayer keeps results for 5 minutes, so a load inside that window reuses the earlier time;
/// this follows that cache closely enough to say "checked 3 min ago".
const PLAYER_CACHE: std::time::Duration = std::time::Duration::from_secs(5 * 60);

fn checked_time(ctx: &StateContext, username: &str) -> String {
    let key = js::trim(username).to_lowercase();
    let mut fetched = ctx.fetched_at.lock().unwrap();
    let fresh = fetched
        .get(&key)
        .is_some_and(|(at, _)| at.elapsed() < PLAYER_CACHE);
    if !fresh {
        fetched.insert(key.clone(), (std::time::Instant::now(), js::now_iso()));
    }
    fetched[&key].1.clone()
}

/// Loads the account a plan tracks.
pub async fn load_account(ctx: &StateContext, username: Option<&str>) -> Account {
    let Some(username) = username.filter(|u| !u.is_empty()) else {
        return Account {
            error: Some("The plan doesn't track an account".into()),
            ..Account::of(None)
        };
    };
    match ctx.osrs.get_player(username).await {
        Ok(Some(player)) => Account {
            checked_at: Some(checked_time(ctx, username)),
            ..Account::of(Some(player))
        },
        Ok(None) => Account {
            error: Some(format!("\"{username}\" isn't on the Hiscores or WikiSync")),
            ..Account::of(None)
        },
        Err(err) => Account {
            error: Some(format!("Couldn't load {username}: {err}")),
            ..Account::of(None)
        },
    }
}

/// The plan with each check run against its tracked account. Worked out on every read so it
/// follows the account. `account` is loaded for the plan's username when not given.
pub async fn view_plan(ctx: &StateContext, plan: &Plan, account: Option<&Account>) -> PlanView {
    let loaded;
    let account = match account {
        Some(a) => a,
        None => {
            loaded = load_account(ctx, js::get_str(plan, "username")).await;
            &loaded
        }
    };
    let mut views: Vec<Value> = steps(plan)
        .iter()
        .map(|s| {
            let mut v = s.as_object().cloned().unwrap_or_default();
            let e = if js::truthy(s.get("check")) {
                evaluate(ctx, &s["check"], account)
            } else {
                None
            };
            let e = e.as_ref();
            js::set_opt(&mut v, "checkStatus", e.map(|e| json!(e.status.as_str())));
            js::set_opt(
                &mut v,
                "checkNote",
                e.and_then(|e| e.note.clone()).map(Value::from),
            );
            v.insert(
                "autoDone".into(),
                json!(e.is_some_and(|e| e.status == CheckStatus::Met)),
            );
            v.insert("blockedBy".into(), json!([]));
            js::set_opt(&mut v, "current", e.and_then(|e| e.current).map(js::number));
            js::set_opt(&mut v, "target", e.and_then(|e| e.target.clone()));
            js::set_opt(
                &mut v,
                "questStatus",
                e.and_then(|e| e.quest_status).map(Value::from),
            );
            Value::Object(v)
        })
        .collect();
    let mut done: Vec<String> = Vec::new();
    for s in &views {
        let id = step_id(s);
        if (js::truthy(s.get("done")) || s["autoDone"] == true) && !done.contains(&id) {
            done.push(id);
        }
    }
    for s in &mut views {
        if done.contains(&step_id(s)) {
            continue;
        }
        let blocked: Vec<Value> = s
            .get("dependsOn")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|d| !done.contains(&js::template(Some(d))))
            .cloned()
            .collect();
        s["blockedBy"] = Value::Array(blocked);
    }
    let seen: Vec<String> = plan
        .get("seenAutoDone")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|v| js::template(Some(v)))
        .collect();
    let new_auto_done: Vec<Value> = views
        .iter()
        .filter(|s| s["autoDone"] == true && !seen.contains(&step_id(s)))
        .map(|s| json!({ "id": s.get("id"), "text": s.get("text") }))
        .collect();
    let total = views.len();
    let mut view = plan.clone();
    view.insert("steps".into(), Value::Array(views));
    view.insert(
        "progress".into(),
        json!({ "done": done.len(), "total": total }),
    );
    let account_state = if js::truthy(plan.get("username")) {
        let mut a = Obj::new();
        a.insert("found".into(), json!(account.player.is_some()));
        a.insert(
            "wikisync".into(),
            json!(account.player.as_ref().is_some_and(|p| p.quests.is_some())),
        );
        js::set_opt(&mut a, "error", account.error.clone().map(Value::from));
        js::set_opt(
            &mut a,
            "checkedAt",
            account.checked_at.clone().map(Value::from),
        );
        js::set_opt(
            &mut a,
            "syncedAt",
            account
                .player
                .as_ref()
                .and_then(|p| p.sources.wikisync_updated.clone())
                .map(Value::from),
        );
        Value::Object(a)
    } else {
        Value::Null
    };
    view.insert("account".into(), account_state);
    view.insert("newAutoDone".into(), Value::Array(new_auto_done));
    view
}

/// Every plan's view, loading each tracked account once however many plans track it.
pub async fn list_plan_views(ctx: &StateContext) -> Result<Vec<PlanView>> {
    let plans = list_plans(ctx)?;
    let mut accounts: HashMap<String, Account> = HashMap::new();
    let mut views = Vec::with_capacity(plans.len());
    for p in &plans {
        let username = js::get_str(p, "username");
        let key = username.map(str::to_lowercase).unwrap_or_default();
        if !accounts.contains_key(&key) {
            let account = load_account(ctx, username).await;
            accounts.insert(key.clone(), account);
        }
        views.push(view_plan(ctx, p, accounts.get(&key)).await);
    }
    Ok(views)
}

/// A plan view without its steps, seenAutoDone and goal.
pub fn summarise(view: &PlanView) -> PlanSummary {
    let mut rest = view.clone();
    for key in ["steps", "seenAutoDone", "goal"] {
        js::delete(&mut rest, key);
    }
    rest
}

/// Records which auto-done steps the player has now seen; ones no longer auto-done drop out so
/// they're news again later.
pub fn mark_seen(ctx: &StateContext, plan: &mut Plan, ids: &[String]) -> Result<()> {
    let known: HashSet<String> = steps(plan).iter().map(step_id).collect();
    let mut seen: Vec<Value> = Vec::new();
    for id in ids.iter().filter(|id| known.contains(*id)) {
        if !seen.iter().any(|s| s == id.as_str()) {
            seen.push(json!(id));
        }
    }
    plan.insert("seenAutoDone".into(), Value::Array(seen));
    save_plan(ctx, plan)
}

/// Each plan step's done, to compare after a change (`doneSteps`).
pub fn done_steps(plan: &Plan) -> HashMap<String, Value> {
    steps(plan)
        .iter()
        .map(|s| (step_id(s), s.get("done").cloned().unwrap_or(Value::Null)))
        .collect()
}

/// Parses a body or tool input against a schema; a shorthand for [`zod::parse`].
pub fn parse(schema: &Z, v: Option<&Value>) -> std::result::Result<Value, zod::ZodError> {
    zod::parse(schema, v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_steps_renames_taken_ids_and_drops_empty_text_fields() {
        let inputs = vec![
            json!({ "id": "a", "text": "One", "notes": "" }),
            json!({ "id": "a", "text": "Two", "dependsOn": ["a", "zz"] }),
        ];
        let (mut steps, warnings) = build_steps(&inputs, &[]);
        assert_eq!(
            warnings,
            vec!["Step id \"a\" was already used, so it was renamed."]
        );
        assert_eq!(
            js::stringify(&steps[0]),
            r#"{"id":"a","text":"One","done":false}"#
        );
        assert_eq!(step_id(&steps[1]), "s1");
        let w = prune_dependencies(&mut steps);
        assert_eq!(
            w,
            vec!["Step \"s1\": dropped dependsOn \"zz\" (no such step)."]
        );
        assert_eq!(steps[1]["dependsOn"], json!(["a"]));
    }

    #[test]
    fn labels() {
        assert_eq!(
            check_label(&json!({ "type": "skill", "skill": "Attack", "level": 60 })),
            "60 Attack"
        );
        assert_eq!(
            check_label(&json!({ "type": "diary", "area": "Varrock", "tier": "Hard" })),
            "Varrock Hard diary"
        );
    }
}
