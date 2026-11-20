//! Port of `backend/src/wiki/eval.ts` as `osrs-planner wiki eval` (issue #94): benchmarks
//! whether the AI answers the question asked, with the right tools and no more context than it
//! needs. See `questions.rs` for the question set and route checks, `judge.rs` for the grading
//! model, `run.rs` for one question's run, `save.rs`/`compare.rs` for the saved JSON and the
//! Markdown comparison table, and `cli.rs` for the `osrs-planner wiki eval` command line.

pub mod cli;
pub mod compare;
pub mod judge;
pub mod questions;
pub mod route;
pub mod run;
pub mod save;
pub mod setup;
pub mod tool_call;

pub use cli::run as cli_run;
