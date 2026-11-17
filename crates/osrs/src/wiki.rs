//! Port of `backend/src/osrs/wiki.ts`: live search and read against the real OSRS Wiki, used for
//! pages the local mirror doesn't have.

use serde::{Deserialize, Serialize};

use crate::OsrsError;
use crate::http::get_json;
use crate::js_url;

const MAX_CHARS: usize = 15_000;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct WikiPage {
    pub title: String,
    pub url: String,
    pub sections: Vec<String>,
    pub truncated: bool,
    pub wikitext: String,
}

#[derive(Debug, Deserialize)]
struct SearchResponse {
    query: Option<SearchQuery>,
}

#[derive(Debug, Deserialize)]
struct SearchQuery {
    search: Vec<SearchHit>,
}

#[derive(Debug, Deserialize)]
struct SearchHit {
    title: String,
    snippet: String,
}

#[derive(Debug, Deserialize)]
struct ParseResponse {
    parse: Option<ParseResult>,
    error: Option<ParseErrorInfo>,
}

#[derive(Debug, Deserialize)]
struct ParseErrorInfo {
    info: String,
}

#[derive(Debug, Deserialize)]
struct ParseResult {
    title: String,
    wikitext: String,
    sections: Vec<ParseSection>,
}

#[derive(Debug, Deserialize)]
struct ParseSection {
    index: String,
    line: String,
}

/// `${wikiBaseUrl}/w/${encodeURI(title.replace(/ /g, "_"))}`.
pub fn wiki_url(base_url: &str, title: &str) -> String {
    format!(
        "{base_url}/w/{}",
        js_url::encode_uri(&title.replace(' ', "_"))
    )
}

fn strip_tags(s: &str) -> String {
    tag_regex().replace_all(s, "").into_owned()
}

fn tag_regex() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"<[^>]+>").unwrap())
}

/// Strip the noisiest wikitext so more of the actual content fits in the model's context.
fn tidy_wikitext(text: &str) -> String {
    static COMMENT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static SELF_REF: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static REF: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static FILE_LINK: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static BLANK_LINES: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();

    let comment = COMMENT.get_or_init(|| regex::Regex::new(r"(?s)<!--.*?-->").unwrap());
    let self_ref = SELF_REF.get_or_init(|| regex::Regex::new(r"<ref[^>]*/>").unwrap());
    let reference = REF.get_or_init(|| regex::Regex::new(r"(?s)<ref[^>]*>.*?</ref>").unwrap());
    let file_link = FILE_LINK.get_or_init(|| regex::Regex::new(r"\[\[File:[^\]]*\]\]").unwrap());
    let blank_lines = BLANK_LINES.get_or_init(|| regex::Regex::new(r"\n{3,}").unwrap());

    let text = comment.replace_all(text, "");
    let text = self_ref.replace_all(&text, "");
    let text = reference.replace_all(&text, "");
    let text = file_link.replace_all(&text, "");
    let text = blank_lines.replace_all(&text, "\n\n");
    text.trim().to_string()
}

impl crate::OsrsContext {
    fn wiki_api_url(&self, params: &[(&str, &str)]) -> String {
        let mut url = reqwest::Url::parse(&format!("{}/api.php", self.wiki_base_url)).unwrap();
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("format", "json");
            q.append_pair("formatversion", "2");
            for (k, v) in params {
                q.append_pair(k, v);
            }
        }
        url.to_string()
    }

    /// Port of `searchWiki`.
    pub async fn search_wiki(&self, query: &str) -> Result<Vec<SearchResult>, OsrsError> {
        self.wiki_search_cache
            .get_or_try_init(query.to_string(), || async {
                let url = self.wiki_api_url(&[
                    ("action", "query"),
                    ("list", "search"),
                    ("srsearch", query),
                    ("srlimit", "8"),
                ]);
                let data: SearchResponse = get_json(&self.http, &self.user_agent, &url)
                    .await
                    .map_err(OsrsError::from)?;
                Ok(data
                    .query
                    .map(|q| q.search)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|r| SearchResult {
                        title: r.title.clone(),
                        url: wiki_url(&self.wiki_base_url, &r.title),
                        snippet: strip_tags(&r.snippet),
                    })
                    .collect())
            })
            .await
    }

    /// Port of `readWikiPage`.
    pub async fn read_wiki_page(
        &self,
        title: &str,
        section: Option<u32>,
    ) -> Result<WikiPage, OsrsError> {
        self.wiki_page_cache
            .get_or_try_init((title.to_string(), section), || async {
                let section_str = section.map(|s| s.to_string());
                let mut params = vec![
                    ("action", "parse"),
                    ("page", title),
                    ("prop", "wikitext|sections"),
                    ("redirects", "1"),
                ];
                if let Some(s) = section_str.as_deref() {
                    params.push(("section", s));
                }
                let url = self.wiki_api_url(&params);
                let data: ParseResponse = get_json(&self.http, &self.user_agent, &url)
                    .await
                    .map_err(OsrsError::from)?;
                let parse = data.parse.ok_or_else(|| {
                    OsrsError::Message(
                        data.error
                            .map(|e| e.info)
                            .unwrap_or_else(|| format!("Wiki page \"{title}\" not found")),
                    )
                })?;

                let text = tidy_wikitext(&parse.wikitext);
                let truncated = text.chars().count() > MAX_CHARS;
                let wikitext: String = text.chars().take(MAX_CHARS).collect();
                Ok(WikiPage {
                    url: wiki_url(&self.wiki_base_url, &parse.title),
                    title: parse.title,
                    sections: parse
                        .sections
                        .iter()
                        .map(|s| format!("{}: {}", s.index, strip_tags(&s.line)))
                        .collect(),
                    truncated,
                    wikitext,
                })
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wiki_url_replaces_spaces_and_keeps_colons_and_apostrophes() {
        assert_eq!(
            wiki_url("https://oldschool.runescape.wiki", "Dragon Slayer I"),
            "https://oldschool.runescape.wiki/w/Dragon_Slayer_I"
        );
        assert_eq!(
            wiki_url("https://oldschool.runescape.wiki", "Category:Quests"),
            "https://oldschool.runescape.wiki/w/Category:Quests"
        );
    }

    #[test]
    fn tidy_wikitext_strips_comments_refs_and_file_links() {
        let input =
            "A<!-- c -->B<ref>note</ref>C<ref name=\"x\"/>D[[File:foo.png|thumb]]E\n\n\n\nF";
        assert_eq!(tidy_wikitext(input), "ABCDE\n\nF");
    }

    #[test]
    fn strip_tags_removes_html_tags_only() {
        assert_eq!(strip_tags("<b>bold</b> text"), "bold text");
    }
}
