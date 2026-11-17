//! Writes a tiny sample wiki.db to the given directory — used manually to check the TS backend
//! can open a database `WikiDbWriter` wrote (the reverse of `tests/real_db.rs`, which checks this
//! crate opens a TS-written one). Not part of the test suite.
//!
//! Usage: `cargo run -p planner-wiki --example make_sample_db -- <dir>`

use planner_wiki::{FieldRow, PageRecord, WikiDbWriter};

fn main() {
    let dir = std::env::args()
        .nth(1)
        .expect("usage: make_sample_db <dir>");
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut writer = WikiDbWriter::create(&dir).unwrap();
    writer
        .write(&PageRecord {
            title: "Dragon Slayer II".to_string(),
            folder: "quests".to_string(),
            url: "https://oldschool.runescape.wiki/w/Dragon_Slayer_II".to_string(),
            summary: "A quest.".to_string(),
            fields: vec![FieldRow {
                field: "members".to_string(),
                version: None,
                value: "Yes".to_string(),
            }],
            ..Default::default()
        })
        .unwrap();
    writer.commit().unwrap();
    writer.close().unwrap();
    println!("Wrote {}", dir.join("wiki.db").display());
}
