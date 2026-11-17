//! Splits a mirrored page's markdown into sections and its tables into rows, so the AI can fetch
//! the one part of a long page it needs: wiki_read's outline and section reads, and the sections,
//! training_methods and quest_order tables in wiki.db.
//! Port of backend/src/wiki/sections.ts.

use std::collections::BTreeSet;

use serde::Serialize;

use crate::js::{self, JsNumber};
use crate::re;
pub use crate::wikitext::OUT_OF_DATE;

/// One section of a page. Offsets are byte offsets into the page text; the TS ones are UTF-16
/// offsets, which is what the JSON form (and so wiki.db) holds, so both are kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    /// 0 is the intro before the first heading; headings count from 1, as wiki_read numbers them.
    pub index: usize,
    pub heading: String,
    /// 2 for "##", 3 for "###", ...; 1 for the intro.
    pub level: usize,
    /// The headings above this one and its own, e.g. "Rewards > Experience"; "" for the intro.
    pub path: String,
    /// Where the heading line starts.
    pub start: usize,
    /// Where the section ends, subsections included.
    pub end: usize,
    /// Where its own text ends: its first subsection, or the end.
    pub own_end: usize,
    /// The same three offsets in UTF-16 units, as the TS reports them.
    pub start16: usize,
    pub end16: usize,
    pub own_end16: usize,
}

impl Serialize for Section {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut st = s.serialize_struct("Section", 7)?;
        st.serialize_field("index", &self.index)?;
        st.serialize_field("heading", &self.heading)?;
        st.serialize_field("level", &self.level)?;
        st.serialize_field("path", &self.path)?;
        st.serialize_field("start", &self.start16)?;
        st.serialize_field("end", &self.end16)?;
        st.serialize_field("ownEnd", &self.own_end16)?;
        st.end()
    }
}

/// Where the page text starts: after the "---" header block and the "# Title" line.
fn body_start(text: &str) -> usize {
    let mut at = if text.starts_with("---") {
        // Math.max(text.indexOf("\n---", 3), 0) + 4
        text.get(3..)
            .and_then(|t| t.find("\n---"))
            .map_or(0, |i| i + 3)
            + 4
    } else {
        0
    };
    at = at.min(text.len());
    if let Some(title) = re!(r"^\s*# .*$", "m").exec(&text[at..])
        && js::trim(&text[at..at + title.start()]).is_empty()
    {
        at += title.end();
    }
    at
}

pub fn sections_of(text: &str) -> Vec<Section> {
    let start = body_start(text);
    let len = text.len();
    let mk = |index, heading: String, level, start| Section {
        index,
        heading,
        level,
        path: String::new(),
        start,
        end: len,
        own_end: len,
        start16: 0,
        end16: 0,
        own_end16: 0,
    };
    let mut sections = vec![mk(0, "Introduction".into(), 1, start)];
    // re.lastIndex = start, then exec: "^" still looks at the char before start.
    let re = re!(r"^(#{2,6}) (.+)$", "gm");
    let mut at = start;
    while let Some(m) = re.exec_at(text, at) {
        sections.push(mk(
            sections.len(),
            js::trim(m.str(2)).to_string(),
            m.str(1).len(),
            m.start(),
        ));
        // The match is never empty ("## x" at least), so no lastIndex bump is needed.
        at = m.end();
    }
    let mut stack: Vec<usize> = Vec::new();
    for i in 1..sections.len() {
        let level = sections[i].level;
        // A section runs until the next heading at the same level or above.
        if let Some(next) = sections[i + 1..].iter().find(|o| o.level <= level) {
            sections[i].end = next.start;
        }
        sections[i].own_end = sections.get(i + 1).map_or(len, |s| s.start);
        while stack.last().is_some_and(|&j| sections[j].level >= level) {
            stack.pop();
        }
        stack.push(i);
        sections[i].path = stack
            .iter()
            .map(|&j| sections[j].heading.as_str())
            .collect::<Vec<_>>()
            .join(" > ");
    }
    let first_end = sections.get(1).map_or(len, |s| s.start);
    sections[0].end = first_end;
    sections[0].own_end = first_end;
    for s in &mut sections {
        s.start16 = js::offset16(text, s.start);
        s.end16 = js::offset16(text, s.end);
        s.own_end16 = js::offset16(text, s.own_end);
    }
    sections
}

