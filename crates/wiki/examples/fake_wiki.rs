//! Serves the sync tests' fake wiki (tests/common/fake_wiki.rs) on a local port, so the TS sync
//! and the Rust one can run against the same wiki for the cross-check (see the #91 report):
//!
//!   cargo run -p planner-wiki --example fake_wiki -- <port>
//!
//! Point WIKI_BASE_URL at http://127.0.0.1:<port>. `POST /_fake/round1` applies the test's first
//! round of edits, for comparing incremental syncs. Not part of the test suite.

#[path = "../tests/common/fake_wiki.rs"]
mod fake_wiki;

use std::sync::{Arc, Mutex};

#[tokio::main]
async fn main() {
    let port: u16 = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(0);
    let mut wiki = fake_wiki::FakeWiki::default();
    fake_wiki::load_fixture_wiki(&mut wiki, fake_wiki::FIXTURE_FILLERS);
    let base = fake_wiki::serve_on(Arc::new(Mutex::new(wiki)), port).await;
    println!("{base}");
    std::future::pending::<()>().await;
}
