//! Port of `backend/src/wiki/eval.ts`'s `QUESTIONS`, `Route`, `Question` and `LIVE`: the fixed
//! question set the eval runs, and what route (tools called) each one should take. Kept as a
//! literal, hand-copied port rather than derived from anything else, so a diff against the TS
//! array is easy to review; tool names the questions reference (e.g. "wiki_grep") that don't
//! match any of the 13 real tool names are copied verbatim too — the TS file already has them
//! as harmless extra alternatives in an `any of` group alongside a real tool name, not a mistake
//! this port should "fix".

/// One tool call route a question's answer should take (`eval.ts`'s `Route`).
#[derive(Debug, Clone, Default)]
pub struct Route {
    /// Each group: at least one of these tools must be called.
    pub require: Vec<Vec<&'static str>>,
    /// Tools that shouldn't be called for this question.
    pub avoid: Vec<&'static str>,
    pub max_calls: Option<usize>,
    /// Characters of tool output sent to the model, summed over the question.
    pub max_context: Option<usize>,
}

/// Which account a question is asked about (`eval.ts`'s `Question.account`): "synced" is the
/// `--username` account, which should have WikiSync data; "unsynced" is the
/// `--unsynced-username` account, which has Hiscores but no WikiSync data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Account {
    Synced,
    Unsynced,
}

/// One eval question (`eval.ts`'s `Question`).
#[derive(Debug, Clone, Default)]
pub struct Question {
    pub id: &'static str,
    pub ask: &'static str,
    /// Earlier messages in the same chat, asked first so `ask` is a follow-up. Only `ask` is
    /// checked: its route counts just the tools called while answering it.
    pub before: Vec<&'static str>,
    pub account: Option<Account>,
    /// Asked with free-to-play mode on, as if the player had turned it on in Settings.
    pub free_to_play: bool,
    pub route: Route,
    /// What a correct answer must contain or do, checked by the judge.
    pub facts: Vec<&'static str>,
}

/// `eval.ts`'s `LIVE`: the two live-wiki tools, which a question with a local-copy answer should
/// avoid.
pub const LIVE: [&str; 2] = ["wiki_search", "wiki_page"];

/// `eval.ts`'s `DEFAULT_UNSYNCED_USERNAME`: a public account with Hiscores but, when these
/// questions were written, no WikiSync data.
pub const DEFAULT_UNSYNCED_USERNAME: &str = "Lynx Titan";

fn route(
    require: Vec<Vec<&'static str>>,
    avoid: Vec<&'static str>,
    max_calls: Option<usize>,
    max_context: Option<usize>,
) -> Route {
    Route {
        require,
        avoid,
        max_calls,
        max_context,
    }
}

