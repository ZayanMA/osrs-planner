//! Port of `backend/src/osrs/*` and `backend/src/wiki/api.ts` (issue #85): Hiscores, WikiSync,
//! GE prices, the live wiki feed, money making guides, and the Quest State Exporter watcher.
//!
//! [`OsrsContext`] bundles one shared `reqwest::Client` (rustls, no OpenSSL dependency) with the
//! external base URLs from `planner_core::config::Config` and this crate's TTL caches — one
//! `OsrsContext` per server process, held in the server crate's `AppState`.

pub mod http;
pub mod js_url;
pub mod money_makers;
pub mod player;
pub mod prices;
pub mod questexport;
pub mod wiki;
pub mod wiki_api;
pub mod world_map;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use http::TtlCache;

/// Errors any osrs-crate call can return. Mirrors the kinds of failure the TS modules just threw
/// (a plain `Error` with a message) and let the `/api` route handler's `catch` turn into a 502.
#[derive(Debug, thiserror::Error)]
pub enum OsrsError {
    #[error("{0}")]
    Message(String),
}

impl From<http::HttpError> for OsrsError {
    fn from(err: http::HttpError) -> Self {
        OsrsError::Message(err.to_string())
    }
}

impl From<wiki_api::ApiError> for OsrsError {
    fn from(err: wiki_api::ApiError) -> Self {
        OsrsError::Message(err.to_string())
    }
}

impl From<OsrsError> for planner_core::error::Error {
    fn from(err: OsrsError) -> Self {
        planner_core::error::Error::msg(err)
    }
}

pub struct OsrsContext {
    http: reqwest::Client,
    user_agent: String,
    hiscores_base_url: String,
    wikisync_base_url: String,
    prices_base_url: String,
    wiki_base_url: String,
    runelite_dir: PathBuf,

    hiscores_cache: TtlCache<String, Option<player::HiscoreResponse>>,
    wikisync_cache: TtlCache<String, Option<player::WikiSyncResponse>>,
    prices_mapping_cache: TtlCache<(), Arc<Vec<prices::MappingItem>>>,
    prices_latest_cache: TtlCache<(), Arc<prices::LatestResponse>>,
    prices_hourly_cache: TtlCache<(), Arc<prices::HourlyResponse>>,
    wiki_search_cache: TtlCache<String, Vec<wiki::SearchResult>>,
    wiki_page_cache: TtlCache<(String, Option<u32>), wiki::WikiPage>,
    money_makers_cache: TtlCache<(), Arc<Vec<money_makers::MoneyMaker>>>,
    world_map_cache: TtlCache<(), world_map::WorldMapTiles>,
}

const MINUTE: Duration = http::MINUTE;
const HOUR: Duration = http::HOUR;

impl OsrsContext {
    /// Builds one shared `reqwest::Client` (rustls, from the workspace's `reqwest` feature set)
    /// and reads the external base URLs and User-Agent from `cfg`.
    pub fn new(cfg: &planner_core::config::Config) -> Self {
        let http = reqwest::Client::builder()
            .build()
            .expect("building the reqwest client");
        Self {
            http,
            user_agent: cfg.user_agent.clone(),
            hiscores_base_url: cfg.external_apis.hiscores_base_url.clone(),
            wikisync_base_url: cfg.external_apis.wiki_sync_base_url.clone(),
            prices_base_url: cfg.external_apis.prices_base_url.clone(),
            wiki_base_url: cfg.external_apis.wiki_base_url.clone(),
            runelite_dir: cfg.runelite_dir.clone(),

            hiscores_cache: TtlCache::new(5 * MINUTE),
            wikisync_cache: TtlCache::new(5 * MINUTE),
            prices_mapping_cache: TtlCache::new(24 * HOUR),
            prices_latest_cache: TtlCache::new(MINUTE),
            prices_hourly_cache: TtlCache::new(5 * MINUTE),
            wiki_search_cache: TtlCache::new(HOUR),
            wiki_page_cache: TtlCache::new(HOUR),
            money_makers_cache: TtlCache::new(6 * HOUR),
            world_map_cache: TtlCache::new(6 * HOUR),
        }
    }

    /// Starts watching `username`'s Quest State Exporter file, as `watchQuestExport` does.
    pub fn watch_quest_export(
        &self,
        username: &str,
    ) -> tokio::sync::mpsc::UnboundedReceiver<questexport::QuestExport> {
        questexport::watch(self.runelite_dir.clone(), username.to_string())
    }
}
