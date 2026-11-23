//! Turns OSRS Wiki wikitext into readable markdown for the local mirror: links become
//! plain text, common templates become words ("{{SCP|Attack|40}}" -> "40 Attack"), drop
//! tables become lists and the page's infobox is pulled out as structured fields.
//!
//! Port of backend/src/wiki/wikitext.ts. The TS module keeps the options and images of the
//! conversion under way in module-level variables; here they're a [`Ctx`] passed down instead.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use indexmap::IndexMap;
use serde::Serialize;

use crate::js::{self, JsNumber, JsObject, Re};
use crate::re;

struct Template {
    name: String,
    /// Positional params, already converted.
    args: Vec<String>,
    /// Named params, already converted.
    params: JsObject<String>,
}

/// How a line holding the wiki's {{Obsolete}} notice starts; sections.rs finds the parts of a page it covers by it.
pub const OUT_OF_DATE: &str = "Out of date:";

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct ConvertOptions {
    /// Keep links as markdown links to the page they point to, "[the Guildmaster](<Guildmaster>)", rather than plain text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub links: Option<bool>,
    /// Keep [[File:]] images as markdown images under images/, for the sync to download.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub images: Option<bool>,
}

/// The state of one conversion: its options and the images seen so far, by the file name they're saved under.
#[derive(Default)]
pub(crate) struct Ctx {
    links: bool,
    images: bool,
    seen_images: IndexMap<String, ImageRef>,
}

/// Stand-ins for the "<" and ">" around link destinations ("[Duke Horacio](<Duke Horacio>)", which
/// markdown needs for spaces), so the HTML tag stripping doesn't take them for tags.
const LT: char = '\u{1}';
const GT: char = '\u{2}';

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ImageRef {
    /// The wiki's file name, without "File:".
    pub file: String,
    /// What the image is saved as in the quest's images folder.
    pub name: String,
    pub caption: String,
}

/// `s.slice(a, b)` on byte offsets: an empty string when they cross, as JS gives.
pub(crate) fn sl(s: &str, a: usize, b: usize) -> &str {
    if a >= b { "" } else { &s[a..b.min(s.len())] }
}

/// A link target as the wiki's page title: "Magic_door_(Thalzar's_room)" -> "Magic door (Thalzar's room)", "silk" -> "Silk".
pub fn page_title(target: &str) -> String {
    // Called for every link, so the TS's regexes are done by hand here.
    let t = target.replace('_', " ");
    // .replace(/#.*$/, ""): from the first "#" with no line terminator after it ("." doesn't match one).
    let cut = t
        .match_indices('#')
        .map(|(i, _)| i)
        .find(|&i| !t[i..].contains(['\n', '\r', '\u{2028}', '\u{2029}']));
    let t = js::collapse_spaces(cut.map_or(&t[..], |i| &t[..i]));
    js::upper_first(js::trim(t.strip_prefix(':').unwrap_or(&t)))
}

/// A wiki file name as a file name that's safe on Windows.
pub fn image_name(file: &str) -> String {
    file.chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '-'
            } else {
                c
            }
        })
        .collect()
}

/// A [[File:...]] used as an inline icon (a bare badge, an item sprite linking somewhere, anything 50px or
/// smaller), not an image worth keeping. Maps and diagrams come with a size, a frame or a caption.
pub fn is_icon<S: AsRef<str>>(parts: &[S]) -> bool {
    !parts.iter().any(|p| !js::trim(p.as_ref()).is_empty())
        || parts.iter().any(|p| {
            let p = p.as_ref();
            re!(r"^\s*link\s*=", "i").is_match(p)
                || (re!(r"^\s*(\d+)(x\d+)?px\s*$", "i").is_match(p)
                    && js::number(re!(r"\d+").exec(p).unwrap().m0()) <= 50.0)
        })
}

/// The caption of a [[File:...]] link: its last part that isn't a layout option.
fn image_caption(ctx: &mut Ctx, parts: &[&str]) -> String {
    let option = re!(
        r"^\s*(thumb|thumbnail|frame|framed|frameless|border|left|right|center|centre|none|upright.*|baseline|middle|sub|super|top|text-top|bottom|text-bottom|\d*x?\d+px|(link|alt|class|page|lang)\s*=.*)\s*$",
        "i"
    );
    let caption = parts
        .iter()
        .rfind(|p| !option.is_match(p))
        .copied()
        .unwrap_or("");
    let caption = replace_links(ctx, caption);
    js::trim(&re!(r"'{2,}", "g").replace_all(&caption, "")).to_string()
}

