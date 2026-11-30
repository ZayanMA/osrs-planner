# Measuring answer quality

## Wiki eval

`npm run wiki:eval` (from the repo root) runs a fixed set of questions through the default provider. It uses your Claude usage like any other chat.

A question passes only if:

- the AI took a sensible route: the right tools, no live-wiki lookups for pages the copy has, and within a budget of calls and context, and
- a judge model finds the answer covers the question's key facts and actually answers what was asked.

The questions cover quests, bosses, drops, gear, concepts, achievement diaries, where NPCs and shops are, item uses and sources, free-to-play, and follow-ups that only make sense after an earlier message.

| Option | What it does |
|---|---|
| `-- --username <RSN>` | Include the questions about your account |
| `-- --unsynced-username <RSN>` | Account to use for questions about an account without WikiSync data (default `Lynx Titan`, Hiscores only) |
| `-- --repeat 3` | Ask each question several times and report pass rates, since a single run is noisy |
| `-- --judge-model <model>` | Judge model (default `claude-haiku-5-5`) |
| `-- --compare <before.json> <after.json>` | Print a per-question Markdown table of pass rate, calls and context between two saved runs, for PR descriptions |

Results are saved in `data/wiki-eval/`, including the trimmed tool results the judge saw, so verdicts can be checked by hand.

Published numbers in issues and PRs use the Claude Code provider with `claude-sonnet-5-5`, judged by `claude-haiku-5-5`, at `--repeat 3`.

## Sync tests

The wiki sync is checked offline by `cargo test -p planner-wiki`, part of `cargo test --all`, so CI runs it on every change. It runs syncs against a small fake wiki in a temporary folder and fails if an incremental sync (after edits, moves, deletions, redirect changes or a failed run) leaves the files, index or database different from a fresh full sync of the same pages.
