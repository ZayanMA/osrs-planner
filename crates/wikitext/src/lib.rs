//! The wiki parsers, ported from backend/src/wiki (issue #84): wikitext to markdown
//! ([`wikitext`]), page facts ([`facts`]), sections and tables ([`sections`]), quest guide steps
//! ([`quest_guide`]) and the mirror's folders and paths ([`mirror`]). Pure functions: no I/O.
//!
//! Every output type serialises to the same JSON the TS functions return, which the golden test
//! (tests/golden.rs) checks page by page. [`js`] holds the JavaScript semantics this depends on.

pub mod facts;
pub mod js;
pub mod mirror;
pub mod quest_guide;
pub mod quests;
pub mod sections;
pub mod wikitext;

pub use facts::{PageFacts, extract_facts};
pub use mirror::{classify, is_quest_folder, is_quick_guide, page_path};
pub use quest_guide::{
    QuestDetails, QuestSteps, all_steps, quest_details, quest_steps, walkthrough_steps,
};
pub use sections::{
    OUT_OF_DATE, Section, guide_skill, notice_sections, out_of_date_sections, own_text,
    quest_order, sections_of, training_methods,
};
pub use wikitext::{ConvertOptions, ConvertedPage, convert_fragment, convert_wikitext};
