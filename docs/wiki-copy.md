# Local wiki copy

The planner can keep a copy of the gameplay parts of the OSRS Wiki on disk: quests, items, monsters, bosses, NPCs, skills, locations, minigames, diaries, guides, and game mechanics pages like quest points, Slayer or Ironman Mode. With it, the AI answers faster and more thoroughly than with the live wiki.

## Downloading and syncing

Open **Settings → Local wiki copy → Download** in the app, or from the repo root run:

```bash
npm run wiki:sync
```

- **First run:** about 15 minutes. It saves its place as it goes, so an interrupted download carries on where it stopped.
- **After that:** a sync only fetches pages edited since the last one.
- **Full resync** (or `npm run wiki:sync -- --full`) throws the copy away and downloads everything again. You only need one after an app update changes the wiki database's layout.

While the app is open it checks the wiki's recent changes every 15 minutes. When pages in your copy have been edited, a notice offers to sync them. A running sync shows a progress ring in the top bar: hover it for details, or click it to open Settings.

The wiki's recent changes only go back about a month, so a copy older than 25 days is synced by listing every page's latest revision instead (a couple of minutes) and fetching only the ones that changed.

## What's in it

The copy lives in `data/wiki` as markdown files in topic folders, plus an index of titles, aliases, categories and summaries. Big topics are split into subfolders so none holds more than about 2,000 pages:

| Folder | Contents |
|---|---|
| `items/` | By type: `equipment/<slot>`, `consumables/{food,potions}`, `skilling/<skill>`, `quest`, `clue-scrolls`, `construction`, `runes`, `discontinued`, `interface`, `other` |
| `npcs/` | By role: `quest`, `merchants`, `discontinued`, `non-interactive`, `other` |
| `concepts/` | Mechanics and hub pages with no infobox of their own |
| `quests/` | A folder per quest and miniquest (see below) |

Each page starts with its infobox as header fields (`combat: 732 (Post-quest), 392 (Dragon Slayer II)` when a field differs between versions), then the page text, with drop tables as compact lists.

Each quest folder has:

- `overview.md`: the quest's page
- `guide.md`: the quick guide, if it has one, with its links, dialogue options and floor numbers kept
- `steps.json`: the guide as stages and numbered steps, each with its links, dialogue options in order, images and sub-points, and each stage's items
- `images/`: the maps and diagrams the guide shows

`places.json` at the top of the copy maps every page whose infobox has a map (NPCs, monsters, locations, shops) to its coordinates, e.g. `"Oziach": {"x":3070,"y":3517,"plane":0}`. The pages themselves have them as a `map` field.

Guide images are saved at most 800 pixels wide and only downloaded again when they change on the wiki. Each sync prints how many images the copy holds and their total size.

## The database

Each sync also builds `data/wiki/wiki.db`, a SQLite database of the same pages:

- Pages and their typed links (quest requirements and unlocks, NPC locations, mentions) form a graph.
- Infobox fields, one row per version, with numbers parsed out.
- Categories, drops with rates, and quest skill requirements.
- Every page split into sections, with a full-text index, so the AI can find which section of which page covers something without reading whole pages.
- The training guides' methods (level range, XP per hour) and the optimal quest guide's order.

## How the AI uses it

Once the copy exists, the AI gets two tools for it:

- **`wiki_query`** runs read-only SQL against `wiki.db`, optionally joined with your account's levels, quests and diaries. That lets it answer questions like "which quests unlock the most that I can start now" or "best melee ring" in one query, and decide for itself how to rank the results. Claude Code only shows the model the first 4,096 characters of a tool's description, so the description covers the tables briefly and calling it with `help: true` returns longer notes and example queries.
- **`wiki_read`** reads a page by title, alias (including abbreviations like "DS2" and common misspellings) or path, suggesting the closest titles when nothing matches. A long page comes back as its introduction and an outline with each section's size, so the AI can read only the sections it needs.

The live wiki tools stay available for pages the copy leaves out.

## License

Wiki content, text and images, is [CC BY-NC-SA 3.0](https://creativecommons.org/licenses/by-nc-sa/3.0/). Keep the copy for your own use.