/// Index just past the "}}" / "]]" that closes the opener at `start`, or None.
/// (The pairs are ASCII, so walking bytes finds the same pairs JS finds walking UTF-16 units.)
pub fn find_close(text: &str, start: usize, open: &str, close: &str) -> Option<usize> {
    let b = text.as_bytes();
    let (open, close) = (open.as_bytes(), close.as_bytes());
    let mut depth = 0i64;
    let mut i = start;
    while i + 1 < b.len() {
        let pair = &b[i..i + 2];
        if pair == open {
            depth += 1;
            i += 1;
        } else if pair == close {
            depth -= 1;
            i += 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}

/// Splits on "|" that isn't inside a nested template or link.
pub fn split_top_level(text: &str) -> Vec<&str> {
    let b = text.as_bytes();
    let mut parts = Vec::new();
    let mut depth = 0i64;
    let mut last = 0;
    let mut i = 0;
    while i < b.len() {
        let pair = b.get(i..i + 2);
        if pair == Some(b"{{") || pair == Some(b"[[") {
            depth += 1;
            i += 1;
        } else if pair == Some(b"}}") || pair == Some(b"]]") {
            depth -= 1;
            i += 1;
        } else if b[i] == b'|' && depth == 0 {
            parts.push(&text[last..i]);
            last = i + 1;
        }
        i += 1;
    }
    parts.push(&text[last..]);
    parts
}

thread_local! {
    /// rawTemplateParams builds its regex from the template name; facts.rs calls it on every line.
    static TEMPLATE_RES: RefCell<HashMap<String, Option<Rc<Re>>>> = RefCell::new(HashMap::new());
}

/// The named params of the first {{name ...}} template in raw wikitext, unconverted; None if there's none.
pub fn raw_template_params(text: &str, name: &str) -> Option<JsObject<String>> {
    // The name goes into the regex unescaped, as in the TS. A name that isn't a valid regex would
    // make the TS throw; here it finds nothing.
    let re = TEMPLATE_RES.with(|cache| {
        cache
            .borrow_mut()
            .entry(name.to_string())
            .or_insert_with(|| {
                Re::new(
                    &format!(r"\{{\{{\s*{}\s*[|}}]", name.replace(' ', "[ _]")),
                    "i",
                )
                .ok()
                .map(Rc::new)
            })
            .clone()
    })?;
    let m = re.exec(text)?;
    let start = m.start();
    let end = find_close(text, start, "{{", "}}")?;
    let mut params = JsObject::new();
    for part in split_top_level(sl(text, start + 2, end - 2))
        .into_iter()
        .skip(1)
    {
        if let Some(eq) = part.find('=')
            && eq > 0
            && !part[..eq].contains(['{', '['])
        {
            params.set(
                js::lower(js::trim(&part[..eq])),
                js::trim(&part[eq + 1..]).to_string(),
            );
        }
    }
    Some(params)
}

/// A point on the game map: x and y in game tiles, plane is the floor (0 for the ground).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MapPoint {
    pub x: JsNumber,
    pub y: JsNumber,
    pub plane: JsNumber,
    /// Set when the point is on a separate map (a dungeon or instance, see RuneScape:Map/mapIDs) rather than the surface.
    #[serde(rename = "mapId", skip_serializing_if = "Option::is_none")]
    pub map_id: Option<JsNumber>,
    /// A pin's label, e.g. "Chicken coop".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desc: Option<String>,
}

/// `Number(x)` of an optional string: undefined is NaN.
fn number_opt(s: Option<&String>) -> f64 {
    s.map_or(f64::NAN, |s| js::number(s))
}

/// A JS string's truthiness.
fn truthy(s: Option<&String>) -> bool {
    s.is_some_and(|s| !s.is_empty())
}

/// The points of every {{Map}} in raw wikitext: "{{Map|name=Oziach|3070,3517|mtype=pin}}",
/// "{{Map|x=3166|y=3288|plane=1}}" or pins written "x:3181,y:3288,desc:Chicken coop".
pub fn map_points(raw: &str) -> Vec<MapPoint> {
    let mut points = Vec::new();
    for m in re!(r"\{\{\s*map\s*[|}]", "gi").match_all(raw) {
        let Some(end) = find_close(raw, m.start(), "{{", "}}") else {
            continue;
        };
        let parts: Vec<&str> = split_top_level(sl(raw, m.start() + 2, end - 2))
            .into_iter()
            .skip(1)
            .map(js::trim)
            .collect();
        let mut named: JsObject<String> = JsObject::new();
        let mut positional = Vec::new();
        for p in parts {
            match re!(r"^([\w ]+?)\s*=\s*([\s\S]*)$").exec(p) {
                Some(eq) => named.set(js::lower(eq.str(1)), js::trim(eq.str(2)).to_string()),
                None => positional.push(p),
            }
        }
        // Number(named.plane) || 0: NaN and -0 are falsy too.
        let plane = {
            let v = number_opt(named.get("plane"));
            if v.is_nan() || v == 0.0 { 0.0 } else { v }
        };
        let id = number_opt(named.get("mapid"));
        // 0 is the surface and -1 lets the map pick; any other id is a map of its own.
        let map_id = (js::is_integer(id) && id > 0.0).then_some(JsNumber(id));
        let mut point = |x: f64, y: f64, p: f64, desc: Option<&String>| {
            if x.is_finite() && y.is_finite() {
                points.push(MapPoint {
                    x: JsNumber(x),
                    y: JsNumber(y),
                    plane: JsNumber(p),
                    map_id,
                    desc: desc.filter(|d| !d.is_empty()).cloned(),
                });
            }
        };
        let mut added = false;
        for p in positional {
            if let Some(xy) = re!(r"^(-?\d+)\s*,\s*(-?\d+)(?:\s*,\s*(\d+))?$").exec(p) {
                let plane = xy
                    .get(3)
                    .filter(|s| !s.is_empty())
                    .map_or(plane, js::number);
                let (x, y) = (js::number(xy.str(1)), js::number(xy.str(2)));
                added |= x.is_finite() && y.is_finite();
                point(x, y, plane, None);
                continue;
            }
            // Pins: comma separated key:value pairs.
            let mut pin: JsObject<String> = JsObject::new();
            for kv in p.split(',') {
                let kv: Vec<&str> = kv.split(':').map(js::trim).collect();
                if kv.len() >= 2 {
                    pin.set(js::lower(kv[0]), kv[1..].join(":"));
                }
            }
            if truthy(pin.get("x")) && truthy(pin.get("y")) {
                let plane = if truthy(pin.get("plane")) {
                    number_opt(pin.get("plane"))
                } else {
                    plane
                };
                let (x, y) = (number_opt(pin.get("x")), number_opt(pin.get("y")));
                added |= x.is_finite() && y.is_finite();
                point(x, y, plane, pin.get("desc"));
            }
        }
        // x= and y= only centre the map when it has points of its own; otherwise they're the point.
        if !added && truthy(named.get("x")) && truthy(named.get("y")) {
            point(
                number_opt(named.get("x")),
                number_opt(named.get("y")),
                plane,
                None,
            );
        }
    }
    points
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Place {
    pub x: JsNumber,
    pub y: JsNumber,
    pub plane: JsNumber,
    #[serde(rename = "mapId", skip_serializing_if = "Option::is_none")]
    pub map_id: Option<JsNumber>,
    /// Which version of a multi-version page the point is for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// The map points in the page's first infobox ("map", or "map1", "map2"... with a version each), the first point of each.
fn infobox_places(ctx: &mut Ctx, text: &str) -> Vec<Place> {
    let Some(m) = re!(r"\{\{\s*(infobox[ _][^|}\n]*?)\s*[|}]", "i").exec(text) else {
        return Vec::new();
    };
    let name = re!(r"[ _]+", "g").replace_all(m.str(1), " ");
    let params = raw_template_params(&text[m.start()..], js::trim(&name)).unwrap_or_default();
    let mut places = Vec::new();
    for (k, v) in params.entries() {
        let Some(n) = re!(r"^map(\d*)$").exec(k) else {
            continue;
        };
        let Some(first) = map_points(v).into_iter().next() else {
            continue;
        };
        let version = if n.str(1).is_empty() {
            None
        } else {
            params.get(&format!("version{}", n.str(1)))
        };
        places.push(Place {
            x: first.x,
            y: first.y,
            plane: first.plane,
            map_id: first.map_id,
            version: version
                .filter(|v| !v.is_empty())
                .map(|v| js::trim(&inline(ctx, v)).to_string()),
        });
    }
    places
}

pub fn point_text(x: JsNumber, y: JsNumber, plane: JsNumber, map_id: Option<JsNumber>) -> String {
    let n = |v: JsNumber| js::number_to_string(v.0);
    let map = map_id
        .filter(|m| m.0 != 0.0 && !m.0.is_nan())
        .map(|m| format!(" (map {})", n(m)))
        .unwrap_or_default();
    format!("{},{},{}{map}", n(x), n(y), n(plane))
}

/// One {{Chat option}}: what to press and what the option says.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ChatOption {
    /// The number (or letter) of the option, "✓" to accept a quest or "~" for any option.
    pub key: String,
    pub text: String,
}

/// {{Chat option|2Can I have a quest?|accept|~}} args -> the options in order, as the wiki's module reads them.
pub fn chat_options<S: AsRef<str>>(args: &[S]) -> Vec<ChatOption> {
    args.iter()
        .map(|a| js::trim(a.as_ref()))
        .filter(|a| !a.is_empty())
        .map(|a| {
            if re!(r"^accept$", "i").is_match(a) {
                return ChatOption {
                    key: "✓".into(),
                    text: "Accept the quest".into(),
                };
            }
            if re!(r"^(any|~)$", "i").is_match(a) {
                return ChatOption {
                    key: "~".into(),
                    text: "Any option".into(),
                };
            }
            match re!(r"^[?A-Za-z0-9#]").exec(a) {
                // The key is one ASCII char, so slice(1) is one byte.
                Some(k) => ChatOption {
                    key: k.m0().to_string(),
                    text: js::trim(&a[1..]).to_string(),
                },
                None => ChatOption {
                    key: String::new(),
                    text: a.to_string(),
                },
            }
        })
        .collect()
}

/// How a step's dialogue options read in markdown: (options: 2 → "Can I have a quest?", 1 → "Yes"), or just the key when the wiki gives only that.
pub fn chat_text(opts: &[ChatOption]) -> String {
    if opts.is_empty() {
        return String::new();
    }
    let shown: Vec<String> = opts
        .iter()
        .map(|o| {
            if o.key == "✓" || o.key == "~" {
                format!("{} ({})", o.key, js::lower(&o.text))
            } else if o.text.is_empty() {
                o.key.clone()
            } else if !o.key.is_empty() {
                format!("{} → \"{}\"", o.key, o.text)
            } else {
                format!("\"{}\"", o.text)
            }
        })
        .collect();
    format!("(options: {})", shown.join(", "))
}

fn ordinal(n: f64) -> String {
    let tens = n % 100.0;
    let suffix = if (11.0..=13.0).contains(&tens) {
        "th"
    } else {
        // ["th", "st", "nd", "rd"][n % 10] ?? "th"
        match n % 10.0 {
            1.0 => "st",
            2.0 => "nd",
            3.0 => "rd",
            _ => "th",
        }
    };
    format!("{}{suffix}", js::number_to_string(n))
}

/// {{FloorNumber|uk=1}} -> "1st floor (UK) / 2nd floor (US)": the wiki numbers floors the British way.
fn floor_text(uk: f64, caps: bool) -> String {
    if uk < 0.0 {
        return if caps { "Basement" } else { "basement" }.into();
    }
    let gb = if uk == 0.0 {
        format!("{} floor", if caps { "Ground" } else { "ground" })
    } else {
        format!("{} floor", ordinal(uk))
    };
    format!("{gb} (UK) / {} floor (US)", ordinal(uk + 1.0))
}

fn parse_template(ctx: &mut Ctx, inner: &str) -> Template {
    let parts = split_top_level(inner);
    let name = js::lower(&js::trim(parts[0]).replace('_', " "));
    let mut t = Template {
        name,
        args: Vec::new(),
        params: JsObject::new(),
    };
    for part in &parts[1..] {
        let eq = part.find('=');
        // "=" inside a nested template or link isn't a param name separator.
        let before = eq.map_or("", |e| &part[..e]);
        match eq {
            Some(e) if !before.contains(['{', '[']) => {
                let v = js::trim(&inline(ctx, &part[e + 1..])).to_string();
                t.params.set(js::lower(js::trim(before)), v);
            }
            _ => {
                let v = js::trim(&inline(ctx, part)).to_string();
                t.args.push(v);
            }
        }
    }
    t
}

const DROP: &[&str] = &[
    "dropstablehead",
    "dropstablebottom",
    "dropstableheadalt",
    "refn",
    "efn",
    "citation",
    "external",
    "has quick guide",
    "questreqstart",
    "clear",
    "reflist",
    "notelist",
    "otheruses",
    "redirect",
    "about",
    "fact",
    "cn",
    "citation needed",
    "stub",
    "incomplete",
    "update",
    "relativelocation",
    "map",
    "listen",
    "sic",
    "anchor",
    "!",
    "=",
    "-",
    "toc",
    "dpl",
    "has calculator",
    "has strategy guide",
    "flipped",
    "hasdisambig",
    "combatstyles",
    "instance",
    "average drop value",
    "droplogproject",
    "hasstrategy",
    "loctablehead",
    "loctablebottom",
    "namedref",
    "subject changes header",
    "subject changes footer",
    "hastask",
    "slayerdropvaluetable",
    "dangerous",
    "emoteclueheader",
    // These list the page's own sources or uses with a live query; offline they only repeat its name.
    "drop sources",
    "used in recommended equipment",
];

/// Shared drop tables a monster rolls on, by template name.
fn drop_table(name: &str) -> Option<&'static str> {
    Some(match name {
        "raredroptable" => "Rare drop table",
        "gemdroptable" => "Gem drop table",
        "herbdroplines" => "Herb drop table",
        "usefulherbdroplines" => "Useful herb drop table",
        "allotmentseeddroplines" => "Allotment seed drop table",
        "rareseeddroplines" => "Rare seed drop table",
        "treeherbseeddroplines" => "Tree-herb seed drop table",
        "uncommonseeddroplines" => "Uncommon seed drop table",
        _ => return None,
    })
}

/// Removes Gallery sections (images and their dates) and headings with nothing under them
/// before the next heading of the same or a higher level (Notes, References...).
fn drop_empty_headings(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let level = |line: &str| re!(r"^(#{1,6}) ").exec(line).map_or(0, |m| m.str(1).len());
    let levels: Vec<usize> = lines.iter().map(|l| level(l)).collect();
    let mut keep = vec![true; lines.len()];
    for i in 0..lines.len() {
        let depth = levels[i];
        if depth == 0 || !re!(r"^#+ Gallery\b").is_match(lines[i]) {
            continue;
        }
        keep[i] = false;
        let mut j = i + 1;
        while j < lines.len() && !(levels[j] != 0 && levels[j] <= depth) {
            keep[j] = false;
            j += 1;
        }
    }
    // Walk backwards so a heading whose only children were empty headings goes too.
    for i in (0..lines.len()).rev() {
        let depth = levels[i];
        if depth == 0 {
            continue;
        }
        let mut j = i + 1;
        while j < lines.len() && (!keep[j] || js::trim(lines[j]).is_empty()) {
            j += 1;
        }
        if j == lines.len() || (levels[j] != 0 && levels[j] <= depth) {
            keep[i] = false;
        }
    }
    let kept: Vec<&str> = lines
        .iter()
        .zip(&keep)
        .filter(|(_, k)| **k)
        .map(|(l, _)| *l)
        .collect();
    js::trim(&re!(r"\n{3,}", "g").replace_all(&kept.join("\n"), "\n\n")).to_string()
}

fn param<'a>(params: &'a JsObject<String>, k: &str) -> Option<&'a str> {
    params.get(k).map(String::as_str)
}