/// A section's own text, without its heading line or subsections.
pub fn own_text<'t>(text: &'t str, s: &Section) -> &'t str {
    let from = if s.index == 0 {
        s.start
    } else {
        // text.indexOf("\n", s.start) + 1 || s.ownEnd
        text[s.start.min(text.len())..]
            .find('\n')
            .map_or(s.own_end, |i| s.start + i + 1)
    };
    js::trim(crate::wikitext::sl(text, from, s.own_end))
}

/// The sections holding the wiki's out-of-date notice, in their own text.
pub fn notice_sections<'s>(text: &str, sections: &'s [Section]) -> Vec<&'s Section> {
    sections
        .iter()
        .filter(|s| re!(r"^Out of date:", "m").is_match(own_text(text, s)))
        .collect()
}

/// Indexes of the sections an out-of-date notice covers: its own and its subsections, or all of them when it's in the introduction.
pub fn out_of_date_sections(text: &str, sections: &[Section]) -> BTreeSet<usize> {
    let mut covered = BTreeSet::new();
    for n in notice_sections(text, sections) {
        if n.index == 0 {
            return sections.iter().map(|s| s.index).collect();
        }
        for s in sections {
            if s.start >= n.start && s.start < n.end {
                covered.insert(s.index);
            }
        }
    }
    covered
}

pub struct Table<'s> {
    /// The section the table is in.
    pub section: &'s Section,
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// "| a | b |" -> ["a", "b"].
fn cells_of(line: &str) -> Vec<String> {
    let t = js::trim(line);
    // slice(1, -1): the row's first and last "|", both one byte.
    let inner = if t.len() >= 2 { &t[1..t.len() - 1] } else { "" };
    inner.split('|').map(|c| js::trim(c).to_string()).collect()
}

/// Every markdown table on the page, with the first row as its header.
pub fn tables_of<'s>(text: &str, sections: &'s [Section]) -> Vec<Table<'s>> {
    let mut tables: Vec<Table<'s>> = Vec::new();
    let mut at = 0;
    let mut current = false;
    for line in text.split('\n') {
        if re!(r"^\|.*\|\s*$").is_match(line) {
            if !current {
                let section = sections
                    .iter()
                    .rev()
                    .find(|s| s.start <= at)
                    .unwrap_or(&sections[0]);
                tables.push(Table {
                    section,
                    header: cells_of(line),
                    rows: Vec::new(),
                });
                current = true;
            } else {
                tables.last_mut().unwrap().rows.push(cells_of(line));
            }
        } else {
            current = false;
        }
        at += line.len() + 1;
    }
    tables.retain(|t| !t.rows.is_empty());
    tables
}

fn num(s: &str) -> f64 {
    js::number(&s.replace(',', ""))
}

/// The level range in "Levels 1–26/33", "50-60", "78+", "40/50+" or "52": the first level and the
/// end of the range, or None when it's open-ended or a single level. None if there's no level.
pub fn level_range(text: &str) -> Option<(f64, Option<f64>)> {
    let m = re!(r"(\d{1,2})(?:\/\d{1,2})?(?:\s*[–—-]\s*(\d{1,2}))?").exec(text)?;
    if num(m.str(1)) > 99.0 {
        return None;
    }
    Some((num(m.str(1)), m.get(2).filter(|s| !s.is_empty()).map(num)))
}

