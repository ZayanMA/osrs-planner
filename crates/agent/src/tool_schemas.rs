//! Hand-authored JSON Schemas for the 7 tools #87 made possible (`quest_progress`, `quest_steps`,
//! `track_quest`, `create_plan`, `list_plans`, `get_plan`, `update_plan`), copied field for field
//! from `z.toJSONSchema()`'s actual output for `backend/src/tools.ts`'s/`plans.ts`'s zod schemas
//! (captured via `backend/src/toolsDump.ts`; see `crates/agent/tests/tools_parity.rs`).
//!
//! The other 6 tools derive their schema from a `schemars`-annotated input struct
//! (`tools.rs`), because their shapes are plain enough for that to track the zod output exactly.
//! These 7 lean on `Check` (a `z.discriminatedUnion`), nullable *and* optional fields
//! (`z.string().nullable().optional()`, which zod renders as `anyOf: [<schema>, {type: "null"}]`,
//! a shape `schemars` has no attribute for) and a schema reused across two tools
//! (`StepInput.shape.sources`, reused by `StepEdit`) — easier to copy as JSON directly than to
//! fight `schemars`'s own conventions into the exact same bytes. The input structs these schemas
//! describe (`tools.rs`) are parsed and validated by hand instead, the same way the other 6 tools'
//! `ValidateInput` impls enforce what `schemars`'s own JSON Schema output doesn't.

use serde_json::{Value, json};

const DRAFT: &str = "https://json-schema.org/draft/2020-12/schema";

/// `username` (`tools.ts`): `z.string().min(1).max(12).describe("The player's OSRS username (RSN)")`.
fn username_schema() -> Value {
    json!({ "type": "string", "minLength": 1, "maxLength": 12, "description": "The player's OSRS username (RSN)" })
}

/// `username.optional().describe("Defaults to the player's")`, used by `quest_progress` and
/// `track_quest`.
fn username_defaults_schema() -> Value {
    json!({ "description": "Defaults to the player's", "type": "string", "minLength": 1, "maxLength": 12 })
}

/// `plans.ts`'s `Check`: `z.discriminatedUnion("type", [...])`, which `z.toJSONSchema` renders as
/// `oneOf` with each branch's tag as a `const` (not `enum`, the way a plain `z.literal` elsewhere
/// renders as a bare `type: "string"` with `const`).
fn check_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "properties": {
                    "type": { "type": "string", "const": "skill" },
                    "skill": { "type": "string", "minLength": 1 },
                    "level": { "type": "integer", "minimum": 1, "maximum": 99 }
                },
                "required": ["type", "skill", "level"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "type": { "type": "string", "const": "quest" },
                    "quest": { "type": "string", "minLength": 1 }
                },
                "required": ["type", "quest"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "type": { "type": "string", "const": "diary" },
                    "area": { "type": "string", "minLength": 1 },
                    "tier": { "type": "string", "minLength": 1 }
                },
                "required": ["type", "area", "tier"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "type": { "type": "string", "const": "combat" },
                    "level": { "type": "integer", "minimum": 3, "maximum": 126 }
                },
                "required": ["type", "level"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "type": { "type": "string", "const": "quest_points" },
                    "points": { "type": "integer", "minimum": 1, "maximum": 500 }
                },
                "required": ["type", "points"],
                "additionalProperties": false
            }
        ]
    })
}

/// `StepInput.shape.sources`: `z.array(z.object({ title: z.string(), url: z.string().url() })).max(6).optional()`,
/// shared by `create_plan`'s steps and `update_plan`'s `edit` (`StepEdit.sources` is the same schema object).
fn sources_schema() -> Value {
    json!({
        "description": "Wiki links from tool results",
        "maxItems": 6,
        "type": "array",
        "items": {
            "type": "object",
            "properties": {
                "title": { "type": "string" },
                "url": { "type": "string", "format": "uri" }
            },
            "required": ["title", "url"],
            "additionalProperties": false
        }
    })
}

/// `StepInput`'s fields (`plans.ts`), shared by `create_plan`'s `steps` and `update_plan`'s `add`
/// (which extends it with `after`).
fn step_input_properties() -> Value {
    json!({
        "id": {
            "description": "Short id unique in the plan, e.g. 'ds2' or 'ranged-70', for dependsOn",
            "type": "string",
            "pattern": "^[\\w-]{1,40}$"
        },
        "text": {
            "type": "string", "minLength": 1, "maxLength": 200,
            "description": "What to do, e.g. 'Complete Dragon Slayer II' or 'Reach 70 Ranged'"
        },
        "notes": {
            "description": "How to do it: catches, a suggested training method",
            "type": "string", "maxLength": 2000
        },
        "method": {
            "description": "Skill steps: the training method in a few words, e.g. 'Canifis rooftops'",
            "type": "string", "maxLength": 120
        },
        "group": {
            "description": "Steps without a check: a short phase heading to list them under, e.g. 'Gear and supplies' or 'The kill'",
            "type": "string", "maxLength": 40
        },
        "sources": sources_schema(),
        "check": {
            "description": "Set when the account can show the step is done; leave out for items, POH setup and the like",
            "oneOf": check_schema()["oneOf"].clone()
        },
        "dependsOn": {
            "description": "Ids of steps that must be done first",
            "maxItems": 20, "type": "array", "items": { "type": "string" }
        }
    })
}

pub fn quest_progress_schema() -> Value {
    json!({
        "$schema": DRAFT,
        "type": "object",
        "properties": {
            "username": username_defaults_schema(),
            "quest": { "description": "Just this tracked quest", "type": "string", "minLength": 1 }
        },
        "additionalProperties": false
    })
}