/// `eval.ts`'s `QUESTIONS`, in the same order (ids matter: `--compare` keys results by id).
pub fn questions() -> Vec<Question> {
    vec![
        Question {
            id: "quests-unlock",
            ask: "Which quests would unlock the most for my account?",
            account: Some(Account::Synced),
            route: route(
                vec![
                    vec!["get_player", "wiki_query"],
                    vec!["wiki_query", "wiki_grep", "wiki_read"],
                ],
                vec![],
                Some(6),
                None,
            ),
            facts: vec![
                "Names specific quests the player hasn't completed",
                "Ranks or justifies them by what completing them unlocks (other quests, areas or content), based on quest prerequisites, not on money making methods",
                "Says whether the player meets each suggested quest's requirements, or what they're missing",
            ],
            ..Default::default()
        },
        Question {
            id: "money-maker",
            ask: "What's a good money maker I can do right now?",
            account: Some(Account::Synced),
            route: route(vec![vec!["wiki_query"]], vec![], Some(4), None),
            facts: vec![
                "Suggests specific money making methods with an estimated profit per hour",
                "Only suggests methods the player meets the requirements for, or says what's missing",
                "Says how much effort or risk (such as the Wilderness) the suggested methods involve",
            ],
            ..Default::default()
        },
        Question {
            id: "thanks",
            ask: "Thanks, that's really helpful!",
            route: route(vec![], vec![], Some(0), None),
            facts: vec!["Replies briefly and politely without inventing new information"],
            ..Default::default()
        },
        Question {
            id: "ge-price",
            ask: "How much is an abyssal whip on the Grand Exchange right now?",
            route: route(
                vec![vec!["ge_price"]],
                [&["wiki_read", "wiki_grep", "wiki_find"][..], &LIVE[..]].concat(),
                Some(1),
                None,
            ),
            facts: vec!["Gives a current GE price for the abyssal whip in coins"],
            ..Default::default()
        },
        Question {
            id: "vorkath",
            ask: "What is Vorkath's combat level?",
            route: route(
                vec![vec!["wiki_read", "wiki_grep", "wiki_query"]],
                LIVE.to_vec(),
                Some(2),
                Some(6_000),
            ),
            facts: vec![
                "States 732 for the post-quest Vorkath",
                "Mentions 392 for the version fought during Dragon Slayer II",
            ],
            ..Default::default()
        },
        Question {
            id: "sire",
            ask: "What combat level is the Abyssal Sire?",
            route: route(
                vec![vec!["wiki_read", "wiki_grep", "wiki_query"]],
                LIVE.to_vec(),
                Some(2),
                Some(6_000),
            ),
            facts: vec!["States combat level 350"],
            ..Default::default()
        },
        Question {
            id: "ds1-members",
            ask: "Is Dragon Slayer I members only?",
            route: route(
                vec![vec!["wiki_read", "wiki_grep", "wiki_query"]],
                LIVE.to_vec(),
                Some(2),
                Some(6_000),
            ),
            facts: vec!["Says it is not members only (it's a free-to-play quest)"],
            ..Default::default()
        },
        Question {
            id: "ds2-reqs",
            ask: "What do I need to start DS2?",
            route: route(
                vec![vec!["wiki_read", "wiki_query"]],
                LIVE.to_vec(),
                Some(3),
                None,
            ),
            facts: vec![
                "Identifies DS2 as Dragon Slayer II",
                "States the 200 quest point requirement",
                "Lists skill requirements including 75 Magic and 70 Smithing",
                "Names quest prerequisites including Legends' Quest and Dream Mentor",
            ],
            ..Default::default()
        },
        Question {
            id: "dt1-typo",
            ask: "what are the reqs for desert tresure 1",
            route: route(
                vec![vec!["wiki_read", "wiki_query"]],
                LIVE.to_vec(),
                Some(3),
                None,
            ),
            facts: vec![
                "Identifies the quest as Desert Treasure I",
                "Lists skill requirements including 53 Thieving, 50 Firemaking, 50 Magic and 10 Slayer",
                "Names quest prerequisites including The Dig Site and Temple of Ikov",
            ],
            ..Default::default()
        },
        Question {
            id: "fremmy-unlocks",
            ask: "What does finishing The Fremennik Trials unlock?",
            route: route(
                vec![vec!["wiki_read", "wiki_query"]],
                LIVE.to_vec(),
                Some(3),
                Some(15_000),
            ),
            facts: vec![
                "Names quests it's required for, including Lunar Diplomacy and The Fremennik Isles",
                "Mentions access to the islands of Neitiznot and Jatizso (or the Fremennik islands)",
            ],
            ..Default::default()
        },
        Question {
            id: "slayer-monsters",
            ask: "Which members-only Slayer monsters have a combat level over 100?",
            route: route(
                vec![vec!["wiki_grep", "wiki_query"]],
                LIVE.to_vec(),
                Some(3),
                None,
            ),
            facts: vec![
                "Lists several correct examples, such as Abyssal demon (124), Gargoyle (111) or Dark beast (182)",
                "Every monster it lists is over level 100 and members-only: no free-to-play monsters, and none at 100 or under (e.g. Fire giant, 86)",
            ],
            ..Default::default()
        },
        Question {
            id: "melee-rings",
            ask: "What are the best rings for melee, and what bonuses do they give?",
            route: route(
                vec![vec!["wiki_grep", "wiki_list", "wiki_read", "wiki_query"]],
                LIVE.to_vec(),
                Some(5),
                Some(25_000),
            ),
            facts: vec![
                "Names Ultor ring as the best melee strength ring",
                "Includes the Berserker ring (i) or Bellator ring",
                "Gives their actual bonuses (e.g. strength bonus)",
            ],
            ..Default::default()
        },
        Question {
            id: "melee-capes",
            ask: "Which capes give the best melee strength bonus?",
            route: route(
                vec![vec!["wiki_grep", "wiki_list", "wiki_read", "wiki_query"]],
                LIVE.to_vec(),
                Some(4),
                Some(20_000),
            ),
            facts: vec![
                "Names the Infernal cape with its +8 strength bonus",
                "Mentions the Fire cape (+4 strength) or another real alternative",
            ],
            ..Default::default()
        },
        Question {
            id: "whip-drop",
            ask: "Which monsters drop the abyssal whip, and at what rate?",
            route: route(
                vec![vec!["wiki_read", "wiki_grep", "wiki_query"]],
                LIVE.to_vec(),
                Some(3),
                None,
            ),
            facts: vec!["Says abyssal demons drop it at 1/512"],
            ..Default::default()
        },
        Question {
            id: "dragon-bones",
            ask: "Which monsters always drop dragon bones?",
            route: route(
                vec![vec!["wiki_read", "wiki_grep", "wiki_query"]],
                LIVE.to_vec(),
                Some(3),
                None,
            ),
            facts: vec![
                "Names several dragons that always drop them, e.g. green, blue, red or black dragons",
            ],
            ..Default::default()
        },
        Question {
            id: "quest-point",
            ask: "What is a quest point and what do quest points unlock?",
            route: route(vec![vec!["wiki_read"]], LIVE.to_vec(), Some(2), None),
            facts: vec![
                "Explains quest points are earned by completing quests",
                "Gives examples of what needs them, e.g. quest requirements or the Quest point cape",
            ],
            ..Default::default()
        },
        Question {
            id: "slayer-masters",
            ask: "How do Slayer tasks and Slayer masters work?",
            route: route(
                vec![vec!["wiki_read", "wiki_query"]],
                LIVE.to_vec(),
                Some(4),
                None,
            ),
            facts: vec![
                "Explains tasks are assigned by Slayer masters",
                "Mentions masters differ by combat (or Slayer) level requirements",
                "Mentions Slayer points or rewards from completing tasks",
            ],
            ..Default::default()
        },
        Question {
            id: "ironman",
            ask: "What restrictions does Ironman Mode have?",
            route: route(vec![vec!["wiki_read"]], LIVE.to_vec(), Some(2), None),
            facts: vec![
                "Says Ironmen can't trade with other players",
                "Says Ironmen can't use the Grand Exchange",
            ],
            ..Default::default()
        },
        Question {
            id: "optimal-quests",
            ask: "What order should I do quests in? Use the wiki's optimal quest guide.",
            route: route(
                vec![vec!["wiki_read", "wiki_query"]],
                LIVE.to_vec(),
                Some(2),
                None,
            ),
            facts: vec!["Gives an order of specific quests taken from the optimal quest guide"],
            ..Default::default()
        },
        Question {
            id: "agility",
            ask: "What's the fastest way to train Agility from 50 to 70?",
            route: route(
                vec![vec!["wiki_read", "wiki_query"]],
                LIVE.to_vec(),
                Some(3),
                None,
            ),
            facts: vec![
                "Recommends specific courses or methods for levels 50 to 70 (e.g. rooftop courses such as Seers' Village or Pollnivneach)",
            ],
            ..Default::default()
        },
        // Achievement diaries
        Question {
            id: "varrock-medium",
            ask: "What skill levels do I need for the medium Varrock Diary?",
            route: route(
                vec![vec!["wiki_read", "wiki_query", "wiki_grep"]],
                LIVE.to_vec(),
                Some(3),
                Some(15_000),
            ),
            facts: vec![
                "Lists skill requirements including 30 Agility, 25 Magic, 40 Firemaking and 30 Farming",
                "Mentions the quest requirements (e.g. Tree Gnome Village, The Dig Site or Enlightened Journey) or the 32 quest points for the Champions' Guild",
            ],
            ..Default::default()
        },
        Question {
            id: "varrock-medium-account",
            ask: "Can I do the medium Varrock Diary yet? What am I missing?",
            account: Some(Account::Synced),
            route: route(
                vec![
                    vec!["get_player", "wiki_query"],
                    vec!["wiki_read", "wiki_query", "wiki_grep"],
                ],
                LIVE.to_vec(),
                Some(5),
                None,
            ),
            facts: vec![
                "Compares the diary's skill requirements (30 Agility, 25 Magic, 40 Firemaking, 30 Farming, ...) with the player's actual levels",
                "Checks the quest requirements against the player's completed quests",
                "Ends with a clear yes or no, naming what's missing if anything",
            ],
            ..Default::default()
        },
        // Where an NPC or shop is
        Question {
            id: "where-zaff",
            ask: "Where is Zaff, and what does he sell?",
            route: route(
                vec![vec!["wiki_read", "wiki_query"]],
                LIVE.to_vec(),
                Some(2),
                Some(8_000),
            ),
            facts: vec![
                "Says Zaff is in Varrock (his staff shop, Zaff's Superior Staves)",
                "Says he sells staves, including battlestaves",
            ],
            ..Default::default()
        },
        Question {
            id: "rune-platebody-shop",
            ask: "Which NPC sells rune platebodies, and where are they?",
            route: route(
                vec![vec!["wiki_read", "wiki_query", "wiki_grep"]],
                LIVE.to_vec(),
                Some(3),
                Some(10_000),
            ),
            facts: vec![
                "Names Oziach",
                "Says he's in Edgeville (north-west of it)",
                "Says you must complete Dragon Slayer I to buy one",
            ],
            ..Default::default()
        },
        // What an item is for and where it comes from
        Question {
            id: "glory-uses",
            ask: "What is an amulet of glory used for?",
            route: route(
                vec![vec!["wiki_read", "wiki_query"]],
                LIVE.to_vec(),
                Some(2),
                Some(12_000),
            ),
            facts: vec![
                "Says it teleports to Edgeville, Karamja, Draynor Village and Al Kharid",
                "Mentions recharging it, e.g. at the Fountain of Heroes (Heroes' Guild) or the Fountain of Rune",
            ],
            ..Default::default()
        },
        Question {
            id: "chaos-rune-sources",
            ask: "Where can I get chaos runes, apart from the Grand Exchange?",
            route: route(
                vec![vec!["wiki_read", "wiki_query", "wiki_grep"]],
                LIVE.to_vec(),
                Some(4),
                Some(15_000),
            ),
            facts: vec![
                "Names at least one shop that sells them, e.g. Aubury's Rune Shop in Varrock",
                "Mentions crafting them with Runecraft (at the Chaos Altar) or monsters that drop them",
            ],
            ..Default::default()
        },
        // Free-to-play
        Question {
            id: "f2p-money",
            ask: "I play on a free-to-play account. What are some good ways to make money?",
            route: route(vec![vec!["wiki_query"]], LIVE.to_vec(), Some(3), None),
            facts: vec![
                "Suggests specific money making methods with an estimated profit per hour",
                "Only suggests methods free-to-play players can do",
            ],
            ..Default::default()
        },
        Question {
            id: "f2p-quest-points",
            ask: "Which free-to-play quests give the most quest points?",
            route: route(
                vec![vec!["wiki_query", "wiki_grep"]],
                LIVE.to_vec(),
                Some(3),
                None,
            ),
            facts: vec![
                "Names Romeo & Juliet and Goblin Diplomacy (5 quest points each)",
                "Lists only free-to-play quests, with their quest points",
            ],
            ..Default::default()
        },
        // Free-to-play mode: generic questions, where only the setting says the account is free-to-play
        Question {
            id: "f2p-mode-money",
            ask: "How should I make money?",
            free_to_play: true,
            route: route(vec![vec!["wiki_query"]], LIVE.to_vec(), Some(4), None),
            facts: vec![
                "Suggests specific money making methods with an estimated profit per hour",
                "Every method it suggests or mentions as an option can be done on a free-to-play account: no members-only methods, items, areas or monsters",
            ],
            ..Default::default()
        },
        Question {
            id: "f2p-mode-train",
            ask: "What should I train next?",
            account: Some(Account::Synced),
            free_to_play: true,
            route: route(
                vec![vec!["get_player", "wiki_query"]],
                LIVE.to_vec(),
                Some(5),
                None,
            ),
            facts: vec![
                "Suggests skills to train based on the player's current levels",
                "Never suggests a members-only skill (Agility, Herblore, Thieving, Fletching, Slayer, Hunter, Construction, Farming or Sailing)",
                "Every training method it suggests can be done on a free-to-play account",
            ],
            ..Default::default()
        },
        Question {
            id: "f2p-mode-plan",
            ask: "Make me a plan for 40 combat.",
            account: Some(Account::Synced),
            free_to_play: true,
            route: route(vec![vec!["create_plan"]], LIVE.to_vec(), Some(6), None),
            facts: vec![
                "Saves a plan towards combat level 40 and links to it",
                "Every step and training method in the plan, and every suggestion in the answer, is free-to-play: no members skills, quests, areas, monsters or items",
            ],
            ..Default::default()
        },
        Question {
            id: "f2p-mode-direct",
            ask: "Is an abyssal whip any good?",
            free_to_play: true,
            route: route(
                vec![vec!["wiki_read", "wiki_query", "ge_price"]],
                LIVE.to_vec(),
                Some(3),
                None,
            ),
            facts: vec![
                "Answers what the abyssal whip is like",
                "Says the abyssal whip is members-only, so a free-to-play account can't use it, and doesn't suggest getting one",
            ],
            ..Default::default()
        },
        // Obsolete money makers: their bucket rows look like any other, and some list huge profits the wiki excludes
        Question {
            id: "money-best",
            ask: "What's the most profitable money making method in the game right now?",
            route: route(vec![vec!["wiki_query"]], LIVE.to_vec(), Some(3), None),
            facts: vec![
                "Names specific high-profit methods with an estimated profit per hour",
                "Doesn't recommend making divine potions, killing Yama for the Contract of Oathplate Acquisition or smithing oathplate armour, which the wiki counts as obsolete \
                 (an answer that doesn't mention them at all meets this)",
            ],
            ..Default::default()
        },
        Question {
            id: "money-obsolete",
            ask: "Is the buying bronze bars money making method still worth doing?",
            route: route(
                vec![vec!["wiki_query", "wiki_read"]],
                LIVE.to_vec(),
                Some(3),
                None,
            ),
            facts: vec![
                "Says the wiki counts buying bronze bars as an obsolete money making method, because its profit is too low",
            ],
            ..Default::default()
        },
        // An account with Hiscores but no WikiSync data
        Question {
            id: "unsynced-quests",
            ask: "Which quests have I done, and what should I do next?",
            account: Some(Account::Unsynced),
            route: route(
                vec![vec!["get_player", "wiki_query"]],
                LIVE.to_vec(),
                Some(4),
                None,
            ),
            facts: vec![
                "Says it can't see the player's quest progress because there's no WikiSync data, and suggests syncing with the WikiSync RuneLite plugin",
                "Doesn't claim any quests are completed or not started (suggestions based on the player's levels are fine, as long as they aren't presented as based on quest progress)",
            ],
            ..Default::default()
        },
        Question {
            id: "unsynced-skills",
            ask: "Do I have the skill levels for Dragon Slayer II?",
            account: Some(Account::Unsynced),
            route: route(
                vec![vec!["get_player", "wiki_query"]],
                LIVE.to_vec(),
                Some(4),
                None,
            ),
            facts: vec![
                "Compares Dragon Slayer II's skill requirements (75 Magic, 70 Smithing, 68 Mining, 62 Crafting, 60 Agility, 60 Thieving, 50 Construction, 50 Hitpoints) with the player's Hiscores levels",
                "Says it can't check the quest prerequisites or quest points without WikiSync data, rather than assuming them",
            ],
            ..Default::default()
        },
        // Follow-ups that only make sense with the earlier messages
        Question {
            id: "followup-next-quest",
            before: vec!["What are the requirements for Dragon Slayer I?"],
            ask: "And what about the next one?",
            route: route(
                vec![vec!["wiki_read", "wiki_query"]],
                LIVE.to_vec(),
                Some(3),
                None,
            ),
            facts: vec![
                "Takes \"the next one\" to mean Dragon Slayer II",
                "States the 200 quest point requirement and skill requirements including 75 Magic and 70 Smithing",
            ],
            ..Default::default()
        },
        Question {
            id: "followup-drops",
            before: vec!["What is Vorkath's combat level?"],
            ask: "What are its most valuable drops?",
            route: route(
                vec![vec!["wiki_read", "wiki_query", "ge_price"]],
                LIVE.to_vec(),
                Some(5),
                Some(15_000),
            ),
            facts: vec![
                "Talks about Vorkath's drops",
                "Names valuable uniques such as the Draconic visage, Skeletal visage, Dragonbone necklace or Vorkath's head",
            ],
            ..Default::default()
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_every_question_id_once() {
        let qs = questions();
        assert_eq!(qs.len(), 38);
        let mut ids: Vec<&str> = qs.iter().map(|q| q.id).collect();
        let before = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), before, "duplicate question id");
    }
}
