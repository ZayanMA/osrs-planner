# Upgrading from older versions

## From the Electron desktop app

The current desktop app uses the same data folder and layout as the older Electron-based one. Install the new version over it and your chats, plans, tracked quests and wiki copy are kept.

## From a clone before the Rust rewrite

Older clones kept their settings and data in `backend/.env` and `backend/data`. Running `npm run setup` moves them to `.env` and `data/` at the repo root, keeping your chats, plans and wiki copy. Until you do, the server keeps reading them from `backend/` and says so when it starts.

## After an update changes the wiki database

If an update changes the wiki database's layout, you need one fresh download to rebuild it: **Settings → Local wiki copy → Full resync**, or `npm run wiki:sync -- --full`.
