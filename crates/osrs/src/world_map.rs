//! The wiki's world map tiles, which the planner's in-app map draws. They're served from
//! `maps.runescape.wiki/osrs/versions/<version>/…`, and each map update gets a new version and
//! drops the old one, so the current version is read from the wiki: a `{{Map}}` it renders points
//! its tile images at it.

use serde::{Deserialize, Serialize};

use crate::OsrsError;
use crate::http::get_json;

const TILE_HOST: &str = "https://maps.runescape.wiki/osrs/versions/";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct WorldMapTiles {
    /// The tiles' base URL, to which `/<mapId>/<zoom>/<plane>_<x>_<y>.png` is added.
    pub tiles: String,
}

#[derive(Debug, Deserialize)]
struct ParseResponse {
    parse: Option<ParseText>,
}

#[derive(Debug, Deserialize)]
struct ParseText {
    text: String,
}

/// The tiles' base URL from the HTML the wiki renders for a `{{Map}}`.
fn tiles_from_html(html: &str) -> Option<String> {
    let start = html.find(TILE_HOST)? + TILE_HOST.len();
    let rest = &html[start..];
    let version = &rest[..rest.find('/')?];
    let ok = !version.is_empty()
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then(|| format!("{TILE_HOST}{version}/tiles/rendered"))
}

impl crate::OsrsContext {
    pub async fn world_map_tiles(&self) -> Result<WorldMapTiles, OsrsError> {
        self.world_map_cache
            .get_or_try_init((), || async {
                let mut url =
                    reqwest::Url::parse(&format!("{}/api.php", self.wiki_base_url)).unwrap();
                url.query_pairs_mut().extend_pairs([
                    ("action", "parse"),
                    ("format", "json"),
                    ("formatversion", "2"),
                    ("prop", "text"),
                    ("contentmodel", "wikitext"),
                    ("text", "{{Map|x=3222|y=3218|plane=0}}"),
                ]);
                let data: ParseResponse = get_json(&self.http, &self.user_agent, url.as_str())
                    .await
                    .map_err(OsrsError::from)?;
                let tiles = data
                    .parse
                    .and_then(|p| tiles_from_html(&p.text))
                    .ok_or_else(|| {
                        OsrsError::Message("The wiki didn't say where its map tiles are".into())
                    })?;
                Ok(WorldMapTiles { tiles })
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_version_from_a_rendered_map() {
        let html = r#"<a class="mw-kartographer-map"><img src="https://maps.runescape.wiki/osrs/versions/2026-11-25_a/tiles/rendered/0/2/0_50_50.png"></a>"#;
        assert_eq!(
            tiles_from_html(html).as_deref(),
            Some("https://maps.runescape.wiki/osrs/versions/2026-11-25_a/tiles/rendered")
        );
    }

    #[test]
    fn no_tiles_no_version() {
        assert_eq!(tiles_from_html("<p>No map</p>"), None);
        assert_eq!(
            tiles_from_html(r#"https://maps.runescape.wiki/osrs/versions/"><script>/"#),
            None
        );
    }
}
