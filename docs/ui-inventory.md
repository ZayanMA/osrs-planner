# UI inventory (baseline for #22)

What the frontend uses today, so the design system covers all of it. Screenshots of each screen are in
`docs/ui-baseline/` (desktop 1440×900, tablet 1024×768, phone 390×844; `-light` and `-dark` for each).
All styling lives in `frontend/src/index.css` (634 lines, no component library). Map colours are read
from CSS variables by `frontend/src/map/palette.ts`; no colours are hard-coded in TSX.

## Screens and states

| Screen | States captured | Not captured |
| --- | --- | --- |
| Chat (`App.tsx`) | empty with suggestion buttons, no account / with account, answer with tool trace, markdown table, sources list, long trace (27 steps), plan-done notice | live streaming reply, "thinking", send error, provider "not set up" notice, wiki out-of-date notice |
| Sidebar (`Sidebar.tsx`) | plans with mini progress bar, chats grouped by day, active chat with rename/delete, Wiki map link + WIP tag, settings cog, phone drawer | inline rename input, new-plan badge |
| Player panel (`PlayerPanel.tsx`) | skills grid (in-game look), quest list tab, not-found error, tablet/phone drawer | loading |
| Plan view (`PlanView.tsx`) | header with goal, tracked account, progress bar, action row; steps with checkbox, tags (checks / blocked by), notes, sources; done and blocked steps | rename form, change-account form, "ticked itself" glow notice |
| Settings (`SettingsDialog.tsx`, `WikiSync.tsx`) | modal with two model selects, local wiki sync section with buttons | sync in progress (progress bar, ring in top bar, hover card), sync error |
| Wiki map (`map/*`) | Overview treemap + hubs list + link matrix, Explore graph with filter panel and details panel, Quest tree (focused and all quests) with status legend, phone layout | 3D view, search results dropdown, no-db empty state |

## Components and patterns

**Buttons**
- Primary (`button` default): accent fill, 8px radius, 600 weight. Used for New chat, Load, Send, Sync now, Open.
- Secondary (`button.secondary`): surface-2 fill. Plan actions, Full resync.
- Danger (`button.secondary.danger`): danger text on surface-2. Plan Delete.
- Ghost / icon (`.icon-button`, `.chat-actions button`, `.menu`): no fill, muted glyph (✕ ✎ 🗑 ⚙ ☰).
- Link button (`.link-button`): looks like a link (Change account, node lists).
- Suggestion button (`.suggestions button`): outlined pill-ish, full text.
- Chip / toggle (`.chip`, `.chip.on`, `aria-pressed`): map presets and link kinds; also the graph Fit button.
- Nav row button (`.map-link`, `.chat-link`, `.plan-link`): full-width list rows with title + small meta line.
- Top-bar account toggle (`.player-toggle`): outlined, shown below 1150px.

**Inputs**
- Text input, textarea (composer, 2 rows, Enter to send), select (provider, models, page cap), checkbox (plan steps, map filters), range slider (Explore depth), combobox with results list (`.page-search`).
- Form label pattern (`.field`: bold label, control, small muted hint; `small.warn`).

**Navigation**
- Left sidebar (260px, sticky; off-canvas drawer + scrim under 800px).
- Right account panel (300px, sticky; off-canvas drawer under 1150px and always in map mode).
- Top bar: title, sync ring, provider select, account toggle, hamburger on narrow.
- Segmented tabs (`.map-tabs`: Overview / Explore / Quest tree).
- In-game icon tabs (`.osrs-tabs`: Skills / Quest List, dark brown stone).
- Breadcrumbs (`.crumbs`, Overview folders).
- Section headings in lists (`.sidebar h2`: MY PLANS, CHATS, TODAY, YESTERDAY).

**Content**
- Chat bubbles: user (accent fill, right), assistant (surface card, left), error (danger text).
- Tool trace (`details.steps`): summary line, emoji icon per tool, linked label, muted detail; failed rows in danger. Open by default.
- Sources block (`.sources`): "Sources" list plus collapsible "Also looked at (n)".
- Markdown: headings, lists, links, tables (bordered, horizontally scrollable).
- Cards: plan header (`.plan-head`), plan step (`.plan-step`), map panels (`.map-controls`, `.map-details`, `.overview-hubs`), treemap tiles.
- Tags (`.tag`, `.tag.ok`, `.tag.warn`, `.tag.blocked`), WIP pill (`.wip-tag`), count badge (`.badge`).
- Skill grid (`.skills`, `.skill`, current/base level, total) and quest list with done/started/todo colours, all in an in-game style (`.osrs-frame`).
- Legends: colour swatches per page group, edge line samples (solid, dashed, dotted, drops, mentions), quest status dots.
- Heat-map matrix (`.matrix`, `.heat-1`…`.heat-9`) and treemap (`.tile`).
- Graph canvas with tooltip (`.graph-tip`) and Fit button.

