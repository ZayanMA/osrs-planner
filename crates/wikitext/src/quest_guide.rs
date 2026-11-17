//! A quest's quick guide as structured steps, written next to its guide.md as steps.json by every sync.
//! Built from the guide's wikitext: each heading is a stage, each top-level list item in it a step.
//! Links are kept as page titles; where those pages are on the map is looked up when the steps are read
//! (places.json), so a moved NPC needs no re-sync of every guide that mentions it.
//! Port of backend/src/wiki/questGuide.ts.

use indexmap::IndexMap;
use serde::Serialize;

use crate::js::{self, JsNumber};
use crate::re;
use crate::wikitext::{
    ChatOption, MapPoint, chat_options, convert_fragment, find_close, image_name, is_icon,
    map_points, page_title, raw_template_params, sl, split_top_level, unwrap_checklists,
};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StepImage {
    /// The wiki's file name.
    pub file: String,
    /// Relative to the quest's folder, e.g. "images/Melzar's Maze map.png".
    pub path: String,
    pub caption: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuestStep {
    /// Numbered through the whole guide from "1", so "step 7" means the same thing everywhere.
    pub id: String,
    /// Markdown, with the dialogue options left out (they're in chat).
    pub text: String,
    /// Pages the step links to, as titles, in order: its NPCs, items and places, then those of its sub-points.
    pub links: Vec<String>,
    /// Dialogue options to pick, in order.
    pub chat: Vec<ChatOption>,
    pub images: Vec<StepImage>,
    /// The step's sub-points (alternatives, how to get an item), indented two spaces per extra level.
    pub details: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuestStage {
    /// The stage's own heading, e.g. "Thalzar's map piece".
    pub heading: String,
    /// Its headings from the top, e.g. "Walkthrough > Map pieces > Thalzar's map piece".
    pub path: String,
    /// As the guide lists them under "Items required".
    #[serde(rename = "itemsRequired")]
    pub items_required: Vec<String>,
    pub recommended: Vec<String>,
    /// Pages the items lines link to.
    #[serde(rename = "itemLinks")]
    pub item_links: Vec<String>,
    /// Other text under the heading, such as warnings.
    pub notes: Vec<String>,
    pub images: Vec<StepImage>,
    /// Points the guide's own map marks for this stage.
    pub pins: Vec<MapPoint>,
    pub steps: Vec<QuestStep>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuestSteps {
    pub quest: String,
    /// The quick guide's title, e.g. "Dragon Slayer I/Quick guide".
    pub guide: String,
    pub url: String,
    pub stages: Vec<QuestStage>,
}

/// Top-level sections that aren't steps.
fn skip(heading: &str) -> bool {
    re!(r"^(details|rewards|required for completing|trivia|references|notes|gallery|music( unlocked)?|transcripts?|see also|changes)$", "i")
        .is_match(heading)
}

/// The [[links]] in raw wikitext with the text they show, as page titles: no files, categories or other wikis.
fn link_pairs(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for m in re!(r"\[\[([^[\]|]+)(?:\|([^[\]]*))?\]\]", "g").match_all(raw) {
        let target = js::trim(m.str(1));
        if re!(r"^(file|image|category|media|[a-z]{2,3}):", "i").is_match(target) {
            continue;
        }
        let title = page_title(target);
        if !title.is_empty() {
            out.push((title, js::trim(m.get(2).unwrap_or(target)).to_string()));
        }
    }
    out
}

fn links_in(raw: &str) -> Vec<String> {
    link_pairs(raw).into_iter().map(|(t, _)| t).collect()
}

/// JS's Canonicalize for a case-insensitive regex without the u flag: a char's toUpperCase when that's
/// a single UTF-16 unit, except that nothing outside ASCII maps into ASCII ("ſ" stays "ſ", not "S").
/// A char outside the BMP is two units, which toUpperCase leaves alone.
fn canonical(c: char) -> char {
    if c.len_utf16() > 1 {
        return c;
    }
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) if u.len_utf16() == 1 && !(c as u32 >= 128 && (u as u32) < 128) => u,
        _ => c,
    }
}

/// `new RegExp(`(^|[^\\w'])${escape(name)}(?![\\w'])`, "i").test(text)`, with `text` and `name` as
/// canonical chars. Matched by hand: the TS builds a regex for every name a guide links, and
/// compiling that many costs far more in Rust than the matching does. Under the i flag `[\w']` is
/// still exactly the ASCII word chars and "'": no other char canonicalizes into it.
fn mentions(text: &str, name: &str) -> bool {
    let edge =
        |c: Option<char>| c.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '\''));
    let mut from = 0;
    while let Some(i) = text[from..].find(name).map(|i| i + from) {
        if edge(text[..i].chars().next_back()) && edge(text[i + name.len()..].chars().next()) {
            return true;
        }
        from = i + text[i..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// The wiki links a page only the first time it's mentioned, so a later step that names the Guildmaster
/// again has no link. Adds the pages a step names without linking, by the text the guide's links show.
fn add_mentions(stages: &mut [QuestStage], pairs: &[(String, String)]) {
    let mut names: IndexMap<String, String> = IndexMap::new();
    for (title, shown) in pairs {
        for name in [shown, title] {
            // name.length counts UTF-16 units.
            let key = js::lower(name);
            if js::len16(name) >= 4 && !names.contains_key(&key) {
                names.insert(key, title.clone());
            }
        }
    }
    let patterns: Vec<(String, String)> = names
        .into_iter()
        .map(|(name, title)| (title, name.chars().map(canonical).collect()))
        .collect();
    for step in stages.iter_mut().flat_map(|s| s.steps.iter_mut()) {
        let mut text = step.text.clone();
        for d in &step.details {
            text.push(' ');
            text.push_str(d);
        }
        let text: String = text.chars().map(canonical).collect();
        let named: Vec<String> = patterns
            .iter()
            .filter(|(_, name)| mentions(&text, name))
            .map(|(t, _)| t.clone())
            .collect();
        let mut links = std::mem::take(&mut step.links);
        links.extend(named);
        step.links = js::unique(links);
    }
}

fn images_in(raw: &str) -> Vec<StepImage> {
    let mut out = Vec::new();
    for m in re!(r"\[\[\s*(?:file|image)\s*:", "gi").match_all(raw) {
        let Some(end) = find_close(raw, m.start(), "[[", "]]") else {
            continue;
        };
        let parts = split_top_level(sl(raw, m.start() + 2, end - 2));
        let (target, rest) = (parts[0], &parts[1..]);
        if is_icon(rest) {
            continue;
        }
        let file = page_title(&re!(r"^\s*(?:file|image)\s*:", "i").replace(target, ""));
        let option = re!(
            r"^\s*(thumb|thumbnail|frame|framed|frameless|border|left|right|center|centre|none|upright.*|\d*x?\d+px|(link|alt|class)\s*=.*)\s*$",
            "i"
        );
        let caption = convert_fragment(
            rest.iter()
                .rfind(|p| !option.is_match(p))
                .copied()
                .unwrap_or(""),
        )
        .replace('*', "");
        out.push(StepImage {
            path: format!("images/{}", image_name(&file)),
            file,
            caption,
        });
    }
    out
}

/// Each {{Chat option}} in raw wikitext, and the text without them.
fn take_chat(raw: &str) -> (String, Vec<ChatOption>) {
    let mut chat = Vec::new();
    let mut rest = String::new();
    let mut i = 0;
    // The TS searches raw.slice(i); with no anchors in the pattern, searching from i is the same.
    while let Some(m) = re!(r"\{\{\s*chat[ _]options?\s*\|", "i").exec_at(raw, i) {
        let start = m.start();
        let Some(end) = find_close(raw, start, "{{", "}}") else {
            break;
        };
        let args: Vec<String> = split_top_level(sl(raw, start + 2, end - 2))
            .into_iter()
            .skip(1)
            .map(convert_fragment)
            .collect();
        chat.extend(chat_options(&args));
        rest.push_str(&raw[i..start]);
        i = end;
    }
    rest.push_str(&raw[i..]);
    (rest, chat)
}

/// Joins the lines of templates that span several, so the rest can be read a line at a time.
fn join_template_lines(text: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    let mut next = text.find("{{");
    while let Some(start) = next {
        let Some(end) = find_close(text, start, "{{", "}}") else {
            break;
        };
        out.push_str(&text[i..start]);
        out.push_str(&re!(r"\s*\n\s*", "g").replace_all(&text[start..end], " "));
        i = end;
        next = text[i..].find("{{").map(|s| s + i);
    }
    out.push_str(&text[i..]);
    out
}

/// Takes out every {{Map}}, returning its points.
fn take_maps(text: &str) -> (String, Vec<MapPoint>) {
    let mut pins = Vec::new();
    let mut rest = String::new();
    let mut i = 0;
    while let Some(m) = re!(r"\{\{\s*map\s*[|}]", "i").exec_at(text, i) {
        let start = m.start();
        let Some(end) = find_close(text, start, "{{", "}}") else {
            break;
        };
        pins.extend(map_points(&text[start..end]));
        rest.push_str(&text[i..start]);
        i = end;
    }
    rest.push_str(&text[i..]);
    (rest, pins)
}

/// Splits at commas and semicolons outside brackets. Commas inside numbers ("2,000") stay.
/// (Walks bytes; every char it looks for, and the digits beside a comma, are ASCII.)
fn split_list(text: &str) -> Vec<String> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    let digit = |i: Option<usize>| i.and_then(|i| b.get(i)).is_some_and(u8::is_ascii_digit);
    for i in 0..b.len() {
        let c = b[i];
        if c == b'(' {
            depth += 1;
        } else if c == b')' {
            depth = depth.saturating_sub(1);
        } else if depth == 0
            && (c == b';'
                || (c == b',' && !digit(i.checked_sub(1)))
                || (c == b',' && !digit(Some(i + 1))))
        {
            out.push(&text[start..i]);
            start = i + 1;
        }
    }
    out.push(&text[start..]);
    out.into_iter()
        .map(|s| {
            let s = re!(r"^(and|or)\s+", "i").replace(js::trim(s), "");
            js::trim(&re!(r"[.:,]+$").replace(&s, "")).to_string()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// "''Silk, lobster pot, and Wizard's mind bomb''" -> ["Silk", "lobster pot", "Wizard's mind bomb"].
/// A choice stays one item ("ranged weapon and ammo OR runes for magic"), and so does a run of words
/// sharing a noun ("crush, slash and stab weapon"); otherwise a last "and" separates two items.
fn item_list(raw: &str) -> Vec<String> {
    let parts = split_list(&re!(r"\*+", "g").replace_all(&convert_fragment(raw), ""));
    let mut out = Vec::new();
    let mut i = 0;
    while i < parts.len() {
        // Single words followed by "x and y noun": one item naming a kind of thing several ways.
        let mut j = i;
        while j + 1 < parts.len() && re!(r"^[a-z]+$").is_match(&parts[j]) {
            j += 1;
        }
        if j > i && re!(r"^\w+ and \w+ \w+").is_match(&parts[j]) {
            out.push(parts[i..=j].join(", "));
            i = j + 1;
            continue;
        }
        let part = re!(r"\bOR\b", "g").replace_all(&parts[i], "or");
        match re!(r"^(.+?)\s+and\s+(.+)$").exec(&part) {
            Some(and) if !re!(r"\bor\b", "i").is_match(&part) && !part.contains('(') => {
                out.push(and.str(1).to_string());
                out.push(and.str(2).to_string());
            }
            _ => out.push(part.clone()),
        }
        i += 1;
    }
    out
}

/// "** Note:** text" -> "**Note:** text": the wiki's bold sometimes has a space inside it.
fn tidy(md: &str) -> String {
    js::trim(&re!(r"\*\*\s*([^*]+?)\s*\*\*", "g").replace_all(md, "**$1**")).to_string()
}

/// A step that only says to bring the items listed elsewhere ("Take all required items with you.").
fn filler(s: &str) -> bool {
    re!(r"^(take|bring|get|gather|grab|collect|have)\b[^.]{0,30}\b(required|needed|listed|necessary)\s+items?\b[^.]{0,30}\.?$", "i").is_match(s)
}

/// A bullet that's only an aside in brackets ("''(You can find bronze arrows south of the cave)''").
fn aside(s: &str) -> Option<js::Caps<'_>> {
    re!(r"^('{2,5})?\s*\(([\s\S]*)\)\s*('{2,5})?\.?$").exec(s)
}

/// A bullet that's a note rather than something to do: indented with ":" or starting "Note:".
fn note(s: &str) -> bool {
    re!(r"^(:+|('{2,5})?\s*(note|warning|important)\b)", "i").is_match(s)
}

fn strip_comments_and_refs(s: &str) -> String {
    let s = re!(r"<!--[\s\S]*?-->", "g").replace_all(s, "");
    let s = re!(r"<ref[^>/]*\/>", "gi").replace_all(&s, "");
    re!(r"<ref[^>]*>[\s\S]*?<\/ref>", "gi").replace_all(&s, "")
}

/// A heading line, "== x ==": [level, the text between].
fn heading(line: &str) -> Option<(usize, &str)> {
    // The regex needs a backreference (fancy-regex), and most lines can't be headings at all.
    if !line.starts_with("==") {
        return None;
    }
    re!(r"^(={2,6})\s*(.+?)\s*\1\s*$")
        .exec(line)
        .map(|h| (h.str(1).len(), h.str(2)))
}

/// Builds the structured steps from a quick guide's wikitext; a guide without list items comes back with no stages.
pub fn quest_steps(wikitext: &str, guide: &str, url: &str) -> QuestSteps {
    let text = join_template_lines(&strip_comments_and_refs(&unwrap_checklists(wikitext)));

    // Split at headings: [level, heading, body].
    let mut sections: Vec<(usize, String, String)> = Vec::new();
    let mut current = (1, String::new(), String::new());
    for line in text.split('\n') {
        match heading(line) {
            Some((level, h)) => {
                sections.push(std::mem::replace(
                    &mut current,
                    (level, convert_fragment(h).replace('*', ""), String::new()),
                ));
            }
            None => {
                current.2.push_str(line);
                current.2.push('\n');
            }
        }
    }
    sections.push(current);

    let mut stages: Vec<QuestStage> = Vec::new();
    let mut path: Vec<String> = Vec::new();
    let mut skipping = false;
    let mut n = 0;
    for (level, heading, body) in &sections {
        if *level > 1 {
            // path.length = level - 2: a deeper heading than the last pads with holes, which join() shows as "".
            path.resize(level - 2, String::new());
            path.push(heading.clone());
            if *level == 2 {
                skipping = skip(heading);
            }
        }
        if skipping {
            continue;
        }

        let (rest, pins) = take_maps(body);
        let mut stage = QuestStage {
            heading: heading.clone(),
            path: path.join(" > "),
            items_required: Vec::new(),
            recommended: Vec::new(),
            item_links: Vec::new(),
            notes: Vec::new(),
            images: Vec::new(),
            pins,
            steps: Vec::new(),
        };
        for raw in rest.split('\n') {
            let line = js::trim(raw);
            if line.is_empty() {
                continue;
            }
            if let Some(bullet) = re!(r"^([*#]+)\s*(.*)$").exec(line) {
                let depth = bullet.str(1).len();
                let body = bullet.str(2);
                if depth > 1
                    && let Some(last) = stage.steps.last_mut()
                {
                    // A sub-point: its dialogue options stay in its text, since they may be an alternative's.
                    let detail = tidy(&convert_fragment(&re!(r"^:+\s*").replace(body, "")));
                    if !detail.is_empty() {
                        last.details
                            .push(format!("{}{detail}", "  ".repeat(depth - 2)));
                    }
                    let mut links = std::mem::take(&mut last.links);
                    links.extend(links_in(body));
                    last.links = js::unique(links);
                    last.images.extend(images_in(body));
                    continue;
                }
                // Asides and notes aren't steps: they go with the step before, or the stage when there's none.
                let aside = aside(js::trim(body));
                if aside.is_some() || note(body) {
                    // An aside's own italics or bold wrap the brackets; a note keeps its bold "Note:".
                    let text = match &aside {
                        Some(a) => tidy(
                            &re!(r"^\*+|\*+$", "g").replace_all(&convert_fragment(a.str(2)), ""),
                        ),
                        None => tidy(&convert_fragment(&re!(r"^:+\s*").replace(body, ""))),
                    };
                    if text.is_empty() {
                        continue;
                    }
                    match stage.steps.last_mut() {
                        Some(last) => {
                            last.details.push(text);
                            let mut links = std::mem::take(&mut last.links);
                            links.extend(links_in(body));
                            last.links = js::unique(links);
                        }
                        None => stage.notes.push(text),
                    }
                    continue;
                }
                let (words, chat) = take_chat(body);
                let text_of = tidy(&convert_fragment(&words));
                if text_of.is_empty() && chat.is_empty() {
                    continue;
                }
                if chat.is_empty() && filler(js::trim(&re!(r"\*+", "g").replace_all(&text_of, "")))
                {
                    continue;
                }
                n += 1;
                stage.steps.push(QuestStep {
                    id: n.to_string(),
                    text: text_of,
                    links: js::unique(links_in(body)),
                    chat,
                    images: images_in(body),
                    details: Vec::new(),
                });
                continue;
            }
            // "'''Items required:''' ''...'' '''Recommended:''' ''...''"
            let labels = re!(
                r"'''\s*(items required|items needed|required items|recommended)\s*:?\s*'''\s*:?",
                "gi"
            )
            .match_all(line);
            if !labels.is_empty() {
                for (i, m) in labels.iter().enumerate() {
                    let part = sl(
                        line,
                        m.end(),
                        labels.get(i + 1).map_or(line.len(), |n| n.start()),
                    );
                    let items = item_list(part);
                    if re!(r"^recommended", "i").is_match(m.str(1)) {
                        stage.recommended.extend(items);
                    } else {
                        stage.items_required.extend(items);
                    }
                    let mut links = std::mem::take(&mut stage.item_links);
                    links.extend(links_in(part));
                    stage.item_links = js::unique(links);
                }
                continue;
            }
            stage.images.extend(images_in(line));
            let note = tidy(&convert_fragment(line));
            if !note.is_empty() {
                stage.notes.push(note);
            }
        }
        if !stage.steps.is_empty() || !stage.items_required.is_empty() || !stage.images.is_empty() {
            stages.push(stage);
        }
    }
    add_mentions(&mut stages, &link_pairs(&text));
    QuestSteps {
        quest: re!(r"\/Quick guide$").replace(guide, ""),
        guide: guide.to_string(),
        url: url.to_string(),
        stages,
    }
}

/// Every step in order.
pub fn all_steps(steps: &QuestSteps) -> Vec<&QuestStep> {
    steps.stages.iter().flat_map(|s| s.steps.iter()).collect()
}

/// Steps from a quest page's own walkthrough, for a quest with no quick guide: each paragraph becomes a step,
/// under the walkthrough's headings, without images. None when the page has no walkthrough with anything to do.
pub fn walkthrough_steps(wikitext: &str, quest: &str, url: &str) -> Option<QuestSteps> {
    let start = re!(r"^==\s*Walkthrough\s*==\s*$", "im").exec(wikitext)?;
    let after = &wikitext[start.end()..];
    let end = re!(r"^==[^=].*==\s*$", "m").exec(after);
    let body = end.map_or(after, |e| &after[..e.start()]);
    let body: Vec<String> = body
        .split('\n')
        .map(|line| {
            if re!(
                r"^\s*$|^\s*([=*#:;|!<]|\{\{|\{\||\[\[\s*(file|image)\s*:)",
                "i"
            )
            .is_match(line)
            {
                line.to_string()
            } else {
                format!("* {}", js::trim(line))
            }
        })
        .collect();
    let mut steps = quest_steps(&format!("==Walkthrough==\n{}", body.join("\n")), quest, url);
    // Only a quick guide's images are downloaded; a walkthrough's are mostly chatheads anyway.
    for stage in &mut steps.stages {
        stage.images.clear();
        for step in &mut stage.steps {
            step.images.clear();
        }
    }
    if all_steps(&steps).is_empty() {
        None
    } else {
        Some(steps)
    }
}

/// One line of a quest page's items, recommended or kills.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DetailItem {
    /// As the page lists it, e.g. "Dramen or Lunar staff".
    pub text: String,
    /// Pages it links to, in order: the item first, then alternatives and where to get it.
    pub links: Vec<String>,
    /// Picked up during the quest rather than brought ("(obtained during quest)").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obtained: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StartMap {
    pub x: JsNumber,
    pub y: JsNumber,
    pub plane: JsNumber,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuestStart {
    pub text: String,
    pub links: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map: Option<StartMap>,
}

/// What a quest page's {{Quest details}} says to bring and where to start, written next to its overview as details.json.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuestDetails {
    pub quest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<QuestStart>,
    pub items: Vec<DetailItem>,
    pub recommended: Vec<DetailItem>,
    pub kills: Vec<DetailItem>,
}

/// A list parameter's items, one per top-level bullet; deeper bullets and plain lines join the item above.
fn detail_items(raw: Option<&String>) -> Vec<DetailItem> {
    let Some(raw) = raw.filter(|r| !r.is_empty()) else {
        return Vec::new();
    };
    let cleaned = strip_comments_and_refs(raw);
    let mut raws: Vec<String> = Vec::new();
    for line in cleaned.split('\n') {
        let m = re!(r"^\s*(\*+)\s*(.*)$").exec(line);
        // Deeper bullets belong to the item above; a line without a bullet is a note of its own.
        match m {
            Some(m) if m.str(1).len() > 1 && !raws.is_empty() => {
                let last = raws.last_mut().unwrap();
                last.push(' ');
                last.push_str(js::trim(m.str(2)));
            }
            Some(m) => raws.push(m.str(2).to_string()),
            None if !js::trim(line).is_empty() => raws.push(js::trim(line).to_string()),
            None => {}
        }
    }
    raws.iter()
        .filter_map(|r| {
            // "{{SCP|Crafting|8}} [[Crafting]]" reads "8 Crafting Crafting": the skill once is enough.
            let text = re!(r"^\*+\s*")
                .replace(&convert_fragment(r), "")
                .replace('*', "");
            let text = js::collapse_spaces(&text);
            let text = js::trim(&re!(r"\b(\d+ ([A-Z][a-z]+)) \2\b", "g").replace_all(&text, "$1"))
                .to_string();
            if text.is_empty() || re!(r"^(none|n\/a|-)\.?$", "i").is_match(&text) {
                return None;
            }
            let obtained = re!(
                r"\(\s*(obtained|obtainable|given|received|provided|acquired|found)\b[^)]*\)",
                "i"
            )
            .is_match(&text)
            .then_some(true);
            Some(DetailItem {
                links: js::unique(links_in(r)),
                text,
                obtained,
            })
        })
        .collect()
}

/// Reads a quest page's {{Quest details}}: where to start and what to bring. None when it has none.
pub fn quest_details(wikitext: &str, quest: &str) -> Option<QuestDetails> {
    let d = raw_template_params(wikitext, "Quest details")?;
    let start_raw = d.get("start").filter(|s| !s.is_empty());
    let start_text = start_raw.map_or(String::new(), |s| {
        let t = convert_fragment(s).replace('*', "");
        js::trim(&js::collapse_spaces(&t)).to_string()
    });
    let map = re!(r"^\s*(\d+)\s*,\s*(\d+)(?:\s*,\s*(\d+))?")
        .exec(d.get("startmap").map_or("", String::as_str))
        .map(|m| StartMap {
            x: JsNumber(js::number(m.str(1))),
            y: JsNumber(js::number(m.str(2))),
            plane: JsNumber(m.get(3).map_or(0.0, js::number)),
        });
    Some(QuestDetails {
        quest: quest.to_string(),
        start: (!start_text.is_empty()).then(|| QuestStart {
            text: start_text,
            links: js::unique(links_in(start_raw.unwrap())),
            map,
        }),
        items: detail_items(d.get("items")),
        recommended: detail_items(d.get("recommended")),
        kills: detail_items(d.get("kills")),
    })
}
