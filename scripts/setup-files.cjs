// The last step of `npm run setup`: gives a clone its .env and data/ folder.
//
// A clone that ran the old TypeScript backend kept them in backend/.env and backend/data. Moving
// them to the repo root carries the settings, chats, plans and wiki copy over; the folder is just
// renamed, so nothing is copied. Otherwise .env starts as a copy of .env.example.
const fs = require("node:fs");

function move(from, to, what) {
  if (fs.existsSync(to) || !fs.existsSync(from)) return false;
  fs.renameSync(from, to);
  console.log(`Moved ${what} from ${from} to ${to}`);
  return true;
}

move("backend/data", "data", "your chats, plans and wiki copy");
if (!move("backend/.env", ".env", "your settings") && !fs.existsSync(".env")) {
  fs.copyFileSync(".env.example", ".env");
  console.log("Created .env from .env.example");
}