/// `a || b`: the first non-empty one.
fn or<'a>(a: Option<&'a str>, b: &'a str) -> &'a str {
    a.filter(|s| !s.is_empty()).unwrap_or(b)
}

/// Renders one template as text. Infoboxes are handled separately and render as nothing here.
fn render_template(ctx: &mut Ctx, t: &Template) -> String {
    let (name, args, params) = (t.name.as_str(), &t.args, &t.params);
    let a0 = args.first().map_or("", String::as_str);
    if name.starts_with('#') || name.starts_with("cite") || DROP.contains(&name) {
        return String::new();
    }
    // The first infobox becomes the page's fields; later ones (e.g. item combat bonuses) stay as text.
    if name.starts_with("infobox") {
        return render_fields(params, &[]);
    }
    if name.starts_with("navbox") || name.ends_with(" navbox") || name.ends_with(" nav") {
        return String::new();
    }
    if name.ends_with("droptableinfo") {
        return String::new();
    }
    // (In the TS, DROP_TABLES[name] is a plain object lookup, so a template named after an
    // Object.prototype member such as "constructor" would also land here; no template is.)
    if drop_table(name).is_some() || re!(r"drop ?(table|lines)$").is_match(name) {
        let shown = drop_table(name).unwrap_or(name);
        return format!(
            "- {shown}{}",
            if a0.is_empty() {
                String::new()
            } else {
                format!(" ({a0})")
            }
        );
    }

    match name {
        "scp" | "skill clickpic" => {
            let level = args
                .get(1)
                .map(String::as_str)
                .or(param(params, "level"))
                .unwrap_or("");
            if re!(r"^quests?$", "i").is_match(a0) {
                return level.to_string();
            }
            return if level.is_empty() {
                a0.to_string()
            } else {
                format!("{level} {a0}")
            };
        }
        "plink" | "plinkp" | "plinkt" | "plinkcontents" => {
            return or(param(params, "txt"), or(param(params, "text"), a0)).to_string();
        }
        "coins" => return format!("{a0} coins"),
        "kg" => return format!("{a0} kg"),
        "nowrap" | "nobr" | "tooltip" | "hover" => return a0.to_string(),
        "boostable" => {
            return if re!(r"^y", "i").is_match(a0) {
                " (boostable)"
            } else if re!(r"^n", "i").is_match(a0) {
                " (not boostable)"
            } else {
                ""
            }
            .into();
        }
        "main" => return format!("(Main article: {})", args.join(", ")),
        "see also" => return format!("(See also: {})", args.join(", ")),
        "members" => {
            return if re!(r"^y", "i").is_match(a0) {
                "(members)".into()
            } else {
                String::new()
            };
        }
        "dropsline" => {
            let qty = param(params, "quantity")
                .filter(|s| !s.is_empty())
                .map(|q| format!(" × {q}"))
                .unwrap_or_default();
            let rarity = match param(params, "rarity").filter(|s| !s.is_empty()) {
                Some(r) => {
                    let notes = param(params, "raritynotes")
                        .filter(|s| !s.is_empty())
                        .map(|n| format!(", {n}"))
                        .unwrap_or_default();
                    format!(" ({r}{notes})")
                }
                None => String::new(),
            };
            // Each DropsLine sits on its own source line already, so no newline of its own.
            return format!("- {}{qty}{rarity}", param(params, "name").unwrap_or(a0));
        }
        "mmgsection" => return a0.to_string(), // The guide's name; its other params only say which monster.
        "obsolete" => {
            // The notice the wiki puts on a page or section an update has made unreliable; on its own line, so it reads as one.
            let update = param(params, "update")
                .filter(|s| !s.is_empty())
                .map(|u| format!(" ({})", re!(r"^Update:", "i").replace(u, "")))
                .unwrap_or_default();
            let reason = if a0.is_empty() {
                String::new()
            } else {
                format!(" Reason: {a0}")
            };
            return format!(
                "\n{OUT_OF_DATE} the wiki warns this may no longer be accurate after an update{update}.{reason}\n"
            );
        }
        "dropslineclue" => {
            let rarity = param(params, "rarity")
                .filter(|s| !s.is_empty())
                .map(|r| format!(" ({r})"))
                .unwrap_or_default();
            return format!(
                "- Clue scroll ({}){rarity}",
                param(params, "type").unwrap_or(a0)
            );
        }
        "subject changes" => {
            let update = param(params, "update")
                .filter(|s| !s.is_empty())
                .map(|u| format!(" ({u})"))
                .unwrap_or_default();
            // Template params skip the block-level pass, so list markers inside them are still wikitext.
            // A one-line change written as a list item would otherwise read "date: - change".
            let change = param(params, "change").unwrap_or("");
            let change = re!(r"^\*+\s*(?![^]*\n\*)").replace(change, "");
            let change = re!(r"^\*+\s*", "gm").replace_all(&change, "- ");
            let change = change.replace('\n', "\n  ");
            let date = param(params, "date");
            let when = if date.is_some_and(|d| !d.is_empty()) || !update.is_empty() {
                js::trim_start(&format!("{}{update}: ", date.unwrap_or(""))).to_string()
            } else {
                String::new()
            };
            return format!("- {when}{change}");
        }
        "locline" => {
            let levels = param(params, "levels")
                .filter(|s| !s.is_empty())
                .map(|l| format!(" (level {l})"))
                .unwrap_or_default();
            return format!(
                "- {}{levels}",
                or(param(params, "location"), or(param(params, "name"), a0))
            );
        }
        "emoteclue" => {
            // An emote clue step an item is worn for; its cost params are GE prices, which aren't worth keeping.
            // A bare {{EmoteClue}} on an item page looks its steps up live, so there's nothing to keep.
            let Some(emote) = param(params, "emote").filter(|s| !s.is_empty()) else {
                return String::new();
            };
            let items: Vec<&str> = params
                .entries()
                .into_iter()
                .filter(|(k, v)| re!(r"^item\d+$").is_match(k) && !v.is_empty())
                .map(|(_, v)| v.as_str())
                .collect();
            let tier = match param(params, "tier").filter(|s| !s.is_empty()) {
                Some(t) => format!("{} emote clue", js::upper_first(t)),
                None => "Emote clue".into(),
            };
            let location = param(params, "location")
                .filter(|s| !s.is_empty())
                .map(|l| format!(" at {l}"))
                .unwrap_or_default();
            let wearing = if items.is_empty() {
                String::new()
            } else {
                format!(", wearing {}", items.join(", "))
            };
            return format!("- {tier}: {emote}{location}{wearing}");
        }
        "brimstone rarity" => {
            // The wiki works the key's rate out from the monster's combat level.
            let level = js::number(&a0.replace(',', ""));
            if level == 0.0 || level.is_nan() {
                return a0.to_string();
            }
            let denom = if level < 100.0 {
                0.2 * (level - 100.0) * (level - 100.0) + 100.0
            } else {
                f64::max(50.0, -0.2 * level + 120.0)
            };
            return format!("1/{}", js::number_to_string(js::math_round(denom)));
        }
        "colour" | "color" => return args.get(1).map_or(a0, String::as_str).to_string(),
        // {{Fairycode|CIS}} shows the code's letters as fairy ring icons on the wiki; text reads as its code.
        "fairycode" => {
            return if a0.is_empty() {
                String::new()
            } else {
                format!("(fairy ring {})", a0.to_uppercase())
            };
        }
        "chat option" | "chat options" => return chat_text(&chat_options(args)),
        "floornumber" | "floor" => {
            let raw = param(params, "uk").unwrap_or(a0);
            let uk = js::number(raw);
            return if !raw.is_empty() && js::is_integer(uk) {
                floor_text(
                    uk,
                    re!(r"^y", "i").is_match(param(params, "caps").unwrap_or("")),
                )
            } else {
                String::new()
            };
        }
        // A quick guide's details are the quest page's, which sits next to it as overview.md.
        "quest details page" => {
            let page = if ctx.links {
                format!("[{a0}](overview.md)")
            } else {
                a0.to_string()
            };
            return format!(
                "See the quest's own page, {page}, for its requirements, items needed and other details."
            );
        }
        "quest rewards page" => {
            let page = if ctx.links {
                format!("[{a0}](overview.md)")
            } else {
                a0.to_string()
            };
            return format!("See the quest's own page, {page}, for its rewards.");
        }
        // The optimal quest guide's total experience in each skill after a quest.
        "optimal quest" => {
            return params
                .entries()
                .into_iter()
                .map(|(skill, xp)| format!("{} {xp} xp", js::upper_first(skill)))
                .collect::<Vec<_>>()
                .join(", ");
        }
        "recommended equipment" | "quest details" | "mmgtable" | "diary tasks" => {
            return render_fields(params, args);
        }
        _ => {}
    }

    // Unknown templates: big ones (lots of named fields) keep their fields, short ones keep their text.
    let named = params
        .entries()
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .count();
    if named >= 2 {
        return render_fields(params, args);
    }
    args.iter()
        .filter(|a| !a.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// `k.charAt(0).toUpperCase() + k.slice(1).replace(/_/g, " ")`: a leading "_" stays.
fn field_label(k: &str) -> String {
    let mut chars = k.chars();
    match chars.next() {
        Some(c) if c.len_utf16() == 1 => {
            format!("{}{}", c.to_uppercase(), chars.as_str().replace('_', " "))
        }
        Some(c) => format!("{c}{}", chars.as_str().replace('_', " ")),
        None => String::new(),
    }
}

fn render_fields(params: &JsObject<String>, args: &[String]) -> String {
    let mut out = String::new();
    for (k, v) in params.entries() {
        if v.is_empty() || re!(r"^(image|map|.*map|.*image)\d*$").is_match(k) {
            continue;
        }
        let label = field_label(k);
        if v.contains('\n') {
            out.push_str(&format!("\n{label}:\n{v}"));
        } else {
            out.push_str(&format!("\n{label}: {v}"));
        }
    }
    for v in args.iter().filter(|a| !a.is_empty()) {
        out.push('\n');
        out.push_str(v);
    }
    out.push('\n');
    out
}

fn replace_templates(
    ctx: &mut Ctx,
    text: &str,
    render: &mut dyn FnMut(&mut Ctx, Template) -> String,
) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < text.len() {
        let Some(start) = text[i..].find("{{").map(|s| s + i) else {
            break;
        };
        // "{{{param}}}" is template-parameter syntax; skip past it.
        let Some(end) = find_close(text, start, "{{", "}}") else {
            break;
        };
        out.push_str(&text[i..start]);
        let t = parse_template(ctx, sl(text, start + 2, end - 2));
        out.push_str(&render(ctx, t));
        i = end;
    }
    out.push_str(&text[i.min(text.len())..]);
    out
}

fn replace_links(ctx: &mut Ctx, text: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < text.len() {
        let Some(start) = text[i..].find("[[").map(|s| s + i) else {
            break;
        };
        let Some(end) = find_close(text, start, "[[", "]]") else {
            break;
        };
        let inner = sl(text, start + 2, end - 2);
        let parts = split_top_level(inner);
        let target = js::trim(parts[0]);
        let mut shown = String::new();
        let file = re!(r"^(?:file|image):\s*(.+)$", "i").exec(target);
        if let Some(file) = file
            .as_ref()
            .filter(|_| ctx.images && !is_icon(&parts[1..]))
        {
            let title = page_title(file.str(1));
            let caption = image_caption(ctx, &parts[1..]);
            let r = ImageRef {
                name: image_name(&title),
                file: title,
                caption,
            };
            shown = format!(
                "![{}]({LT}images/{}{GT})",
                r.caption.replace(['[', ']'], ""),
                r.name
            );
            ctx.seen_images.insert(r.name.clone(), r);
        } else if !re!(r"^(file|image|category|media|[a-z]{2,3}):", "i").is_match(target) {
            let raw = if parts.len() > 1 {
                parts[parts.len() - 1].to_string()
            } else {
                let t = re!(r"^:").replace(target, "");
                t.rsplit('#').next().unwrap_or("").to_string()
            };
            shown = replace_links(ctx, &raw);
            let title = page_title(target);
            if ctx.links && !title.is_empty() && !js::trim(&shown).is_empty() {
                shown = format!("[{shown}]({LT}{title}{GT})");
            }
        }
        // Trailing letters stick to the link in wikitext: [[plank]]s -> planks.
        out.push_str(&text[i..start]);
        out.push_str(&shown);
        i = end;
    }
    out.push_str(&text[i.min(text.len())..]);
    out
}

/// Converts a fragment (template param, cell, line) without block-level handling.
fn inline(ctx: &mut Ctx, text: &str) -> String {
    let t = replace_templates(ctx, text, &mut |ctx, t| render_template(ctx, &t));
    let t = replace_links(ctx, &t);
    let t = re!(r"\[(https?:\/\/[^\s\]]+)\s+([^\]]+)\]", "g").replace_all(&t, "$2");
    let t = re!(r"\[(https?:\/\/[^\s\]]+)\]", "g").replace_all(&t, "$1");
    let t = re!(r"'''''(.+?)'''''", "g").replace_all(&t, "***$1***");
    let t = re!(r"'''(.+?)'''", "g").replace_all(&t, "**$1**");
    let t = re!(r"''(.+?)''", "g").replace_all(&t, "*$1*");
    // Some quick guides name a fairy ring as plain "fairy code CIS" (or "fairy code: CIS") rather than
    // the {{Fairycode}} template; keep it short and consistent as "(fairy ring CIS)". Codes only use
    // A-D, I-L, P-S in that order, and \b keeps a word that merely starts like one ("also") out. A code
    // already bracketed keeps just those brackets; one at the end of a bracketed phrase gets none of its own.
    re!(
        r"(\(\s*)?\bfairy\s+code\s*:?\s*([a-d][i-l][p-s])\b(\s*\))?",
        "gi"
    )
    .replace_all_fn(&t, |m| {
        let ring = format!("fairy ring {}", m.str(2).to_uppercase());
        match (m.get(1), m.get(3)) {
            (Some(_), close) => format!("({ring}{}", close.unwrap_or("")),
            (None, Some(close)) => format!("{ring}{close}"),
            (None, None) => format!("({ring})"),
        }
    })
}

/// A table cell's line breaks as text, so each row stays on one markdown line: "Quick<br>Guide" ->
/// "Quick Guide" in headers, "Hard diary:<br>53,000" -> "Hard diary: 53,000" and other breaks -> "; ".
fn one_line(cell: &str, header: bool) -> String {
    let t = re!(r"\s*<br\s*\/?>\s*", "gi").replace_all_fn(cell, |m| {
        if header || re!(r"[:;,]$").is_match(js::trim_end(&cell[..m.start()])) {
            " ".into()
        } else {
            "; ".into()
        }
    });
    js::trim(&re!(r"\s*\n\s*", "g").replace_all(&t, " ")).to_string()
}

fn convert_tables(ctx: &mut Ctx, text: &str) -> String {
    re!(r"^\{\|[\s\S]*?^\|\}", "gm").replace_all_fn(text, |m| {
        let table = m.m0();
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut row: Vec<String> = Vec::new();
        let mut caption = String::new();
        let lines: Vec<&str> = table.split('\n').collect();
        let inner = if lines.len() >= 2 {
            &lines[1..lines.len() - 1]
        } else {
            &[][..]
        };
        for raw in inner {
            let line = js::trim(raw);
            if line.starts_with("|-") {
                if !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                }
                row = Vec::new();
            } else if let Some(c) = line.strip_prefix("|+") {
                caption = js::trim(c).to_string();
            } else if line.starts_with('!') || line.starts_with('|') {
                let header = line.starts_with('!');
                let cells = if header {
                    re!(r"!!|\|\|", "g").split(&line[1..])
                } else {
                    re!(r"\|\|", "g").split(&line[1..])
                };
                for cell in cells {
                    // "style=... | content": the part after the first top-level pipe is the content.
                    let parts = split_top_level(cell);
                    let content = if parts.len() > 1
                        && parts[0].contains('=')
                        && !parts[0].contains(['[', '{'])
                    {
                        parts[1..].join("|")
                    } else {
                        cell.to_string()
                    };
                    row.push(one_line(&content, header));
                }
            } else if let Some(last) = row.last_mut() {
                *last = one_line(&format!("{last} {line}"), false);
            }
        }
        if !row.is_empty() {
            rows.push(row);
        }
        // Drop columns with nothing in any row once converted, such as images. Only when every row lines up
        // with the header, since a short row's cells can't be matched to their columns.
        let kept: Vec<&Vec<String>> = rows
            .iter()
            .filter(|r| r.iter().any(|c| !c.is_empty()))
            .collect();
        // Converting a cell also records its images, as in the TS, so this runs in the same order.
        let mut blank = |cell: &str| {
            js::trim(&re!(r"<[^>]*>", "g").replace_all(&inline(ctx, cell), "")).is_empty()
        };
        let mut empty = std::collections::HashSet::new();
        if kept.len() > 1 && kept.iter().all(|r| r.len() == kept[0].len()) {
            for i in 0..kept[0].len() {
                if kept[1..].iter().all(|r| blank(&r[i])) {
                    empty.insert(i);
                }
            }
        }
        let body: Vec<String> = kept
            .iter()
            .map(|r| {
                let cells: Vec<&str> = r
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !empty.contains(i))
                    .map(|(_, c)| c.as_str())
                    .collect();
                format!("| {} |", cells.join(" | "))
            })
            .collect();
        let body = body.join("\n");
        if caption.is_empty() {
            body
        } else {
            format!("{caption}\n{body}")
        }
    })
}