/// The highest rate in text like "45,000-50,000 experience per hour", "up to 30k xp/h" or a table
/// cell such as "50,000–56,000": the text it came from and the number, or None.
pub fn xp_rate(text: &str, cell: bool) -> Option<(String, f64)> {
    let re = if cell {
        re!(r"(\d[\d,.]*k?)(?:\s*[–—-]\s*(\d[\d,.]*k?))?", "gi")
    } else {
        re!(
            r"(\d[\d,.]*k?)(?:\s*[–—-]\s*(\d[\d,.]*k?))?\s*(?:experience|exp|xp)\s*(?:per hour|an hour|\/\s*h(?:ou)?r?\b|p\/?h\b|\/hour)",
            "gi"
        )
    };
    let mut best: Option<(String, f64)> = None;
    for m in re.match_all(text) {
        let top = m.get(2).unwrap_or(m.str(1));
        let n = if top.ends_with(['k', 'K']) {
            num(&top[..top.len() - 1]) * 1000.0
        } else {
            num(top)
        };
        // Cells also hold levels and lap counts; real rates are in the thousands.
        if !n.is_finite() || n < 1000.0 {
            continue;
        }
        if best.as_ref().is_none_or(|b| n > b.1) {
            best = Some((js::trim(m.m0()).to_string(), js::math_round(n)));
        }
    }
    best
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TrainingMethod {
    pub section: String,
    pub method: String,
    pub levels: String,
    #[serde(rename = "minLevel")]
    pub min_level: JsNumber,
    #[serde(rename = "maxLevel")]
    pub max_level: Option<JsNumber>,
    #[serde(rename = "xpPerHour")]
    pub xp_per_hour: Option<String>,
    #[serde(rename = "xpRate")]
    pub xp_rate: Option<JsNumber>,
    pub details: String,
    /// The wiki warns that the method's section may be out of date.
    #[serde(rename = "outOfDate")]
    pub out_of_date: bool,
}

const DETAILS_CHARS: usize = 200;

/// Cuts text to `n` UTF-16 units (as `.length` counts them), ending in "…" when it was longer.
fn clip(s: &str, n: usize) -> String {
    if js::len16(s) > n {
        format!("{}…", js::trim_end(js::slice16_to(s, n - 1)))
    } else {
        s.to_string()
    }
}

/// Methods from a training guide: each "Levels 50–60: Falador" style section, and each row of a
/// table with a level column (e.g. the rooftop courses by level, with their XP/h).
pub fn training_methods(text: &str) -> Vec<TrainingMethod> {
    let sections = sections_of(text);
    let stale = out_of_date_sections(text, &sections);
    let mut methods = Vec::new();
    for s in &sections[1..] {
        let Some(m) = re!(r"^Levels?\s+([^:]+):\s*(.+)$", "i").exec(&s.heading) else {
            continue;
        };
        let Some(range) = level_range(m.str(1)) else {
            continue;
        };
        let own = re!(r"^\|.*$", "gm").replace_all(own_text(text, s), "");
        let own = js::trim(&js::collapse_spaces(&own)).to_string();
        let xp = xp_rate(&own, false);
        methods.push(TrainingMethod {
            section: s.path.clone(),
            method: js::trim(m.str(2)).to_string(),
            levels: js::trim(m.str(1)).to_string(),
            min_level: JsNumber(range.0),
            max_level: range.1.map(JsNumber),
            xp_per_hour: xp.as_ref().map(|x| x.0.clone()),
            xp_rate: xp.as_ref().map(|x| JsNumber(x.1)),
            details: clip(&own, DETAILS_CHARS),
            out_of_date: stale.contains(&s.index),
        });
    }
    for t in tables_of(text, &sections) {
        let Some(level_col) = t
            .header
            .iter()
            .position(|h| re!(r"level", "i").is_match(h) && !re!(r"after|boost", "i").is_match(h))
        else {
            continue;
        };
        let xp_col = t.header.iter().position(|h| {
            re!(r"\b(xp|exp|experience)\b", "i").is_match(h)
                && re!(r"h(ou)?r?\b|\/h", "i").is_match(h)
        });
        let Some(name_col) = (0..t.header.len()).find(|&i| i != level_col && Some(i) != xp_col)
        else {
            continue;
        };
        for row in &t.rows {
            let Some(range) = level_range(row.get(level_col).map_or("", String::as_str)) else {
                continue;
            };
            let Some(name) = row
                .get(name_col)
                .map(|n| js::trim(&n.replace('*', "")).to_string())
                .filter(|n| !n.is_empty())
            else {
                continue;
            };
            let xp_cell = xp_col.and_then(|c| row.get(c)).map_or("", String::as_str);
            let xp = xp_rate(xp_cell, true);
            let rest: Vec<String> = t
                .header
                .iter()
                .enumerate()
                .filter_map(|(i, h)| match row.get(i) {
                    Some(v) if i != level_col && i != name_col && !v.is_empty() => {
                        Some(format!("{h}: {v}"))
                    }
                    _ => None,
                })
                .collect();
            methods.push(TrainingMethod {
                section: if t.section.path.is_empty() {
                    t.section.heading.clone()
                } else {
                    t.section.path.clone()
                },
                // A bare number ("1" in a Floor column) means little without its column.
                method: if re!(r"^\d+$").is_match(&name) {
                    format!("{} {name}", t.header[name_col])
                } else {
                    name
                },
                levels: row[level_col].clone(),
                min_level: JsNumber(range.0),
                max_level: range.1.map(JsNumber),
                xp_per_hour: (!xp_cell.is_empty()).then(|| xp_cell.to_string()),
                xp_rate: xp.map(|x| JsNumber(x.1)),
                details: clip(&rest.join("; "), DETAILS_CHARS),
                out_of_date: stale.contains(&t.section.index),
            });
        }
    }
    methods
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuestStep {
    pub position: usize,
    pub quest: String,
    #[serde(rename = "questPoints")]
    pub quest_points: Option<JsNumber>,
    pub notes: String,
    pub location: String,
}

/// The rows of the optimal quest guide's table, in order.
pub fn quest_order(text: &str) -> Vec<QuestStep> {
    let sections = sections_of(text);
    let mut tables: Vec<Table> = tables_of(text, &sections)
        .into_iter()
        .filter(|t| re!(r"quest", "i").is_match(t.header.first().map_or("", String::as_str)))
        .collect();
    // The guide's own table is by far its longest. (Array.prototype.sort is stable, as is sort_by.)
    tables.sort_by_key(|t| std::cmp::Reverse(t.rows.len()));
    let Some(table) = tables.into_iter().next() else {
        return Vec::new();
    };
    // The wiki fills the running "Total QP" column in with a script, so the rows have no cell for it.
    let width = table.rows.iter().map(Vec::len).max().unwrap_or(0);
    let header: Vec<&String> = if table.header.len() > width {
        table
            .header
            .iter()
            .filter(|h| !re!(r"^total", "i").is_match(h))
            .collect()
    } else {
        table.header.iter().collect()
    };
    let col = |re: &js::Re| header.iter().position(|h| re.is_match(h));
    let qp = col(re!(r"^quest points$", "i"));
    let notes = col(re!(r"additional info|notes", "i"));
    let location = col(re!(r"location", "i"));
    table
        .rows
        .iter()
        .filter(|r| r.first().is_some_and(|c| !c.is_empty()))
        .enumerate()
        .map(|(i, r)| QuestStep {
            position: i + 1,
            quest: js::trim(&r[0].replace('*', "")).to_string(),
            quest_points: qp
                .and_then(|c| r.get(c))
                .filter(|v| re!(r"^\d+$").is_match(v))
                .map(|v| JsNumber(js::number(v))),
            notes: notes.map_or(String::new(), |c| {
                clip(r.get(c).map_or("", String::as_str), 600)
            }),
            location: location.and_then(|c| r.get(c)).cloned().unwrap_or_default(),
        })
        .collect()
}

/// The skill a training guide is for: "Pay-to-play Melee training" -> "Melee".
pub fn guide_skill(title: &str) -> Option<String> {
    re!(r"^(?:Free-to-play |Pay-to-play )?(.+?) training$", "i")
        .exec(title)
        .map(|m| m.str(1).to_string())
}
