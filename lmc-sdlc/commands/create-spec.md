---
description: Turn an idea into a specification — you answer its open decisions, each shown with its impact on the code. Feeds /lmc-sdlc:plan.
argument-hint: <idea> | <idea-file.md> | <slug>
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/scripts/lmc *), AskUserQuestion, Agent, Skill
---
Arguments: $ARGUMENTS

Run this command. The shell changes nothing in the text between the two `LMC_IDEA`, so write the arguments there as the human typed them.

```sh
"${CLAUDE_PLUGIN_ROOT}/scripts/lmc" spec - <<'LMC_IDEA'
<the arguments>
LMC_IDEA
```

- The human asked in a sentence of their own, and did not type this command: that sentence is the idea, whole, with every step they asked for. Never pass only a file they named.
- A file that the human names as background, such as a handover: add `--source "<file>"` for each one. Leave its text out of the idea. Only a file that the human gives alone is the idea itself.
- A refusal says that the idea names an open session: show it and end your turn. Add `--new` only when the human then says that they want another session.
- Options go on the first line, after the `-`. The human may type `--target`, `--ref`, `--source`, `--new` or `--slug` with the idea or the slug. Put them on the first line too. Leave them out of the text: lmc reads no option there.
- A text that has a line `LMC_IDEA` of its own: write it to a file, and put the file's path between the two in its place.
- For a long idea, add `--slug` with 2 to 4 words that name it: `--slug french-greeting`.
- When the idea names another repository to build in, add `--target "<folder>"`. For each folder to read only, add `--ref "<folder>"`. Give absolute paths: the shell does not expand `~` in quotes.
- A folder the human names later: run `"${CLAUDE_PLUGIN_ROOT}/scripts/lmc" spec <slug>` with `--target` or `--ref`.
- Stay in the folder Claude Code started in: never `cd` for lmc. When a refusal tells you to put `LMC_ROOT` before the command, keep it on every later one, and on the `init` of the plan that follows.

The human can also say something between two questions:

- An instruction about the spec: run `"${CLAUDE_PLUGIN_ROOT}/scripts/lmc" spec note <slug> -` with the same heredoc. Write down what the human said and nothing else, and never give it only to an agent. An answer to a question is not a note: only the pop-up takes it.
- They want to change an answer, also when they say so in their own words at the closing question: run `"${CLAUDE_PLUGIN_ROOT}/scripts/lmc" spec reopen <slug> <id>...` with the id of each such decision, before the command `after` names. The closing question lists the ids. The human gives the new answers in the pop-up that follows: never choose one for them.
- They take an instruction back, also in their own words at a question: run `"${CLAUDE_PLUGIN_ROOT}/scripts/lmc" spec forget <slug> -` with the same heredoc, before the command `after` names. Write each such instruction on a line of its own, exactly as the closing question shows it. When you do not know its text, run it with your best guess: the refusal lists them all. When they take back only a part of one, take the whole line back and give the rest again with `spec note`.
- They give a session up, or the arguments are `close <slug>`: run `"${CLAUDE_PLUGIN_ROOT}/scripts/lmc" spec close <slug>`. The human confirms in the pop-up.
- Several changes at once go in one call, because each call sends a griller: name every id, and for an instruction end with `-` and the same heredoc (`spec reopen <slug> D2 D3 - <<'LMC_IDEA'`). Several instructions go in one `spec note`, with an empty line between them: each can then be taken back alone.
- The human types an answer in the chat, or says continue, after a pop-up closed: run `"${CLAUDE_PLUGIN_ROOT}/scripts/lmc" spec <slug>` at once and ask what it returns. Say that only the pop-up takes an answer. Never pick the typed answer for them.

It prints one JSON verdict. Do every entry of `actions` in order, then run the command `after` names and read its verdict the same way. Run lmc alone, never in the same message as another tool call.

| `kind` | Do |
|---|---|
| `agent` | Show `message` first. Call `Agent` with `subagent_type` = `agent`, `description` and `prompt` verbatim, and `run_in_background` = `false`. Agents listed together go in one message, so they run in parallel. When an agent runs in the background all the same, end your turn: its hand-back wakes you. |
| `ask` | Show `intro` verbatim if present. Call `AskUserQuestion` with `questions` exactly as given, and never pass `answers`. A hook records each answer: record nothing yourself and reword nothing. When the pop-up closes with no answer, show `if_closed` and end your turn: do not ask again by yourself. |
| `skill` | Call `Skill` with `skill` and `args`. |

Without `after`: show `message`, or `reason`, verbatim. When there is no `actions` either, end your turn.

`waiting` means that an agent of the session is still at work: the griller, or one of the research agents that read before it. When you know that every one of them has ended, that the human stopped it, or that you never started it, run the command once more with `--again`. Never use `--again` while one is at work: lmc would go on without it, or start a second one.
