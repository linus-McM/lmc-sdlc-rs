---
description: Write a stretch brief from a roadmap or a backlog — the plan if building cost a tenth. Advice only; plans and builds nothing.
argument-hint: <roadmap-or-backlog.md>
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/scripts/lmc *), Agent
---
Arguments: $ARGUMENTS

Run `"${CLAUDE_PLUGIN_ROOT}/scripts/lmc" stretch <file>`. It prints one JSON verdict.

- With `actions`: call `Agent` for each, with `subagent_type` = `agent`, `description` and `prompt` verbatim, and `run_in_background` = `false`. Then run the command `after` names, and read its verdict the same way.
- Without `actions`: your last line is `message`, or `reason`, verbatim. End your turn. Start no plan.
