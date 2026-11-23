//! Syncs the local wiki mirror from the command line (port of `backend/src/wiki/cli.ts`):
//!
//!   osrs-planner wiki sync          fetches only what the copy is missing (the first run, or the
//!                                   rest of an interrupted one, downloads everything)
//!   osrs-planner wiki sync --full   throw the copy away and re-download everything

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::Mutex;

use super::mirror::{PARENT_FOLDERS, folder_counts, folders, read_index};
use super::service::to_fixed;
use super::{SyncContext, SyncMode, SyncProgress, sync_wiki};

fn mb(bytes: u64) -> String {
    format!("{} MB", to_fixed(bytes as f64 / 1e6, 1))
}

/// Runs a sync, printing its progress and what the copy holds afterwards. Returns the process's
/// exit code: 1 (after printing the error) when the sync fails.
const USAGE: &str = "Usage: osrs-planner wiki sync [--full]

  osrs-planner wiki sync          fetch only what the copy is missing (the first run, or the rest
                                  of an interrupted one, downloads everything)
  osrs-planner wiki sync --full   throw the copy away and re-download everything
";

pub async fn run(sync: &SyncContext, args: &[String]) -> i32 {
    // A sync downloads from the live wiki, so anything but --full (a typo, or --help) prints the
    // usage instead of starting one.
    if let Some(other) = args.iter().find(|a| *a != "--full") {
        let help = other == "--help" || other == "-h";
        if !help {
            eprintln!("Unknown option: {other}");
        }
        eprint!("{USAGE}");
        return if help { 0 } else { 2 };
    }
    let full = args.iter().any(|a| a == "--full");
    let last_phase = Mutex::new(String::new());
    let on_progress = |p: SyncProgress| {
        let mut last = last_phase.lock().unwrap();
        let mut out = std::io::stdout().lock();
        if !last.is_empty() && p.phase != *last {
            let _ = writeln!(out);
        }
        *last = p.phase.clone();
        let of = p
            .total
            .map(|t| format!("/{}{t}", if p.estimated == Some(true) { "~" } else { "" }))
            .unwrap_or_default();
        let kept = p.kept.map(|k| format!(" (kept {k})")).unwrap_or_default();
        let _ = write!(out, "\r{}: {}{of}{kept}…", p.phase, p.done);
        let _ = out.flush();
    };
    let result = match sync_wiki(sync, full, &on_progress).await {
        Ok(r) => r,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    println!();
    let images = &result.images;
    println!(
        "Quest guide images: {} ({}) in the copy; downloaded {} ({}) this time.",
        images.files,
        mb(images.bytes),
        images.downloaded,
        mb(images.downloaded_bytes)
    );
    if !result.guides_without_steps.is_empty() {
        println!(
            "Quick guides with no steps found (their steps.json is empty): {}",
            result.guides_without_steps.join(", ")
        );
    }

    if result.mode == SyncMode::Incremental {
        let how = if result.compared == Some(true) {
            " (compared every page: the copy was too old for recent changes)"
        } else {
            ""
        };
        let fetched = result.fetched.unwrap_or(0);
        println!(
            "Updated {fetched} changed page{}{how}. Mirror now has {} pages.",
            if fetched == 1 { "" } else { "s" },
            result.pages
        );
        return 0;
    }
    let wiki_dir = sync.wiki_dir();
    println!(
        "Mirrored {} pages into {}:",
        result.pages,
        wiki_dir.display()
    );
    let pages = read_index(&wiki_dir).map(|i| i.pages).unwrap_or_default();
    let counts = folder_counts(pages.iter().map(|p| p.folder.as_str()));
    // { ...PARENT_FOLDERS, ...FOLDERS }, listed by name (all ASCII, so byte order is JS's sort()).
    let mut holds: BTreeMap<String, String> = PARENT_FOLDERS
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    holds.extend(folders());
    for (folder, what) in &holds {
        println!(
            "  {folder:<28} {:>5}  {what}",
            counts.get(folder).copied().unwrap_or(0)
        );
    }
    0
}
