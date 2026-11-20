# Parity harness

Proves two backend builds — the TS one, the Rust one — give the same answers on the same data,
and reports how they compare on memory and speed. Every issue in the Rust port (#83–#95) used
this as its acceptance check, run with `--b` pointed at the Rust binary, until it came back with
zero differences.

**This repo's own `backend/` (the TS backend) was deleted once the Rust port replaced it (#95).**
This harness is kept for anyone who still wants to re-run the comparison, but it now needs a
separate checkout of a commit that still has `backend/` — `main`, until this branch merges:

```sh
git worktree add ../ts-backend main   # from the repo root; creates a sibling checkout
ln -s /path/to/main-checkout/backend/node_modules ../ts-backend/backend/node_modules
```

Everything below that used to say "symlink `backend/node_modules`" now reads from that checkout
instead, via `TS_BACKEND_DIR` (default: the sibling `../ts-backend` path above; set it to point
elsewhere). See "Running it" below.

Plain Node ESM/TypeScript, run with that checkout's own `tsx` (no new dependencies, nothing to
install here). Nothing in here touches a real checkout's data folder; everything it builds lives
under `parity/.generated/` (gitignored) and is deleted after each run unless you pass `--keep`.

## What's here

- **`requests.ts`** — the list of requests sent to both backends: every `GET` route in
  `backend/src/index.ts` (and `frontend/src/api.ts`), plus a few writes: `PATCH /api/settings`,
  tracking a quest, ticking a step, creating/renaming/deleting a group, creating/renaming/deleting
  a chat, and a handful of plan edits. A few routes are listed with `skip` and a `TODO` instead of
  being run — see "What's not covered yet" below.
- **`fixtures/build.ts`** — builds the fixture data folder: a small wiki copy (via
  `backend/src/wiki/fixtures.ts`'s fake wiki, the same one `npm run wiki:test` and
  `npm run wiki:golden --fake` use — see that file before touching fixture pages) plus a settings
  file, two chats, a plan and a tracked quest, written by hand in the exact shapes
  `backend/src/{chats,plans,quests,settings}.ts` read and write. Every id and timestamp in it is
  fixed, not random, so the fixture (and `requests.ts`, which refers to those ids) stays the same
  from one build to the next.
- **`fixtures/recorded/`** — real responses from the Hiscores and GE prices APIs for the public
  account "Lynx Titan" (the wiki's own example maxed account), recorded once by
  **`fixtures/record.ts`**. Committed so the harness never needs the network. Re-run
  `fixtures/record.ts` only if one of those APIs' response shape actually changes — it's the only
  script here that touches the network, and it makes four requests total.
- **`lib/mockServer.ts`** — a small local HTTP server that replays the recorded fixtures above,
  so both backends' `HISCORES_BASE_URL`, `WIKISYNC_BASE_URL` and `PRICES_BASE_URL` (see
  `backend/src/config.ts`) point at it instead of the real services.
- **`lib/backend.ts`** — spawns a backend from a shell command, waits for its first successful
  request, and can report its process tree's RSS and stop it.
