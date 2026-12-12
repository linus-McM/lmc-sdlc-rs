---
description: Turn an idea into a specification — you answer its open decisions, each shown with its impact on the code. Feeds /lmc-sdlc:plan.
argument-hint: <idea> | <idea-file.md> | <slug>
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/scripts/lmc *), AskUserQuestion, Agent, Skill
---
Arguments: $ARGUMENTS

Run `"${CLAUDE_PLUGIN_ROOT}/scripts/lmc" spec '<arguments>'`. It prints one JSON verdict. Do every entry of `actions` in order, then run the command `after` names and read its verdict the same way. Run lmc alone, never in the same message as another tool call.

| `kind` | Do |
|---|---|
| `agent` | Call `Agent` with `subagent_type` = `agent`, `description` and `prompt` verbatim, and `run_in_background` = `false`. |
| `ask` | Show `intro` verbatim. Call `AskUserQuestion` with `questions` exactly as given, and never pass `answers`. A hook records each answer: record nothing yourself and reword nothing. |
| `skill` | Call `Skill` with `skill` and `args`. |

Without `after`: show `message`, or `reason`, verbatim. When there is no `actions` either, end your turn.
