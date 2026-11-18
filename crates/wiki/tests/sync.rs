//! Checks that incremental syncs keep the mirror (markdown files, index and wiki.db) in step with
//! the wiki: the port of `backend/src/wiki/test.ts` (`npm run wiki:test`).
//!
//! Runs the real sync code against a small fake wiki (tests/common/fake_wiki.rs, served over HTTP
//! on a local port) in a temporary data folder. After each round of edits, moves, deletions and
//! redirect changes it runs an incremental sync, then a fresh full sync of the same revisions, and
//! fails if the two copies differ.
//!
//! Left out here, as they test other crates' ports: test.ts's quest tracking, plans, tools,
//! system prompt and wiki_read checks (planner-agent, quests and `local`) and the Quest State
//! Exporter file (planner-osrs).

mod common;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use common::fake_wiki::{
    self, FIXTURE_FILLERS, FakeWiki, MAZE_IMAGE, filler_title, item, load_fixture_wiki, quest,
    quest_guide_table, quick_guide,
};
use planner_wiki::db::{db_is_current, db_path, read_db};
use planner_wiki::query::{QueryJob, QueryResult, query_wiki_db};
use planner_wiki::sync::mirror::{
    INDEX_FILE, IndexEntry, QUEST_FILES_VERSION, WikiIndex, quest_files_to_refresh,
};
use planner_wiki::sync::service::WikiService;
use planner_wiki::sync::{SyncContext, SyncMode, SyncResult, sync_wiki};
use planner_wiki::types::{MoneyMakerRequirement, MoneyMakerRow};
use rusqlite::types::ValueRef;
use serde_json::Value;

const FILLERS: u32 = FIXTURE_FILLERS;
const TABLES: [&str; 10] = [
    "pages",
    "aliases",
    "fields",
    "categories",
    "links",
    "drops",
    "requirements",
    "sections",
    "training_methods",
    "quest_order",
];

/// Columns to compare, where not all of them: section ids depend on the order rows were written.
fn columns(table: &str) -> &'static str {
    if table == "sections" {
        "title, idx, heading, path, level, chars, text, out_of_date"
    } else {
        "*"
    }
}

struct Snapshot {
    files: BTreeMap<String, String>,
    index: BTreeMap<String, String>,
    tables: BTreeMap<&'static str, Vec<String>>,
}

/// The checks' failures, reported together at the end as test.ts does.
#[derive(Default)]
struct Checks {
    failures: Vec<String>,
}

impl Checks {
    fn fail(&mut self, message: impl Into<String>) {
        let message = message.into();
        println!("    FAIL {message}");
        self.failures.push(message);
    }

    fn check(&mut self, ok: bool, message: impl Into<String>) {
        if !ok {
            self.fail(message);
        }
    }
}

fn row_json(row: &rusqlite::Row, n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| match row.get_ref(i).unwrap() {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(v) => Value::from(v),
            ValueRef::Real(v) => Value::from(v),
            ValueRef::Text(t) => Value::from(String::from_utf8_lossy(t).into_owned()),
            ValueRef::Blob(b) => Value::from(b.to_vec()),
        })
        .collect()
}

/// Rows of a query against the copy's database.
fn query(dir: &Path, sql: &str, params: &[&str]) -> Vec<Vec<Value>> {
    let conn = read_db(&db_path(dir)).unwrap();
    let mut stmt = conn.prepare(sql).unwrap();
    let n = stmt.column_count();
    let rows = stmt
        .query_map(rusqlite::params_from_iter(params), |r| Ok(row_json(r, n)))
        .unwrap();
    rows.map(Result::unwrap).collect()
}

fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            walk(&path, root, out);
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == INDEX_FILE || name.starts_with("wiki.db") {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        out.insert(
            rel,
            String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned(),
        );
    }
}

fn snapshot(dir: &Path, checks: &mut Checks) -> Snapshot {
    let mut files = BTreeMap::new();
    walk(dir, dir, &mut files);
    let raw: WikiIndex =
        serde_json::from_str(&fs::read_to_string(dir.join(INDEX_FILE)).unwrap()).unwrap();
    // Alias order is whatever the wiki returned and means nothing.
    let index = raw
        .pages
        .into_iter()
        .map(|mut e| {
            e.aliases.sort();
            (e.title.clone(), serde_json::to_string(&e).unwrap())
        })
        .collect();
    let mut tables = BTreeMap::new();
    for t in TABLES {
        let mut rows: Vec<String> = query(dir, &format!("SELECT {} FROM {t}", columns(t)), &[])
            .iter()
            .map(|r| serde_json::to_string(r).unwrap())
            .collect();
        rows.sort();
        tables.insert(t, rows);
    }
    // The full-text index must match the sections it indexes, however the rows got there.
    let rw = rusqlite::Connection::open(db_path(dir)).unwrap();
    if let Err(err) = rw
        .execute_batch("INSERT INTO sections_fts(sections_fts, rank) VALUES ('integrity-check', 1)")
    {
        checks.fail(format!(
            "the full-text index is out of step with sections: {err}"
        ));
    }
    Snapshot {
        files,
        index,
        tables,
    }
}

/// Rows in a but not b, counting duplicates.
fn minus(a: &[String], b: &[String]) -> Vec<String> {
    let mut left: HashMap<&str, usize> = HashMap::new();
    for r in b {
        *left.entry(r).or_default() += 1;
    }
    a.iter()
        .filter(|r| match left.get_mut(r.as_str()) {
            Some(n) if *n > 0 => {
                *n -= 1;
                false
            }
            _ => true,
        })
        .cloned()
        .collect()
}

fn show(rows: &[String]) -> String {
    let mut out = rows
        .iter()
        .take(5)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n           ");
    if rows.len() > 5 {
        out += &format!("\n           …and {} more", rows.len() - 5);
    }
    out
}

fn clip(s: &str) -> String {
    s.chars().take(300).collect()
}

