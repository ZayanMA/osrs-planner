# OSRS Planner

[![Rust](https://github.com/ZayanMA/osrs-planner/actions/workflows/rust.yml/badge.svg)](https://github.com/ZayanMA/osrs-planner/actions/workflows/rust.yml)
[![Latest release](https://img.shields.io/github/v/release/ZayanMA/osrs-planner)](https://github.com/ZayanMA/osrs-planner/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

A self-hosted AI planner for Old School RuneScape. It reads your real account (skills, quests, diaries) and the OSRS Wiki, then recommends money makers, quests and goals you can actually do, with the catches spelled out up front.

![A plan to unlock Vorkath, with steps checked against the account's levels and quests shown alongside](docs/screenshot.png)

## Video

[![OSRS Planner - An AI Planner for Old School RuneScape](https://img.youtube.com/vi/b02Cs1XRkCQ/hqdefault.jpg)](https://www.youtube.com/watch?v=b02Cs1XRkCQ&t=312s)

A walkthrough of the app on YouTube.

## Features

- **Advice that fits your account.** Answers are checked against your levels, quests and diaries, so it tells you what's blocking you rather than guessing.
- **A local copy of the wiki.** The gameplay parts of the OSRS Wiki, downloaded once and kept up to date, which the AI searches with SQL. [More](docs/wiki-copy.md)
- **Wiki map.** Browse how quests, items, monsters and places link together, including a quest tree marked with your progress. [More](docs/features.md#wiki-map)
- **Quest guide.** Follow a quest's quick guide step by step, track several quests at once, and ask the AI about the step you're on. [More](docs/features.md#quest-guide)
- **Plans.** Turn a goal into steps that tick themselves off as your account catches up.
- **Your choice of AI.** Claude Code, the Anthropic API, or a local model through Ollama.

## Quick start

### Desktop app

Download the file for your system from the [latest release](https://github.com/ZayanMA/osrs-planner/releases/latest). Nothing else needs installing.

| OS | File | Notes |
|---|---|---|
| Windows (64-bit) | `OSRS-Planner-<version>-win-x64.exe` | Not code signed yet: if SmartScreen blocks it, click **More info → Run anyway**. |
| macOS (Apple Silicon / Intel) | `OSRS-Planner-<version>-mac-arm64.dmg` / `-mac-x64.dmg` | Not notarized yet: the first time, open it, then click **Open Anyway** in **System Settings → Privacy & Security**. |
| Linux (x64) | `OSRS-Planner-<version>-linux-x86_64.AppImage` | `chmod +x` it and run it. |
| Debian / Ubuntu (x64) | `OSRS-Planner-<version>-linux-amd64.deb` | `sudo apt install ./OSRS-Planner-<version>-linux-amd64.deb` |

To update, install the new version over the old one. Your chats, plans and wiki copy are kept.

### From source

You need [Rust](https://rustup.rs), [Node.js](https://nodejs.org) 22.12 or newer, and Git.

```bash
git clone https://github.com/ZayanMA/osrs-planner
cd osrs-planner
npm run setup
npm start
```

Then open http://127.0.0.1:4100. Run `npm run setup` again after pulling updates.

<details>
<summary>Installing the prerequisites</summary>

| OS | Rust | Node.js | Git |
|---|---|---|---|
| Windows | `winget install Rustlang.Rustup` | `winget install OpenJS.NodeJS.LTS` | `winget install Git.Git` |
| macOS | `brew install rustup` then `rustup-init` | `brew install node` | `xcode-select --install` |
| Linux | [rustup.rs](https://rustup.rs) (distro packages are often too old) | [nvm](https://github.com/nvm-sh/nvm) or [fnm](https://github.com/Schniz/fnm) (`nvm install --lts`) | `sudo apt install git` / `sudo dnf install git` |

On Windows, open a new terminal afterwards so it finds `cargo`, `node` and `git`.

</details>

<details>
<summary>What <code>npm run setup</code> does</summary>

It builds the frontend, builds the Rust server, and creates `.env` from `.env.example` if you don't have one. By hand, from the repo root:

```bash
npm --prefix frontend install
npm --prefix frontend run build
cargo build --release -p osrs-planner
cp .env.example .env
```

`npm start` runs `cargo run --release -p osrs-planner`. Run it from the repo root, since the server reads `.env` from the folder it starts in.

</details>

## Choosing an AI provider

| Provider | What it uses | Cost |
|---|---|---|
| **Claude Code** (default) | Your own installed Claude Code and its login | Counts toward your Claude subscription |
| **Anthropic API** | Your `ANTHROPIC_API_KEY` | Pay per use |
| **Local model** | [Ollama](https://ollama.com) on your machine | Free, but worse at following the "check the wiki first" rules |

Pick the model (Haiku, Sonnet or Opus) for each Claude provider from the settings cog at the bottom of the sidebar.

**Claude Code.** [Install Claude Code](https://code.claude.com/docs/en/setup) (2.1.281 or newer), then run `claude` and use `/login` once, as the same user that runs the planner. The planner runs your own `claude`; it never sees or stores your login, and doesn't bundle a copy. You're responsible for using your Claude account in line with Anthropic's terms.

**Anthropic API.** Set `ANTHROPIC_API_KEY` in your settings.

**Local model.** Install Ollama and pull a model that supports tool calling, e.g. `ollama pull qwen3:8b`. Set `OLLAMA_MODEL` if you use a different one.

## Connecting your account

Type your RuneScape name into the account panel. The planner then reads:

| Data | Source |
|---|---|
| Skill levels, boss and minigame counts | [OSRS Hiscores](https://secure.runescape.com/m=hiscore_oldschool/overall) |
| Quests and achievement diaries | [WikiSync](https://oldschool.runescape.wiki/w/RuneScape:WikiSync), a RuneLite plugin. Install it and log in once. |
| Live quest progress (optional) | [Quest State Exporter](https://github.com/iamthecodeDECODEDORG/runelite-quest-state-exporter), a RuneLite plugin. Play on the same computer as the planner. |
| Guides, drops, money makers, GE prices | The OSRS Wiki and its [real-time prices](https://prices.runescape.wiki) |

Without WikiSync, the planner still knows your levels but asks you about quests instead of guessing.

## Local wiki copy

Recommended. In the app, open **Settings → Local wiki copy → Download**, or run `npm run wiki:sync`. The first download takes about 15 minutes and can be interrupted; after that, only changed pages are fetched, and the app offers to sync when the wiki changes.

With the copy, the AI answers faster and more thoroughly than with the live wiki. See [docs/wiki-copy.md](docs/wiki-copy.md) for what's in it and how it works.

## Configuration

Every setting is optional. When running from source they go in `.env` at the repo root (see [`.env.example`](.env.example)). In the desktop app, use **Settings → Desktop app → App settings**, which saves them to `config.env` in the app's data folder.

| Setting | Default | What it does |
|---|---|---|
| `DEFAULT_PROVIDER` | `claude-code` | `claude-code`, `anthropic-api` or `ollama` |
| `ANTHROPIC_API_KEY` | | Key for the Anthropic API provider |
| `CLAUDE_CODE_MODEL`, `ANTHROPIC_MODEL` | `claude-sonnet-5-5` | Starting model; the settings cog overrides it |
| `CLAUDE_CODE_PATH` | | Full path to `claude`, if it isn't on `PATH` |
| `OLLAMA_URL`, `OLLAMA_MODEL` | `http://127.0.0.1:11434`, `qwen3:8b` | Ollama server and model |
| `PORT` | `4100` | Port the server listens on |
| `RUNELITE_DIR` | `~/.runelite` | RuneLite's folder, for Quest State Exporter |

The desktop app keeps its settings, chats, plans, wiki copy and logs in:

| OS | Data folder |
|---|---|
| Windows | `%APPDATA%\OSRS Planner` |
| macOS | `~/Library/Application Support/OSRS Planner` |
| Linux | `~/.config/OSRS Planner` |

Uninstalling leaves this folder alone; delete it to remove everything. When running from source, the same data lives in `data/` at the repo root.

## Troubleshooting

**Claude Code shows as unavailable.** The Providers list in Settings says why. Install `claude`, run `claude update` if it's older than 2.1.281, or set `CLAUDE_CODE_PATH`.

**`claude`, `cargo` or `node` not found.** Install it, then open a new terminal. If `cargo` or `node` is too old, use rustup and nvm/fnm rather than your distro's packages.

**`EADDRINUSE` / the desktop app says the server couldn't start.** Something else, often another copy of the planner, is using port 4100. Stop it or set another `PORT`. The desktop app's `logs/backend.log` has details.

**`Cannot GET /`, or a blank page.** The frontend isn't built. Run `npm run setup` and restart.

**Settings in `.env` are ignored.** Start the server from the repo root with `npm start`.

**`'&&' is not a valid statement separator` in PowerShell.** Run the setup commands one per line.

**Windows: a full wiki sync fails to rename `wiki.new` to `wiki`.** Close any terminal, editor or Explorer window open in `data/wiki`, then try again.

## Development

```bash
npm run dev:backend    # API on :4100, restarts on changes (with cargo-watch)
npm run dev:frontend   # UI on :5173 with hot reload; open this one
```

See [docs/development.md](docs/development.md) for the project layout, building the desktop app and releasing, and [docs/wiki-eval.md](docs/wiki-eval.md) for measuring answer quality. Upgrading from an older version? See [docs/migration.md](docs/migration.md).

## Security

The server only listens on `127.0.0.1`. Don't expose it to a network without adding your own authentication: anyone who can reach it can spend your Claude usage or API credit.

## License

The code is [MIT](LICENSE) licensed. Wiki content comes from the [Old School RuneScape Wiki](https://oldschool.runescape.wiki) under [CC BY-NC-SA 3.0](https://creativecommons.org/licenses/by-nc-sa/3.0/), so keep your local copy for your own use.
