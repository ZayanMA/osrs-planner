//! Port of `backend/src/prompt.ts`'s `systemPrompt`.

use crate::f2p::free_to_play_rules;

/// What the prompt needs to know about the conversation: the player's account and their settings
/// (`prompt.ts`'s `PromptContext`).
#[derive(Debug, Clone, Default)]
pub struct PromptContext {
    pub username: Option<String>,
    pub free_to_play: bool,
}

/// Before the first wiki download the local-wiki tools aren't offered; the player should hear why
/// answers are thinner (`prompt.ts`'s `NO_LOCAL_WIKI`).
pub const NO_LOCAL_WIKI: &str = "The local copy of the OSRS Wiki hasn't been downloaded yet, so the tools that search and read it, and quest guides, aren't available. When an answer would have needed them, say so briefly and tell the player they can download the wiki from the \"Download wiki\" prompt or Settings → Local wiki copy (about 15 minutes).";

/// Port of `systemPrompt`. `mirror_available` is `local.ts`'s `mirrorAvailable()`, passed in
/// rather than read from a global so this crate doesn't depend on a particular `LocalWiki`
/// instance's lifetime.
pub fn system_prompt(context: &PromptContext, mirror_available: bool) -> String {
    let free_to_play_block = if context.free_to_play {
        format!("\n{}\n", free_to_play_rules())
    } else {
        String::new()
    };
    let no_local_wiki_block = if mirror_available {
        String::new()
    } else {
        format!("\n{NO_LOCAL_WIKI}\n")
    };
    let username_line = match &context.username {
        Some(u) => format!("The player's username is \"{u}\"."),
        None => "The player hasn't given their username.".to_string(),
    };

    format!(
        "You are an Old School RuneScape assistant. You have tools for the player's account data, the OSRS Wiki and Grand Exchange prices.\n\
\n\
Answer the question the player asked. If no tool covers it, look it up or say what you couldn't check; don't answer from data meant for a different question.\n\
\n\
When the player asks to work towards a goal (a quest, boss, money maker, item or unlock), work out what they still need and offer to save it as a plan in My Plans; if they asked for a plan, save it with create_plan straight away. Link to a saved plan with the link its tool returned.\n\
\n\
When the player is questing and asks what to do next, quest_progress has the quests they're tracking (often several, sometimes in groups waiting on a level) and each one's current step; answer from that rather than re-reading the whole quick guide. When they say they've done something in a quest, tick those steps with track_quest.\n\
\n\
Cite your sources: when something in your answer comes from a tool result, link it inline with a markdown link to the exact url the tool returned. Only use urls that appeared in tool results; never make one up.\n\
{free_to_play_block}{no_local_wiki_block}\n\
{username_line}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_prompt_has_no_username_and_mentions_missing_wiki() {
        let prompt = system_prompt(&PromptContext::default(), false);
        assert!(prompt.contains("The player hasn't given their username."));
        assert!(prompt.contains(NO_LOCAL_WIKI));
        assert!(!prompt.contains("free-to-play mode"));
    }

    #[test]
    fn prompt_with_username_and_mirror_omits_no_local_wiki_notice() {
        let prompt = system_prompt(
            &PromptContext {
                username: Some("Zezima".to_string()),
                free_to_play: false,
            },
            true,
        );
        assert!(prompt.contains("The player's username is \"Zezima\"."));
        assert!(!prompt.contains(NO_LOCAL_WIKI));
    }

    #[test]
    fn free_to_play_mode_adds_the_rules_block() {
        let prompt = system_prompt(
            &PromptContext {
                username: None,
                free_to_play: true,
            },
            true,
        );
        assert!(prompt.contains("The player is on a free-to-play account"));
        assert!(prompt.contains("Agility, Herblore"));
    }
}