/// Reports every way the incrementally synced copy differs from a fresh full sync.
fn compare(inc: &Snapshot, full: &Snapshot, checks: &mut Checks) {
    let before = checks.failures.len();
    for (what, a, b) in [
        ("file", &inc.files, &full.files),
        ("index entry", &inc.index, &full.index),
    ] {
        let extra: Vec<String> = a.keys().filter(|k| !b.contains_key(*k)).cloned().collect();
        let missing: Vec<String> = b.keys().filter(|k| !a.contains_key(*k)).cloned().collect();
        let differ: Vec<&String> = a
            .keys()
            .filter(|k| b.get(*k).is_some_and(|v| v != &a[*k]))
            .collect();
        if !extra.is_empty() {
            checks.fail(format!(
                "{what}s only in the incremental copy:\n           {}",
                show(&extra)
            ));
        }
        if !missing.is_empty() {
            checks.fail(format!(
                "{what}s missing from the incremental copy:\n           {}",
                show(&missing)
            ));
        }
        for k in differ.into_iter().take(5) {
            checks.fail(format!(
                "{what} differs: {k}\n           incremental: {}\n           full:        {}",
                clip(&a[k]),
                clip(&b[k])
            ));
        }
    }
    for t in TABLES {
        let extra = minus(&inc.tables[t], &full.tables[t]);
        let missing = minus(&full.tables[t], &inc.tables[t]);
        if !extra.is_empty() {
            checks.fail(format!(
                "{t}: rows only in the incremental copy:\n           {}",
                show(&extra)
            ));
        }
        if !missing.is_empty() {
            checks.fail(format!(
                "{t}: rows missing from the incremental copy:\n           {}",
                show(&missing)
            ));
        }
    }
    if checks.failures.len() == before {
        println!("    incremental copy matches a fresh full sync");
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    sync: Arc<SyncContext>,
    wiki: fake_wiki::Shared,
}

impl Env {
    fn dir(&self) -> PathBuf {
        self.sync.wiki_dir()
    }

    async fn sync(&self, full: bool) -> Result<SyncResult, planner_wiki::sync::SyncError> {
        sync_wiki(&self.sync, full, &|_| {}).await
    }

    fn wiki(&self) -> std::sync::MutexGuard<'_, FakeWiki> {
        self.wiki.lock().unwrap()
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.dir().join(file)).unwrap_or_default()
    }

    fn query(&self, sql: &str, params: &[&str]) -> Vec<Vec<Value>> {
        query(&self.dir(), sql, params)
    }

    fn count(&self, sql: &str) -> usize {
        self.query(sql, &[]).len()
    }

    /// The index, files and database agree on which pages the copy has.
    fn check_consistent(&self, checks: &mut Checks) {
        let snap = snapshot(&self.dir(), checks);
        let entries: Vec<IndexEntry> = snap
            .index
            .values()
            .map(|e| serde_json::from_str(e).unwrap())
            .collect();
        let pages = snap.files.keys().filter(|f| f.ends_with(".md")).count();
        let rows: std::collections::HashSet<String> = snap.tables["pages"]
            .iter()
            .map(|r| s(&serde_json::from_str::<Vec<Value>>(r).unwrap()[0]))
            .collect();
        checks.check(
            entries.len() == rows.len() && entries.iter().all(|e| rows.contains(&e.title)),
            format!("index has {} pages, database {}", entries.len(), rows.len()),
        );
        checks.check(
            entries.len() == pages && entries.iter().all(|e| snap.files.contains_key(&e.path)),
            format!(
                "index has {} pages, folders {pages} markdown files",
                entries.len()
            ),
        );
    }

    async fn incremental_then_full(&self, label: &str, checks: &mut Checks) -> Snapshot {
        println!("  {label}");
        let result = self.sync(false).await.unwrap();
        checks.check(
            result.mode == SyncMode::Incremental,
            format!("expected an incremental sync, got {:?}", result.mode),
        );
        self.check_consistent(checks);
        let inc = snapshot(&self.dir(), checks);
        self.sync(true).await.unwrap();
        let full = snapshot(&self.dir(), checks);
        compare(&inc, &full, checks);
        inc
    }

    fn set_synced_at(&self, iso: &str) {
        let file = self.dir().join(INDEX_FILE);
        let mut index: WikiIndex =
            serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        index.synced_at = iso.to_string();
        fs::write(&file, serde_json::to_string(&index).unwrap()).unwrap();
    }
}

async fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().to_path_buf();
    let mut fake = FakeWiki::default();
    load_fixture_wiki(&mut fake, FILLERS);
    let wiki = Arc::new(Mutex::new(fake));
    let base = fake_wiki::serve(wiki.clone()).await;
    let sync = Arc::new(SyncContext::new(&data, "osrs-planner tests", &base));
    Env {
        _tmp: tmp,
        data,
        sync,
        wiki,
    }
}

/// A row's values joined as JS's `row.join(":")` does.
fn join_row(row: &[Value]) -> String {
    row.iter().map(s).collect::<Vec<_>>().join(":")
}

fn mm(page: &str, members: bool, obsolete: Option<&str>) -> MoneyMakerRow {
    MoneyMakerRow {
        page: page.to_string(),
        url: format!(
            "https://oldschool.runescape.wiki/w/{}",
            page.replace(' ', "_")
        ),
        activity: page.to_string(),
        category: "Skilling".to_string(),
        members,
        intensity: None,
        profit_per_hour: Some(500_000),
        recurring: false,
        profit_per_run: None,
        run_minutes: None,
        recurrence: None,
        requirements: None,
        other_requirements: None,
        missing: None,
        obsolete: obsolete.map(str::to_string),
        skills: Vec::new(),
        quests: Vec::new(),
    }
}

