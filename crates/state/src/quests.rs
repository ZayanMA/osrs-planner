//! Port of `backend/src/quests.ts`: quest guides from the mirror's steps.json, with each step's
//! pages sorted into NPCs, items and places and its location looked up in places.json; and the
//! player's quest tracking: the quests they're doing, in optional groups that open once the
//! account meets their conditions, and the steps they've ticked off, saved per player under
//! data/quest-tracking.
//!
//! Guides and tracking entries are kept as the JSON objects they are in the files (steps.json's
//! steps, a tracking file's quests and groups), extended the way the TS code spreads them, so the
//! API's answers and the saved files keep the TS key order.

use crate::chats;
use crate::js::{self, Obj};
use crate::plans::{self, Check, Plan, SKILLS, check_label, evaluate_check};
use crate::wiki_local::{DETAILS_FILE, IMAGES_DIR, QUESTS_DIR, STEPS_FILE, WALKTHROUGH_FILE};
use crate::{Result, StateContext, StateError};
use planner_osrs::player::{Player, QuestsSource};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

/// `QuestError`: an unknown quest or group. Routes answer it with a 404 (400 for a plan's quests).
pub fn quest_error(message: impl Into<String>) -> StateError {
    StateError::Quest(message.into())
}

pub type QuestError = StateError;

/// A guide view: `{ quest, guide, url, questUrl?, fromWalkthrough?, details?, questDetails?, stages, total }`.
pub type GuideView = Obj;

fn key(s: &str) -> String {
    s.to_lowercase()
}

fn now() -> String {
    js::now_iso()
}

// --- Guides ------------------------------------------------------------------------------------

/// Each title's page in the mirror (following redirects) and its folder, by lower-cased title.
fn pages_for(ctx: &StateContext, titles: &[String]) -> Result<HashMap<String, (String, String)>> {
    let mut out = HashMap::new();
    if titles.is_empty() || !ctx.wiki.db_available() {
        return Ok(out);
    }
    let pool = ctx.wiki.pool();
    let conn = pool.get()?;
    let mut rows: Vec<(String, String, String)> = Vec::new();
    // SQLite caps the variables in one statement, so look the titles up in batches.
    for chunk in titles.chunks(10_000) {
        let marks = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT a.alias AS name, p.title, p.folder FROM aliases a JOIN pages p ON p.title = a.title WHERE a.alias IN ({marks})
       UNION ALL SELECT title AS name, title, folder FROM pages WHERE title IN ({marks})"
        );
        let mut stmt = conn.prepare(&sql)?;
        let params: Vec<&dyn rusqlite::ToSql> = chunk
            .iter()
            .chain(chunk.iter())
            .map(|s| s as &dyn rusqlite::ToSql)
            .collect();
        let found = stmt.query_map(params.as_slice(), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            ))
        })?;
        for row in found {
            rows.push(row?);
        }
    }
    // Real titles win over aliases.
    rows.sort_by_key(|(name, title, _)| name == title);
    for (name, title, folder) in rows {
        out.insert(key(&name), (title, folder));
    }
    Ok(out)
}

static NPC_FOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(npcs|monsters|bosses)(/|$)").unwrap());
static ITEM_FOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^items(/|$)").unwrap());
static QUICK_GUIDE_I: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)/Quick guide$").unwrap());
static QUICK_GUIDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/Quick guide$").unwrap());

/// Where a quest's guide is: its title, its folder in the mirror, which file its steps are in,
/// and the quest page's url.
#[derive(Debug, Clone)]
pub struct Located {
    pub title: String,
    pub dir: String,
    pub steps_file: &'static str,
    pub quest_url: Option<String>,
}

fn posix_dirname(p: &str) -> String {
    match p.rfind('/') {
        Some(0) => "/".into(),
        Some(i) => p[..i].into(),
        None => ".".into(),
    }
}

/// The quest a name, alias or guide title is about, and the file its steps are in: the quick
/// guide's, or failing that the quest page's own walkthrough. None if the mirror has neither.
pub fn locate_guide(ctx: &StateContext, quest: &str) -> Result<Option<Located>> {
    let name = QUICK_GUIDE_I.replace(js::trim(quest), "").into_owned();
    let entry = match ctx.wiki.find_page(&format!("{name}/Quick guide"))? {
        Some(e) => e,
        None => match ctx.wiki.find_page(&name)? {
            Some(e) => e,
            None => return Ok(None),
        },
    };
    let dir = posix_dirname(&entry.path);
    let folder = ctx.wiki.dir().join(&dir);
    let Some(steps_file) = [STEPS_FILE, WALKTHROUGH_FILE]
        .into_iter()
        .find(|f| folder.join(f).exists())
    else {
        return Ok(None);
    };
    let title = QUICK_GUIDE.replace(&entry.title, "").into_owned();
    let page = ctx.wiki.find_page(&title)?;
    let quest_url = page.filter(|p| p.title == title).map(|p| p.url);
    Ok(Some(Located {
        title,
        dir,
        steps_file,
        quest_url,
    }))
}

