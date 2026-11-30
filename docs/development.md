# Development

## Project layout

- [`crates/`](../crates/README.md): the Rust workspace. The server, the AI providers and tools, the wiki sync and database, and the desktop app, one crate per concern.
- `frontend/`: the React UI, built with Vite and served by the Rust server.
- `scripts/`: setup helpers.

The tools the AI can call are defined once in [`crates/agent/src/tools.rs`](../crates/agent/src/tools.rs). Each provider in `crates/agent/src/providers/` adapts them to its own tool format.

## Running in development

Run `npm run setup` once, then use two terminals, both at the repo root:

```bash
npm run dev:backend
```

```bash
npm run dev:frontend
```

- **`dev:backend`** runs the API on http://127.0.0.1:4100 as a debug build. With [`cargo-watch`](https://crates.io/crates/cargo-watch) installed (`cargo install cargo-watch`) it restarts when you change server code; without it, it's a plain `cargo run -p osrs-planner`.
- **`dev:frontend`** serves the UI on http://localhost:5173 with hot reload and proxies `/api` to the server. Open :5173 while developing. If you've changed `PORT`, change the proxy target in `frontend/vite.config.ts` to match.

On Windows, `dev:backend` needs a POSIX shell to detect `cargo-watch`. Run `cargo watch -x 'run -p osrs-planner'` or `cargo run -p osrs-planner` directly instead, or use Git Bash.

## Checks

CI ([`rust.yml`](../.github/workflows/rust.yml)) runs `cargo fmt --check`, Clippy and `cargo test --all`. See [wiki-eval.md](wiki-eval.md) for measuring the AI's answers.

## Desktop app

[`crates/desktop`](../crates/README.md) is the desktop app, built with [Tauri 2](https://tauri.app). It runs the server in-process on its own tokio runtime and shows it in the system webview, passing `OSRS_PLANNER_HOME=<the app's data folder>`. With that set, the server reads `config.env` there instead of `.env`, and keeps its data in `data/` there. Links to other sites open in your browser. Quitting stops the server and exits, forcing the exit after 5 seconds if something (like an open SSE stream) keeps it from stopping cleanly.

### Building it

Install the Tauri CLI once:

```bash
cargo install tauri-cli --version "^2"
```

On Linux, building also needs the WebKitGTK 4.1 development packages:

```bash
sudo apt install libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev
```

Windows and macOS need nothing extra (Tauri uses WebView2 and WKWebView, which are built in).

From `crates/desktop`:

| Command | What it does |
|---|---|
| `cargo tauri dev` | Runs the app from source with hot reload, building the frontend first. |
| `cargo tauri build` | Builds and embeds the frontend, and packages installers for the current OS into `target/release/bundle/`. `--bundles deb`, `appimage`, `nsis`, `dmg` or `app` picks one. |
| `osrs-planner-desktop --smoke` | Checks a built package without opening a window: starts the server on a temporary data folder, checks the UI and API are served, data and logs land in the right place, whether `claude` is found, restarting with new settings, and quitting within 5 seconds. CI runs it on every OS. |
| `osrs-planner-desktop --smoke-ui` | The same, plus opens the window and checks it rendered, including WebGL for the wiki map's 3D view. |

Packages can only be built for the OS and CPU you're on.

## Releasing

The [Release workflow](../.github/workflows/release.yml) builds Windows, macOS (Apple Silicon and Intel) and Linux (AppImage and .deb) packages when a `v*` tag is pushed, and attaches them to a draft release. The app's version comes from the tag (`v0.2.0` → 0.2.0). You can also run it by hand from the Actions tab to build the packages without releasing.
