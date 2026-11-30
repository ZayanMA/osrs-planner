# Features

Both features below need the [local wiki copy](wiki-copy.md).

## Wiki map

**Wiki map** in the chat sidebar draws the wiki database so you can browse it yourself. The whole graph is far too big to draw at once (over 22,000 pages and nearly 250,000 links), so the map has three views:

- **Overview:** a treemap of the copy's folders sized by page count (click a folder to open its subfolders), a grid of how often each topic links to each other one (requirements and locations, drops, or plain wiki links), and the most linked-to pages in the folder you're looking at.
- **Explore:** the pages around one page, up to three links out, as a graph you can zoom and drag.
  - Filters pick which kinds of link (requirements, alternatives, locations, drops, wiki links) and which kinds of page to include. Presets cover common questions like "where is it?" and "what drops it?".
  - Clicking a page adds its neighbours. The panel beside the graph lists the selected page's links and opens it on the wiki.
  - Graphs are capped at 500 pages by default (up to 2,000) and say when they were cut short, keeping the pages most tied to the rest.
- **Quest tree:** quests and their prerequisites, laid out left to right, for every quest or for one (e.g. Dragon Slayer II). Prerequisites already implied by another one are left out. With your name loaded and WikiSync set up, quests are marked completed, in progress, ready to start or locked, and a locked quest lists what's still missing.

Explore and the quest tree can also be drawn in 3D. The map's place is kept in the address bar, so a link or a reload brings you back to the same view.

## Quest guide

**Quest guide** in the sidebar follows a quest's quick guide step by step: stages with the current step highlighted, the dialogue options to pick in order, the items each stage needs (with GE prices and a total), the guide's maps and diagrams, and where each step happens, linked to the wiki's world map.

### Tracking quests

- The guide opens on the **Tracked** box: a card for each quest you're doing, with its current step and progress. Click one to open its guide.
- Quests the game shows as started but that you aren't tracking are listed under **In progress in game**, one click to track.
- Optionally, a card's menu puts quests in groups. A group can hold sub-groups and wait for a condition ("after 70 Magic", "after Waterfall Quest"), checked against your account.
- Wherever a quest is named (the account panel, plans, the quest tree, chat answers), clicking or right-clicking it offers **Open guide**, **Track** / **Stop tracking** and **Open wiki page**.

Ticks are saved per account in `data/quest-tracking/`, so they survive restarts. With Quest State Exporter or WikiSync, the guide shows whether you've started or finished the quest, and offers to tick every step once the game says it's done. Steps aren't ticked automatically from the game yet; that needs a RuneLite plugin of our own ([#44](https://github.com/ZayanMA/osrs-planner/issues/44)).

A guide's requirements are checked against your levels and quests, and a missing prerequisite quest can be tracked ahead of it.

### Plans and quests

A plan with quests has **Track these quests**, which makes a group named after the plan with a sub-group per stage (quests behind a level you don't have yet wait in a later one). Plan and guide stay in step: finishing a quest in the guide ticks its plan step, and the other way round.

### Asking about a step

**Ask about this step** docks a chat beside the guide, one per quest (or group), kept for when you come back. It already knows which quest and step you're on. Say "I've done that" and the AI ticks the steps; the guide and Tracked box update straight away.

The AI has the same view:

- `quest_progress` gives every tracked quest's current step in one call, so it can choose across quests.
- `quest_steps` reads any quest's guide as numbered steps.
- `track_quest` tracks quests, groups them or ticks steps from the chat ("I'm doing Dragon Slayer", "done with step 6").

## Live quest progress

[Quest State Exporter](https://github.com/iamthecodeDECODEDORG/runelite-quest-state-exporter) writes each quest's state to `~/.runelite/quest-state-exporter/<name>.json` (`%USERPROFILE%\.runelite\...` on Windows) whenever a quest changes in game, with no network access. When that file exists, the planner uses it or WikiSync, whichever is newer, and the account panel's quest list updates live while you play. Set `RUNELITE_DIR` if RuneLite's folder is somewhere else.
