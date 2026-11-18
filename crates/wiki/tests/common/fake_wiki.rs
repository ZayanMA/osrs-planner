//! A fake OSRS Wiki for the sync tests: a port of `backend/src/wiki/fixtures.ts`. The fixture
//! pages (a quest with a quick guide, a miniquest with only a page walkthrough, prerequisites nested
//! two deep, a monster with drops, an item, NPCs with and without a map pin, a training guide with
//! an out-of-date rooftop table, the optimal quest guide's table, and a quick guide with the wiki's
//! more awkward lines), and a minimal stand-in for the MediaWiki API, served over HTTP on a local
//! port so the real sync code (and the TS sync, for the cross-check) can run against it.
//! Not real wiki content.

#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::{Value, json};

// --- The fixture pages ---------------------------------------------------------------------------

pub fn quest(
    name: &str,
    requirements: &str,
    required_for: &str,
    details: &str,
    walkthrough: &str,
) -> String {
    format!(
        "{{{{Infobox Quest\n|name = {name}\n|members = Yes\n}}}}\n'''{name}''' is a quest.\n{{{{Quest details\n|difficulty = Experienced\n|length = Long\n|requirements = {requirements}{details}\n}}}}\n{walkthrough}\n==Rewards==\n{{{{Quest rewards\n|qp = 2\n}}}}\n==Required for completing==\n{required_for}\n"
    )
}

pub fn monster(name: &str, combat: u32, location: &str, drops: &[&str]) -> String {
    let lines: Vec<String> = drops
        .iter()
        .map(|d| format!("{{{{DropsLine|name={d}|quantity=1|rarity=1/128}}}}"))
        .collect();
    format!(
        "{{{{Infobox Monster\n|name = {name}\n|combat = {combat}\n|members = No\n|location = {location}\n}}}}\nA '''{name}''' is a monster.\n==Drops==\n{{{{DropsTableHead}}}}\n{}\n{{{{DropsTableBottom}}}}\n",
        lines.join("\n")
    )
}

pub fn item(name: &str, extra: &str) -> String {
    format!(
        "{{{{Infobox Item\n|name = {name}\n|members = Yes\n|tradeable = Yes{extra}\n}}}}\nThe '''{name}''' is an item.\n"
    )
}