pub fn quest_steps_schema() -> Value {
    json!({
        "$schema": DRAFT,
        "type": "object",
        "properties": {
            "quest": {
                "type": "string", "minLength": 1,
                "description": "Quest title or alias, e.g. 'Dragon Slayer I' or 'DS1'"
            },
            "from": { "description": "First step id to return", "type": "string" },
            "count": { "type": "integer", "minimum": 1, "maximum": 100 },
            "username": username_schema()
        },
        "required": ["quest"],
        "additionalProperties": false
    })
}

pub fn track_quest_schema() -> Value {
    json!({
        "$schema": DRAFT,
        "type": "object",
        "properties": {
            "username": username_defaults_schema(),
            "quest": { "type": "string", "minLength": 1, "description": "Quest title or alias" },
            "untrack": { "description": "Stop tracking it", "type": "boolean" },
            "done": {
                "description": "Step ids to tick off in that quest",
                "maxItems": 200, "type": "array", "items": { "type": "string" }
            },
            "undone": {
                "description": "Step ids to untick",
                "maxItems": 200, "type": "array", "items": { "type": "string" }
            },
            "group": {
                "description": "Group to put it in, by name; null takes it out of its group",
                "anyOf": [
                    { "type": "string", "minLength": 1, "maxLength": 80 },
                    { "type": "null" }
                ]
            },
            "parentGroup": {
                "description": "For a new group: the group to make it a sub-group of",
                "type": "string", "minLength": 1, "maxLength": 80
            },
            "groupConditions": {
                "description": "The group's conditions; [] clears them",
                "maxItems": 6, "type": "array", "items": check_schema()
            }
        },
        "required": ["quest"],
        "additionalProperties": false
    })
}

pub fn create_plan_schema() -> Value {
    json!({
        "$schema": DRAFT,
        "type": "object",
        "properties": {
            "title": {
                "type": "string", "minLength": 1, "maxLength": 80,
                "description": "Short name, e.g. 'Unlock Vorkath'"
            },
            "goal": {
                "type": "string", "minLength": 1, "maxLength": 500,
                "description": "What the player asked for"
            },
            "steps": {
                "minItems": 1, "maxItems": 80, "type": "array",
                "items": {
                    "type": "object",
                    "properties": step_input_properties(),
                    "required": ["text"],
                    "additionalProperties": false
                }
            },
            "username": {
                "description": "The account to track; defaults to the player's",
                "type": "string", "minLength": 1, "maxLength": 12
            },
            "trackQuests": {
                "description": "Also track the plan's quests in the quest guide, as a group",
                "type": "boolean"
            }
        },
        "required": ["title", "goal", "steps"],
        "additionalProperties": false
    })
}

pub fn list_plans_schema() -> Value {
    json!({ "$schema": DRAFT, "type": "object", "properties": {}, "additionalProperties": false })
}

pub fn get_plan_schema() -> Value {
    json!({
        "$schema": DRAFT,
        "type": "object",
        "properties": { "id": { "type": "string", "description": "Plan id from list_plans" } },
        "required": ["id"],
        "additionalProperties": false
    })
}

/// `update_plan`'s schema: `{ id: z.string().describe("Plan id"), ...PlanEdit.shape, trackQuests: z.boolean().optional() }`.
pub fn update_plan_schema() -> Value {
    let mut add_properties = step_input_properties();
    add_properties["after"] = json!({
        "description": "Insert after this step id; default is the end",
        "type": "string"
    });
    json!({
        "$schema": DRAFT,
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "Plan id" },
            "title": { "type": "string", "minLength": 1, "maxLength": 80 },
            "goal": { "type": "string", "minLength": 1, "maxLength": 500 },
            "add": {
                "maxItems": 40, "type": "array",
                "items": {
                    "type": "object",
                    "properties": add_properties,
                    "required": ["text"],
                    "additionalProperties": false
                }
            },
            "edit": {
                "maxItems": 40, "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "text": { "type": "string", "minLength": 1, "maxLength": 200 },
                        "notes": { "anyOf": [{ "type": "string", "maxLength": 2000 }, { "type": "null" }] },
                        "method": { "anyOf": [{ "type": "string", "maxLength": 120 }, { "type": "null" }] },
                        "group": { "anyOf": [{ "type": "string", "maxLength": 40 }, { "type": "null" }] },
                        "sources": sources_schema(),
                        "check": {
                            "description": "null removes the check",
                            "anyOf": [check_schema(), { "type": "null" }]
                        },
                        "dependsOn": { "maxItems": 20, "type": "array", "items": { "type": "string" } },
                        "done": { "type": "boolean" }
                    },
                    "required": ["id"],
                    "additionalProperties": false
                }
            },
            "remove": { "maxItems": 40, "type": "array", "items": { "type": "string" } },
            "order": {
                "description": "Every step id in the new order",
                "type": "array", "items": { "type": "string" }
            },
            "trackQuests": { "type": "boolean" }
        },
        "required": ["id"],
        "additionalProperties": false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every schema here must at least be well-formed (an object with "properties"); the real
    /// check against the TS backend's own output is `tests/tools_parity.rs`.
    #[test]
    fn schemas_are_json_objects_with_properties() {
        for schema in [
            quest_progress_schema(),
            quest_steps_schema(),
            track_quest_schema(),
            create_plan_schema(),
            list_plans_schema(),
            get_plan_schema(),
            update_plan_schema(),
        ] {
            assert!(schema["properties"].is_object());
        }
    }
}
