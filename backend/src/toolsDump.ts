// Dumps name/description/JSON-schema/help for all 13 tools ported to Rust in #86, exactly as the
// Anthropic provider builds them (z.toJSONSchema(t.schema)), for the Rust parity test
// (crates/agent/tests/tools_parity.rs) to diff against. Lives under backend/src/ (not parity/) so
// plain ESM module resolution finds backend's own node_modules (zod) by walking up from this
// file's own path; a script under parity/ can't reach it without duplicating node_modules there.
//
// Run with the backend's own tsx: backend/node_modules/.bin/tsx src/toolsDump.ts > dump.json
import { z } from "zod";
import { tools } from "./tools.js";

const PORTED = new Set([
  "get_player", "wiki_query", "wiki_read", "wiki_search", "wiki_page", "ge_price",
  "quest_progress", "quest_steps", "track_quest", "create_plan", "list_plans", "get_plan", "update_plan",
]);

const dump = tools
  .filter((t) => PORTED.has(t.name))
  .map((t) => ({
    name: t.name,
    description: t.description,
    descriptionLength: t.description.length,
    help: t.help ?? null,
    local: t.local ?? false,
    writes: t.writes ?? false,
    schema: z.toJSONSchema(t.schema),
  }));

console.log(JSON.stringify(dump, null, 2));
