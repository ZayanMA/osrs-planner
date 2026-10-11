/**
 * Runs one wiki_query in a child process, so a slow query can be killed (see query.ts): a worker
 * thread can't be stopped while SQLite is busy in native code. The database is opened read-only;
 * the player's data, if any, goes into temporary tables that only this connection sees.
 */
import { DatabaseSync } from "node:sqlite";
import type { QueryJob } from "./query.js";

function run({ file, sql, player, maxRows }: QueryJob) {
  const db = new DatabaseSync(file, { readOnly: true });
  try {
    if (player) {
      db.exec(`
        CREATE TEMP TABLE player (username TEXT, combat_level INTEGER, total_level INTEGER, quest_data INTEGER);
        CREATE TEMP TABLE player_skills (skill TEXT COLLATE NOCASE, level INTEGER);
        CREATE TEMP TABLE player_quests (quest TEXT COLLATE NOCASE, status TEXT);
        CREATE TEMP TABLE player_diaries (area TEXT COLLATE NOCASE, tier TEXT COLLATE NOCASE);`);
      db.prepare("INSERT INTO player VALUES (?, ?, ?, ?)").run(player.username, player.combatLevel, player.totalLevel, Number(player.quests !== null));
      const skill = db.prepare("INSERT INTO player_skills VALUES (?, ?)");
      for (const [s, level] of Object.entries(player.levels)) skill.run(s, level);
      const quest = db.prepare("INSERT INTO player_quests VALUES (?, ?)");
      for (const [status, list] of Object.entries(player.quests ?? {})) {
        for (const q of list) quest.run(q, status === "inProgress" ? "in progress" : status === "notStarted" ? "not started" : "completed");
      }
      const diary = db.prepare("INSERT INTO player_diaries VALUES (?, ?)");
      for (const [area, tiers] of Object.entries(player.diaries ?? {})) for (const tier of tiers) diary.run(area, tier);
    }

    const stmt = db.prepare(sql);
    const columns = stmt.columns().map((c) => c.name);
    const rows: unknown[][] = [];
    let more = false;
    for (const row of stmt.iterate() as Iterable<Record<string, unknown>>) {
      if (rows.length === maxRows) {
        more = true;
        break;
      }
      rows.push(columns.map((c) => row[c]));
    }
    return { columns, rows, more };
  } finally {
    db.close();
  }
}

process.once("message", (job: QueryJob) => {
  let result: unknown;
  try {
    result = run(job);
  } catch (err) {
    result = { error: err instanceof Error ? err.message : String(err) };
  }
  process.send!(result, () => process.exit(0));
});