/// "{{Checklist|*step|*step}}" -> its steps on lines of their own, as raw wikitext: template params are
/// converted inline, which would turn a step's leading bold into list markers.
pub fn unwrap_checklists(text: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    // (The TS searches text.slice(i); the pattern has no anchors or lookbehind, so searching from i is the same.)
    while let Some(m) = re!(r"\{\{\s*checklist\s*\|", "i").exec_at(text, i) {
        let start = m.start();
        let Some(end) = find_close(text, start, "{{", "}}") else {
            break;
        };
        out.push_str(&text[i..start]);
        out.push('\n');
        out.push_str(js::trim(sl(text, start + m.m0().len(), end - 2)));
        out.push('\n');
        i = end;
    }
    out.push_str(&text[i..]);
    out
}

/// "{{Multi Infobox|item1={{Infobox Monster ...}}|item2={{Infobox NPC ...}}}}" (or Switch infobox) -> the first nested
/// infobox, so it's picked up as the page's infobox instead of being flattened into the body.
fn unwrap_multi_infobox(text: &str) -> String {
    let Some(m) = re!(r"\{\{\s*(?:multi|switch)[ _]infobox\b", "i").exec(text) else {
        return text.to_string();
    };
    let Some(end) = find_close(text, m.start(), "{{", "}}") else {
        return text.to_string();
    };
    let inner = sl(text, m.start() + 2, end - 2);
    let first = re!(r"\{\{\s*infobox\b", "i")
        .exec(inner)
        .and_then(|b| find_close(inner, b.start(), "{{", "}}").map(|e| &inner[b.start()..e]))
        .unwrap_or("");
    format!("{}{first}{}", &text[..m.start()], &text[end..])
}

