//! The free-to-play views `wiki_query` needs, ported from `backend/src/f2p.ts`. Only the part
//! `wiki_query` uses: the rest of `f2p.ts` (membership checks for plan steps, the prompt note,
//! `MEMBERS_SKILLS`) belongs to the `agent`/`osrs` crates (#85/#86), not this one.

/// Run on each wiki_query connection in free-to-play mode. Temporary views take precedence over
/// the database's own tables of the same name, so the model's queries read these without
/// changing; `main.<table>` still reads everything, for when the player asks about members
/// content by name. Pages with `members = null` (no flag in their infobox) are kept: the prompt
/// says to check them before recommending them.
pub const FREE_TO_PLAY_VIEWS: &str = r#"
CREATE TEMP VIEW pages AS SELECT * FROM main.pages WHERE members IS NOT 1;
CREATE TEMP VIEW fields AS SELECT * FROM main.fields WHERE title NOT IN (SELECT title FROM main.pages WHERE members = 1);
CREATE TEMP VIEW sections AS SELECT * FROM main.sections WHERE title NOT IN (SELECT title FROM main.pages WHERE members = 1);
CREATE TEMP VIEW drops AS SELECT * FROM main.drops WHERE monster NOT IN (SELECT title FROM main.pages WHERE members = 1);
CREATE TEMP VIEW quest_order AS SELECT * FROM main.quest_order WHERE quest NOT IN (SELECT title FROM main.pages WHERE members = 1);
CREATE TEMP VIEW training_methods AS SELECT * FROM main.training_methods WHERE guide LIKE 'Free-to-play%';"#;
