# OSRS Planner

A self-hosted AI planner for Old School RuneScape. It looks up your real account (skills, quests, diaries) and the OSRS Wiki, then recommends money makers, quests and goals that fit what you can actually do, with the catches spelled out up front.

You choose which AI runs it:

| Provider | What it uses | Cost |
|---|---|---|
| **Claude Code** (default) | The Claude account you're logged into with Claude Code on your machine | Counts toward your Claude subscription usage |
| **Anthropic API** | Your own `ANTHROPIC_API_KEY` | Pay per use |
| **Local model** | [Ollama](https://ollama.com) running on your machine | Free, but weaker at following the "check the wiki first" rules |

This app never asks for, sees or stores your Claude login. In Claude Code mode it runs Claude Code through the [Claude Agent SDK](https://code.claude.com/docs/en/agent-sdk), which uses your existing login on your machine. You're responsible for using your own Claude account in line with Anthropic's terms.

## What it knows

| Data | Source |
|---|---|
| Skill levels, boss and minigame counts | [OSRS Hiscores](https://secure.runescape.com/m=hiscore_oldschool/overall) |
| Quests and achievement diaries | [WikiSync](https://oldschool.runescape.wiki/w/RuneScape:WikiSync), a RuneLite plugin. Install it and log in once. |
| Live quest progress (optional) | [Quest State Exporter](https://github.com/iamthecodeDECODEDORG/runelite-quest-state-exporter), a RuneLite Plugin Hub plugin. Play on the same computer as the planner. |
| Money makers and their requirements | The OSRS Wiki's money making guide data |
| Guides, locations, drops | The OSRS Wiki |
| Live GE prices and volume | [OSRS Wiki real-time prices](https://prices.runescape.wiki) |

Without WikiSync, the planner still has your levels but asks you about quests instead of guessing.

Quest State Exporter writes each quest's state to `~/.runelite/quest-state-exporter/<name>.json` (`%USERPROFILE%.runelite...` on Windows) whenever a quest changes in game, with no network access. When that file exists, the planner uses it or WikiSync, whichever is newer, and the account panel's quest list follows along live while you play. Set `RUNELITE_DIR` (in the desktop app's **Settings → App settings**, or `backend/.env`) if RuneLite's folder is somewhere else.

## Download

The desktop app needs nothing else installed: no Node.js, Git or terminal. Get the file for your system from the [latest release](https://github.com/ZayanMA/osrs-planner/releases/latest):

| OS | File | Notes |
|---|---|---|
| Windows (64-bit) | `OSRS-Planner-<version>-win-x64.exe` | An installer. The app isn't code signed yet, so SmartScreen may say it "protected your PC": click **More info → Run anyway**. |
| macOS (Apple Silicon) | `OSRS-Planner-<version>-mac-arm64.dmg` | Drag it to Applications. It isn't notarized yet, so the first time, open it, then go to **System Settings → Privacy & Security** and click **Open Anyway**. |
| macOS (Intel) | `OSRS-Planner-<version>-mac-x64.dmg` | Same as Apple Silicon. |
| Linux (x64) | `OSRS-Planner-<version>-linux-x86_64.AppImage` | Make it executable (`chmod +x`, or the file's Properties) and run it. |
| Debian / Ubuntu (x64) | `OSRS-Planner-<version>-linux-amd64.deb` | `sudo apt install ./OSRS-Planner-<version>-linux-amd64.deb` |

The app starts the planner's server and opens it in its own window; closing the window stops the server. Use **Settings → Open in browser** if you'd rather use a browser tab while the app is open.

**Settings** (provider, `ANTHROPIC_API_KEY`, Ollama, `PORT`, `RUNELITE_DIR`) are under **Settings → App settings** in the menu bar. Saving restarts the server. They're stored in `config.env`, which takes the same settings as `backend/.env` below, in the app's data folder:

| OS | Data folder |
|---|---|
| Windows | `%APPDATA%\OSRS Planner` |
| macOS | `~/Library/Application Support/OSRS Planner` |
| Linux | `~/.config/OSRS Planner` |

That folder also holds `data/` (chats, plans, model choices and the local wiki copy, the same as `backend/data` when running from source) and `logs/backend.log`. **Settings → Open data folder** opens it. Updating or uninstalling the app leaves it alone, so delete it yourself to remove everything.

Claude Code mode needs Claude Code installed ([instructions for each OS](https://code.claude.com/docs/en/setup)) and logged in once with `claude` → `/login`. The app doesn't include its own copy, which would more than double the download: it runs the `claude` on your PATH, or in `~/.local/bin` where the installer puts it. If yours is somewhere else, set its path under **Settings → App settings → Claude Code path**. Until it's found, the app shows a banner saying how to install it.

To update, install the new version over the old one.

## Running from source

Contributors, or anyone who'd rather not use the desktop app, can run the planner from a clone of the repo. The rest of this README describes that setup; paths like `backend/.env` and `backend/data` are `config.env` and `data/` in the desktop app's data folder.

## Prerequisites

- **Node.js 22.12 or newer.** The current LTS is recommended. The local wiki database uses Node's built-in SQLite, and the frontend's build tools need 22.12+ too. Check with `node --version`.
- **Git**, to clone the repo.

| OS | Node.js | Git |
|---|---|---|
| Windows | `winget install OpenJS.NodeJS.LTS`, or the installer from [nodejs.org](https://nodejs.org) | `winget install Git.Git`, or [git-scm.com](https://git-scm.com/download/win) |
| macOS | `brew install node`, or the installer from [nodejs.org](https://nodejs.org) | `xcode-select --install` (or `brew install git`) |
| Linux | Your distro's package is often too old, so use [nvm](https://github.com/nvm-sh/nvm) or [fnm](https://github.com/Schniz/fnm) (`nvm install --lts`), or [NodeSource](https://github.com/nodesource/distributions) | `sudo apt install git` (Debian/Ubuntu), `sudo dnf install git` (Fedora) |

On Windows, open a new terminal after installing so it picks up `node`, `npm` and `git`. [nvm-windows](https://github.com/coreybutler/nvm-windows) and fnm also work if you need several Node versions.

## Setup

Run these one at a time in a terminal: PowerShell or Command Prompt on Windows, Terminal on macOS or Linux. They're the same on every OS and shell.

```
git clone https://github.com/ZayanMA/osrs-planner
cd osrs-planner
npm run setup
npm start
```

Open http://127.0.0.1:4100. Stop the app with Ctrl+C.

`npm run setup` installs and builds the frontend and the backend, and creates `backend/.env` from `backend/.env.example` if you don't have one yet. Run it again after pulling updates. `npm start` starts the backend, which also serves the built frontend. Both run from the repo root (the `osrs-planner` folder).

Settings such as `PORT` or `ANTHROPIC_API_KEY` go in `backend/.env`. Every setting has a default, so you only need to edit it to change something.

<details>
<summary>Doing the same steps by hand</summary>

From the `osrs-planner` folder:

```
npm --prefix frontend install
npm --prefix frontend run build
npm --prefix backend install
npm --prefix backend run build
```

Then copy `backend/.env.example` to `backend/.env` (optional):

| Shell | Command |
|---|---|
| macOS/Linux, PowerShell | `cp backend/.env.example backend/.env` |
| Command Prompt (cmd) | `copy backend\.env.example backend\.env` |

Start the backend from inside `backend/`, because it reads `.env` from the folder it's started in. Running `node backend/dist/index.js` from the repo root silently ignores `backend/.env`.

```
cd backend
npm start
```

</details>

### Claude Code mode

Log in to Claude Code once on the same machine, as the same user that runs the app: run `claude` in a terminal and use `/login`. If you don't have the `claude` command, install Claude Code first ([instructions for each OS](https://code.claude.com/docs/en/setup)). Run from source, the app uses the copy of Claude Code that `npm run setup` installs with the Agent SDK (it shares your login), and falls back to your own `claude` (on PATH or in `~/.local/bin`) if that copy is missing. `CLAUDE_CODE_PATH` in `.env` picks a specific one.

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
- `quests/` has a folder per quest and miniquest: `overview.md` is the quest's page, and quests with a quick guide also have `guide.md` (the guide, with its links, dialogue options and floor numbers kept), `steps.json` (the guide as stages and numbered steps, each with its links, dialogue options in order, images and sub-points, and each stage's items) and `images/` (the maps and diagrams the guide shows)

`places.json` at the top of the copy maps every page whose infobox has a map (NPCs, monsters, locations, shops) to its coordinates, e.g. `"Oziach": {"x":3070,"y":3517,"plane":0}`; the pages themselves have them as a `map` field. Guide images are saved at most 800 pixels wide and only downloaded again when the file changes on the wiki; a full resync copies unchanged ones over from the old copy. Each sync prints how many images the copy holds and their total size (a sample of three image-heavy quests came to 1.3 MB). Like the text, the images are CC BY-NC-SA 3.0.

Each page starts with its infobox as header fields (`combat: 732 (Post-quest), 392 (Dragon Slayer II)` when a field differs between versions), then the page text with drop tables as compact lists. The first run takes about 15 minutes and saves its place as it goes, so an interrupted download carries on where it stopped. After that, syncing only fetches pages edited since the last sync. Only **Full resync** (or `npm run wiki:sync -- --full`) throws the copy away and downloads everything again, apart from when an app update changes the wiki database's layout, which needs one fresh download to rebuild it.

While the app is open it checks the wiki's recent changes every 15 minutes, asking only for changes since its last check. When pages in your copy have been edited on the wiki, a notice offers to sync them. While a sync runs, a small progress ring sits in the top bar: hover it for details, or click it to open Settings. The wiki's recent changes only go back about a month, so a sync of a copy older than 25 days lists every page's latest revision instead (a couple of minutes) and fetches only the ones that changed.

Once it exists, the AI gets two tools for it, which are faster and more thorough than the live wiki: `wiki_query` runs SQL against the database described below, and `wiki_read` reads a page by title, alias (including abbreviations like "DS2" and common misspellings) or path, suggesting the closest titles when nothing matches. Claude Code only shows the model the first 4,096 characters of a tool's description, so `wiki_query`'s describes the tables briefly and returns longer notes and example queries when called with `help: true`. Reading a long page returns its introduction and an outline with the size of each section, so the AI can read just the sections it needs rather than the whole page.

Each sync also builds `backend/data/wiki/wiki.db`, a SQLite database of the same pages: pages and their typed links (quest requirements and unlocks, NPC locations, mentions) form a graph, alongside tables of infobox fields (one row per version, with numbers parsed out), categories, drops with rates, quest skill requirements, and every page split into sections with a full-text index, so the AI can find which section of which page covers something without reading whole pages. The training guides' methods (level range, XP per hour) and the optimal quest guide's order are tables too. The AI queries it with read-only SQL, optionally joined with your account's levels, quests and diaries, so it can answer questions like "which quests unlock the most that I can start now" or "best melee ring" in one query and decide for itself how to rank the results. The live wiki tools stay available for pages the copy leaves out. Wiki content is [CC BY-NC-SA 3.0](https://creativecommons.org/licenses/by-nc-sa/3.0/), so keep the copy for your own use.

### Wiki map

**Wiki map** in the chat sidebar draws that database, so you can browse it yourself. The whole graph is far too big to draw at once (over 22,000 pages and nearly 250,000 links), so the map has three views:

- **Overview**: a treemap of the copy's folders sized by page count (click a folder to open its subfolders), a grid of how often each topic links to each other one (requirements and locations, drops, or plain wiki links), and the most linked-to pages in the folder you're looking at.
- **Explore**: the pages around one page, up to three links out, as a graph you can zoom and drag. Filters pick which kinds of link (requirements, alternatives, locations, drops, wiki links) and which kinds of page to include, and presets cover common questions like "where is it?" and "what drops it?". Clicking a page adds its neighbours; the panel beside the graph lists the selected page's links and opens it on the wiki. Graphs are capped (500 pages by default, up to 2,000) and say when they were cut short, keeping the pages most tied to the rest.
- **Quest tree**: quests and their own prerequisites, laid out left to right with prerequisites that are already implied by another one left out, either for every quest or for one (e.g. Dragon Slayer II). With your name loaded and WikiSync set up, quests are marked completed, in progress, ready to start or locked, and a locked quest lists what's still missing.

Explore and the quest tree can also be drawn in 3D. The map's place is kept in the address bar, so a link or a reload brings you back to the same view.

### Quest guide

**Quest guide** in the sidebar follows a quest's quick guide from the local wiki copy step by step: stages with the current step highlighted, the dialogue options to pick in order, the items each stage needs, the guide's maps and diagrams, and where each step happens (the NPC or place with its coordinates, linked to the wiki's world map). Its first page is the **Tracked** box: a card for each quest you're doing (you can track several), with its current step and progress; click one to open its guide. Quests the game shows started but you aren't tracking are listed under **In progress in game**, one click to track. If you want, a card's menu puts quests in groups, and a group can hold sub-groups and wait for a condition ("after 70 Magic", "after Waterfall Quest"), checked against your account like plan steps; without groups it's just a flat list. A plan with quests has **Track these quests**, which makes a group named after the plan with a sub-group per stage (quests behind a level you don't have yet wait in a later one), and plan and guide stay in step: finishing a quest in the guide ticks its plan step, and ticking the plan step finishes the quest in the guide. Wherever a quest is named (the account panel's quest list, plans, the quest tree and chat answers), clicking or right-clicking it opens a menu: Open guide, Track or Stop tracking, Open wiki page. **Ask about this step** docks a chat beside the guide: one per quest (or group, from its menu), kept for when you come back, and it already knows which quest and step you're on. Say "I've done that" and the AI ticks the steps; the guide and Tracked box update straight away, whoever made the change. A guide's requirements are checked against your levels and quests (a missing prerequisite quest can be tracked ahead of it), and the items each stage needs show GE prices with a total. Tick steps off as you go; ticks are saved per account in `backend/data/quest-tracking/`, so they survive restarts. With Quest State Exporter or WikiSync, the guide shows whether the account has started or finished the quest, and offers to tick every step once the game says it's done. The AI sees the same thing: `quest_progress` gives it every tracked quest's current step in one call, so it can choose across quests; `quest_steps` reads any quest's guide as numbered steps; and `track_quest` lets you track quests, group them or tick steps from the chat ("I'm doing Dragon Slayer", "done with step 6"). Steps aren't ticked automatically from the game yet; that needs a RuneLite plugin of our own (#44).

To check how well the AI answers with these tools, `npm run wiki:eval` (from `backend/`) runs a fixed set of questions through the default provider. Each question passes only if the AI took a sensible route (the right tools, no live-wiki lookups for pages the copy has, within a budget of calls and context) and a judge model finds the answer covers the question's key facts and actually answers what was asked. The questions cover quests, bosses, drops, gear, concepts, achievement diaries, where NPCs and shops are, item uses and sources, free-to-play play, and follow-ups that only make sense after an earlier message. Add `-- --username <your RSN>` to include the questions about your account, and `-- --repeat 3` to ask each question several times and report pass rates, since a single run is noisy. Questions about an account without WikiSync data use `Lynx Titan` (Hiscores only); pass `-- --unsynced-username <RSN>` to use another. Results are saved in `backend/data/wiki-eval/`, including the trimmed tool results the judge saw, so verdicts can be checked by hand. `npm run wiki:eval -- --compare <before.json> <after.json>` prints a per-question Markdown table of pass rate, calls and context between two saved runs, for PR descriptions. It uses your Claude usage like any other chat.

Published numbers (in issues and PRs) use the Claude Code provider with `claude-sonnet-5-5`, judged by `claude-haiku-5-5` (the default; `--judge-model` changes it), at `--repeat 3`.

`npm run wiki:test` (from `backend/`) checks the sync itself, offline: it runs syncs against a small fake wiki in a temporary folder and fails if an incremental sync (after edits, moves, deletions, redirect changes or a failed run) leaves the files, index or database different from a fresh full sync of the same pages.

### Choosing a model

Both Claude modes start on `claude-sonnet-5-5`. Pick Haiku, Sonnet or Opus for each mode from the settings cog at the bottom of the chat sidebar; the choice is saved in `backend/data/settings.json`. `CLAUDE_CODE_MODEL` and `ANTHROPIC_MODEL` in `.env` only set the starting model.

### Local model mode

Install Ollama and pull a model that supports tool calling, for example `ollama pull qwen3:8b`. Then set `OLLAMA_MODEL` in `.env` if you use a different model.

## Development

Run `npm run setup` once, then use two terminals, both in the `osrs-planner` folder:

```
npm run dev:backend
```

```
npm run dev:frontend
```

The first runs the API on http://127.0.0.1:4100 and restarts it when you change backend code. The second serves the UI on http://localhost:5173 with hot reload and passes `/api` requests on to the backend at 127.0.0.1:4100, so open :5173 while developing. If you've set a different `PORT`, change the proxy target in `frontend/vite.config.ts` to match. Stop each with Ctrl+C.

The same scripts exist inside each folder (`npm run dev` in `backend/` or `frontend/`). Other backend commands, such as `npm run wiki:sync` or `npm run typecheck`, run from `backend/`.

The tools the AI can call are defined once in `backend/src/tools.ts`. Each provider in `backend/src/providers/` adapts them to its own tool format.

### Desktop app

`desktop/` is an [Electron](https://www.electronjs.org) wrapper. It runs the built backend as a child process using Electron's own Node (Electron 44 has Node 24, with the built-in SQLite the wiki database needs), passing `OSRS_PLANNER_HOME=<the app's data folder>`. With that set, the backend reads `config.env` there instead of `.env`, and keeps its data in `data/` there instead of `backend/data`. The window shows the UI the backend serves; links elsewhere open in your browser. Quitting asks the backend to stop over its IPC channel (it also stops by itself if the app goes away), and kills it after 5 seconds if it hasn't.

From `desktop/`:

| Command | What it does |
|---|---|
| `npm ci` | Installs Electron and electron-builder. |
| `npm start` | Opens the app using the repo's built `backend/dist` and `frontend/dist` (run `npm run setup` first). |
| `npm run dist` | Builds the frontend and backend, stages them in `desktop/stage/` with the backend's production dependencies, and packages an installer for the current OS into `desktop/release/`. |
| `npm run smoke` | Checks the package from `npm run dist` without opening a window: runs its backend with the packaged binary, checks the UI, API and data folder, checks Claude Code mode asks for Claude Code when it isn't installed and finds it when it is, and stops the backend. CI runs it on every OS. |

Packages don't include Claude Code (the Agent SDK's copy is a 250 MB binary); the packaged app uses the user's own install. Build packages on the OS (and CPU) they're for. The [Release workflow](.github/workflows/release.yml) builds Windows, macOS (Apple Silicon and Intel) and Linux (AppImage and .deb) packages when a `v*` tag is pushed and attaches them to a draft release, taking the app's version from the tag (`v0.2.0` → 0.2.0). You can also run it by hand from the Actions tab to build the packages without releasing.

## Troubleshooting

**`npm warn EBADENGINE`, or errors about `node:sqlite` or an unsupported Node version.** Your Node is older than 22.12. Check with `node --version`, install the current LTS (see [Prerequisites](#prerequisites)), open a new terminal, and run `npm run setup` again.

**`'&&' is not a valid statement separator` in PowerShell.** Windows PowerShell 5.1 can't chain commands with `&&`. Run the commands one per line, as in [Setup](#setup).

**The desktop app says Claude Code isn't installed.** Install it ([instructions for each OS](https://code.claude.com/docs/en/setup)), run `claude` once to log in, then restart the app. If it's installed somewhere the app doesn't look (it checks your PATH and `~/.local/bin`; an app opened from the Dock may not see your shell's PATH), set **Settings → App settings → Claude Code path** to the `claude` file (`claude.exe` on Windows; `which claude` or `where claude` in a terminal prints it).

**Running from source, Claude Code mode fails to start, or says it can't find the Claude Code executable.** The Agent SDK installs its copy of Claude Code as an optional dependency for your OS and CPU (for example `@anthropic-ai/claude-agent-sdk-win32-x64`, `-darwin-arm64` or `-linux-x64`, and `-musl` variants on Alpine). Check that one is in `backend/node_modules/@anthropic-ai/`. If not, it was probably installed with `--omit=optional` (or `--no-optional`, or `omit=optional` in an `.npmrc`), or `node_modules` was copied from another machine. Delete `backend/node_modules` and run `npm run setup` again, without those options.

**`npm warn allow-scripts ... esbuild ... (postinstall: node install.js)` during setup.** Newer npm versions don't run dependencies' install scripts until you approve them. This one is harmless: the backend builds and `npm run dev:backend` works without it. You can leave it, or run `npm approve-scripts esbuild` in `backend/`.

**`claude` is not recognized / `command not found: claude`.** Claude Code isn't installed, or the terminal was opened before it was. Install it ([instructions for each OS](https://code.claude.com/docs/en/setup)), open a new terminal, and run `claude` to log in.

**`Couldn't listen on 127.0.0.1:4100: listen EADDRINUSE`.** Something else is using the port, possibly another copy of the app. Stop it, or set another port in `backend/.env`, e.g. `PORT=4101`, and open that port instead. For `npm run dev:frontend`, also change the `/api` proxy target in `frontend/vite.config.ts`.

**The desktop app says the server couldn't start.** The message shows the reason, and `logs/backend.log` in the app's data folder has the rest. The usual cause is the port being taken, for example by a copy of the planner started with `npm start`: stop that, or pick another port in **Settings → App settings**.

**Settings in `backend/.env` are ignored.** The backend reads `.env` from the folder it's started in. Start it with `npm start` from the repo root, or from inside `backend/`, not with `node backend/dist/index.js` from elsewhere.

**The page says `Cannot GET /`.** The frontend hasn't been built. Run `npm run setup` (or `npm --prefix frontend run build`) and restart.

**On Windows, a full wiki sync ends with "Couldn't rename ... wiki.new to ... wiki".** Windows can't rename a folder that another program has open. Close any terminal, editor or file explorer window that's in `backend/data/wiki` or `backend/data/wiki.new` (antivirus scans can hold it briefly too). The sync retries for about 30 seconds before giving up; after that, close whatever has it open and rename `backend/data/wiki.new` to `wiki` yourself.

## Security

The server listens on `127.0.0.1` only. Don't expose it to a network without adding your own authentication: anyone who can reach it can spend your Claude usage or API credit.
