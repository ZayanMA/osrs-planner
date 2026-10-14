/**
 * Runs one wiki_query in a child process, so a slow query can be killed (see query.ts): a worker
 * thread can't be stopped while SQLite is busy in native code. The database is opened read-only;
 * the player's data, if any, goes into temporary tables that only this connection sees.
 */
import { DatabaseSync } from "node:sqlite";
import { FREE_TO_PLAY_VIEWS } from "../f2p.js";
import { missingFor, requirementsText } from "../osrs/moneyMakers.js";
import { wikiUrl } from "../osrs/wiki.js";
import type { QueryJob } from "./query.js";

function run({ file, sql, player, moneyMakers, freeToPlay, maxRows }: QueryJob) {
  const db = new DatabaseSync(file, { readOnly: true });
  try {
    if (freeToPlay) db.exec(FREE_TO_PLAY_VIEWS);
    if (moneyMakers) {
      // Obsolete guides get a table of their own, so a query ranking money_makers can't recommend one by accident.
      // In free-to-play mode so do members guides, worthwhile or not.
      const columns = "page TEXT COLLATE NOCASE, url TEXT, activity TEXT, category TEXT, members INTEGER, intensity TEXT, profit_per_hour INTEGER, " +
        "recurring INTEGER, profit_per_run INTEGER, run_minutes REAL, recurrence TEXT, requirements TEXT, other_requirements TEXT, missing TEXT, obsolete_reason TEXT";
      db.exec(`
        CREATE TEMP TABLE money_makers (${columns});
        CREATE TEMP TABLE obsolete_money_makers (${columns});
        ${freeToPlay ? `CREATE TEMP TABLE members_money_makers (${columns});` : ""}
        CREATE TEMP TABLE money_maker_requirements (page TEXT COLLATE NOCASE, type TEXT, name TEXT COLLATE NOCASE, level INTEGER, optional INTEGER);`);
      const values = `VALUES (${Array(15).fill("?").join(", ")})`;
      const guide = db.prepare(`INSERT INTO money_makers ${values}`);
      const obsolete = db.prepare(`INSERT INTO obsolete_money_makers ${values}`);
      const members = freeToPlay ? db.prepare(`INSERT INTO members_money_makers ${values}`) : null;
      const req = db.prepare("INSERT INTO money_maker_requirements VALUES (?, ?, ?, ?, ?)");
      for (const m of moneyMakers) {
        const row = [m.page, wikiUrl(m.page), m.activity, m.category, Number(m.members), m.intensity, m.profitPerHour,
          Number(m.recurring), m.profitPerRun, m.runMinutes, m.recurrence, requirementsText(m), m.otherRequirements, player ? missingFor(m, player) : null, m.obsolete];
        (members && m.members ? members : m.obsolete ? obsolete : guide).run(...row);
        for (const s of m.skills) req.run(m.page, "skill", s.name, s.level ?? null, Number(s.optional));
        for (const q of m.quests) req.run(m.page, "quest", q.name, null, Number(q.optional));
      }
    }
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
