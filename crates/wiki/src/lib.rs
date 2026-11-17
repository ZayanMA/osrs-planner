//! `planner-wiki`: the wiki database layer (#83), porting `backend/src/wiki/db.ts`,
//! `backend/src/wiki/query.ts`, `backend/src/wiki/queryWorker.ts` and the `wiki_query`-relevant
//! part of `backend/src/f2p.ts`.
//!
//! This crate is the database layer only: it has no wikitext parser (that's `wikitext`, #84) and
//! no rich `Player`/`MoneyMaker` types (that's `osrs`, #85). Both of those crates will build this
//! crate's plain-data structs (`types.rs`) from their own richer types and hand them in.

pub mod db;
pub mod error;
pub mod f2p;
pub mod local;
pub mod pool;
pub mod query;
pub mod types;

pub use db::{
    BUSY_TIMEOUT_MS, DB_FILE, PlacePoint, SCHEMA, SCHEMA_VERSION, WikiDbWriter, db_changed_at,
    db_is_current, db_path, finalize_full_rebuild, places_from,
};
pub use error::{Result, WikiDbError};
pub use f2p::FREE_TO_PLAY_VIEWS;
pub use local::{IndexEntry, LocalWiki, ReadOptions, WikiIndex};
pub use pool::{PooledConnection, ReadPool};
pub use query::{
    QueryJob, QueryResult, database_available, mentions_money_makers, query_wiki_db,
    query_wiki_db_with_timeout, simple_job,
};
pub use types::*;