**Progress and status**
- Plan progress bar (8px, ok colour) with `n / total` count.
- Sidebar mini bar (3px).
- Native `<progress>` in the wiki sync section, plus `.sync-progress` box.
- Sync ring in the top bar (SVG arc, spinning when indeterminate) with hover card (`.sync-card`).
- Blinking caret on a streaming reply; italic "thinking" line.

**Feedback**
- Inline notices (`.notice`): warning colour on surface-2; variants for wiki out-of-date (with Sync now and dismiss) and plan steps done since last visit (ok colour, Open and dismiss). These are the closest thing to toasts; there is no toast component.
- `.saved` confirmation text, `.error` text, `.muted` text.
- Empty states: chat suggestions, `.sidebar-empty`, `.panel-empty`, `.map-empty`, `.map-message`, `.graph-loading`.

**Overlays**
- Modal (`.modal-scrim` + `.modal`, 440px, 12px radius, ✕ close).
- Drawers (sidebar, account panel) with scrim.
- Popovers: sync card, search results, graph tooltip.

**Motion**
- Drawer slide 0.2s, progress bar width transitions, step "fresh" glow and checkbox pop, sync ring spin, caret blink. Reduced-motion handled for the ring, the step glow and the bars only.

## Hard-coded values in index.css

**Theme tokens that exist** (`:root`, overridden for dark): `--bg`, `--surface`, `--surface-2`, `--text`,
`--muted`, `--accent`, `--accent-text`, `--border`, `--ok`, `--warn`, `--danger`. Map palette tokens:
`--series-1`…`--series-8` and `--seq-1`…`--seq-9` (both themes). Dark mode follows `prefers-color-scheme`
only; `data-theme` is checked but nothing sets it, so there is no manual toggle.

**Colours outside the tokens**
- In-game panel: `#3e3529` (stone), `#1e1a14` (border), `#5b4f3e` (inner line), `#6b2a1d` + `#b0412a` (active tab), `#5c5141`/`#4a4033` (skill gradient), `#2a241b`, `#7a6c56`, `#2f281f` (bevels), `#ffff00` (yellow text, as `--osrs-yellow`), `#000` (text shadow).
- Quest list: `#ff981f` (title orange), `#0dc10d` (done), `#ffff00` (started), `#ff0000` (not started).
- Shadows and scrims: `rgb(0 0 0 / 0.12 | 0.15 | 0.2 | 0.3 | 0.35 | 0.45)`.
- `color-mix()` tints of `--ok` (fresh step) and `--group` (treemap tiles).

**Spacing** (no scale; values in use)
- Padding: 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 24px in many pairings (30 distinct `padding` values).
- Gap: 2, 4, 6, 8, 10, 12, 14, 16px.
- Fixed widths: sidebar 260px, account panel 300px, app column max 820px, modal 440px, sync card 260px, map columns 220px / 300px / 200px, overview aside 280px, search 200–420px.

**Radius**: 0, 2, 4, 6, 8, 9, 10, 12px, 50%, 999px (plus 6px 6px 0 0 and 0 4px 4px 4px for the in-game tabs).

**Type**: one family (`system-ui` stack), base 15px/1.5. Sizes 10, 11, 12, 13, 14, 15, 16, 17, 18, 20px; 13px is used 28 times.
Weights 400/600/700. Uppercase 11–12px labels with 0.04em tracking. The in-game panel asks for
"RuneScape UF"/"RuneScape Small" but no font is bundled, so it falls back to Trebuchet MS.

**Shadows**: `0 1px 3px` (tab), `0 6px 20px` (popovers), `0 12px 32px` (modal), `±4px 0 16px` (drawers), plus in-game insets.

**Breakpoints**: 400px (account panel full width), 800px (sidebar drawer, map stacks), 1100px (map details below), 1150px (account panel drawer).

## Gaps the design system should close

- No tokens for spacing, radius, type scale, shadows, z-index or motion.
- No focus-visible styles anywhere; keyboard focus relies on browser defaults.
- No toast; notices are inline paragraphs.
- No loading skeletons or spinners other than the sync ring and text.
- Icons are emoji and text glyphs (☰ ⚙ ✎ ✕ 📖 💰), rendered differently per OS.
- Tool traces are open by default and long (27 rows in one answer), pushing the reply below the fold.
- Plan steps are a flat list; nothing groups them or shows current vs target values (see #20).
- Map filter panel stacks under the graph on phones; the quest tree's default fit is crowded (see #24).
- Phone: the off-canvas sidebar's shadow leaks in as a faint band along the left edge (`phone-02-chat-answer-light.png`).
- Deleting a chat uses the browser's `window.confirm`; there is no in-app confirm dialog.
- Dark mode only follows the OS; there is no in-app switch.
