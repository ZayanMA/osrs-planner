# Crates

The Rust port of `backend/` (see issue #81 and the tracking issue #96). One crate per concern, so
parallel work on different issues doesn't collide on the same files.

- **core** (`planner-core`) — config (port of `config.ts`), settings (port of `settings.ts`),
  shared types, and JSON storage helpers (atomic write, read) that chats, plans and tracking will
  reuse. No I/O beyond the data folder; no HTTP.
- **wiki** (`planner-wiki`) — `wiki.db` and `wiki_query` (#83), reading the local copy for
  `wiki_read` (`local`), the wiki graph: map, quest tree, links-between (`graph`, #88), and the wiki
  sync with its images and status (`sync`, #91). Ports `backend/src/wiki/*` apart from the parsers.
- **wikitext** (`planner-wikitext`) — the pure wiki parsers (issue #84): wikitext to markdown,
  facts, sections, quest guide steps and the mirror's classification. No I/O. Checked against the
  TS output page by page by `tests/golden.rs` (see `backend/src/wiki/golden.ts`).
- **osrs** (`planner-osrs`) — Hiscores, WikiSync, GE prices, the live wiki feed, and the Quest State
  Exporter watcher, plus the MediaWiki API client the sync uses. Ports `backend/src/osrs/*` and
  `backend/src/wiki/api.ts` (#85).
- **agent** (`planner-agent`) — the tool registry, system prompt, and the three chat providers
  (Claude Code, Anthropic API, Ollama). Ports `backend/src/tools.ts`, `backend/src/prompt.ts`,
  `backend/src/providers/*` (#86, #89, #90). Claude Code mode runs the user's own `claude` CLI.
- **eval** (`planner-eval`) — `osrs-planner wiki eval`, the port of `backend/src/wiki/eval.ts`
  (#94).
- **state** (`planner-state`) — chats, goal plans and quest tracking (ports `chats.ts`, `plans.ts`,
  `quests.ts`): the files under `data/chats`, `data/plans` and `data/quest-tracking`, quest guide
  views, plan checks, group conditions and the per-player tracking change broadcast (#87).
- **server** (`osrs-planner`) — the axum app: routes, SSE streams, static/embedded frontend, and
  the `osrs-planner` binary. Ports `backend/src/index.ts` and wires the other crates together.
- **desktop** (not yet added, later) — the Tauri 2 shell that replaces `desktop/` (Electron). See
  issue #92.