/// Multi-version infoboxes number their fields: version1 = Post-quest, combat1 = 732, combat2 = 392.
/// Folds each numbered field into one line next to its version names,
/// e.g. combat: "732 (Post-quest), 392 (Dragon Slayer II)", so a plain search for the field matches.
fn merge_versions(fields: &JsObject<String>) -> JsObject<String> {
    let mut versions: IndexMap<String, String> = IndexMap::new();
    for (k, v) in fields.entries() {
        if let Some(m) = re!(r"^version(\d+)$").exec(k) {
            versions.insert(m.str(1).to_string(), v.clone());
        }
    }
    if versions.is_empty() {
        return fields.clone();
    }

    let mut out: JsObject<String> = JsObject::new();
    let mut numbered: IndexMap<String, Vec<(String, String)>> = IndexMap::new();
    for (k, v) in fields.entries() {
        if re!(r"^version\d+$").is_match(k) {
            continue;
        }
        match re!(r"^(.*?\D)(\d+)$").exec(k) {
            Some(m) if versions.contains_key(m.str(2)) => {
                numbered
                    .entry(m.str(1).to_string())
                    .or_default()
                    .push((m.str(2).to_string(), v.clone()));
                out.set_default(m.str(1), String::new()); // Holds the field's place; filled in below.
            }
            _ => out.set(k.clone(), v.clone()),
        }
    }
    for (base, values) in &numbered {
        let current = out.get(base).cloned().unwrap_or_default();
        // The same value in every version needs no labels.
        let distinct: std::collections::HashSet<&String> = values.iter().map(|(_, v)| v).collect();
        if values.len() == versions.len() && distinct.len() == 1 && current.is_empty() {
            out.set(base.clone(), values[0].1.clone());
            continue;
        }
        let merged: Vec<String> = values
            .iter()
            .map(|(n, v)| format!("{v} ({})", versions[n]))
            .collect();
        let merged = merged.join(", ");
        out.set(
            base.clone(),
            if current.is_empty() {
                merged
            } else {
                format!("{current}; {merged}")
            },
        );
    }
    out.set(
        "versions",
        versions.values().cloned().collect::<Vec<_>>().join(", "),
    );
    out
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FieldRow {
    pub field: String,
    /// Which version of a multi-version page this value is for, e.g. "Post-quest".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub value: String,
}

/// The same fields as merge_versions, but one row per value instead of one merged line per field.
fn field_rows(fields: &JsObject<String>) -> Vec<FieldRow> {
    let mut versions: IndexMap<String, String> = IndexMap::new();
    for (k, v) in fields.entries() {
        if let Some(m) = re!(r"^version(\d+)$").exec(k) {
            versions.insert(m.str(1).to_string(), v.clone());
        }
    }
    fields
        .entries()
        .into_iter()
        .filter(|(k, _)| !re!(r"^version\d+$").is_match(k))
        .map(|(k, value)| match re!(r"^(.*?\D)(\d+)$").exec(k) {
            Some(m) if versions.contains_key(m.str(2)) => FieldRow {
                field: m.str(1).to_string(),
                version: Some(versions[m.str(2)].clone()),
                value: value.clone(),
            },
            _ => FieldRow {
                field: k.clone(),
                version: None,
                value: value.clone(),
            },
        })
        .collect()
}

/// {{Infobox Bonuses}} params -> the names the game's equipment screen uses.
fn bonus_name(k: &str) -> Option<&'static str> {
    Some(match k {
        "astab" => "stab attack",
        "aslash" => "slash attack",
        "acrush" => "crush attack",
        "amagic" => "magic attack",
        "arange" => "ranged attack",
        "dstab" => "stab defence",
        "dslash" => "slash defence",
        "dcrush" => "crush defence",
        "dmagic" => "magic defence",
        "drange" => "ranged defence",
        "str" => "melee strength",
        "rstr" => "ranged strength",
        "mdmg" => "magic damage",
        "prayer" => "prayer bonus",
        "speed" => "attack speed",
        "attackrange" => "attack range",
        "combatstyle" => "combat style",
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConvertedPage {
    /// Fields from the page's first infobox, e.g. { members: "Yes", difficulty: "Experienced" }.
    pub infobox: JsObject<String>,
    #[serde(rename = "infoboxType", skip_serializing_if = "Option::is_none")]
    pub infobox_type: Option<String>,
    /// The infobox fields as rows, one per version for multi-version pages.
    pub fields: Vec<FieldRow>,
    pub markdown: String,
    /// First sentence of the intro.
    pub summary: String,
    /// Where the page's infobox puts it on the game map, from its map field(s).
    pub places: Vec<Place>,
    /// With the images option: the images the markdown shows, for the sync to download.
    pub images: Vec<ImageRef>,
}

pub fn convert_wikitext(
    wikitext: &str,
    title: Option<&str>,
    opts: ConvertOptions,
) -> ConvertedPage {
    let mut ctx = Ctx {
        links: opts.links.unwrap_or(false),
        images: opts.images.unwrap_or(false),
        ..Ctx::default()
    };
    convert(&mut ctx, wikitext, title)
}

/// Converts a fragment of wikitext (a line, a template param) on its own, to one line with plain text links and no images.
pub fn convert_fragment(text: &str) -> String {
    let mut ctx = Ctx::default();
    let t = re!(r"<!--[\s\S]*?-->", "g").replace_all(text, "");
    let t = re!(r"<ref[^>/]*\/>", "gi").replace_all(&t, "");
    let t = re!(r"<ref[^>]*>[\s\S]*?<\/ref>", "gi").replace_all(&t, "");
    let t = inline(&mut ctx, &t);
    let t = re!(r"<br\s*\/?>", "gi").replace_all(&t, " ");
    let t = re!(r"<\/?[a-z][^>]*>", "gi").replace_all(&t, "");
    let t = t.replace("&nbsp;", " ");
    let t = js::collapse_spaces(&t);
    js::trim(&t).to_string()
}

/// `^(={2,6})\s*(.+?)\s*\1\s*$` (gm), a wikitext heading. The backreference is spelled out as one
/// alternative per length, longest first, which is the order a backtracking engine tries `={2,6}` in,
/// so the regex crate (leftmost-first, like JS) finds the same matches without fancy-regex's much
/// slower backtracking over the whole page. Read the groups with [`heading_parts`].
fn headings() -> &'static Re {
    re!(
        r"^(?:(======)\s*(.+?)\s*======|(=====)\s*(.+?)\s*=====|(====)\s*(.+?)\s*====|(===)\s*(.+?)\s*===|(==)\s*(.+?)\s*==)\s*$",
        "gm"
    )
}

/// A [`headings`] match's "=" count and heading text (the original pattern's groups 1 and 2).
fn heading_parts<'h>(m: &js::Caps<'h>) -> (usize, &'h str) {
    let i = [1, 3, 5, 7, 9]
        .into_iter()
        .find(|&i| m.get(i).is_some())
        .expect("one alternative matched");
    (m.str(i).len(), m.str(i + 1))
}

/// `text.replace(/\b(\d[\d,]*) ([A-Z][a-z]+) \2\b/g, "$1 $2")`: "8 Crafting Crafting" -> "8 Crafting".
/// Written out by hand, since the backreference needs fancy-regex, which is slow on a whole page. The
/// pattern can only match one way from a given start (each run is greedy and must be followed by a
/// char the run can't take), so trying each start in order finds what JS finds.
fn one_skill_name(text: &str) -> String {
    let b = text.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let at = |i: usize| -> Option<(usize, usize)> {
        if !b[i].is_ascii_digit() || (i > 0 && word(b[i - 1])) {
            return None;
        }
        let mut j = i + 1;
        while j < b.len() && (b[j].is_ascii_digit() || b[j] == b',') {
            j += 1;
        }
        if b.get(j) != Some(&b' ') || !b.get(j + 1).is_some_and(u8::is_ascii_uppercase) {
            return None;
        }
        let mut k = j + 2;
        while k < b.len() && b[k].is_ascii_lowercase() {
            k += 1;
        }
        if k == j + 2 || b.get(k) != Some(&b' ') {
            return None;
        }
        let name = &b[j + 1..k];
        let end = k + 1 + name.len();
        if b.get(k + 1..end) != Some(name) || b.get(end).is_some_and(|c| word(*c)) {
            return None;
        }
        // Keep up to the first name; drop " Name" after it.
        Some((k, end))
    };
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let (mut i, mut copied) = (0, 0);
    while i < b.len() {
        match at(i) {
            Some((keep, end)) => {
                out.extend_from_slice(&b[copied..keep]);
                copied = end;
                i = end;
            }
            None => i += 1,
        }
    }
    out.extend_from_slice(&b[copied..]);
    String::from_utf8(out).expect("cut only at ASCII")
}

fn clean(params: &JsObject<String>) -> JsObject<String> {
    let mut out = JsObject::new();
    for (k, v) in params.entries() {
        if v.is_empty()
            || re!(r"(image|map|^id\d*$|^aka$|^update\d*$|^removal|^dropversion)").is_match(k)
        {
            continue;
        }
        out.set(
            k.clone(),
            re!(r"\s*<br\s*\/?>\s*", "gi").replace_all(v, "; "),
        );
    }
    out
}

fn convert(ctx: &mut Ctx, wikitext: &str, title: Option<&str>) -> ConvertedPage {
    let mut infobox: JsObject<String> = JsObject::new();
    let mut infobox_type: Option<String> = None;

    let text = unwrap_checklists(&unwrap_multi_infobox(wikitext));
    // The title is a JS replacement string here, "$&" and all, as in the TS.
    let text = re!(r"\{\{\s*PAGENAME\s*\}\}", "g").replace_all(&text, title.unwrap_or(""));
    let text = re!(r"<!--[\s\S]*?-->", "g").replace_all(&text, "");
    let text = re!(r"<ref[^>/]*\/>", "gi").replace_all(&text, "");
    let text = re!(r"<ref[^>]*>[\s\S]*?<\/ref>", "gi").replace_all(&text, "");
    let text = re!(r"<gallery[^>]*>[\s\S]*?<\/gallery>", "gi").replace_all(&text, "");
    // <(noinclude|includeonly)>[\s\S]*?<\/\1> (gi) with the backreference spelled out (under the i flag
    // JS compares it case-insensitively too), so it runs on the regex crate rather than fancy-regex.
    let text = re!(
        r"<noinclude>[\s\S]*?<\/noinclude>|<includeonly>[\s\S]*?<\/includeonly>",
        "gi"
    )
    .replace_all(&text, "");
    let text = re!(r"__[A-Z]+__", "g").replace_all(&text, "");

    let places = infobox_places(ctx, &text);
    let mut rows: Vec<FieldRow> = Vec::new();

    // Pull out the first infobox as fields before the rest is flattened.
    let text = replace_templates(ctx, &text, &mut |ctx, t| {
        // `!infoboxType`: an infobox named just "infobox" leaves it "", which is falsy, so a later one still counts.
        if infobox_type.as_deref().is_none_or(str::is_empty) && t.name.starts_with("infobox") {
            infobox_type = Some(re!(r"^infobox\s*").replace(&t.name, ""));
            infobox = merge_versions(&clean(&t.params));
            rows = field_rows(&clean(&t.params));
            // Coordinates rather than the map itself: "map: 3070,3517,0", plane last.
            if !places.is_empty() {
                let shown: Vec<String> = places
                    .iter()
                    .map(|p| {
                        let v = p
                            .version
                            .as_ref()
                            .filter(|v| !v.is_empty() && places.len() > 1)
                            .map(|v| format!(" ({v})"))
                            .unwrap_or_default();
                        format!("{}{v}", point_text(p.x, p.y, p.plane, p.map_id))
                    })
                    .collect();
                infobox.set("map", js::unique(shown).join(", "));
                rows.extend(places.iter().map(|p| FieldRow {
                    field: "map".into(),
                    version: p.version.clone().filter(|v| !v.is_empty()),
                    value: point_text(p.x, p.y, p.plane, p.map_id),
                }));
            }
            return String::new();
        }
        // An item's combat bonuses sit in a second infobox; they belong with its other fields.
        if t.name == "infobox bonuses" && infobox_type.as_deref() == Some("item") {
            let params = clean(&t.params);
            for (k, v) in merge_versions(&params).entries() {
                infobox.set_default(bonus_name(k).unwrap_or(k), v.clone());
            }
            rows.extend(
                field_rows(&params)
                    .into_iter()
                    .filter(|r| r.field != "versions")
                    .map(|r| FieldRow {
                        field: bonus_name(&r.field).map_or(r.field.clone(), str::to_string),
                        ..r
                    }),
            );
            return String::new();
        }
        render_template(ctx, &t)
    });

    let text = convert_tables(ctx, &text);
    // Block syntax first, while "*" and "#" at a line start can only mean lists:
    // bold ('''x''' -> **x**) and markdown headings (## x) would otherwise look like lists.
    let text = re!(r"^(\*+)\s*", "gm")
        .replace_all_fn(&text, |m| format!("{}- ", "  ".repeat(m.str(1).len() - 1)));
    let text = re!(r"^(#+)\s*", "gm")
        .replace_all_fn(&text, |m| format!("{}1. ", "  ".repeat(m.str(1).len() - 1)));
    let text = headings().replace_all_fn(&text, |m| {
        let (eq, title) = heading_parts(m);
        format!("{} {title}", "#".repeat(eq))
    });
    let text = re!(r"^;\s*(.+)$", "gm").replace_all(&text, "'''$1'''");
    let text = re!(r"^:+\s*", "gm").replace_all(&text, "");
    let text = inline(ctx, &text);
    let text = re!(r"<br\s*\/?>", "gi").replace_all(&text, "\n");
    let text = re!(r"<\/?[a-z][^>]*>", "gi").replace_all(&text, "");
    let text = text.replace("&nbsp;", " ");
    // "{{SCP|Crafting|8}} [[Crafting]]" shows as icon + level + link; keep one skill name.
    let text = one_skill_name(&text);
    let text = re!(r"[ \t]+$", "gm").replace_all(&text, "");
    let text = re!(r"\n{3,}", "g").replace_all(&text, "\n\n");
    let text = js::trim(&text).replace(LT, "<").replace(GT, ">");
    let text = drop_empty_headings(&text);

    let intro = re!(r"\n#", "g").split(&text)[0].replace("**", "");
    let intro = js::trim(&js::collapse_spaces(&intro)).to_string();
    let first = re!(r"^.+?[.!?](?=\s|$)")
        .exec(&intro)
        .map(|m| m.m0().to_string());
    // .slice(0, 300) counts UTF-16 units.
    let summary = js::slice16_to(first.as_deref().unwrap_or(&intro), 300).to_string();
    // Only the images still in the text: ones in dropped templates or sections never show.
    let images = std::mem::take(&mut ctx.seen_images)
        .into_values()
        .filter(|img| text.contains(&format!("(<images/{}>)", img.name)))
        .collect();
    ConvertedPage {
        infobox,
        infobox_type,
        fields: rows,
        markdown: text,
        summary,
        places,
        images,
    }
}
