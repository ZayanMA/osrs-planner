//! Dumps every distinct `pages.title` in a real `wiki.db`, sorted with an ICU collator matching
//! JS's default `String.prototype.localeCompare()` (ECMA-402 `sensitivity: "variant"` ==
//! `Strength::Quaternary`) — for checking against Node's `localeCompare` order on the real copy
//! (see `dump_sorted_titles.mjs` in the #88 follow-up verification). Not part of the test suite.
//!
//! Usage: `cargo run -p planner-wiki --release --example dump_sorted_titles -- <wiki.db> <locale>`

use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::{Collator, CollatorBorrowed};
use icu_locale::Locale;
use rusqlite::Connection;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .expect("usage: dump_sorted_titles <wiki.db path> <locale>");
    let locale_str = args.next().unwrap_or_else(|| "en".to_string());
    let locale: Locale = locale_str.parse().expect("valid locale");

    let mut options = CollatorOptions::default();
    options.strength = Some(Strength::Quaternary);
    let collator: CollatorBorrowed<'static> =
        Collator::try_new(locale.into(), options).expect("collator data");

    let conn =
        Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mut stmt = conn.prepare("SELECT DISTINCT title FROM pages").unwrap();
    let mut rows = stmt.query([]).unwrap();
    let mut titles = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        titles.push(row.get::<_, String>(0).unwrap());
    }
    titles.sort_by(|a, b| collator.compare(a, b));
    let mut out = String::new();
    for t in titles {
        out.push_str(&t);
        out.push('\n');
    }
    print!("{out}");
}
