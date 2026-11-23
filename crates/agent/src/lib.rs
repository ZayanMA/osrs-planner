//! `planner-agent`: the chat providers (`backend/src/providers/*.ts`) and the seam the tool
//! registry (#86) will plug into (`backend/src/tools.ts`). See `crates/README.md`.

pub mod f2p;
pub mod prompt;
pub mod providers;
pub mod tool_api;
pub mod tool_schemas;
pub mod tool_text;
pub mod tool_validation;
pub mod tools;