/// What the quest page says to bring and where to start; None for a copy synced before
/// details.json was written.
fn read_details(ctx: &StateContext, dir: &str) -> Option<Value> {
    let text = std::fs::read_to_string(ctx.wiki.dir().join(dir).join(DETAILS_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

fn str_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|x| js::template(Some(x)))
        .collect()
}

fn stages_of(v: &Value) -> &[Value] {
    v.get("stages")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn steps_of(stage: &Value) -> &[Value] {
    stage
        .get("steps")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// Every step of a guide, in order.
pub fn all_steps(guide: &GuideView) -> Vec<&Value> {
    guide
        .get("stages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|s| steps_of(s).iter())
        .collect()
}

fn id_of(step: &Value) -> String {
    js::template(step.get("id"))
}

/// A quest's quick guide as stages and steps, ticked as `done` says; None if the mirror has no
/// guide for it.
pub fn quest_guide(
    ctx: &StateContext,
    quest: &str,
    done: &HashSet<String>,
) -> Result<Option<GuideView>> {
    let Some(found) = locate_guide(ctx, quest)? else {
        return Ok(None);
    };
    let steps: Value = serde_json::from_str(&std::fs::read_to_string(
        ctx.wiki.dir().join(&found.dir).join(found.steps_file),
    )?)?;
    let quest_details = read_details(ctx, &found.dir);
    let mut all_links: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for stage in stages_of(&steps) {
        for step in steps_of(stage) {
            for l in str_list(step.get("links")) {
                if seen.insert(l.clone()) {
                    all_links.push(l);
                }
            }
        }
    }
    let pages = pages_for(ctx, &all_links)?;
    let coords = ctx.wiki.places()?;
    let located = |title: &str| -> Option<Value> {
        let page = pages.get(&key(title)).map_or(title, |(t, _)| t.as_str());
        let p = coords.get(page)?;
        let mut loc = Obj::new();
        loc.insert("title".into(), json!(page));
        if let Some(o) = p.as_object() {
            for (k, v) in o {
                loc.insert(k.clone(), v.clone());
            }
        }
        Some(Value::Object(loc))
    };

    let stages: Vec<Value> = stages_of(&steps)
        .iter()
        .map(|stage| {
            let mut s = stage.as_object().cloned().unwrap_or_default();
            let views: Vec<Value> = steps_of(stage)
                .iter()
                .map(|step| {
                    let links = str_list(step.get("links"));
                    let folder = |l: &str| {
                        pages
                            .get(&key(l))
                            .map_or("", |(_, f)| f.as_str())
                            .to_string()
                    };
                    let npcs: Vec<String> = links
                        .iter()
                        .filter(|l| NPC_FOLDER.is_match(&folder(l)))
                        .cloned()
                        .collect();
                    let items: Vec<String> = links
                        .iter()
                        .filter(|l| ITEM_FOLDER.is_match(&folder(l)))
                        .cloned()
                        .collect();
                    // An NPC to talk to says more than the town they're in; anything else with coordinates comes after.
                    let location = npcs
                        .iter()
                        .chain(
                            links
                                .iter()
                                .filter(|l| !npcs.contains(l) && !items.contains(l)),
                        )
                        .find_map(|l| located(l));
                    let mut v = step.as_object().cloned().unwrap_or_default();
                    v.insert("done".into(), json!(done.contains(&id_of(step))));
                    v.insert("npcs".into(), json!(npcs));
                    v.insert("items".into(), json!(items));
                    if let Some(location) = location {
                        v.insert("location".into(), location);
                    }
                    Value::Object(v)
                })
                .collect();
            s.insert("steps".into(), Value::Array(views));
            Value::Object(s)
        })
        .collect();

    let mut details = None;
    if found.quest_url.is_some() {
        static DETAILS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#+ Details\s*").unwrap());
        if let Some(content) = ctx.wiki.read_section(&found.title, "Details")? {
            details = Some(DETAILS.replace(&content, "").into_owned());
        }
    }
    let total: usize = stages.iter().map(|s| steps_of(s).len()).sum();
    let mut g = Obj::new();
    g.insert("quest".into(), json!(found.title));
    js::set_opt(&mut g, "guide", steps.get("guide").cloned());
    js::set_opt(&mut g, "url", steps.get("url").cloned());
    if let Some(u) = &found.quest_url {
        g.insert("questUrl".into(), json!(u));
    }
    if found.steps_file == WALKTHROUGH_FILE {
        g.insert("fromWalkthrough".into(), json!(true));
    }
    if let Some(d) = details.filter(|d| !d.is_empty()) {
        g.insert("details".into(), json!(d));
    }
    if let Some(q) = quest_details {
        g.insert("questDetails".into(), q);
    }
    g.insert("stages".into(), Value::Array(stages));
    g.insert("total".into(), json!(total));
    Ok(Some(g))
}

/// The file holding one of a quest's images, or None if the quest or image isn't there.
pub fn quest_image(ctx: &StateContext, quest: &str, file: &str) -> Result<Option<PathBuf>> {
    let Some(found) = locate_guide(ctx, quest)? else {
        return Ok(None);
    };
    if file.contains('/') || file.contains('\\') || file.starts_with('.') {
        return Ok(None);
    }
    let full = ctx.wiki.dir().join(&found.dir).join(IMAGES_DIR).join(file);
    Ok(full.exists().then_some(full))
}

fn guide_ids(guide: &GuideView) -> Vec<String> {
    let mut ids = Vec::new();
    for s in all_steps(guide) {
        let id = id_of(s);
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

fn guide_title_of(guide: &GuideView) -> String {
    js::get_str(guide, "quest").unwrap_or_default().to_string()
}

fn guide_total(guide: &GuideView) -> usize {
    guide.get("total").and_then(Value::as_u64).unwrap_or(0) as usize
}

// --- Tracking ----------------------------------------------------------------------------------

/// A player's tracking file, brought up to date by [`migrate_tracking`]: `{ username, tracked,
/// groups, quests, chats? }`. Tracked quests are `{ quest, group?, plan?: { id, step }, addedAt }`,
/// groups `{ id, name, parent?, conditions?, plan? }`, and `quests` the ticks per quest
/// (`{ done, startedAt, updatedAt }`), kept when a quest stops being tracked. `chats` holds the
/// chat docked beside each quest's guide ("quest:<title>") or group ("group:<id>").
#[derive(Debug, Clone)]
pub struct QuestTracking {
    pub username: Value,
    pub tracked: Vec<Obj>,
    pub groups: Vec<Obj>,
    pub quests: Obj,
    pub chats: Option<Obj>,
}

impl QuestTracking {
    pub fn to_value(&self) -> Value {
        let mut o = Obj::new();
        o.insert("username".into(), self.username.clone());
        o.insert(
            "tracked".into(),
            Value::Array(self.tracked.iter().cloned().map(Value::Object).collect()),
        );
        o.insert(
            "groups".into(),
            Value::Array(self.groups.iter().cloned().map(Value::Object).collect()),
        );
        o.insert("quests".into(), Value::Object(self.quests.clone()));
        if let Some(c) = &self.chats {
            o.insert("chats".into(), Value::Object(c.clone()));
        }
        Value::Object(o)
    }

    /// The ticked step ids of a quest.
    pub fn done(&self, quest: &str) -> HashSet<String> {
        str_list(self.quests.get(quest).and_then(|q| q.get("done")))
            .into_iter()
            .collect()
    }

    fn quest_entry(&mut self, title: &str, at: &str) -> &mut Obj {
        if self.quests.get(title).is_none_or(Value::is_null) {
            self.quests.insert(
                title.into(),
                json!({ "done": [], "startedAt": at, "updatedAt": at }),
            );
        }
        self.quests
            .get_mut(title)
            .and_then(Value::as_object_mut)
            .expect("an object")
    }

    fn ensure_quest(&mut self, title: &str) {
        if self.quests.get(title).is_none_or(Value::is_null) {
            let at = now();
            self.quest_entry(title, &at);
        }
    }
}

fn quest_of(q: &Obj) -> &str {
    js::get_str(q, "quest").unwrap_or("")
}

fn group_of(q: &Obj) -> Option<&str> {
    js::get_str(q, "group").filter(|g| !g.is_empty())
}

fn id_str(g: &Obj) -> &str {
    js::get_str(g, "id").unwrap_or("")
}

fn name_of(g: &Obj) -> &str {
    js::get_str(g, "name").unwrap_or("")
}

fn parent_of(g: &Obj) -> Option<&str> {
    js::get_str(g, "parent").filter(|p| !p.is_empty())
}

/// One file per account, named loosely so "Some Player" and "some_player" share it.
pub(crate) fn tracking_file(ctx: &StateContext, username: &str) -> PathBuf {
    static NON_ALNUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9]+").unwrap());
    let lower = username.to_lowercase();
    let slug = NON_ALNUM.replace_all(&lower, "-");
    let slug = slug.strip_prefix('-').unwrap_or(&slug);
    let slug = slug.strip_suffix('-').unwrap_or(slug);
    let name = if slug.is_empty() { "_" } else { slug };
    ctx.data_dir
        .join("quest-tracking")
        .join(format!("{name}.json"))
}

/// Brings an older file up to date: files from before several quests could be tracked have one
/// `active` quest instead of `tracked`, which becomes the first tracked quest.
pub fn migrate_tracking(raw: &Value) -> QuestTracking {
    let quests = raw
        .get("quests")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let tracked = match raw.get("tracked") {
        Some(Value::Array(list)) => list.iter().filter_map(|q| q.as_object().cloned()).collect(),
        _ => match raw.get("active") {
            Some(active) if js::truthy(Some(active)) => {
                let name = js::template(Some(active));
                let added = quests
                    .get(&name)
                    .and_then(|q| q.get("startedAt"))
                    .filter(|v| !v.is_null())
                    .cloned()
                    .unwrap_or_else(|| json!(now()));
                let mut q = Obj::new();
                q.insert("quest".into(), active.clone());
                q.insert("addedAt".into(), added);
                vec![q]
            }
            _ => Vec::new(),
        },
    };
    let groups = match raw.get("groups") {
        Some(Value::Array(list)) => list.iter().filter_map(|g| g.as_object().cloned()).collect(),
        _ => Vec::new(),
    };
    QuestTracking {
        username: raw.get("username").cloned().unwrap_or(Value::Null),
        tracked,
        groups,
        quests,
        chats: raw
            .get("chats")
            .filter(|c| js::truthy(Some(c)))
            .and_then(Value::as_object)
            .cloned(),
    }
}

pub fn get_tracking(ctx: &StateContext, username: &str) -> Result<QuestTracking> {
    match std::fs::read_to_string(tracking_file(ctx, username)) {
        Ok(text) => Ok(migrate_tracking(&serde_json::from_str(&text)?)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(QuestTracking {
            username: json!(username),
            tracked: Vec::new(),
            groups: Vec::new(),
            quests: Obj::new(),
            chats: None,
        }),
        Err(err) => Err(err.into()),
    }
}

/// Drops groups with nothing left in them, and references to groups that are gone.
pub fn prune(t: &mut QuestTracking) {
    let ids: HashSet<String> = t.groups.iter().map(|g| id_str(g).to_string()).collect();
    for q in &mut t.tracked {
        if group_of(q).is_some_and(|g| !ids.contains(g)) {
            js::delete(q, "group");
        }
    }
    let mut used: HashSet<String> = t
        .tracked
        .iter()
        .filter_map(|q| group_of(q).map(str::to_string))
        .collect();
    for g in &t.groups {
        if let Some(p) = parent_of(g)
            && used.contains(id_str(g))
        {
            used.insert(p.to_string());
        }
    }
    t.groups.retain(|g| used.contains(id_str(g)));
    let left: HashSet<String> = t.groups.iter().map(|g| id_str(g).to_string()).collect();
    for g in &mut t.groups {
        if parent_of(g).is_some_and(|p| !left.contains(p)) {
            js::delete(g, "parent");
        }
    }
}

/// Reads, changes and saves a player's tracking, one change at a time per player, so the guide
/// and the AI can't overwrite each other. Everyone listening hears about it once it's saved.
pub async fn update<T>(
    ctx: &StateContext,
    username: &str,
    change: impl FnOnce(&mut QuestTracking) -> Result<T>,
) -> Result<T> {
    let file = tracking_file(ctx, username);
    let lock = ctx.tracking_lock(&file);
    let _held = lock.lock().await;
    let mut t = get_tracking(ctx, username)?;
    let result = change(&mut t)?;
    prune(&mut t);
    js::write_json_atomic(&file, &t.to_value())?;
    ctx.notify_file(&file);
    Ok(result)
}

static GROUP_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{1,40}$").unwrap());

pub fn is_group_id(id: &str) -> bool {
    GROUP_ID.is_match(id)
}

fn no_guide(quest: &str) -> StateError {
    quest_error(format!(
        "There's no quick guide for \"{quest}\" in the local wiki copy."
    ))
}

/// The quest's title, if the mirror has a quick guide for it.
fn guide_title(ctx: &StateContext, quest: &str) -> Result<String> {
    match locate_guide(ctx, quest)? {
        Some(found) => Ok(found.title),
        None => Err(no_guide(quest)),
    }
}

fn find_group(t: &QuestTracking, group: &str) -> Result<usize> {
    t.groups
        .iter()
        .position(|x| id_str(x) == group)
        .or_else(|| t.groups.iter().position(|x| key(name_of(x)) == key(group)))
        .ok_or_else(|| {
            let names = if t.groups.is_empty() {
                String::new()
            } else {
                format!(
                    "; the groups are {}",
                    t.groups
                        .iter()
                        .map(|x| format!("\"{}\"", name_of(x)))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            quest_error(format!("There's no quest group \"{group}\"{names}."))
        })
}

fn short_id() -> String {
    js::random_uuid()[..8].to_string()
}

/// Where to put a tracked quest (`TrackOptions`).
#[derive(Debug, Clone, Default)]
pub struct TrackOptions {
    /// The group to put it in (id or name); `Some(None)` takes it out of its group.
    pub group: Option<Option<String>>,
    /// Put it just ahead of this tracked quest, in the same group unless group says otherwise:
    /// for a missing prerequisite.
    pub before: Option<String>,
    /// The plan that added it, and that plan's step for the quest.
    pub plan: Option<(String, String)>,
}

/// Starts tracking a quest, or moves a tracked one into or out of a group. Returns the quest's title.
pub async fn track_quest(
    ctx: &StateContext,
    username: &str,
    quest: &str,
    opts: TrackOptions,
) -> Result<String> {
    let title = guide_title(ctx, quest)?;
    let before = match opts.before.as_deref().filter(|b| !b.is_empty()) {
        Some(b) => locate_guide(ctx, b)?.map(|f| f.title),
        None => None,
    };
    update(ctx, username, |t| {
        // None: leave it; Some(None): out of its group; Some(Some(id)): into that group. An empty
        // name does neither, as in the TS (it's falsy but not null).
        let group: Option<Option<String>> = match &opts.group {
            None => None,
            Some(None) => Some(None),
            Some(Some(g)) if g.is_empty() => Some(Some(String::new())),
            Some(Some(g)) => Some(Some(id_str(&t.groups[find_group(t, g)?]).to_string())),
        };
        let at = match t.tracked.iter().position(|q| quest_of(q) == title) {
            Some(i) => i,
            None => {
                let mut entry = Obj::new();
                entry.insert("quest".into(), json!(title));
                entry.insert("addedAt".into(), json!(now()));
                let at = before
                    .as_ref()
                    .and_then(|b| t.tracked.iter().position(|q| quest_of(q) == b));
                if let Some(i) = at
                    && group.is_none()
                    && let Some(g) = t.tracked[i]
                        .get("group")
                        .filter(|g| js::truthy(Some(g)))
                        .cloned()
                {
                    entry.insert("group".into(), g);
                }
                let index = at.unwrap_or(t.tracked.len());
                t.tracked.insert(index, entry);
                t.ensure_quest(&title);
                index
            }
        };
        let entry = &mut t.tracked[at];
        match &group {
            Some(Some(g)) if !g.is_empty() => {
                entry.insert("group".into(), json!(g));
            }
            Some(None) => js::delete(entry, "group"),
            _ => {}
        }
        if let Some((id, step)) = &opts.plan {
            entry.insert("plan".into(), json!({ "id": id, "step": step }));
        }
        Ok(title.clone())
    })
    .await
}

/// Stops tracking a quest; its ticks are kept. Returns its title, or None if it wasn't tracked.
pub async fn untrack_quest(
    ctx: &StateContext,
    username: &str,
    quest: &str,
) -> Result<Option<String>> {
    let title = locate_guide(ctx, quest)?.map_or_else(|| quest.to_string(), |f| f.title);
    update(ctx, username, |t| {
        let was = t.tracked.len();
        t.tracked.retain(|q| key(quest_of(q)) != key(&title));
        Ok((t.tracked.len() < was).then_some(title.clone()))
    })
    .await
}

/// Swaps a tracked quest with its neighbour in the same group (or the flat list).
pub async fn move_quest(ctx: &StateContext, username: &str, quest: &str, by: i32) -> Result<()> {
    update(ctx, username, |t| {
        let Some(at) = t
            .tracked
            .iter()
            .position(|q| key(quest_of(q)) == key(quest))
        else {
            return Err(quest_error(format!("\"{quest}\" isn't tracked.")));
        };
        let group = t.tracked[at].get("group").cloned();
        let peers: Vec<usize> = (0..t.tracked.len())
            .filter(|&i| t.tracked[i].get("group").cloned() == group)
            .collect();
        let me = peers.iter().position(|&i| i == at).unwrap() as i64;
        if let Some(&to) = usize::try_from(me + i64::from(by))
            .ok()
            .and_then(|i| peers.get(i))
        {
            t.tracked.swap(at, to);
        }
        Ok(())
    })
    .await
}

/// A new group (`GroupInput`).
#[derive(Debug, Clone, Default)]
pub struct GroupInput {
    pub name: String,
    /// A top-level group (id or name) to make this a sub-group of.
    pub parent: Option<String>,
    pub conditions: Option<Vec<Check>>,
    pub plan: Option<String>,
}

/// Makes a group and puts the given quests in it (tracking them if they aren't yet).
pub async fn create_group(
    ctx: &StateContext,
    username: &str,
    input: GroupInput,
    quests: &[String],
) -> Result<Obj> {
    let titles = quests
        .iter()
        .map(|q| guide_title(ctx, q))
        .collect::<Result<Vec<_>>>()?;
    update(ctx, username, |t| {
        let parent = match input.parent.as_deref().filter(|p| !p.is_empty()) {
            Some(p) => Some(t.groups[find_group(t, p)?].clone()),
            None => None,
        };
        if let Some(p) = &parent
            && parent_of(p).is_some()
        {
            return Err(quest_error(format!(
                "\"{}\" is already a sub-group; groups only go one level deep.",
                name_of(p)
            )));
        }
        let mut group = Obj::new();
        let id = short_id();
        group.insert("id".into(), json!(id));
        let name = js::slice16(js::trim(&input.name), 80);
        group.insert(
            "name".into(),
            json!(if name.is_empty() { "Group" } else { name }),
        );
        if let Some(p) = &parent {
            group.insert("parent".into(), json!(id_str(p)));
        }
        if let Some(c) = input.conditions.as_ref().filter(|c| !c.is_empty()) {
            group.insert("conditions".into(), json!(c));
        }
        if let Some(plan) = input.plan.as_ref().filter(|p| !p.is_empty()) {
            group.insert("plan".into(), json!(plan));
        }
        // Sub-groups go after their parent's other sub-groups; top-level groups at the end.
        let last = parent.as_ref().and_then(|p| {
            let pid = id_str(p);
            t.groups
                .iter()
                .rposition(|g| id_str(g) == pid || parent_of(g) == Some(pid))
        });
        let index = last.map_or(t.groups.len(), |i| i + 1);
        t.groups.insert(index, group.clone());
        for title in &titles {
            match t.tracked.iter_mut().find(|q| quest_of(q) == title) {
                Some(entry) => {
                    entry.insert("group".into(), json!(id));
                }
                None => {
                    let mut entry = Obj::new();
                    entry.insert("quest".into(), json!(title));
                    entry.insert("group".into(), json!(id));
                    entry.insert("addedAt".into(), json!(now()));
                    t.tracked.push(entry);
                }
            }
            t.ensure_quest(title);
        }
        Ok(group)
    })
    .await
}

/// A change to a group: a new name, and conditions (`Some(None)` or an empty list clears them).
#[derive(Debug, Clone, Default)]
pub struct GroupChange {
    pub name: Option<String>,
    pub conditions: Option<Option<Vec<Check>>>,
}

/// Renames a group or changes its conditions.
pub async fn update_group(
    ctx: &StateContext,
    username: &str,
    id: &str,
    change: GroupChange,
) -> Result<Obj> {
    update(ctx, username, |t| {
        let i = find_group(t, id)?;
        let g = &mut t.groups[i];
        if let Some(name) = change
            .name
            .as_deref()
            .map(js::trim)
            .filter(|n| !n.is_empty())
        {
            g.insert("name".into(), json!(js::slice16(name, 80)));
        }
        match &change.conditions {
            Some(None) => js::delete(g, "conditions"),
            Some(Some(c)) if c.is_empty() => js::delete(g, "conditions"),
            Some(Some(c)) => {
                g.insert("conditions".into(), json!(c));
            }
            None => {}
        }
        Ok(g.clone())
    })
    .await
}

/// Removes a group and its sub-groups. Their quests stop being tracked with untrack, otherwise
/// they move up: out of a sub-group into its parent, out of a top-level group into the flat list.
pub async fn remove_group(
    ctx: &StateContext,
    username: &str,
    id: &str,
    untrack: bool,
) -> Result<()> {
    update(ctx, username, |t| {
        let g = t.groups[find_group(t, id)?].clone();
        let gid = id_str(&g).to_string();
        let mut gone: HashSet<String> = HashSet::from([gid.clone()]);
        for s in &t.groups {
            if parent_of(s) == Some(gid.as_str()) {
                gone.insert(id_str(s).to_string());
            }
        }
        if untrack {
            t.tracked
                .retain(|q| group_of(q).is_none_or(|x| !gone.contains(x)));
        }
        for q in &mut t.tracked {
            if !group_of(q).is_some_and(|x| gone.contains(x)) {
                continue;
            }
            match parent_of(&g) {
                Some(p) => {
                    q.insert("group".into(), json!(p));
                }
                None => js::delete(q, "group"),
            }
        }
        t.groups.retain(|x| !gone.contains(id_str(x)));
        Ok(())
    })
    .await
}

/// Swaps a group with its neighbour among its siblings.
pub async fn move_group(ctx: &StateContext, username: &str, id: &str, by: i32) -> Result<()> {
    update(ctx, username, |t| {
        let at = find_group(t, id)?;
        let parent = t.groups[at].get("parent").cloned();
        let peers: Vec<usize> = (0..t.groups.len())
            .filter(|&i| t.groups[i].get("parent").cloned() == parent)
            .collect();
        let me = peers.iter().position(|&i| i == at).unwrap() as i64;
        if let Some(&to) = usize::try_from(me + i64::from(by))
            .ok()
            .and_then(|i| peers.get(i))
        {
            t.groups.swap(at, to);
        }
        Ok(())
    })
    .await
}

/// Ticks steps off (or back on) in a quest, by id; unknown ids are refused. Ticking a step off in
/// a quest that isn't tracked starts tracking it. Returns the quest's title.
pub async fn tick_steps(
    ctx: &StateContext,
    username: &str,
    quest: &str,
    steps: &[String],
    done: bool,
) -> Result<String> {
    let Some(guide) = quest_guide(ctx, quest, &HashSet::new())? else {
        return Err(no_guide(quest));
    };
    let title = guide_title_of(&guide);
    let ids = guide_ids(&guide);
    let unknown: Vec<&str> = steps
        .iter()
        .filter(|s| !ids.contains(s))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        return Err(quest_error(format!(
            "{title}'s guide has no step {}; its steps are 1 to {}.",
            unknown.join(", "),
            guide_total(&guide)
        )));
    }
    let finished = update(ctx, username, |t| {
        let at = now();
        let q = t.quest_entry(&title, &at);
        let current = str_list(q.get("done"));
        let before = current.len() == ids.len();
        let mut set: HashSet<String> = current.into_iter().collect();
        for s in steps {
            if done {
                set.insert(s.clone());
            } else {
                set.remove(s);
            }
        }
        // Kept in guide order, so the file reads naturally.
        let kept: Vec<&String> = ids.iter().filter(|id| set.contains(*id)).collect();
        let after = kept.len() == ids.len();
        q.insert("done".into(), json!(kept));
        q.insert("updatedAt".into(), json!(at));
        if done && !t.tracked.iter().any(|x| quest_of(x) == title) {
            let mut entry = Obj::new();
            entry.insert("quest".into(), json!(title));
            entry.insert("addedAt".into(), json!(at));
            t.tracked.push(entry);
        }
        Ok((before != after).then_some(after))
    })
    .await?;
    // Ticking the last step finishes the quest, so its plan steps are done too; unticking one takes that back.
    if let Some(finished) = finished {
        sync_plan_steps(ctx, username, &title, finished)?;
    }
    Ok(title)
}

// --- Plans -------------------------------------------------------------------------------------

fn is_quest_check(s: &Value) -> bool {
    s.get("check")
        .and_then(|c| c.get("type"))
        .and_then(Value::as_str)
        == Some("quest")
}

fn check_quest(s: &Value) -> String {
    js::template(s.get("check").and_then(|c| c.get("quest")))
}

/// Ticks (or unticks) the quest's step in each of the player's plans.
fn sync_plan_steps(ctx: &StateContext, username: &str, quest: &str, done: bool) -> Result<()> {
    for mut plan in plans::list_plans(ctx)? {
        let Some(owner) = js::get_str(&plan, "username").filter(|u| !u.is_empty()) else {
            continue;
        };
        if loose(owner) != loose(username) {
            continue;
        }
        let mut changed = false;
        for s in plans::steps_mut(&mut plan) {
            if is_quest_check(s)
                && key(&check_quest(s)) == key(quest)
                && s.get("done") != Some(&Value::Bool(done))
            {
                s["done"] = json!(done);
                changed = true;
            }
        }
        if !changed {
            continue;
        }
        plan.insert("updatedAt".into(), json!(now()));
        plans::save_plan(ctx, &plan)?;
    }
    Ok(())
}

/// Follows plan steps ticked or unticked by hand into the guide: a quest step ticked in a plan
/// ticks every step of the quest's guide, and unticking it unticks the guide's last step, so the
/// quest isn't finished. `before` is each step's done before the change (from
/// [`plans::done_steps`]); the plan must be saved already.
pub async fn plan_steps_changed(
    ctx: &StateContext,
    plan: &Plan,
    before: &HashMap<String, Value>,
) -> Result<()> {
    let Some(username) = js::get_str(plan, "username").filter(|u| !u.is_empty()) else {
        return Ok(());
    };
    for step in plans::steps(plan) {
        let id = plans::step_id(step);
        let now_done = step.get("done").cloned().unwrap_or(Value::Null);
        if before.get(&id).is_none_or(|b| *b == now_done) || !is_quest_check(step) {
            continue;
        }
        let Some(guide) = quest_guide(ctx, &check_quest(step), &HashSet::new())? else {
            continue;
        };
        let title = guide_title_of(&guide);
        let ids = guide_ids(&guide);
        let done = get_tracking(ctx, username)?.done(&title);
        if js::truthy(Some(&now_done)) && ids.iter().any(|id| !done.contains(id)) {
            Box::pin(tick_steps(ctx, username, &title, &ids, true)).await?;
        } else if !js::truthy(Some(&now_done))
            && !ids.is_empty()
            && ids.iter().all(|id| done.contains(id))
        {
            Box::pin(tick_steps(
                ctx,
                username,
                &title,
                &ids[ids.len() - 1..],
                false,
            ))
            .await?;
        }
    }
    Ok(())
}

/// What [`group_from_plan`] made: the group, the quests now tracked in it by sub-group name (the
/// group's own name when it has no sub-groups), and the quest steps left out, and why.
#[derive(Debug, Clone)]
pub struct PlanGroupResult {
    pub group: Obj,
    pub stages: Vec<Value>,
    pub skipped: Vec<Value>,
}

impl PlanGroupResult {
    pub fn to_value(&self) -> Value {
        json!({ "group": self.group, "stages": self.stages, "skipped": self.skipped })
    }
}

/// Tracks a plan's quests as one group named after the plan, with a sub-group per stage: quests
/// behind a level (or other non-quest check) the account doesn't meet yet go in a later sub-group
/// that waits for it. What a quest waits for comes from its dependsOn (followed through other
/// steps); in a plan without any, from the checked steps listed before it. Quests the account has
/// completed, and ones without a quick guide, are left out. Making the group again replaces the
/// plan's earlier group. `player` is looked up when not given.
pub async fn group_from_plan(
    ctx: &StateContext,
    username: &str,
    plan: &Plan,
    player: Option<Option<Player>>,
) -> Result<PlanGroupResult> {
    let account = match player {
        Some(p) => p,
        None => look_up(ctx, username).await,
    };
    let steps = plans::steps(plan);
    let by_id: HashMap<String, &Value> = steps.iter().map(|s| (plans::step_id(s), s)).collect();
    let deps = |s: &Value| str_list(s.get("dependsOn"));
    let gate = |s: &Value| js::truthy(s.get("check")) && !is_quest_check(s);
    let use_deps = steps
        .iter()
        .any(|s| is_quest_check(s) && !deps(s).is_empty());

    // The non-quest checks the account doesn't meet yet, by step id.
    let unmet_ids: HashSet<String> = steps
        .iter()
        .filter(|s| gate(s))
        .filter(|s| {
            evaluate_check(ctx, &s["check"], account.as_ref())
                .is_none_or(|e| e.status != plans::CheckStatus::Met)
        })
        .map(plans::step_id)
        .collect();

    let gates_of = |step: &Value, index: usize| -> Vec<String> {
        if !use_deps {
            return steps[..index]
                .iter()
                .map(plans::step_id)
                .filter(|id| unmet_ids.contains(id))
                .collect();
        }
        let mut seen: Vec<String> = Vec::new();
        fn walk(id: &str, by_id: &HashMap<String, &Value>, seen: &mut Vec<String>) {
            if seen.iter().any(|s| s == id) {
                return;
            }
            seen.push(id.to_string());
            for d in by_id
                .get(id)
                .map(|s| str_list(s.get("dependsOn")))
                .unwrap_or_default()
            {
                walk(&d, by_id, seen);
            }
        }
        for d in deps(step) {
            walk(&d, &by_id, &mut seen);
        }
        seen.into_iter()
            .filter(|id| unmet_ids.contains(id))
            .collect()
    };

    struct Stage {
        gates: Vec<String>,
        quests: Vec<(String, String)>,
    }
    let mut skipped: Vec<Value> = Vec::new();
    // A first stage that waits for nothing, for quests that need nothing; dropped if none do.
    let mut all = vec![Stage {
        gates: Vec::new(),
        quests: Vec::new(),
    }];
    // Each gate step's id, with the stage that waits for it.
    let mut covered: HashMap<String, usize> = HashMap::new();
    for (index, step) in steps.iter().enumerate() {
        if !is_quest_check(step) {
            continue;
        }
        let quest = check_quest(step);
        if quest_status(account.as_ref(), &quest) == Some("completed") {
            skipped.push(json!({ "quest": quest, "reason": "completed on the account" }));
            continue;
        }
        let Some(found) = locate_guide(ctx, &quest)? else {
            skipped
                .push(json!({ "quest": quest, "reason": "no quick guide in the local wiki copy" }));
            continue;
        };
        let gates = gates_of(step, index);
        let fresh: Vec<String> = gates
            .iter()
            .filter(|id| !covered.contains_key(*id))
            .cloned()
            .collect();
        if !fresh.is_empty() {
            all.push(Stage {
                gates: fresh.clone(),
                quests: Vec::new(),
            });
        }
        for id in &fresh {
            covered.insert(id.clone(), all.len() - 1);
        }
        // In the earliest stage that has everything it waits for: a quest needing nothing goes first.
        let at = if fresh.is_empty() {
            gates
                .iter()
                .map(|id| covered.get(id).copied().unwrap_or(0))
                .max()
                .unwrap_or(0)
        } else {
            all.len() - 1
        };
        all[at].quests.push((found.title, plans::step_id(step)));
    }
    let stages: Vec<Stage> = all.into_iter().filter(|s| !s.quests.is_empty()).collect();
    let plan_title = js::template(plan.get("title"));
    let plan_id = js::template(plan.get("id"));
    if stages.is_empty() {
        let why = if skipped.is_empty() {
            String::new()
        } else {
            format!(
                ": {}",
                skipped
                    .iter()
                    .map(|s| format!(
                        "{} ({})",
                        js::template(s.get("quest")),
                        js::template(s.get("reason"))
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        return Err(quest_error(format!(
            "\"{plan_title}\" has no quests to track{why}."
        )));
    }

    let conditions_of = |gates: &[String]| -> Vec<Value> {
        gates
            .iter()
            .filter_map(|id| by_id.get(id).and_then(|s| s.get("check")).cloned())
            .collect()
    };
    let stage_name = |gates: &[String], i: usize| -> String {
        if !gates.is_empty() {
            format!(
                "After {}",
                conditions_of(gates)
                    .iter()
                    .map(check_label)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else if i == 0 {
            "First".into()
        } else {
            format!("Stage {}", i + 1)
        }
    };
    let single = stages.len() == 1;
    let group = update(ctx, username, |t| {
        // A group made from this plan before is replaced; its quests are tracked again below.
        let mut old: HashSet<String> = HashSet::new();
        for g in t
            .groups
            .iter()
            .filter(|g| js::get_str(g, "plan") == Some(plan_id.as_str()))
        {
            old.insert(id_str(g).to_string());
            for s in t.groups.iter().filter(|s| parent_of(s) == Some(id_str(g))) {
                old.insert(id_str(s).to_string());
            }
        }
        t.groups.retain(|g| !old.contains(id_str(g)));
        let mut group = Obj::new();
        group.insert("id".into(), json!(short_id()));
        group.insert(
            "name".into(),
            plan.get("title").cloned().unwrap_or(Value::Null),
        );
        group.insert(
            "plan".into(),
            plan.get("id").cloned().unwrap_or(Value::Null),
        );
        if single && !stages[0].gates.is_empty() {
            group.insert(
                "conditions".into(),
                Value::Array(conditions_of(&stages[0].gates)),
            );
        }
        let gid = id_str(&group).to_string();
        t.groups.push(group.clone());
        let at = now();
        for (i, stage) in stages.iter().enumerate() {
            let mut home = gid.clone();
            if !single {
                let mut sub = Obj::new();
                sub.insert("id".into(), json!(short_id()));
                sub.insert("name".into(), json!(stage_name(&stage.gates, i)));
                sub.insert("parent".into(), json!(gid));
                sub.insert(
                    "plan".into(),
                    plan.get("id").cloned().unwrap_or(Value::Null),
                );
                if !stage.gates.is_empty() {
                    sub.insert(
                        "conditions".into(),
                        Value::Array(conditions_of(&stage.gates)),
                    );
                }
                home = id_str(&sub).to_string();
                t.groups.push(sub);
            }
            for (title, step) in &stage.quests {
                let linked_plan = json!({ "id": plan.get("id"), "step": step });
                match t.tracked.iter_mut().find(|x| quest_of(x) == title) {
                    Some(entry) => {
                        entry.insert("group".into(), json!(home));
                        entry.insert("plan".into(), linked_plan);
                    }
                    None => {
                        let mut entry = Obj::new();
                        entry.insert("quest".into(), json!(title));
                        entry.insert("addedAt".into(), json!(at));
                        entry.insert("group".into(), json!(home));
                        entry.insert("plan".into(), linked_plan);
                        t.tracked.push(entry);
                    }
                }
                if t.quests.get(title).is_none_or(Value::is_null) {
                    t.quests.insert(
                        title.clone(),
                        json!({ "done": [], "startedAt": at, "updatedAt": at }),
                    );
                }
            }
        }
        Ok(group)
    })
    .await?;
    Ok(PlanGroupResult {
        group,
        stages: stages
            .iter()
            .enumerate()
            .map(|(i, s)| {
                json!({
                    "name": if single { plan_title.clone() } else { stage_name(&s.gates, i) },
                    "conditions": conditions_of(&s.gates).iter().map(check_label).collect::<Vec<_>>(),
                    "quests": s.quests.iter().map(|(t, _)| t.clone()).collect::<Vec<_>>(),
                })
            })
            .collect(),
        skipped,
    })
}

/// Titles of the quests (and miniquests) the wiki copy has a guide for: a quick guide, or a
/// walkthrough on the quest's own page.
pub fn guide_titles(ctx: &StateContext) -> Result<Arc<Vec<String>>> {
    let Some(mtime) = ctx.wiki.db_mtime() else {
        return Ok(Arc::new(Vec::new()));
    };
    if let Some(titles) = ctx.wiki.cached_guide_titles(mtime) {
        return Ok(titles);
    }
    let mut titles: Vec<String> = {
        let pool = ctx.wiki.pool();
        let conn = pool.get()?;
        let mut stmt = conn
            .prepare("SELECT title FROM pages WHERE title LIKE '%/Quick guide' ORDER BY title")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|r| r.map(|t| QUICK_GUIDE.replace(&t, "").into_owned()))
            .collect::<std::result::Result<_, _>>()?
    };
    let have: HashSet<String> = titles.iter().map(|t| key(t)).collect();
    let quests_dir = ctx.wiki.dir().join(QUESTS_DIR);
    for dir in js::read_dir_sorted(&quests_dir).unwrap_or_default() {
        let file = quests_dir.join(&dir).join(WALKTHROUGH_FILE);
        if !file.exists() {
            continue;
        }
        let steps: Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
        let quest = js::template(steps.get("quest"));
        if !have.contains(&key(&quest)) {
            titles.push(quest);
        }
    }
    titles.sort_by(|a, b| js::locale_compare(a, b));
    Ok(ctx.wiki.cache_guide_titles(mtime, titles))
}

// --- Progress ----------------------------------------------------------------------------------

/// `quests.ts`'s `loose`: lower case, runs of anything else as one space.
fn loose(s: &str) -> String {
    static NON_ALNUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9]+").unwrap());
    NON_ALNUM
        .replace_all(&s.to_lowercase(), " ")
        .trim()
        .to_string()
}

/// What the account's quest data says about a quest: "completed", "in progress" or "not
/// started"; None without quest data (or when the quest isn't in it).
pub fn quest_status(player: Option<&Player>, quest: &str) -> Option<&'static str> {
    let quests = player?.quests.as_ref()?;
    let q = loose(quest);
    let has = |list: &[String]| list.iter().any(|x| loose(x) == q);
    if has(&quests.completed) {
        Some("completed")
    } else if has(&quests.in_progress) {
        Some("in progress")
    } else if has(&quests.not_started) {
        Some("not started")
    } else {
        None
    }
}

fn status_value(s: Option<&'static str>) -> Value {
    s.map_or(Value::Null, Value::from)
}

fn quests_source(player: Option<&Player>) -> Value {
    match player.and_then(|p| p.sources.quests) {
        Some(QuestsSource::QuestStateExporter) => json!("quest-state-exporter"),
        Some(QuestsSource::Wikisync) => json!("wikisync"),
        None => Value::Null,
    }
}

/// The player's tracking as the guide shows it: `{ username, quests, groups, inGame, questData }`.
pub type TrackingOverview = Obj;

struct Loaded {
    overview: TrackingOverview,
    guides: HashMap<String, GuideView>,
}

/// Each condition the account doesn't meet, in words. Ones that can't be checked (no quest data)
/// don't hold a group back.
fn unmet(ctx: &StateContext, conditions: &[Value], player: Option<&Player>) -> Vec<String> {
    conditions
        .iter()
        .filter_map(|c| {
            let e = evaluate_check(ctx, c, player)?;
            (e.status == plans::CheckStatus::Unmet).then(|| match e.current {
                Some(cur) => format!("{} ({})", check_label(c), js::num_str(cur)),
                None => check_label(c),
            })
        })
        .collect()
}

fn load(ctx: &StateContext, username: &str, player: Option<&Player>) -> Result<Loaded> {
    let t = get_tracking(ctx, username)?;
    let mut guides = HashMap::new();
    let mut plan_titles: HashMap<String, Value> = HashMap::new();
    for q in &t.tracked {
        let Some(id) = q
            .get("plan")
            .and_then(|p| p.get("id"))
            .map(|id| js::template(Some(id)))
        else {
            continue;
        };
        if plan_titles.contains_key(&id) {
            continue;
        }
        if let Ok(Some(plan)) = plans::get_plan(ctx, &id) {
            plan_titles.insert(id, plan.get("title").cloned().unwrap_or(Value::Null));
        }
    }
    let mut quests: Vec<Obj> = Vec::new();
    for q in &t.tracked {
        // The guide went from the wiki copy; the quest stays in the file in case it comes back.
        let Some(guide) = quest_guide(ctx, quest_of(q), &t.done(quest_of(q)))? else {
            continue;
        };
        let title = guide_title_of(&guide);
        let total = guide_total(&guide);
        let steps = all_steps(&guide);
        let step = steps
            .iter()
            .find(|s| s.get("done") != Some(&Value::Bool(true)));
        let done = steps
            .iter()
            .filter(|s| s.get("done") == Some(&Value::Bool(true)))
            .count();
        let status = quest_status(player, &title);
        let mut v = q.clone();
        v.insert("done".into(), json!(done));
        v.insert("total".into(), json!(total));
        v.insert("status".into(), status_value(status));
        v.insert(
            "current".into(),
            match step {
                Some(s) => {
                    let mut c = Obj::new();
                    c.insert("id".into(), s.get("id").cloned().unwrap_or(Value::Null));
                    c.insert("text".into(), s.get("text").cloned().unwrap_or(Value::Null));
                    if let Some(l) = s.get("location") {
                        c.insert("location".into(), l.clone());
                    }
                    Value::Object(c)
                }
                None => Value::Null,
            },
        );
        v.insert(
            "finished".into(),
            json!(status == Some("completed") || (total > 0 && done == total)),
        );
        if let Some(title) = q
            .get("plan")
            .and_then(|p| p.get("id"))
            .and_then(|id| plan_titles.get(&js::template(Some(id))))
        {
            v.insert("planTitle".into(), title.clone());
        }
        quests.push(v);
        guides.insert(title, guide);
    }

    let mut groups: Vec<Obj> = t
        .groups
        .iter()
        .map(|g| {
            let conditions = g
                .get("conditions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let waiting_for = unmet(ctx, &conditions, player);
            let mut v = g.clone();
            v.insert(
                "state".into(),
                json!(if waiting_for.is_empty() {
                    "open"
                } else {
                    "waiting"
                }),
            );
            v.insert("waitingFor".into(), json!(waiting_for));
            v
        })
        .collect();
    for i in 0..groups.len() {
        let parent_waiting = groups[i]
            .get("parent")
            .and_then(|p| groups.iter().find(|x| x.get("id") == Some(p)))
            .is_some_and(|p| p["state"] == "waiting");
        // A sub-group waits while its parent does.
        if parent_waiting && groups[i]["state"] == "open" {
            groups[i].insert("state".into(), json!("waiting"));
        }
        let gid = groups[i].get("id").cloned();
        let members: Vec<&Obj> = quests
            .iter()
            .filter(|q| {
                let qg = q.get("group");
                qg == gid.as_ref()
                    || groups.iter().any(|s| {
                        s.get("parent") == gid.as_ref() && s.get("id") == qg && qg.is_some()
                    })
            })
            .collect();
        if !members.is_empty() && members.iter().all(|q| q["finished"] == true) {
            groups[i].insert("state".into(), json!("done"));
        }
    }

    let tracked: HashSet<String> = quests.iter().map(|q| key(quest_of(q))).collect();
    let mut in_game: Vec<String> = Vec::new();
    for q in player
        .and_then(|p| p.quests.as_ref())
        .map(|q| q.in_progress.as_slice())
        .unwrap_or(&[])
    {
        if tracked.contains(&key(q)) {
            continue;
        }
        if let Some(found) = locate_guide(ctx, q)?
            && !tracked.contains(&key(&found.title))
            && !in_game.contains(&found.title)
        {
            in_game.push(found.title);
        }
    }
    let mut overview = Obj::new();
    overview.insert("username".into(), t.username.clone());
    overview.insert(
        "quests".into(),
        Value::Array(quests.into_iter().map(Value::Object).collect()),
    );
    overview.insert(
        "groups".into(),
        Value::Array(groups.into_iter().map(Value::Object).collect()),
    );
    overview.insert("inGame".into(), json!(in_game));
    overview.insert("questData".into(), quests_source(player));
    Ok(Loaded { overview, guides })
}

/// `getPlayer(username).catch(() => null)`.
pub async fn look_up(ctx: &StateContext, username: &str) -> Option<Player> {
    ctx.osrs.get_player(username).await.ok().flatten()
}

/// A quest's guide ticked as far as the player has got, and whether they track it.
pub fn player_guide(ctx: &StateContext, username: &str, quest: &str) -> Result<Option<GuideView>> {
    let t = get_tracking(ctx, username)?;
    let Some(mut guide) = quest_guide(ctx, quest, &HashSet::new())? else {
        return Ok(None);
    };
    let title = guide_title_of(&guide);
    let done = t.done(&title);
    if let Some(stages) = guide.get_mut("stages").and_then(Value::as_array_mut) {
        for stage in stages {
            if let Some(steps) = stage.get_mut("steps").and_then(Value::as_array_mut) {
                for step in steps {
                    let id = id_of(step);
                    step["done"] = json!(done.contains(&id));
                }
            }
        }
    }
    guide.insert(
        "tracked".into(),
        json!(t.tracked.iter().any(|q| quest_of(q) == title)),
    );
    Ok(Some(guide))
}

/// The player's tracked quests with their current steps, their groups and whether each is open,
/// and quests started in game but not tracked. `player` is looked up when not given.
pub async fn tracking_overview(
    ctx: &StateContext,
    username: &str,
    player: Option<Option<Player>>,
) -> Result<TrackingOverview> {
    let player = match player {
        Some(p) => p,
        None => look_up(ctx, username).await,
    };
    Ok(load(ctx, username, player.as_ref())?.overview)
}

/// The group a quest's in, as "Group > Sub-group".
fn group_path(groups: &[Value], id: Option<&Value>) -> Option<String> {
    let g = groups.iter().find(|x| x.get("id") == id && id.is_some())?;
    let parent = groups
        .iter()
        .find(|x| x.get("id").is_some() && x.get("id") == g.get("parent"));
    let name = js::template(g.get("name"));
    Some(match parent {
        Some(p) => format!("{} > {name}", js::template(p.get("name"))),
        None => name,
    })
}

/// How many quests quest_progress describes in full; the rest get their current step's text.
const IN_FULL: usize = 4;

/// Options for [`quest_progress`].
#[derive(Debug, Clone, Default)]
pub struct ProgressOptions {
    /// The account; looked up when None.
    pub player: Option<Option<Player>>,
    /// How many steps after the current one to list (2 by default).
    pub upcoming: Option<usize>,
    /// Just this tracked quest.
    pub quest: Option<String>,
}

/// Every tracked quest with its current step (in full for the first few that can be done now),
/// and which groups are waiting on what: `{ username, statusSource, quests, finished }`.
pub async fn quest_progress(
    ctx: &StateContext,
    username: &str,
    opts: ProgressOptions,
) -> Result<Obj> {
    let player = match opts.player {
        Some(p) => p,
        None => look_up(ctx, username).await,
    };
    let Loaded { overview, guides } = load(ctx, username, player.as_ref())?;
    let focus = match opts.quest.as_deref().filter(|q| !q.is_empty()) {
        Some(q) => Some(locate_guide(ctx, q)?.map_or_else(|| q.to_string(), |f| f.title)),
        None => None,
    };
    let groups: Vec<Value> = overview["groups"].as_array().cloned().unwrap_or_default();
    let quests: Vec<Value> = overview["quests"].as_array().cloned().unwrap_or_default();
    let group_for = |q: &Value| {
        groups
            .iter()
            .find(|g| q.get("group").is_some() && g.get("id") == q.get("group"))
    };
    let waiting = |q: &Value| group_for(q).is_some_and(|g| g["state"] == "waiting");
    let unfinished: Vec<&Value> = quests
        .iter()
        .filter(|q| {
            q["finished"] != true
                && focus
                    .as_ref()
                    .is_none_or(|f| key(&js::template(q.get("quest"))) == key(f))
        })
        .collect();
    let ordered: Vec<&Value> = unfinished
        .iter()
        .filter(|q| !waiting(q))
        .chain(unfinished.iter().filter(|q| waiting(q)))
        .copied()
        .collect();
    let mut full = 0;
    let mut entries = Vec::new();
    for q in ordered {
        let title = js::template(q.get("quest"));
        let Some(guide) = guides.get(&title) else {
            return Err(StateError::other(format!("No guide loaded for {title}")));
        };
        let group = group_for(q);
        let mut base = Obj::new();
        base.insert("quest".into(), json!(title));
        if let Some(g) = group {
            js::set_opt(
                &mut base,
                "group",
                group_path(&groups, g.get("id")).map(Value::from),
            );
            if g["state"] == "waiting" {
                let own = g["waitingFor"].as_array().cloned().unwrap_or_default();
                let waiting_for = if !own.is_empty() {
                    Value::Array(own)
                } else {
                    groups
                        .iter()
                        .find(|p| g.get("parent").is_some() && p.get("id") == g.get("parent"))
                        .and_then(|p| p.get("waitingFor").cloned())
                        .unwrap_or_else(|| json!([]))
                };
                base.insert("waitingFor".into(), waiting_for);
            }
        }
        base.insert(
            "guideUrl".into(),
            guide.get("url").cloned().unwrap_or(Value::Null),
        );
        if let Some(u) = guide.get("questUrl") {
            base.insert("questUrl".into(), u.clone());
        }
        for k in ["status", "done", "total"] {
            base.insert(k.into(), q.get(k).cloned().unwrap_or(Value::Null));
        }
        let steps: Vec<(&Value, &Value)> = guide["stages"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|stage| steps_of(stage).iter().map(move |step| (step, stage)))
            .collect();
        let Some(at) = steps
            .iter()
            .position(|(s, _)| s.get("done") != Some(&Value::Bool(true)))
        else {
            base.insert("current".into(), Value::Null);
            entries.push(Value::Object(base));
            continue;
        };
        let brief = |s: &Value| json!({ "id": s.get("id"), "text": s.get("text") });
        if waiting(q) || {
            full += 1;
            full > IN_FULL
        } {
            base.insert("current".into(), brief(steps[at].0));
            entries.push(Value::Object(base));
            continue;
        }
        let (step, stage) = steps[at];
        let mut current = step.as_object().cloned().unwrap_or_default();
        let mut s = Obj::new();
        for k in ["path", "itemsRequired", "recommended", "notes"] {
            if let Some(v) = stage.get(k) {
                s.insert(k.into(), v.clone());
            }
        }
        current.insert("stage".into(), Value::Object(s));
        base.insert("current".into(), Value::Object(current));
        let upcoming = opts.upcoming.unwrap_or(2);
        base.insert(
            "upcoming".into(),
            Value::Array(
                steps[at + 1..]
                    .iter()
                    .take(upcoming)
                    .map(|(s, _)| brief(s))
                    .collect(),
            ),
        );
        entries.push(Value::Object(base));
    }
    let finished: Vec<Value> = quests
        .iter()
        .filter(|q| q["finished"] == true)
        .map(|q| q["quest"].clone())
        .collect();
    let mut out = Obj::new();
    out.insert("username".into(), overview["username"].clone());
    out.insert("statusSource".into(), overview["questData"].clone());
    out.insert("quests".into(), Value::Array(entries));
    out.insert("finished".into(), Value::Array(finished));
    Ok(out)
}

// --- Chat beside the guide ---------------------------------------------------------------------

/// What a docked chat is about: one quest, or a group of them.
#[derive(Debug, Clone)]
pub enum ChatTarget {
    Quest(String),
    Group(String),
}

/// The chat kept for a quest or group, made the first time (or again if it was deleted). Returns its id.
pub async fn guide_chat(ctx: &StateContext, username: &str, target: &ChatTarget) -> Result<String> {
    let t = get_tracking(ctx, username)?;
    let (slot, title) = match target {
        ChatTarget::Quest(q) => {
            let quest = guide_title(ctx, q)?;
            (format!("quest:{quest}"), quest)
        }
        ChatTarget::Group(g) => {
            let g = &t.groups[find_group(&t, g)?];
            (format!("group:{}", id_str(g)), name_of(g).to_string())
        }
    };
    if let Some(existing) = t
        .chats
        .as_ref()
        .and_then(|c| c.get(&slot))
        .filter(|v| js::truthy(Some(v)))
    {
        let id = js::template(Some(existing));
        if chats::get_chat(ctx, &id)?.is_some() {
            return Ok(id);
        }
    }
    let mut chat = chats::create_chat(ctx, Some(username))?;
    chat.insert("title".into(), json!(title));
    chats::save_chat(ctx, &chat)?;
    let id = js::template(chat.get("id"));
    update(ctx, username, |fresh| {
        let mut chats = fresh.chats.take().unwrap_or_default();
        chats.insert(slot.clone(), json!(id));
        fresh.chats = Some(chats);
        Ok(())
    })
    .await?;
    Ok(id)
}

/// A note for the model about what the player has open beside the chat: the quest and the step
/// they're on, or the group and its quests. Sent with each message (not saved in the chat), so
/// it's always current and the player never has to say which quest or step they mean.
pub async fn chat_focus(
    ctx: &StateContext,
    username: &str,
    target: &ChatTarget,
) -> Result<Option<String>> {
    match target {
        ChatTarget::Quest(q) => {
            let Some(guide) = player_guide(ctx, username, q)? else {
                return Ok(None);
            };
            let steps = all_steps(&guide);
            let at = steps
                .iter()
                .find(|s| s.get("done") != Some(&Value::Bool(true)));
            let done = steps
                .iter()
                .filter(|s| s.get("done") == Some(&Value::Bool(true)))
                .count();
            let tracked = guide.get("tracked") == Some(&Value::Bool(true));
            Ok(Some(format!(
                "[The player has {}'s quick guide open beside this chat{}: {done} of {} steps ticked{}. When they say they've done something, tick those steps with track_quest; quest_progress or quest_steps has the details.]",
                guide_title_of(&guide),
                if tracked { "" } else { " (not tracked)" },
                guide_total(&guide),
                match at {
                    Some(s) => format!(
                        ", on step {}: \"{}\". \"This step\" or \"it\" means that step",
                        id_of(s),
                        js::template(s.get("text"))
                    ),
                    None => ", every step ticked".into(),
                }
            )))
        }
        ChatTarget::Group(group) => {
            let overview = tracking_overview(ctx, username, None).await?;
            let groups = overview["groups"].as_array().cloned().unwrap_or_default();
            let Some(g) = groups.iter().find(|x| x.get("id") == Some(&json!(group))) else {
                return Ok(None);
            };
            let mut ids = vec![g["id"].clone()];
            ids.extend(
                groups
                    .iter()
                    .filter(|s| s.get("parent").is_some() && s.get("parent") == g.get("id"))
                    .map(|s| s["id"].clone()),
            );
            let quests: Vec<String> = overview["quests"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|q| {
                    q.get("group")
                        .is_some_and(|x| js::truthy(Some(x)) && ids.contains(x))
                })
                .map(|q| {
                    let name = js::template(q.get("quest"));
                    if q["finished"] == true {
                        format!("{name} (finished)")
                    } else {
                        let step = q
                            .get("current")
                            .and_then(|c| c.get("id"))
                            .filter(|v| !v.is_null())
                            .map_or_else(|| "?".to_string(), |v| js::template(Some(v)));
                        format!("{name} (step {step} of {})", js::template(q.get("total")))
                    }
                })
                .collect();
            let waiting = if g["state"] == "waiting" {
                format!(
                    ", waiting for {} (current levels in brackets)",
                    str_list(g.get("waitingFor")).join(", ")
                )
            } else {
                String::new()
            };
            Ok(Some(format!(
                "[The player has their tracked quest group \"{}\" open beside this chat{waiting}: {}. quest_progress has each quest's current step; tick steps with track_quest.]",
                js::template(g.get("name")),
                quests.join(", ")
            )))
        }
    }
}

// --- Requirements and prices ---------------------------------------------------------------------

struct RequirementRow {
    kind: String,
    name: String,
    level: Value,
    boostable: Option<i64>,
}

fn requirement_row(r: &rusqlite::Row, at: usize) -> rusqlite::Result<RequirementRow> {
    let level = match r.get_ref(at + 2)? {
        rusqlite::types::ValueRef::Integer(i) => json!(i),
        rusqlite::types::ValueRef::Real(f) => js::number(f),
        rusqlite::types::ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
        _ => Value::Null,
    };
    Ok(RequirementRow {
        kind: r.get::<_, Option<String>>(at)?.unwrap_or_default(),
        name: r.get::<_, Option<String>>(at + 1)?.unwrap_or_default(),
        level,
        boostable: r.get(at + 3)?,
    })
}

/// A quest's requirement rows and prerequisite quests as checks: levels, combat, quest points,
/// then quests. Each with whether the level can be boosted, when the wiki says.
fn checks_for(rows: &[RequirementRow], prereqs: &[String]) -> Vec<(Check, Option<bool>)> {
    let mut checks = Vec::new();
    for r in rows {
        match r.kind.as_str() {
            "skill" => {
                if let Some(skill) = SKILLS.iter().find(|s| key(s) == key(&r.name)) {
                    checks.push((
                        json!({ "type": "skill", "skill": skill, "level": r.level }),
                        r.boostable.map(|b| b != 0),
                    ));
                }
            }
            "combat" => checks.push((json!({ "type": "combat", "level": r.level }), None)),
            "quest_points" => {
                checks.push((json!({ "type": "quest_points", "points": r.level }), None))
            }
            _ => {}
        }
    }
    for q in prereqs {
        checks.push((json!({ "type": "quest", "quest": q }), None));
    }
    checks
}

/// A quest's levels, quest points and prerequisite quests (its own, not inherited ones), each
/// checked against the account. None when there's no guide for it, or no wiki database.
pub async fn quest_requirements(
    ctx: &StateContext,
    quest: &str,
    username: Option<&str>,
) -> Result<Option<Vec<Value>>> {
    let Some(found) = locate_guide(ctx, quest)? else {
        return Ok(None);
    };
    if !ctx.wiki.db_available() {
        return Ok(None);
    }
    let (rows, prereqs) = {
        let pool = ctx.wiki.pool();
        let conn = pool.get()?;
        let mut stmt =
            conn.prepare("SELECT type, name, level, boostable FROM requirements WHERE title = ?")?;
        let rows = stmt
            .query_map([&found.title], |r| requirement_row(r, 0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT l.target FROM links l JOIN pages p ON p.title = l.target AND p.folder LIKE 'quests%' WHERE l.source = ? AND l.kind = 'requires' AND l.depth = 1",
        )?;
        let prereqs = stmt
            .query_map([&found.title], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        (rows, prereqs)
    };
    let checks = checks_for(&rows, &prereqs);
    let guides: HashSet<String> = guide_titles(ctx)?.iter().map(|t| key(t)).collect();
    let player = match username {
        Some(u) => look_up(ctx, u).await,
        None => None,
    };
    let account = plans::Account::of(player);
    let mut out = Vec::new();
    for (check, boostable) in checks {
        let e = plans::evaluate_with(ctx, &check, &account);
        let mut r = Obj::new();
        r.insert("check".into(), check.clone());
        r.insert("label".into(), json!(check_label(&check)));
        r.insert(
            "status".into(),
            json!(e.as_ref().map_or("unknown", |e| e.status.as_str())),
        );
        if let Some(cur) = e.as_ref().and_then(|e| e.current) {
            r.insert("have".into(), js::number(cur));
        }
        if let Some(b) = boostable {
            r.insert("boostable".into(), json!(b));
        }
        if check["type"] == "quest" {
            r.insert(
                "hasGuide".into(),
                json!(guides.contains(&key(&js::template(check.get("quest"))))),
            );
        }
        out.push(Value::Object(r));
    }
    Ok(Some(out))
}

/// What the account can do across the quests (#77): what's holding each tracked quest back,
/// which quests it could start now, and the levels worth training (`{ tracked, ready, gaps }`).
/// Reads every quest's requirements in one go.
pub async fn quest_readiness(ctx: &StateContext, username: &str) -> Result<Value> {
    let empty = json!({ "tracked": {}, "ready": [], "gaps": [] });
    let Some(player) = look_up(ctx, username).await else {
        return Ok(empty);
    };
    if !ctx.wiki.db_available() {
        return Ok(empty);
    }
    let titles = guide_titles(ctx)?;
    let wanted: HashSet<String> = titles.iter().map(|t| key(t)).collect();
    let mut rows: HashMap<String, Vec<RequirementRow>> = HashMap::new();
    let mut prereqs: HashMap<String, Vec<String>> = HashMap::new();
    {
        let pool = ctx.wiki.pool();
        let conn = pool.get()?;
        let mut stmt =
            conn.prepare("SELECT title, type, name, level, boostable FROM requirements")?;
        let all = stmt.query_map([], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                requirement_row(r, 1)?,
            ))
        })?;
        for row in all {
            let (title, r) = row?;
            if wanted.contains(&key(&title)) {
                rows.entry(key(&title)).or_default().push(r);
            }
        }
        let mut stmt = conn.prepare(
            "SELECT DISTINCT l.source, l.target FROM links l JOIN pages p ON p.title = l.target AND p.folder LIKE 'quests%' WHERE l.kind = 'requires' AND l.depth = 1",
        )?;
        let links = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for link in links {
            let (source, target) = link?;
            if wanted.contains(&key(&source)) {
                prereqs.entry(key(&source)).or_default().push(target);
            }
        }
    }
    let account = plans::Account::of(Some(player.clone()));

    // Requirements not met, or None when one can't be checked (so the quest isn't offered as ready).
    let unmet = |quest: &str| -> Option<Vec<(Check, Obj)>> {
        let mut out = Vec::new();
        let none = Vec::new();
        for (check, boostable) in checks_for(
            rows.get(&key(quest)).map_or(&[][..], Vec::as_slice),
            prereqs.get(&key(quest)).unwrap_or(&none),
        ) {
            let e = plans::evaluate_with(ctx, &check, &account)?;
            match e.status {
                plans::CheckStatus::Unknown => return None,
                plans::CheckStatus::Unmet => {
                    let mut b = Obj::new();
                    b.insert("label".into(), json!(check_label(&check)));
                    if let Some(cur) = e.current {
                        b.insert("have".into(), js::number(cur));
                    }
                    if let Some(x) = boostable {
                        b.insert("boostable".into(), json!(x));
                    }
                    out.push((check, b));
                }
                plans::CheckStatus::Met => {}
            }
        }
        Some(out)
    };

    let tracking = get_tracking(ctx, username)?;
    let tracked_names: HashSet<String> =
        tracking.tracked.iter().map(|t| key(quest_of(t))).collect();
    let mut tracked = Obj::new();
    let mut gaps: Vec<Obj> = Vec::new();
    for t in &tracking.tracked {
        let quest = quest_of(t);
        let Some(missing) = unmet(quest) else {
            continue;
        };
        tracked.insert(
            quest.into(),
            Value::Array(
                missing
                    .iter()
                    .map(|(_, b)| Value::Object(b.clone()))
                    .collect(),
            ),
        );
        if quest_status(Some(&player), quest) == Some("completed") {
            continue;
        }
        for (check, blocker) in &missing {
            if check["type"] != "skill" {
                continue;
            }
            let skill = js::template(check.get("skill"));
            let level = js::to_f64(check.get("level"));
            let i = match gaps.iter().position(|g| g["skill"] == json!(skill)) {
                Some(i) => i,
                None => {
                    let mut g = Obj::new();
                    g.insert("skill".into(), json!(skill));
                    g.insert(
                        "have".into(),
                        blocker.get("have").cloned().unwrap_or(json!(1)),
                    );
                    g.insert("need".into(), json!(0));
                    g.insert("boostable".into(), json!(true));
                    g.insert("quests".into(), json!([]));
                    gaps.push(g);
                    gaps.len() - 1
                }
            };
            let g = &mut gaps[i];
            let need = js::to_f64(g.get("need")).max(level);
            g.insert("need".into(), js::number(need));
            let boost =
                g["boostable"] == true && blocker.get("boostable") == Some(&Value::Bool(true));
            g.insert("boostable".into(), json!(boost));
            if let Some(Value::Array(list)) = g.get_mut("quests") {
                list.push(json!({ "quest": quest, "level": check.get("level") }));
            }
        }
    }
    let mut ready = Vec::new();
    for title in titles.iter() {
        if tracked_names.contains(&key(title))
            || quest_status(Some(&player), title) != Some("not started")
        {
            continue;
        }
        if unmet(title).is_some_and(|m| m.is_empty()) {
            ready.push(json!(title));
        }
    }
    let count = |g: &Obj| g["quests"].as_array().map_or(0, Vec::len);
    let gap = |g: &Obj| js::to_f64(g.get("need")) - js::to_f64(g.get("have"));
    gaps.sort_by(|a, b| {
        count(b).cmp(&count(a)).then_with(|| {
            gap(a)
                .partial_cmp(&gap(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });
    Ok(json!({ "tracked": tracked, "ready": ready, "gaps": gaps }))
}

/// A guide line's item and quantity: "3 planks" → 3 × "planks", "2,000 coins" → 2000 coins,
/// "a hammer" → 1 × "hammer".
pub fn parse_item(text: &str) -> (String, f64) {
    static QUOTES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"['"]+$"#).unwrap());
    static ARTICLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(an?|your|some)\s+").unwrap());
    static COUNT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^([0-9,]+)\s*(?:x\s+)?(.+)$").unwrap());
    let clean = QUOTES.replace(text, "");
    let clean = ARTICLE.replace(&clean, "");
    let clean = js::trim(&clean);
    match COUNT.captures(clean) {
        Some(m) => {
            let digits = m[1].replace(',', "");
            let n: f64 = if digits.is_empty() {
                0.0
            } else {
                digits.parse().unwrap_or(0.0)
            };
            (js::trim(&m[2]).to_string(), if n == 0.0 { 1.0 } else { n })
        }
        None => (clean.to_string(), 1.0),
    }
}

fn strip_s(name: &str) -> String {
    static S: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)s$").unwrap());
    S.replace(name, "").into_owned()
}

/// GE prices for each stage's items needed, and the stage's total. Items are matched to GE names
/// exactly (or without a plural "s"); ones that don't match (gear, "food", untradeables) are left
/// out. Ok(None) when there's no guide; Err(message) when the prices can't be fetched.
pub async fn quest_item_prices(
    ctx: &StateContext,
    quest: &str,
) -> std::result::Result<Option<Value>, String> {
    let guide = quest_guide(ctx, quest, &HashSet::new()).map_err(|e| e.to_string())?;
    let Some(guide) = guide else {
        return Ok(None);
    };
    struct Parsed {
        text: String,
        name: String,
        quantity: f64,
    }
    let stages = stages_of(&Value::Object(guide.clone())).to_vec();
    let parsed: Vec<Vec<Parsed>> = stages
        .iter()
        .map(|s| {
            str_list(s.get("itemsRequired"))
                .into_iter()
                .map(|text| {
                    let (name, quantity) = parse_item(&text);
                    Parsed {
                        text,
                        name,
                        quantity,
                    }
                })
                .collect()
        })
        .collect();
    // The quest page's items to bring, by the item each links to first ("[[Dramen staff|Dramen]] or ..."), else their text.
    let brought: Vec<Parsed> = guide
        .get("questDetails")
        .and_then(|d| d.get("items"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|i| !js::truthy(i.get("obtained")))
        .map(|i| {
            let text = js::template(i.get("text"));
            let first = i
                .get("links")
                .and_then(|l| l.get(0))
                .filter(|v| !v.is_null())
                .map_or_else(|| text.clone(), |v| js::template(Some(v)));
            Parsed {
                name: parse_item(&first).0,
                quantity: parse_item(&text).1,
                text,
            }
        })
        .collect();
    let names: Vec<String> = parsed
        .iter()
        .flatten()
        .chain(brought.iter())
        .flat_map(|p| [p.name.clone(), strip_s(&p.name)])
        .collect();
    let prices = ctx
        .osrs
        .prices_by_name(&names)
        .await
        .map_err(|e| e.to_string())?;
    static COINS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^coins?$").unwrap());
    let price = |p: &Parsed| -> Option<(Value, f64)> {
        let item = |name: &str, each: f64| json!({ "text": p.text, "item": name, "quantity": js::number(p.quantity), "price": js::number(each) });
        if COINS.is_match(&p.name) {
            return Some((item("Coins", 1.0), p.quantity));
        }
        let hit = prices
            .get(&p.name.to_lowercase())
            .or_else(|| prices.get(&strip_s(&p.name).to_lowercase()))?;
        Some((
            item(&hit.name, hit.price as f64),
            hit.price as f64 * p.quantity,
        ))
    };
    let mut total = 0.0;
    let stage_views: Vec<Value> = stages
        .iter()
        .zip(&parsed)
        .map(|(s, items)| {
            let priced: Vec<(Value, f64)> = items.iter().filter_map(price).collect();
            let sum: f64 = priced.iter().map(|(_, n)| n).sum();
            total += sum;
            json!({
                "heading": s.get("heading"),
                "items": priced.into_iter().map(|(v, _)| v).collect::<Vec<_>>(),
                "total": js::number(sum),
            })
        })
        .collect();
    let items: Vec<(Value, f64)> = brought.iter().filter_map(price).collect();
    let items_total: f64 = items.iter().map(|(_, n)| n).sum();
    Ok(Some(json!({
        "stages": stage_views,
        "total": js::number(total),
        "items": items.into_iter().map(|(v, _)| v).collect::<Vec<_>>(),
        "itemsTotal": js::number(items_total),
    })))
}

/// The path of a tracking file, for tests and tools that want to read it.
pub fn tracking_path(ctx: &StateContext, username: &str) -> PathBuf {
    tracking_file(ctx, username)
}