- **`lib/compare.ts`** — normalises timestamps and generated ids (chat/plan uuids, a group's
  random hex8, a chat's session id) before two JSON responses are compared, so two separate runs
  — which naturally get different clocks and different random ids — can still match exactly.
- **`runner.ts`** — ties it together: builds the fixture, copies it once per backend, starts both,
  runs every request in `requests.ts` against each (with its own captured ids — a backend's own
  new chat/group id is used in that backend's later steps), diffs the normalised responses,
  diffs every JSON file each backend wrote under its data dir, and finally starts each backend's
  command again pointed at *the other's* data dir to check it can read what the other wrote.
- **`bench.ts`** — startup time, idle and post-load memory, `wiki_query`-equivalent latency
  (`GET /api/wiki/search`, which hits `wiki.db` the way the AI's `wiki_query` tool does) and a
  quest guide load, each backend in its own table row.

## Running it

With the TS checkout set up as above (and its `backend/node_modules` symlinked in from some
checkout's `npm install`), everything here runs through its `tsx`:

```sh
export TS_BACKEND_DIR=../ts-backend   # the default; only needed if your checkout is elsewhere

# TS backend against itself — the harness proving itself:
"$TS_BACKEND_DIR/backend/node_modules/.bin/tsx" parity/runner.ts

# TS vs the Rust binary:
"$TS_BACKEND_DIR/backend/node_modules/.bin/tsx" parity/runner.ts \
  --a "node dist/index.js" --a-cwd "$TS_BACKEND_DIR/backend" --a-label TS \
  --b "cargo run -p osrs-planner --release" --b-cwd . --b-label Rust

# Benchmarks, same flags:
"$TS_BACKEND_DIR/backend/node_modules/.bin/tsx" parity/bench.ts --runs 100 \
  --a "node dist/index.js" --a-cwd "$TS_BACKEND_DIR/backend" --a-label TS \
  --b "cargo run -p osrs-planner --release" --b-cwd . --b-label Rust
```

`--a`/`--b` are full shell commands (quotes and flags included); `--a-cwd`/`--b-cwd` default to
`$TS_BACKEND_DIR/backend`. With no flags at all, both sides run `tsx src/index.ts` there — i.e.
the TS backend against itself. Add `--keep` to leave `parity/.generated/runs/<timestamp>/` (or
`.../bench/<timestamp>/`) on disk afterwards, for example to inspect what a backend actually wrote.

`runner.ts` exits non-zero if anything differs (or errors), after printing every route's result
and a final count — so it's a normal CI-style pass/fail check.

## Current result (TS backend against itself)

```
0 of 57 compared routes differ (4 skipped, see TODOs above).
```

That's the harness's own acceptance check: run against itself, it must show zero differences, and
it does.

## What's not covered yet

Each of these is marked `skip` with a `TODO` right in `requests.ts`, printed by the runner as
`SKIP` rather than silently missing:

- **`POST /api/chats/:id/messages`** — needs an LLM. Driving this offline needs either a recorded
  Anthropic API response to replay (like the external APIs above) or a trivial fake provider that
  echoes tool calls predictably; once one exists, diff the saved chat's messages (normalising
  `steps[].detail` and any timing) between the two backends.
- **`GET /api/player/:username/quests/live`** and **`GET /api/quests/:username/live`** — both are
  server-sent-event streams, not a single request/response. The runner would need to open the
  stream, assert it connects and gets at least one event, then close it, rather than diffing a
  single JSON body.
- **`POST /api/wiki/sync`** — both backends already share the same fixture wiki copy (built by
  `fixtures/build.ts`), so there's nothing for a *sync* to prove yet. Recording the live wiki
  API the way Hiscores/WikiSync/prices are recorded (`fixtures/record.ts`, replayed by
  `lib/mockServer.ts`) would let this route run a real incremental sync against a mocked wiki and
  compare the resulting `index.json`/`wiki.db` between backends — see `wiki/test.ts`'s own
  before/after comparison for the approach.
- **RSS on macOS/Windows** — `lib/backend.ts`'s `rssBytes()` reads `/proc`, Linux-only. Elsewhere
  it would need a different source (e.g. shelling out to `ps -o rss=` for the whole process tree).
- **File-by-file wiki copy comparison** — `runner.ts`'s data-dir diff covers `settings.json`,
  `chats/`, `plans/` and `quest-tracking/` (what the request list's writes actually touch); it
  deliberately skips `wiki/` (markdown, `index.json`, `wiki.db`), since nothing in the request list
  mutates the wiki copy. Once `POST /api/wiki/sync` is covered (above), extend the diff to that
  folder too.

## A note on the fixture wiki

The fixture's wiki copy comes from the TS checkout's `backend/src/wiki/fixtures.ts` — the same
fake wiki `backend/src/wiki/test.ts` (the sync test) and `backend/src/wiki/golden.ts --fake` used.
If you add a page there for one of those, this harness's fixture picks it up too, automatically,
the next time it builds (nothing here needs updating unless a request in `requests.ts` should
exercise the new page specifically).
