//! Port of `backend/src/tools.ts`: the tool registry (issue #86).
//!
//! Only 6 of the 13 TS tools are ported here — `get_player`, `wiki_query`, `wiki_read`,
//! `wiki_search`, `wiki_page`, `ge_price` — plus everything they share (`COMPACT_SCHEMA`,
//! `help: true` handling, the `local`/`writes` flags, free-to-play enforcement, `ToolStep`
//! building). The other 7 (`quest_progress`, `quest_steps`, `track_quest`, `create_plan`,
//! `list_plans`, `get_plan`, `update_plan`) read and write chats/plans/quest tracking, which
//! depend on #87's `planner-state` crate — not yet in `rust-integration`. See
//! `REMAINING_TOOLS_TODO` at the bottom of this file for exactly how they slot into [`TOOLS`] once
//! that crate lands.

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
use planner_wiki::{
    LocalWiki, MoneyMakerRequirement, MoneyMakerRow, PlayerQuests as WikiPlayerQuests, QueryJob,
    QueryPlayer, QueryResult, ReadOptions, database_available, mentions_money_makers,
    query_wiki_db,
};

use crate::f2p::{FREE_TO_PLAY_QUERY_NOTE, MembersFlag, members_flags, members_note};
use crate::tool_api::{Source, StepPlan, ToolResult, ToolRunner, ToolSpec, ToolStep};
use crate::tool_text::{
    GE_PRICE_DESCRIPTION, GET_PLAYER_DESCRIPTION, MAX_DESCRIPTION_CHARS, WIKI_PAGE_DESCRIPTION,
    WIKI_QUERY_HELP, WIKI_READ_DESCRIPTION, WIKI_SEARCH_DESCRIPTION, wiki_query_description,
};

/// What the conversation a tool runs in knows: the player's account and the chat (`tools.ts`'s
/// `ToolContext`), bound into the registry once per conversation (see [`ToolRegistry::new`]) —
/// unlike the TS version, which threads it through every `runTool` call, since `ToolRunner::run`
/// (`tool_api.rs`) doesn't take one.
#[derive(Debug, Clone, Default)]
pub struct ToolContext {
    pub username: Option<String>,
    /// Unused by the 6 tools here; kept for #87's `create_plan`/`update_plan`.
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
    context: ToolContext,
}

impl ToolRegistry {
    /// Builds the registry, refusing to start if any tool's description is over
    /// [`MAX_DESCRIPTION_CHARS`] — the acceptance criterion for #86 tightens this from a warning
    /// (`tools.ts`'s `defineTool`) to a hard error.
    pub fn new(
        osrs: Arc<OsrsContext>,
        local_wiki: Arc<LocalWiki>,
        wiki_db_path: PathBuf,
        hiscores_base_url: String,
        wiki_base_url: String,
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

// TODO(#87): the remaining 7 tools (quest_progress, quest_steps, track_quest, create_plan,
// list_plans, get_plan, update_plan) depend on planner-state's chats/plans/quest-tracking types,
// which don't exist in rust-integration yet. Each slots into TOOLS above as a further ToolMeta
// entry (quest_progress/quest_steps/track_quest with local: true, create_plan/update_plan with
// writes: true), with a matching input struct, a `ToolRegistry::run_*` method, and a match arm in
// `ToolRunner::run`'s dispatch — the same shape every tool here already follows. f2p.rs's
// members_steps/members_steps_error are already ported and ready for create_plan/update_plan to
// call; planner_state's real `Check`/`StepInput`/`PlanEdit` types replace f2p::StepLike's
// loosely-typed JSON `check` field once that crate lands.
