# OSRS Planner

A self-hosted AI planner for Old School RuneScape. It looks up your real account (skills, quests, diaries) and the OSRS Wiki, then recommends money makers, quests and goals that fit what you can actually do, with the catches spelled out up front.

You choose which AI runs it:

| Provider | What it uses | Cost |
|---|---|---|
| **Claude Code** (default) | The Claude account you're logged into with Claude Code on your machine | Counts toward your Claude subscription usage |
| **Anthropic API** | Your own `ANTHROPIC_API_KEY` | Pay per use |
| **Local model** | [Ollama](https://ollama.com) running on your machine | Free, but weaker at following the "check the wiki first" rules |

This app never asks for, sees or stores your Claude login. In Claude Code mode it runs the Claude Code bundled with the [Claude Agent SDK](https://code.claude.com/docs/en/agent-sdk), which uses your existing login on your machine. You're responsible for using your own Claude account in line with Anthropic's terms.

## What it knows

| Data | Source |
|---|---|
| Skill levels, boss and minigame counts | [OSRS Hiscores](https://secure.runescape.com/m=hiscore_oldschool/overall) |
| Quests and achievement diaries | [WikiSync](https://oldschool.runescape.wiki/w/RuneScape:WikiSync), a RuneLite plugin. Install it and log in once. |
| Money makers and their requirements | The OSRS Wiki's money making guide data |
| Guides, locations, drops | The OSRS Wiki |
| Live GE prices and volume | [OSRS Wiki real-time prices](https://prices.runescape.wiki) |

Without WikiSync, the planner still has your levels but asks you about quests instead of guessing.

## Setup

You need Node.js 22.12 or newer (the local wiki database uses Node's built-in SQLite).

```bash
git clone https://github.com/ZayanMA/osrs-planner
cd osrs-planner/frontend && npm install && npm run build
cd ../backend && npm install && cp .env.example .env
npm run build && npm start
```

Open http://127.0.0.1:4100.

### Claude Code mode

Log in to Claude Code once on the same machine: run `claude` in a terminal and use `/login`. If you don't have the `claude` command, [install Claude Code](https://code.claude.com/docs) first.

Claude Code mode ignores any `ANTHROPIC_API_KEY` in `.env`, so it always uses your login rather than the key.

### API key mode

Set `ANTHROPIC_API_KEY` in `backend/.env`.

### Local wiki copy (optional, recommended)

Open **Settings → Local wiki copy → Download** in the app, or run:

```bash
cd backend
npm run wiki:sync
```

This downloads the gameplay parts of the OSRS Wiki (quests, items, monsters, bosses, NPCs, skills, locations, minigames, diaries, guides, and game mechanics pages like quest points, Slayer or Ironman Mode) into `backend/data/wiki` as markdown files in topic folders, plus an index of titles, aliases, categories and summaries. Big topics are split into subfolders, so none holds more than about 2,000 pages:

- `items/` by type: `equipment/<slot>`, `consumables/{food,potions}`, `skilling/<skill>`, `quest`, `clue-scrolls`, `construction`, `runes`, `discontinued`, `interface` and `other`
- `npcs/` by role: `quest`, `merchants`, `discontinued`, `non-interactive` and `other`
- `concepts/` for mechanics and hub pages that have no infobox of their own

Each page starts with its infobox as header fields (`combat: 732 (Post-quest), 392 (Dragon Slayer II)` when a field differs between versions), then the page text with drop tables as compact lists. The first run takes about 15 minutes and saves its place as it goes, so an interrupted download carries on where it stopped. After that, syncing only fetches pages edited since the last sync. Only **Full resync** (or `npm run wiki:sync -- --full`) throws the copy away and downloads everything again, apart from when an app update changes the wiki database's layout, which needs one fresh download to rebuild it.

While the app is open it checks the wiki's recent changes every 15 minutes, asking only for changes since its last check. When pages in your copy have been edited on the wiki, a notice offers to sync them. While a sync runs, a small progress ring sits in the top bar: hover it for details, or click it to open Settings. The wiki's recent changes only go back about a month, so a sync of a copy older than 25 days lists every page's latest revision instead (a couple of minutes) and fetches only the ones that changed.

Once it exists, the AI gets two tools for it, which are faster and more thorough than the live wiki: `wiki_query` runs SQL against the database described below, and `wiki_read` reads a page by title, alias (including abbreviations like "DS2" and common misspellings) or path, suggesting the closest titles when nothing matches. Claude Code only shows the model the first 4,096 characters of a tool's description, so `wiki_query`'s describes the tables briefly and returns longer notes and example queries when called with `help: true`. Reading a long page returns its introduction and an outline with the size of each section, so the AI can read just the sections it needs rather than the whole page.

Each sync also builds `backend/data/wiki/wiki.db`, a SQLite database of the same pages: pages and their typed links (quest requirements and unlocks, NPC locations, mentions) form a graph, alongside tables of infobox fields (one row per version, with numbers parsed out), categories, drops with rates, quest skill requirements, and every page split into sections with a full-text index, so the AI can find which section of which page covers something without reading whole pages. The training guides' methods (level range, XP per hour) and the optimal quest guide's order are tables too. The AI queries it with read-only SQL, optionally joined with your account's levels, quests and diaries, so it can answer questions like "which quests unlock the most that I can start now" or "best melee ring" in one query and decide for itself how to rank the results. The live wiki tools stay available for pages the copy leaves out. Wiki content is [CC BY-NC-SA 3.0](https://creativecommons.org/licenses/by-nc-sa/3.0/), so keep the copy for your own use.

To check how well the AI answers with these tools, `npm run wiki:eval` (from `backend/`) runs a fixed set of questions through the default provider. Each question passes only if the AI took a sensible route (the right tools, no live-wiki lookups for pages the copy has, within a budget of calls and context) and a judge model finds the answer covers the question's key facts and actually answers what was asked. The questions cover quests, bosses, drops, gear, concepts, achievement diaries, where NPCs and shops are, item uses and sources, free-to-play play, and follow-ups that only make sense after an earlier message. Add `-- --username <your RSN>` to include the questions about your account, and `-- --repeat 3` to ask each question several times and report pass rates, since a single run is noisy. Questions about an account without WikiSync data use `Lynx Titan` (Hiscores only); pass `-- --unsynced-username <RSN>` to use another. Results are saved in `backend/data/wiki-eval/`, including the trimmed tool results the judge saw, so verdicts can be checked by hand. `npm run wiki:eval -- --compare <before.json> <after.json>` prints a per-question Markdown table of pass rate, calls and context between two saved runs, for PR descriptions. It uses your Claude usage like any other chat.

Published numbers (in issues and PRs) use the Claude Code provider with `claude-sonnet-5-5`, judged by `claude-haiku-5-5` (the default; `--judge-model` changes it), at `--repeat 3`.

`npm run wiki:test` (from `backend/`) checks the sync itself, offline: it runs syncs against a small fake wiki in a temporary folder and fails if an incremental sync (after edits, moves, deletions, redirect changes or a failed run) leaves the files, index or database different from a fresh full sync of the same pages.

### Choosing a model

Both Claude modes start on `claude-sonnet-5-5`. Pick Haiku, Sonnet or Opus for each mode from the settings cog at the bottom of the chat sidebar; the choice is saved in `backend/data/settings.json`. `CLAUDE_CODE_MODEL` and `ANTHROPIC_MODEL` in `.env` only set the starting model.

### Local model mode

Install Ollama and pull a model that supports tool calling, for example `ollama pull qwen3:8b`. Then set `OLLAMA_MODEL` in `.env` if you use a different model.

## Development

```bash
cd backend && npm run dev     # API on :4100, restarts on change
cd frontend && npm run dev    # UI on :5173, proxies /api to the backend
```

The tools the AI can call are defined once in `backend/src/tools.ts`. Each provider in `backend/src/providers/` adapts them to its own tool format.

## Security

The server listens on `127.0.0.1` only. Don't expose it to a network without adding your own authentication: anyone who can reach it can spend your Claude usage or API credit.