pub fn agility_guide(falador: &str) -> String {
    format!(
        "'''Agility training''' is about obstacle courses.
==Fastest experience==
===Levels 1–20: Questing===
Do [[The Tourist Trap]] for early levels.
===Levels 47–62: Wilderness Agility Course===
Around 45,000-50,000 experience per hour.
==Rooftop courses==
{{{{obsolete|Rates changed with the latest update.}}}}
{{| class=\"wikitable\"
! Agility levels !! Course !! Agility XP/h
|-
| 40–50 || [[Canifis]] || 14,000–17,000
|-
| 50–60 || [[Falador]] || {falador}
|-
| 60–70 || [[Seers' Village]] || Teleport:<br>50,000–56,000
|}}
"
    )
}

pub fn quest_guide_table(quests: &[&str]) -> String {
    let rows: Vec<String> = quests
        .iter()
        .map(|q| format!("|-\n|[[{q}]]\n|1\n|Do it early.\n|[[Lumbridge]]"))
        .collect();
    format!(
        "The '''optimal quest guide''' lists quests in order.\n==Guide==\n{{| class=\"wikitable\"\n! Quest !! Quest <br>points !! Total <br>QP !! Additional info !! Location\n{}\n|}}\n",
        rows.join("\n")
    )
}

pub fn npc(name: &str, map: &str) -> String {
    format!(
        "{{{{Infobox NPC\n|name = {name}\n|members = No\n|map = {map}\n}}}}\n'''{name}''' is an NPC.\n"
    )
}

pub const MAZE_IMAGE: &str = "[[File:Melzar's Maze map.png|thumb|A map of the maze]]";

pub fn quick_guide(oziach_chat: &str, maze_image: &str) -> String {
    format!(
        "{{{{Quick Guide}}}}
==Details==
{{{{Quest details page|Dragon Slayer I}}}}

==Walkthrough==
===Beginning===
'''Recommended:''' ''[[Amulet of glory]] (members)''

{{{{Checklist|
*Talk to the [[Guildmaster]] in the [[Champions' Guild]]. {{{{Chat option|2Can I have a quest?}}}}
*Talk to [[Oziach]] in [[Edgeville]]. {{{{Chat option|{oziach_chat}}}}}
*Speak to [[Duke Horacio]] on the {{{{FloorNumber|uk=1}}}} of [[Lumbridge Castle]]. Then talk to the Guildmaster again.
**''(Optional)'' Bring an [[anti-dragon shield]].
}}}}

===Map pieces===
'''Items required:''' ''[[Silk]], [[lobster pot]], 2,000 coins, and [[Wizard's mind bomb]]''
{maze_image}
{{{{Checklist|
*Talk to [[Oracle]] on [[Ice Mountain]]. {{{{Chat option|1I seek a piece of the map.|accept}}}}
*'''Congratulations, quest complete!'''
}}}}

==Rewards==
{{{{Quest rewards page|Dragon Slayer I}}}}
"
    )
}

pub enum FixtureEntry {
    Page {
        title: String,
        content: String,
        categories: Vec<String>,
    },
    Redirect {
        title: String,
        target: String,
    },
    File {
        title: String,
        content: String,
    },
}

fn page(title: &str, content: String, categories: &[&str]) -> FixtureEntry {
    FixtureEntry::Page {
        title: title.to_string(),
        content,
        categories: categories.iter().map(|c| c.to_string()).collect(),
    }
}

fn redirect(title: &str, target: &str) -> FixtureEntry {
    FixtureEntry::Redirect {
        title: title.to_string(),
        target: target.to_string(),
    }
}

/// The fixture pages, redirects and files, in the order the fake wiki should receive them.
pub fn fixture_entries() -> Vec<FixtureEntry> {
    vec![
        page("Dragon Slayer I", quest("Dragon Slayer I", "* {{SCP|Quest|32}} [[quest points]]\n* [[Rune Mysteries]]",
            "* [[DS2]] (completion of [[Monkey Madness I]] may be used instead)",
            concat!("\n|start = Talk to the [[Guildmaster]] in the [[Champions' Guild]].\n|startmap = 3191,3362",
                "\n|items = *[[Dramen staff|Dramen]] or [[Lunar staff]]\n*2,000 [[coins]]\n*[[Anti-dragon shield]] (obtainable during the quest)",
                "\n|recommended = *{{SCP|Combat|45|link=yes}}\n|kills = *[[Elvarg]] ''(level 83)''"), ""), &["Quests"]),
        // A miniquest with no quick guide: its steps come from the walkthrough on its own page.
        page("Hidden Path", quest("Hidden Path", "None", "", "", "==Walkthrough==
===Start===
[[File:Oracle chathead.png|left|80px]]
Speak to the [[Oracle]] on [[Ice Mountain]]. She asks you to find a path.

{{Map|name=Oracle|x:3013,y:3501|plane=0}}
Walk north and search the bush.
===End===
Return to the Oracle to finish the miniquest.
"), &["Miniquests"]),
        // Prerequisites of prerequisites are nested under the quest needing them.
        page("Dragon Slayer II", quest("Dragon Slayer II",
            "* {{SCP|Magic|75}}\n* Completion of the following quests:\n** [[DS1]]\n*** [[Cook's Assistant]]\n** [[Lost City]]\n* The ability to defeat [[Elvarg]] with [[Melee]] or [[Magic]]", "", "", ""), &["Quests"]),
        page("Rune Mysteries", quest("Rune Mysteries", "None", "", "", ""), &["Quests"]),
        page("Green dragon", monster("Green dragon", 79, "[[Taverley Dungeon]]", &["Dragon bones", "Green dragonhide", "Whip"]), &["Dragons"]),
        page("Taverley Dungeon", "{{Obsolete|update=Update:Taverley rework}}\n{{Infobox Location\n|name = Taverley Dungeon\n|members = Yes\n}}\nHome to the [[Green dragon]], which can drop a [[Whip]].\n".to_string(), &["Dungeons"]),
        page("Abyssal whip", item("Abyssal whip", "\n|weight = 0.453"), &["Weapon slot items"]),
        page("Old sword", item("Old sword", ""), &[]),
        page("Fishing trawler", "{{Infobox Activity\n|name = Fishing trawler\n|members = Yes\n}}\nA fishing minigame.\n".to_string(), &["Minigames"]),
        page("Quest points", "'''Quest points''' are earned by completing quests such as [[Dragon Slayer I]].\n".to_string(), &["Quests"]),
        page("Agility training", agility_guide("29,000–34,000"), &["Training guides"]),
        page("Optimal quest guide", quest_guide_table(&["Cook's Assistant", "Rune Mysteries", "Dragon Slayer I"]), &["Guides", "Quests"]),
        page("Oziach", npc("Oziach", "{{Map|name=Oziach|3070,3517|mtype=pin}}"), &["Quest NPCs"]),
        page("Duke Horacio", npc("Duke Horacio", "{{Map|name=Duke Horacio|3210,3222|plane=1|mtype=pin}}"), &["Quest NPCs"]),
        page("Oracle", npc("Oracle", "{{Map|x=3013|y=3501|mtype=pin}}"), &["Quest NPCs"]),
        page("Dragon Slayer I/Quick guide", quick_guide("1Can you sell me a rune platebody?|3A dragon, that sounds like fun.", MAZE_IMAGE), &["Quick guides"]),
        FixtureEntry::File { title: "Melzar's Maze map.png".to_string(), content: "maze map, version 1".to_string() },
        // A second guide, so several quests can be tracked at once.
        page("Rune Mysteries/Quick guide", "{{Quick Guide}}
==Walkthrough==
===Start===
{{Checklist|
*Talk to [[Duke Horacio]] in [[Lumbridge Castle]].
*Take the air talisman to the [[Oracle]].
*'''Congratulations, quest complete!'''
}}
".to_string(), &["Quick guides"]),
        // A quick guide with the wiki's awkward lines: a filler step, an item list with a choice and a run of
        // words sharing a noun, an aside on its own line and a note indented under a step.
        page("Golem Trouble/Quick guide", "{{Quick Guide}}
==Walkthrough==
===The golems===
'''Items required:''' ''Tele Grab runes, needle and thread, ranged weapon and ammo OR runes for magic, crush, slash and stab weapon.''
* Take all required items with you.
* Talk to [[Oracle]] on [[Ice Mountain]].
* '''''(You can find a bronze pickaxe south of the cave)'''''
* Kill the golems.
*:'''Note:''' The door can stick.
* ''' Congratulations, quest complete!'''
".to_string(), &["Quick guides"]),
        redirect("DS1", "Dragon Slayer I"),
        redirect("Green dragons", "Green dragon"),
        redirect("Whip", "Abyssal whip"),
        redirect("Lost City", "Rune Mysteries"),
    ]
}

/// How many filler pages the test adds beyond the fixtures above, to exercise paging through a full sync.
pub const FIXTURE_FILLERS: u32 = 600;

/// One filler item's title, e.g. filler_title(3) -> "Filler item 003".
pub fn filler_title(n: u32) -> String {
    format!("Filler item {n:03}")
}

pub fn filler_content(n: u32) -> String {
    item(&filler_title(n), &format!("\n|weight = {n}"))
}

// --- The fake wiki itself ------------------------------------------------------------------------

#[derive(Clone)]
struct FakePage {
    pageid: u64,
    revid: u64,
    content: String,
    categories: Vec<String>,
    /// Set when the page is a redirect.
    target: Option<String>,
}

#[derive(Clone)]
pub struct FakeChange {
    kind: &'static str,
    title: String,
    revid: u64,
    timestamp: String,
    redirect: bool,
    target_title: Option<String>,
}

pub struct FakeWiki {
    /// In insertion order, as the TS fake's Map: it decides the order of a page's redirects.
    pages: indexmap::IndexMap<String, FakePage>,
    /// Uploaded files (File: pages) by name, with their content.
    pub files: HashMap<String, String>,
    /// Image downloads served, by file name.
    pub downloads: Vec<String>,
    pub changes: Vec<FakeChange>,
    /// Fail this many title fetches from now (counting down; the one reaching 0 fails).
    pub fail_in: Option<i64>,
    next_id: u64,
    next_rev: u64,
    // Each change gets its own millisecond, so recent changes sort the way the real feed does.
    clock: i64,
    /// Where this wiki is served, for image URLs.
    base: String,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// `encodeURIComponent`.
fn encode_uri_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Default for FakeWiki {
    fn default() -> Self {
        Self {
            pages: indexmap::IndexMap::new(),
            files: HashMap::new(),
            downloads: Vec::new(),
            changes: Vec::new(),
            fail_in: None,
            next_id: 1,
            next_rev: 1000,
            clock: now_ms(),
            base: String::new(),
        }
    }
}

impl FakeWiki {
    fn stamp(&mut self) -> String {
        self.clock = (self.clock + 1).max(now_ms());
        iso(self.clock)
    }

    fn record(
        &mut self,
        kind: &'static str,
        title: &str,
        revid: u64,
        redirect: bool,
        target_title: Option<&str>,
    ) {
        let timestamp = self.stamp();
        self.changes.push(FakeChange {
            kind,
            title: title.to_string(),
            revid,
            timestamp,
            redirect,
            target_title: target_title.map(str::to_string),
        });
    }

    pub fn revid(&self, title: &str) -> Option<u64> {
        self.pages.get(title).map(|p| p.revid)
    }

    /// Creates or edits a page.
    pub fn set(&mut self, title: &str, content: &str, categories: &[&str]) {
        let old = self.pages.get(title).map(|p| p.pageid);
        let revid = self.next_rev;
        self.next_rev += 1;
        let pageid = old.unwrap_or_else(|| {
            self.next_id += 1;
            self.next_id - 1
        });
        self.pages.insert(
            title.to_string(),
            FakePage {
                pageid,
                revid,
                content: content.to_string(),
                categories: categories.iter().map(|c| c.to_string()).collect(),
                target: None,
            },
        );
        self.record(
            if old.is_some() { "edit" } else { "new" },
            title,
            revid,
            false,
            None,
        );
    }

    /// Creates a redirect, or points an existing page or redirect somewhere else.
    pub fn redirect(&mut self, title: &str, target: &str) {
        let old = self.pages.get(title).map(|p| p.pageid);
        let revid = self.next_rev;
        self.next_rev += 1;
        let pageid = old.unwrap_or_else(|| {
            self.next_id += 1;
            self.next_id - 1
        });
        self.pages.insert(
            title.to_string(),
            FakePage {
                pageid,
                revid,
                content: format!("#REDIRECT [[{target}]]"),
                categories: Vec::new(),
                target: Some(target.to_string()),
            },
        );
        self.record(
            if old.is_some() { "edit" } else { "new" },
            title,
            revid,
            true,
            None,
        );
    }

    /// Moves a page, leaving a redirect behind as the wiki does by default.
    pub fn move_page(&mut self, from: &str, to: &str) {
        let mut page = self.pages.shift_remove(from).unwrap();
        // A move adds a null revision to the moved page.
        page.revid = self.next_rev;
        self.next_rev += 1;
        self.pages.insert(to.to_string(), page);
        self.record("log", from, 0, false, Some(to));
        let pageid = self.next_id;
        self.next_id += 1;
        let revid = self.next_rev;
        self.next_rev += 1;
        self.pages.insert(
            from.to_string(),
            FakePage {
                pageid,
                revid,
                content: format!("#REDIRECT [[{to}]]"),
                categories: Vec::new(),
                target: Some(to.to_string()),
            },
        );
    }

    pub fn delete(&mut self, title: &str) {
        self.pages.shift_remove(title);
        self.record("log", title, 0, false, None);
    }

    fn latest(&self) -> u64 {
        self.pages.values().map(|p| p.revid).max().unwrap_or(0)
    }

    fn full(&self, title: &str) -> Value {
        let p = &self.pages[title];
        let redirects: Vec<(&String, &FakePage)> = self
            .pages
            .iter()
            .filter(|(_, r)| r.target.as_deref() == Some(title))
            .collect();
        let mut out = json!({
            "pageid": p.pageid, "title": title,
            "revisions": [{ "revid": p.revid, "slots": { "main": { "content": p.content } } }],
        });
        if !p.categories.is_empty() {
            out["categories"] = p
                .categories
                .iter()
                .map(|c| json!({ "title": format!("Category:{c}") }))
                .collect();
        }
        if !redirects.is_empty() {
            out["redirects"] = redirects
                .iter()
                .map(|(t, _)| json!({ "title": t }))
                .collect();
        }
        out
    }

    fn sorted_titles(&self) -> Vec<String> {
        let mut titles: Vec<String> = self.pages.keys().cloned().collect();
        titles.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        titles
    }

    /// Answers one api.php query, as much of the API as the sync uses. None is an injected failure.
    pub fn answer(&mut self, q: &HashMap<String, String>) -> Result<Option<Value>, String> {
        let get = |k: &str| q.get(k).map(String::as_str);
        if get("list") == Some("recentchanges") {
            if get("rclimit") == Some("1") {
                return Ok(Some(
                    json!({ "query": { "recentchanges": [{ "revid": self.latest() }] } }),
                ));
            }
            let since = get("rcend").unwrap_or("");
            let recent: Vec<Value> = self
                .changes
                .iter()
                .filter(|c| c.timestamp.as_str() >= since)
                .rev()
                .map(|c| {
                    let mut v = json!({ "type": c.kind, "title": c.title, "revid": c.revid, "timestamp": c.timestamp });
                    if c.redirect {
                        v["redirect"] = json!(true);
                    }
                    if let Some(t) = &c.target_title {
                        v["logparams"] = json!({ "target_title": t });
                    }
                    v
                })
                .collect();
            return Ok(Some(json!({ "query": { "recentchanges": recent } })));
        }
        if get("meta") == Some("siteinfo") {
            return Ok(Some(
                json!({ "query": { "statistics": { "articles": self.pages.len() } } }),
            ));
        }

        if get("generator") == Some("allpages") {
            let titles = self.sorted_titles();
            if get("prop") == Some("info") {
                // Comparing every page's revision: redirects included, no content.
                let pages: Vec<Value> = titles
                    .iter()
                    .map(|t| {
                        let p = &self.pages[t];
                        let mut v = json!({ "pageid": p.pageid, "title": t, "lastrevid": p.revid });
                        if p.target.is_some() {
                            v["redirect"] = json!(true);
                        }
                        v
                    })
                    .collect();
                return Ok(Some(
                    json!({ "batchcomplete": true, "query": { "pages": pages } }),
                ));
            }
            // The full download: content pages only, 50 at a time.
            let content: Vec<&String> = titles
                .iter()
                .filter(|t| self.pages[*t].target.is_none())
                .collect();
            let start = get("gapcontinue")
                .map(|from| content.iter().position(|t| *t == from).unwrap_or(0))
                .unwrap_or(0);
            let limit: usize = get("gaplimit").and_then(|l| l.parse().ok()).unwrap_or(50);
            let end = (start + limit).min(content.len());
            let pages: Vec<Value> = content[start..end].iter().map(|t| self.full(t)).collect();
            let mut out = json!({ "batchcomplete": true, "query": { "pages": pages } });
            if let Some(next) = content.get(start + limit) {
                out["continue"] = json!({ "gapcontinue": next, "continue": "gapcontinue||" });
            }
            return Ok(Some(out));
        }

        if get("prop") == Some("imageinfo") {
            let pages: Vec<Value> = get("titles")
                .unwrap_or("")
                .split('|')
                .map(|title| {
                    let name = title.strip_prefix("File:").unwrap_or(title);
                    match self.files.get(name) {
                        None => json!({ "title": title, "missing": true }),
                        Some(content) => {
                            let url =
                                format!("{}/images/{}", self.base, encode_uri_component(name));
                            let sha1 = sha1_smol::Sha1::from(content.as_bytes())
                                .digest()
                                .to_string();
                            json!({ "title": title, "imageinfo": [{ "url": url, "sha1": sha1 }] })
                        }
                    }
                })
                .collect();
            return Ok(Some(
                json!({ "batchcomplete": true, "query": { "pages": pages } }),
            ));
        }

        if let Some(titles) = get("titles") {
            if let Some(n) = self.fail_in.as_mut() {
                *n -= 1;
                if *n <= 0 {
                    self.fail_in = None;
                    return Ok(None);
                }
            }
            let mut out: indexmap::IndexMap<String, Value> = indexmap::IndexMap::new();
            for title in titles.split('|') {
                let p = self.pages.get(title);
                // redirects=1 swaps a redirect for the page it points to.
                let resolved = match p.and_then(|p| p.target.as_ref()) {
                    Some(t) if q.contains_key("redirects") => t.clone(),
                    _ => title.to_string(),
                };
                let v = if self.pages.contains_key(&resolved) {
                    self.full(&resolved)
                } else {
                    json!({ "title": resolved, "missing": true })
                };
                out.insert(resolved, v);
            }
            let pages: Vec<Value> = out.into_values().collect();
            return Ok(Some(
                json!({ "batchcomplete": true, "query": { "pages": pages } }),
            ));
        }
        Err(format!("The fake wiki can't answer {q:?}"))
    }
}

/// Loads fixture_entries() and `fillers` filler items into a fresh FakeWiki, then clears its change
/// log: the copy starts from a full download, so these pages needn't show up as recent changes.
pub fn load_fixture_wiki(wiki: &mut FakeWiki, fillers: u32) {
    for e in fixture_entries() {
        match e {
            FixtureEntry::Page {
                title,
                content,
                categories,
            } => {
                let cats: Vec<&str> = categories.iter().map(String::as_str).collect();
                wiki.set(&title, &content, &cats);
            }
            FixtureEntry::Redirect { title, target } => wiki.redirect(&title, &target),
            FixtureEntry::File { title, content } => {
                wiki.files.insert(title, content);
            }
        }
    }
    for n in 1..=fillers {
        wiki.set(&filler_title(n), &filler_content(n), &["Fishing"]);
    }
    wiki.changes.clear();
}

/// Round 1 of the sync test: edits, a folder move, a page move, a deletion, new and replaced
/// redirects. Also what the cross-check against the TS sync applies between its two syncs.
pub fn apply_round1(w: &mut FakeWiki) {
    // An edit that changes fields, drops and links.
    w.set(
        "Green dragon",
        &monster(
            "Green dragon",
            80,
            "[[Taverley Dungeon]], [[Myths' Guild]]",
            &["Dragon bones", "Dragon dagger"],
        ),
        &["Dragons"],
    );
    // An item that becomes discontinued moves folder.
    w.set(
        "Old sword",
        &item("Old sword", ""),
        &["Discontinued content"],
    );
    // A move that only changes case leaves a redirect differing only in case.
    w.move_page("Fishing trawler", "Fishing Trawler");
    w.delete("Quest points");
    // A new redirect, which Dragon Slayer I (not re-fetched) already links to.
    w.redirect("DS2", "Dragon Slayer II");
    // A redirect replaced by a real page, which Dragon Slayer II (not re-fetched) links to.
    w.set(
        "Lost City",
        &quest("Lost City", "* {{SCP|Crafting|31}}", "", "", ""),
        &["Quests"],
    );
    // A quick guide edit: steps.json follows, and its unchanged image isn't downloaded again.
    w.set(
        "Dragon Slayer I/Quick guide",
        &quick_guide(
            "1Can you sell me a rune platebody?|2Something else.",
            MAZE_IMAGE,
        ),
        &["Quick guides"],
    );
    // An NPC that moves: places.json follows.
    w.set(
        "Oziach",
        &npc("Oziach", "{{Map|name=Oziach|3071,3518|mtype=pin}}"),
        &["Quest NPCs"],
    );
    // A guide edit that changes a table row: its sections and training methods are replaced.
    w.set(
        "Agility training",
        &agility_guide("31,000–36,000"),
        &["Training guides"],
    );
}

pub type Shared = Arc<Mutex<FakeWiki>>;

async fn api(State(wiki): State<Shared>, Query(q): Query<HashMap<String, String>>) -> Response {
    let answer = wiki.lock().unwrap().answer(&q);
    match answer {
        Ok(Some(body)) => axum::Json(body).into_response(),
        Ok(None) => (StatusCode::BAD_REQUEST, "injected failure").into_response(),
        // A 400 rather than a 5xx, so the client doesn't retry it.
        Err(err) => (StatusCode::BAD_REQUEST, err).into_response(),
    }
}

async fn image(State(wiki): State<Shared>, Path(name): Path<String>) -> Response {
    let mut w = wiki.lock().unwrap();
    match w.files.get(&name).cloned() {
        None => (StatusCode::NOT_FOUND, "no such file").into_response(),
        Some(content) => {
            w.downloads.push(name);
            content.into_response()
        }
    }
}

/// Applies round 1 (for the cross-check, which drives the fake wiki from outside).
async fn round1(State(wiki): State<Shared>) -> &'static str {
    apply_round1(&mut wiki.lock().unwrap());
    "ok"
}

/// Serves `wiki` on a free local port; returns its base URL (what WIKI_BASE_URL would be).
pub async fn serve(wiki: Shared) -> String {
    serve_on(wiki, 0).await
}

/// Serves `wiki` on the given local port (0 for any free one).
pub async fn serve_on(wiki: Shared, port: u16) -> String {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    wiki.lock().unwrap().base = base.clone();
    let app = Router::new()
        .route("/api.php", get(api))
        .route("/images/{name}", get(image))
        .route("/_fake/round1", axum::routing::post(round1))
        .with_state(wiki);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}