fn worker(
    dir: &Path,
    sql: &str,
    free_to_play: bool,
    money_makers: Option<Vec<MoneyMakerRow>>,
) -> String {
    let result = query_wiki_db(QueryJob {
        file: db_path(dir),
        sql: sql.to_string(),
        player: None,
        money_makers,
        free_to_play,
        max_rows: 50,
    });
    match result {
        QueryResult::Error { error } => format!("error: {error}"),
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| join_row(r))
            .collect::<Vec<_>>()
            .join(","),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn incremental_syncs_match_a_full_sync() {
    let env = env().await;
    let mut c = Checks::default();
    let dir = env.dir();

    println!("Full sync of the fake wiki");
    env.sync(true).await.unwrap();
    env.check_consistent(&mut c);
    c.check(
        env.count("SELECT 1 FROM pages") == 18 + FILLERS as usize,
        "every content page is in the database",
    );
    let methods = env.query(
        "SELECT method, min_level, max_level, xp_rate FROM training_methods WHERE skill = 'Agility' ORDER BY min_level, method",
        &[],
    );
    c.check(
        methods.len() == 5,
        format!("Agility training has 5 methods (got {})", methods.len()),
    );
    c.check(
        methods.iter().any(|m| {
            s(&m[0]) == "Wilderness Agility Course" && m[1] == 47 && m[2] == 62 && m[3] == 50_000
        }),
        "a method from a 'Levels 47–62' heading, with its XP/h from the text",
    );
    c.check(
        methods
            .iter()
            .any(|m| s(&m[0]) == "Seers' Village" && m[3] == 56_000),
        "a method from a table row, with a line break in its XP/h cell",
    );
    let order = env.query(
        "SELECT position, quest, quest_points, location FROM quest_order ORDER BY position",
        &[],
    );
    c.check(
        order.iter().map(|q| s(&q[1])).collect::<Vec<_>>().join(",")
            == "Cook's Assistant,Rune Mysteries,Dragon Slayer I",
        "the optimal quest guide's order is in quest_order",
    );
    c.check(
        order.iter().all(|q| q[2] == 1 && s(&q[3]) == "Lumbridge"),
        "quest_order lines up columns despite the missing Total QP cells",
    );
    let links = |source: &str, kind: &str| {
        env.query(
            "SELECT target, depth FROM links WHERE source = ? AND kind = ? ORDER BY target",
            &[source, kind],
        )
        .iter()
        .map(|l| {
            if l[1].is_null() {
                s(&l[0])
            } else {
                format!("{}@{}", s(&l[0]), l[1])
            }
        })
        .collect::<Vec<_>>()
        .join(",")
    };
    let ds2 = links("Dragon Slayer II", "requires");
    c.check(
        ds2 == "Cook's Assistant@2,Dragon Slayer I@1,Elvarg@1,Melee@1,Rune Mysteries@1",
        format!("direct requirements have depth 1 and nested ones 2 (got {ds2})"),
    );
    c.check(
        links("Dragon Slayer II", "alternative") == "Magic@1",
        "a requirement after 'or' is an alternative, not a requirement",
    );
    c.check(
        links("Dragon Slayer I", "required_for") == "DS2" && links("Dragon Slayer I", "alternative") == "Monkey Madness I",
        "a quest that 'may be used instead' is an alternative, not something this quest is required for",
    );
    let intro = env.query(
        "SELECT s.path FROM sections_fts JOIN sections s ON s.id = sections_fts.rowid WHERE sections_fts MATCH 'tourist trap'",
        &[],
    );
    c.check(
        intro.len() == 1 && s(&intro[0][0]) == "Fastest experience > Levels 1–20: Questing",
        "full-text search finds the section and its heading path",
    );
    let stale = env
        .query(
            "SELECT method FROM training_methods WHERE out_of_date = 1 ORDER BY method",
            &[],
        )
        .iter()
        .map(|m| s(&m[0]))
        .collect::<Vec<_>>()
        .join(",");
    c.check(
        stale == "Canifis,Falador,Seers' Village",
        format!("methods under an out-of-date notice are flagged, and only those (got {stale})"),
    );
    let ood = |title: &str| {
        env.query("SELECT out_of_date FROM pages WHERE title = ?", &[title])
            .first()
            .map(|r| s(&r[0]))
    };
    c.check(
        ood("Agility training").as_deref() == Some("Rooftop courses"),
        "a page names its out-of-date sections",
    );
    c.check(
        ood("Taverley Dungeon").as_deref() == Some("whole page")
            && env.count(
                "SELECT 1 FROM sections WHERE title = 'Taverley Dungeon' AND out_of_date = 0",
            ) == 0,
        "a notice in the introduction covers the whole page",
    );
    c.check(
        env.count("SELECT 1 FROM pages WHERE out_of_date IS NOT NULL") == 2,
        "pages without a notice aren't out of date",
    );
    // test.ts reads this through wiki_read (local.ts); the section's own text is what it returns.
    let agility = env.read("guides/training/Agility training.md");
    let sections = planner_wikitext::sections_of(&agility);
    let rooftops = sections
        .iter()
        .find(|s| s.heading == "Rooftop courses")
        .map(|s| planner_wikitext::own_text(&agility, s));
    c.check(
        rooftops.is_some_and(|t| {
            regex::Regex::new(r"(?m)^Out of date: the wiki warns .*Reason: Rates changed")
                .unwrap()
                .is_match(t)
        }),
        "the notice is in the section's text",
    );

    println!("Quest folders, quick guide steps, places and images");
    let quest_dir = "quests/Dragon Slayer I";
    let guide_md = env.read(&format!("{quest_dir}/guide.md"));
    c.check(
        env.read(&format!("{quest_dir}/overview.md"))
            .contains("title: Dragon Slayer I\n"),
        "a quest's page is overview.md in its own folder",
    );
    c.check(
        guide_md.contains("(options: 2 → \"Can I have a quest?\")")
            && guide_md.contains("(options: 1 → \"Can you sell me a rune platebody?\", 3 → \"A dragon, that sounds like fun.\")"),
        "dialogue options read as numbered options",
    );
    use planner_wikitext::wikitext::{chat_options, chat_text};
    c.check(
        chat_text(&chat_options(&["1", "2", "1"])) == "(options: 1, 2, 1)",
        "options the wiki gives only as numbers read as numbers, without empty quotes",
    );
    c.check(
        guide_md.contains(
            "on the 1st floor (UK) / 2nd floor (US) of [Lumbridge Castle](<Lumbridge Castle>)",
        ),
        "a floor number names the floor in UK and US terms",
    );
    c.check(
        guide_md.contains("[Oziach](<Oziach>)")
            && guide_md.contains("[Duke Horacio](<Duke Horacio>)")
            && guide_md.contains("[Oracle](<Oracle>)"),
        "the guide keeps its links",
    );
    c.check(
        guide_md.contains("![A map of the maze](<images/Melzar's Maze map.png>)"),
        "an image is shown from the quest's images folder",
    );
    c.check(
        guide_md.contains("[Dragon Slayer I](overview.md)"),
        "the details point to the quest's overview",
    );
    let steps: Value = serde_json::from_str(&env.read(&format!("{quest_dir}/steps.json"))).unwrap();
    let step_list: Vec<&Value> = steps["stages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|st| st["steps"].as_array().unwrap())
        .collect();
    let ids: Vec<String> = step_list.iter().map(|st| s(&st["id"])).collect();
    c.check(
        ids.join(",") == "1,2,3,4,5",
        format!(
            "steps are numbered through the guide (got {})",
            ids.join(",")
        ),
    );
    c.check(
        step_list[1]["chat"] == serde_json::json!([{ "key": "1", "text": "Can you sell me a rune platebody?" }, { "key": "3", "text": "A dragon, that sounds like fun." }])
            && !s(&step_list[1]["text"]).contains("options"),
        "a step's dialogue options are kept in order, out of its text",
    );
    let strs = |v: &Value| v.as_array().unwrap().iter().map(s).collect::<Vec<_>>();
    c.check(
        strs(&step_list[2]["links"]).join(",")
            == "Duke Horacio,Lumbridge Castle,Anti-dragon shield,Guildmaster"
            && s(&step_list[2]["details"][0]) == "*(Optional)* Bring an anti-dragon shield.",
        format!(
            "a step has its links, sub-points and the pages it names again without a link (got {})",
            strs(&step_list[2]["links"]).join(",")
        ),
    );
    c.check(
        step_list[3]["chat"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| s(&c["key"]))
            .collect::<String>()
            == "1✓",
        "accepting a quest is an option of its own",
    );
    c.check(
        strs(&steps["stages"][1]["itemsRequired"]).join("|")
            == "Silk|lobster pot|2,000 coins|Wizard's mind bomb"
            && s(&steps["stages"][1]["images"][0]["path"]) == "images/Melzar's Maze map.png",
        format!(
            "a stage has its items and images (got {})",
            strs(&steps["stages"][1]["itemsRequired"]).join("|")
        ),
    );
    c.check(
        env.read(&format!("{quest_dir}/images/Melzar's Maze map.png")) == "maze map, version 1"
            && env.wiki().downloads.len() == 1,
        "the guide's image is downloaded once",
    );
    let places: Value = serde_json::from_str(&env.read("places.json")).unwrap();
    c.check(
        places["Oziach"] == serde_json::json!({ "x": 3070, "y": 3517, "plane": 0 })
            && places["Duke Horacio"]["plane"] == 1
            && places["Oracle"]["x"] == 3013,
        format!("places.json has each NPC's coordinates (got {places})"),
    );
    c.check(
        env.read("npcs/quest/Oziach.md")
            .contains("\nmap: 3070,3517,0\n"),
        "an NPC page keeps its map coordinates as a field",
    );

    println!("Quest details, walkthrough steps and awkward guide lines");
    let details: Value =
        serde_json::from_str(&env.read(&format!("{quest_dir}/details.json"))).unwrap();
    c.check(
        s(&details["start"]["text"]) == "Talk to the Guildmaster in the Champions' Guild."
            && strs(&details["start"]["links"]).join(",") == "Guildmaster,Champions' Guild"
            && details["start"]["map"] == serde_json::json!({ "x": 3191, "y": 3362, "plane": 0 }),
        format!(
            "a quest's start is read with its map point (got {})",
            details["start"]
        ),
    );
    let items: Vec<String> = details["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            format!(
                "{}{}",
                s(&i["text"]),
                if i["obtained"] == true {
                    " [obtained]"
                } else {
                    ""
                }
            )
        })
        .collect();
    c.check(
        items.join("|") == "Dramen or Lunar staff|2,000 coins|Anti-dragon shield (obtainable during the quest) [obtained]"
            && strs(&details["items"][0]["links"]).join(",") == "Dramen staff,Lunar staff",
        format!("a quest's items are read, with what's obtained during it (got {})", details["items"]),
    );
    c.check(
        s(&details["recommended"][0]["text"]) == "45 Combat"
            && s(&details["kills"][0]["text"]) == "Elvarg (level 83)",
        format!(
            "recommended and kills are read (got {} {})",
            details["recommended"], details["kills"]
        ),
    );
    let golem: Value = serde_json::from_str(&env.read("quests/Golem Trouble/steps.json")).unwrap();
    let golem_steps: Vec<&Value> = golem["stages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|st| st["steps"].as_array().unwrap())
        .collect();
    c.check(
        strs(&golem["stages"][0]["itemsRequired"]).join("|")
            == "Tele Grab runes|needle|thread|ranged weapon and ammo or runes for magic|crush, slash and stab weapon",
        format!("an item list keeps a choice and a run of words sharing a noun together (got {})", strs(&golem["stages"][0]["itemsRequired"]).join("|")),
    );
    let texts: Vec<String> = golem_steps.iter().map(|st| s(&st["text"])).collect();
    c.check(
        texts.join("|") == "Talk to Oracle on Ice Mountain.|Kill the golems.|**Congratulations, quest complete!**",
        format!("filler, asides and notes aren't steps (got {})", texts.join("|")),
    );
    c.check(
        strs(&golem_steps[0]["details"]).join("|")
            == "You can find a bronze pickaxe south of the cave"
            && strs(&golem_steps[1]["details"]).join("|") == "**Note:** The door can stick.",
        "an aside and a note go with the step before",
    );
    let hidden: Value =
        serde_json::from_str(&env.read("quests/Hidden Path/walkthrough.json")).unwrap();
    let hidden_stages = hidden["stages"].as_array().unwrap();
    c.check(
        hidden_stages
            .iter()
            .map(|st| {
                format!(
                    "{}:{}",
                    s(&st["heading"]),
                    st["steps"].as_array().unwrap().len()
                )
            })
            .collect::<Vec<_>>()
            .join(",")
            == "Start:2,End:1"
            && strs(&hidden_stages[0]["steps"][0]["links"]).contains(&"Oracle".to_string()),
        "a quest page's walkthrough becomes steps, a paragraph each",
    );
    c.check(
        hidden_stages.iter().all(|st| {
            st["images"].as_array().unwrap().is_empty()
                && st["steps"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|x| x["images"].as_array().unwrap().is_empty())
        }),
        "a walkthrough's images are left out, since only a quick guide's are downloaded",
    );
    let synced: WikiIndex = serde_json::from_str(&env.read("index.json")).unwrap();
    c.check(
        synced.quest_files == Some(QUEST_FILES_VERSION)
            && quest_files_to_refresh(&synced).is_empty(),
        "a sync records the version its quest files were written at",
    );
    let older = quest_files_to_refresh(&WikiIndex {
        quest_files: None,
        ..synced.clone()
    });
    let has = |t: &str| older.iter().any(|o| o == t);
    c.check(
        has("Dragon Slayer I")
            && has("Dragon Slayer I/Quick guide")
            && has("Hidden Path")
            && !has("Green dragon"),
        format!(
            "a copy from an older version fetches its quest pages and quick guides again (got {})",
            older.join(",")
        ),
    );

    println!("Free-to-play mode");
    // In the fixture every quest and the whip are members, Oziach and the green dragon aren't, and Quest points has no infobox flag.
    let rows_of = |sql: &str, f2p: bool| worker(&dir, sql, f2p, None);
    let some = "('Dragon Slayer I', 'Abyssal whip', 'Oziach', 'Green dragon', 'Quest points')";
    let kept = rows_of(
        &format!("SELECT title FROM pages WHERE title IN {some} ORDER BY title"),
        true,
    );
    c.check(
        kept == "Green dragon,Oziach,Quest points",
        format!("pages leaves members pages out, but keeps unflagged ones (got {kept})"),
    );
    c.check(
        rows_of(
            &format!("SELECT count(*) FROM main.pages WHERE title IN {some}"),
            true,
        ) == "5"
            && rows_of(
                &format!("SELECT count(*) FROM pages WHERE title IN {some}"),
                false,
            ) == "5",
        "main.pages still has them, and so does pages with the mode off",
    );
    c.check(
        rows_of(
            "SELECT count(*) FROM fields WHERE title = 'Abyssal whip'",
            true,
        ) == "0"
            && rows_of(
                "SELECT count(*) FROM sections WHERE title = 'Dragon Slayer I'",
                true,
            ) == "0",
        "fields and sections leave members pages out",
    );
    c.check(
        rows_of(
            "SELECT count(*) FROM drops WHERE monster = 'Green dragon'",
            true,
        ) == "3",
        "drops keep free-to-play monsters",
    );
    c.check(
        rows_of("SELECT quest FROM quest_order ORDER BY position", true) == "Cook's Assistant",
        "quest_order leaves members quests out",
    );
    c.check(
        rows_of("SELECT count(*) FROM training_methods", true) == "0"
            && rows_of("SELECT count(*) FROM main.training_methods", true) == "5",
        "training_methods only has the free-to-play guides",
    );
    let fts_sql = "SELECT s.title FROM sections_fts JOIN sections s ON s.id = sections_fts.rowid WHERE sections_fts MATCH 'elvarg' ORDER BY s.title";
    let (fts, fts_f2p) = (rows_of(fts_sql, false), rows_of(fts_sql, true));
    c.check(
        fts.contains("Dragon Slayer II")
            && !fts_f2p.contains("Dragon Slayer II")
            && !fts_f2p.starts_with("error"),
        format!(
            "full-text search joined to sections leaves members pages out (got {fts} / {fts_f2p})"
        ),
    );
    let guides = || {
        vec![
            mm("Money making guide/Members", true, None),
            mm(
                "Money making guide/Members old",
                true,
                Some("marked obsolete"),
            ),
            mm("Money making guide/Free", false, None),
        ]
    };
    c.check(
        worker(&dir, "SELECT page FROM money_makers", true, Some(guides()))
            == "Money making guide/Free"
            && worker(
                &dir,
                "SELECT count(*) FROM obsolete_money_makers",
                true,
                Some(guides()),
            ) == "0",
        "money_makers and obsolete_money_makers only hold free-to-play guides",
    );
    c.check(
        worker(
            &dir,
            "SELECT page FROM members_money_makers ORDER BY page",
            true,
            Some(guides()),
        ) == "Money making guide/Members,Money making guide/Members old",
        "members guides are in members_money_makers, for direct questions",
    );
    c.check(
        worker(
            &dir,
            "SELECT count(*) FROM members_money_makers",
            false,
            Some(guides()),
        )
        .starts_with("error"),
        "members_money_makers only exists in free-to-play mode",
    );
    c.check(
        worker(
            &dir,
            "SELECT page FROM money_makers ORDER BY page",
            false,
            Some(guides()),
        ) == "Money making guide/Free,Money making guide/Members",
        "with the mode off, money_makers is as before",
    );

    println!(
        "Round 1, from recent changes: edits, a folder move, a page move, a deletion, new and replaced redirects"
    );
    fake_wiki::apply_round1(&mut env.wiki());
    let r1 = env.incremental_then_full("incremental sync", &mut c).await;
    let downloads = env.wiki().downloads.len();
    c.check(downloads == 1, format!("an edited guide reuses its unchanged image, and so does the full resync ({downloads} downloads)"));
    c.check(
        r1.files["quests/Dragon Slayer I/steps.json"].contains("Something else.")
            && r1.files["places.json"].contains("\"Oziach\": {\"x\":3071,\"y\":3518,\"plane\":0}"),
        "steps.json and places.json follow edits",
    );
    c.check(
        r1.files.contains_key("items/discontinued/Old sword.md")
            && !r1.files.contains_key("items/other/Old sword.md"),
        "Old sword moved to items/discontinued",
    );
    c.check(
        env.query("SELECT variant FROM pages WHERE title = 'Old sword'", &[])
            .first()
            .map(|r| s(&r[0]))
            .as_deref()
            == Some("discontinued"),
        "Old sword's variant is discontinued",
    );
    c.check(
        env.count("SELECT 1 FROM drops WHERE monster = 'Green dragon'") == 2,
        "Green dragon's drops were replaced, not added to",
    );
    c.check(
        env.count("SELECT 1 FROM training_methods WHERE method = 'Falador' AND xp_rate = 36000")
            == 1
            && env.count("SELECT 1 FROM training_methods") == 5,
        "Agility training's methods were replaced, not added to",
    );
    c.check(
        env.count("SELECT 1 FROM sections WHERE title = 'Quest points'") == 0
            && env.count("SELECT 1 FROM sections_fts WHERE sections_fts MATCH 'earned'") == 0,
        "a deleted page's sections are gone from the table and the full-text index",
    );

    println!(
        "Round 2, comparing every page (copy too old for recent changes): deleted and retargeted redirects"
    );
    {
        let mut w = env.wiki();
        w.delete("Green dragons");
        w.redirect("Whip", "Old sword");
        w.set(
            "Abyssal whip",
            &item("Abyssal whip", "\n|weight = 0.5"),
            &["Weapon slot items"],
        );
        w.set(
            "Myths' Guild",
            "{{Infobox Location\n|name = Myths' Guild\n|members = Yes\n}}\nA guild.\n",
            &["Guilds", "Dungeons"],
        );
        w.delete("Rune Mysteries");
        // A new version of the image is downloaded with the guide's next edit.
        w.files.insert(
            "Melzar's Maze map.png".to_string(),
            "maze map, version 2".to_string(),
        );
        w.set(
            "Dragon Slayer I/Quick guide",
            &quick_guide("1Can you sell me a rune platebody?", MAZE_IMAGE),
            &["Quick guides"],
        );
    }
    let thirty_days_ago = chrono::Utc::now() - chrono::Duration::days(30);
    env.set_synced_at(&thirty_days_ago.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string());
    env.wiki().set(
        "Optimal quest guide",
        &quest_guide_table(&["Rune Mysteries", "Cook's Assistant"]),
        &["Guides", "Quests"],
    );
    env.incremental_then_full("incremental sync (compare)", &mut c)
        .await;
    c.check(
        env.query("SELECT quest FROM quest_order ORDER BY position", &[])
            .iter()
            .map(|q| s(&q[0]))
            .collect::<Vec<_>>()
            .join(",")
            == "Rune Mysteries,Cook's Assistant",
        "quest_order follows an edited guide",
    );
    c.check(
        env.wiki().downloads.len() == 2
            && env.read(&format!("{quest_dir}/images/Melzar's Maze map.png"))
                == "maze map, version 2",
        "a changed image is downloaded again, once",
    );

    println!("Round 2b: a quick guide that loses its image, then is deleted");
    env.wiki().set(
        "Dragon Slayer I/Quick guide",
        &quick_guide("1Can you sell me a rune platebody?", ""),
        &["Quick guides"],
    );
    let no_image = env.incremental_then_full("incremental sync", &mut c).await;
    c.check(
        !no_image.files.keys().any(|f| f.contains("/images/")),
        "an image the guide stops showing is removed",
    );
    {
        let mut w = env.wiki();
        w.delete("Dragon Slayer I/Quick guide");
        w.delete("Dragon Slayer I");
    }
    let gone = env.incremental_then_full("incremental sync", &mut c).await;
    c.check(
        !gone
            .files
            .keys()
            .any(|f| f.starts_with(&format!("{quest_dir}/"))),
        "a deleted quest and guide leave no folder behind",
    );

    println!("Round 3, an incremental sync that fails part way");
    {
        let mut w = env.wiki();
        for n in 1..=FILLERS {
            w.set(
                &filler_title(n),
                &item(&filler_title(n), &format!("\n|weight = {}", n as f64 + 0.5)),
                &["Fishing"],
            );
        }
        w.set(
            "Dragon Slayer II",
            &quest(
                "Dragon Slayer II",
                "* {{SCP|Magic|75}}\n* [[DS1]]",
                "",
                "",
                "",
            ),
            &["Quests"],
        );
    }
    let tables = snapshot(&dir, &mut c).tables;
    // Batches of 50: fail the second, before anything is saved.
    env.wiki().fail_in = Some(2);
    c.check(env.sync(false).await.is_err(), "expected the sync to fail");
    let after = snapshot(&dir, &mut c).tables;
    c.check(
        TABLES.iter().all(|t| {
            minus(&tables[t], &after[t]).is_empty() && minus(&after[t], &tables[t]).is_empty()
        }),
        "the database is unchanged after a failure before the first save",
    );
    // Fail the twelfth, after the first ten batches were saved: the index and database still agree.
    env.wiki().fail_in = Some(12);
    c.check(env.sync(false).await.is_err(), "expected the sync to fail");
    let index: WikiIndex = serde_json::from_str(&env.read(INDEX_FILE)).unwrap();
    let saved = {
        let w = env.wiki();
        index
            .pages
            .iter()
            .filter(|e| {
                w.revid(&e.title) == Some(e.revid)
                    && (e.title.starts_with("Filler item") || e.title == "Dragon Slayer II")
            })
            .count()
    };
    c.check(
        saved == 500,
        format!("the first 500 changed pages were saved (got {saved})"),
    );
    let titles: std::collections::HashSet<String> = env
        .query("SELECT title FROM pages", &[])
        .iter()
        .map(|r| s(&r[0]))
        .collect();
    c.check(
        index.pages.len() == titles.len() && index.pages.iter().all(|e| titles.contains(&e.title)),
        "the index and database agree after the failure",
    );
    env.incremental_then_full("incremental sync after the failures", &mut c)
        .await;

    println!("Out-of-date databases");
    let set = |version: i64| {
        let db = rusqlite::Connection::open(db_path(&dir)).unwrap();
        db.execute_batch(&format!("PRAGMA user_version = {version}"))
            .unwrap();
    };
    let service = WikiService::new(env.sync.clone());
    set(1);
    c.check(
        !db_is_current(&dir),
        "a database from an older schema isn't current",
    );
    c.check(
        service.wiki_status().await.needs_database,
        "the app says an older database needs a full sync",
    );
    c.check(
        env.sync(false).await.unwrap().mode == SyncMode::Full,
        "a sync rebuilds an older database in full",
    );
    c.check(db_is_current(&dir), "the rebuilt database is current");
    fs::remove_file(db_path(&dir)).unwrap();
    c.check(!db_is_current(&dir), "a missing database isn't current");
    c.check(
        service.wiki_status().await.needs_database,
        "the app says a missing database needs a full sync",
    );
    c.check(
        env.sync(false).await.unwrap().mode == SyncMode::Full,
        "a sync rebuilds a missing database in full",
    );

    println!("Obsolete money makers");
    obsolete_money_makers(&dir, &mut c);

    assert!(env.data.exists());
    assert!(
        c.failures.is_empty(),
        "{} check(s) failed",
        c.failures.len()
    );
}

fn obsolete_money_makers(dir: &Path, c: &mut Checks) {
    use planner_osrs::money_makers::{
        MoneyMaker, ObsoleteFlags, Requirement, missing_for, obsolete_reason, requirements_text,
    };
    let guide = |members: bool, profit: i64, has_inputs: bool, recurring: bool| ObsoleteFlags {
        members,
        profit,
        has_inputs,
        recurring,
    };
    let low = |g: ObsoleteFlags| {
        obsolete_reason(&g, false).is_some_and(|r| r.starts_with("low profit: "))
    };
    c.check(
        low(guide(true, 100_000, false, false))
            && obsolete_reason(&guide(true, 100_001, false, false), false).is_none(),
        "members guides are obsolete at 100k/h or less",
    );
    c.check(
        low(guide(false, 20_000, true, false))
            && obsolete_reason(&guide(false, 20_000, false, false), false).is_none(),
        "free-to-play guides with inputs are obsolete at 20k/h or less",
    );
    c.check(
        low(guide(false, 15_000, false, false)),
        "any guide is obsolete at 15k/h or less",
    );
    c.check(
        obsolete_reason(&guide(true, 5_000, false, true), false).is_none()
            && low(guide(true, 0, false, true)),
        "recurring guides are obsolete only without profit",
    );
    c.check(
        obsolete_reason(&guide(true, 2_000_000, false, false), true).as_deref()
            == Some("marked obsolete by the wiki's editors"),
        "a profitable guide in the obsolete category (Exclude) is obsolete",
    );
    let two = || {
        Some(vec![
            mm("Money making guide/Good", true, None),
            mm("Money making guide/Old", true, Some("marked obsolete")),
        ])
    };
    c.check(
        worker(dir, "SELECT page FROM money_makers", false, two()) == "Money making guide/Good",
        "money_makers leaves obsolete guides out",
    );
    c.check(
        worker(dir, "SELECT page, obsolete_reason FROM money_makers UNION ALL SELECT page, obsolete_reason FROM obsolete_money_makers", false, two())
            == "Money making guide/Good:,Money making guide/Old:marked obsolete",
        "the two tables line up in a UNION",
    );
    c.check(
        worker(
            dir,
            "SELECT page, obsolete_reason FROM obsolete_money_makers",
            false,
            two(),
        ) == "Money making guide/Old:marked obsolete",
        "obsolete_money_makers has them, with the reason",
    );

    let req = |name: &str, level: Option<i64>, optional: bool| Requirement {
        name: name.to_string(),
        level,
        optional,
    };
    let foxes = MoneyMaker {
        page: "Money making guide/Hunting pyre foxes".to_string(),
        activity: "Money making guide/Hunting pyre foxes".to_string(),
        category: "Skilling".to_string(),
        members: true,
        intensity: None,
        profit_per_hour: Some(500_000),
        recurring: false,
        profit_per_run: None,
        run_minutes: None,
        recurrence: None,
        obsolete: None,
        skills: vec![
            req("Hunter", Some(57), false),
            req("Magic", Some(54), true),
            req("Combat level", Some(90), false),
        ],
        quests: vec![
            req("Children of the Sun", None, false),
            req("Regicide", None, false),
            req("Fairy rings", None, false),
            req("Lost City", None, true),
        ],
        other_requirements: None,
    };
    let player = test_player;
    c.check(
        requirements_text(&foxes).as_deref()
            == Some("Hunter 57, Magic 54 (optional), Combat level 90, Children of the Sun, Regicide, Fairy rings, Lost City (optional)"),
        "requirements reads as one line",
    );
    let missing = missing_for(&foxes, &player(true));
    c.check(
        missing.as_deref() == Some("Combat level 90 (has 80), Regicide"),
        format!("missing has unmet levels and unfinished quests, not optional ones or links that aren't quests (got {missing:?})"),
    );
    let met = MoneyMaker {
        skills: vec![],
        quests: vec![req("Children of the Sun", None, false)],
        ..foxes.clone()
    };
    c.check(
        missing_for(&met, &player(true)).is_none(),
        "missing is null when the player meets everything",
    );
    let unknown = MoneyMaker {
        skills: vec![],
        ..foxes.clone()
    };
    c.check(
        missing_for(&unknown, &player(false)).as_deref()
            == Some("Children of the Sun (quest progress unknown), Regicide (quest progress unknown), Fairy rings (quest progress unknown)"),
        "without WikiSync data, quests are unknown rather than guessed",
    );
    let to_row = |m: &MoneyMaker| MoneyMakerRow {
        requirements: requirements_text(m),
        missing: missing_for(m, &player(true)),
        skills: m
            .skills
            .iter()
            .map(|s| MoneyMakerRequirement {
                name: s.name.clone(),
                level: s.level,
                optional: s.optional,
            })
            .collect(),
        quests: m
            .quests
            .iter()
            .map(|s| MoneyMakerRequirement {
                name: s.name.clone(),
                level: None,
                optional: s.optional,
            })
            .collect(),
        ..mm(&m.page, m.members, None)
    };
    let good = MoneyMaker {
        page: "Money making guide/Good".to_string(),
        skills: vec![],
        quests: vec![],
        ..foxes.clone()
    };
    let r = worker(
        dir,
        "SELECT page, missing FROM money_makers WHERE missing IS NOT NULL",
        false,
        Some(vec![to_row(&foxes), to_row(&good)]),
    );
    // One row: the foxes guide, with what the player is missing (which itself has commas).
    c.check(
        r == format!("{}:Combat level 90 (has 80), Regicide", foxes.page),
        format!("money_makers.missing is filled in for the player in queries (got {r})"),
    );
}

/// test.ts's player: Hunter 60, Magic 50, combat 80; with quest data, Children of the Sun done.
fn test_player(quests: bool) -> planner_osrs::player::Player {
    use planner_osrs::player::{Player, PlayerSources, QuestLists, QuestsSource};
    Player {
        username: "Test".to_string(),
        levels: [("Hunter".to_string(), 60), ("Magic".to_string(), 50)]
            .into_iter()
            .collect(),
        combat_level: 80,
        total_level: 110,
        sources: PlayerSources {
            hiscores: true,
            wikisync: quests,
            wikisync_updated: None,
            quest_export: false,
            quest_export_updated: None,
            quests: quests.then_some(QuestsSource::Wikisync),
        },
        quests: quests.then(|| QuestLists {
            completed: vec!["children of the sun".to_string()],
            in_progress: vec![],
            not_started: vec!["Regicide".to_string(), "Lost City".to_string()],
        }),
        diaries: None,
        activities: vec![],
    }
}

#[test]
fn converter_leftovers() {
    use planner_wikitext::convert_wikitext;
    let conv = |t: &str| convert_wikitext(t, None, Default::default()).markdown;
    let mut c = Checks::default();
    let md = conv(
        &[
            "Intro.",
            "==Drops==",
            "{{DropsLine|name=Brimstone key|quantity=1|rarity={{Brimstone rarity|732}}}}",
            "{{DropsLine|name=Brimstone key|quantity=1|rarity={{Brimstone rarity|86}}}}",
            "==Treasure Trails==",
            "{{EmoteClue}}",
            "==Item sources==",
            "{{Drop sources|Fake}}",
            "==Changes==",
            "{{Subject changes|date=1 May 2020|change=* Renamed.}}",
            "{{Subject changes|change=Value changed.}}",
            "===Gallery (historical)===",
            "{|",
            "|[[File:Fake.png]]",
            "|-",
            "|2004 – present",
            "|}",
            "==Notes==",
            "==References==",
            "{{Reflist}}",
        ]
        .join("\n"),
    );
    c.check(
        md.contains("Brimstone key × 1 (1/50)") && md.contains("Brimstone key × 1 (1/139)"),
        "brimstone key rates are worked out from the combat level",
    );
    c.check(
        !regex::Regex::new("Treasure Trails|Item sources|Gallery|Notes|References|2004")
            .unwrap()
            .is_match(&md),
        format!("empty sections and galleries are dropped (got {md:?})"),
    );
    c.check(
        md.contains("- 1 May 2020: Renamed.") && md.contains("\n- Value changed."),
        "changes read cleanly with and without a date",
    );

    // Plain "fairy code CIS" (as some quick guides write it) and the {{Fairycode}} template both read inline.
    let fairy = conv(
        "Travel to fairy code CKP. Wait here, or use {{Fairycode|dir}} to return. fairy ring DKS stays.",
    );
    c.check(fairy.contains("(fairy ring CKP)") && fairy.contains("(fairy ring DIR)"), format!("a plain \"fairy code\" and the {{{{Fairycode}}}} template render as \"(fairy ring XXX)\" (got {fairy:?})"));
    c.check(
        fairy.contains("fairy ring DKS stays") && !fairy.contains("fairy code"),
        format!("already-correct \"fairy ring DKS\" is left alone (got {fairy:?})"),
    );
    let bracketed = conv("Nature Spirit's grotto (fairy code BIP). Mort Myre ( Fairy code: bkr ).");
    c.check(
        bracketed.contains("grotto (fairy ring BIP).") && bracketed.contains("Myre (fairy ring BKR )") && !bracketed.contains("(("),
        format!("an already-bracketed \"(fairy code BIP)\" keeps one pair of brackets (got {bracketed:?})"),
    );
    let miscellania = conv(
        "Travel to Miscellania (Either go to Rellekka middle dock to travel by sailor or fairy code: CIP)",
    );
    c.check(
        miscellania.contains("or fairy ring CIP)") && !miscellania.contains("))"),
        format!("a code at the end of a longer bracketed phrase gets no brackets of its own (got {miscellania:?})"),
    );
    let open_later = conv("(fairy code CKR, then run east)");
    c.check(
        open_later == "(fairy ring CKR, then run east)",
        format!("an opening bracket that closes later keeps exactly one pair (got {open_later:?})"),
    );
    let whole_word = conv("Enter the fairy code also shown below.");
    c.check(
        whole_word.contains("fairy code also") && !whole_word.contains("fairy ring"),
        format!("a word that only starts with code letters isn't matched (got {whole_word:?})"),
    );
    let not_code = conv("Enter the fairy code and then go. {{Fairycode}} here.");
    c.check(not_code.contains("fairy code and then go") && !not_code.contains("fairy ring"), format!("a word that isn't a code, and an empty {{{{Fairycode}}}}, add nothing (got {not_code:?})"));
    assert!(
        c.failures.is_empty(),
        "{} check(s) failed",
        c.failures.len()
    );
}
