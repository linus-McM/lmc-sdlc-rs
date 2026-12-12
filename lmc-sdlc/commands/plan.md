---
description: Plan a specification through the CHECKPOINT framework — plan, draw.io diagram, open questions, your approval. Stops at approval; /lmc-sdlc:run builds it.
argument-hint: <spec-path> | <slug> | status
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/scripts/lmc *), Bash(.checkpoint/lmc *), Bash(open *), AskUserQuestion, Agent, Skill
---
Arguments: $ARGUMENTS

- `status`: run `.checkpoint/lmc status` and show its `message`. Stop.
- A spec path: run `"${CLAUDE_PLUGIN_ROOT}/scripts/lmc" init <spec-path>`, then the loop. Add `--no-worktree`, `--branch <name>` or `--kind <batch|experiment>` only when the human asked for it. When the verdict has `worktree.message`, show it verbatim before the loop. When it has `actions`, do them, then do what its `after` says.
- The slug of an active feature: the loop for that feature.
- Nothing: the loop (it resumes the plan in progress).

## Loop
With a slug, or once a verdict names a command that ends with `--feature <slug>`, end every `.checkpoint/lmc` command with `--feature <slug>`.

Run `.checkpoint/lmc next --stage plan`. It prints one JSON verdict. Do every entry of `actions` in order, then run `.checkpoint/lmc next --stage plan` again. Stop only at `wait_human`, `handoff` or `done`. Run `lmc next` alone: never in the same message as another tool call, and only after the result of every action is back.

| `kind` | Do |
|---|---|
| `agent` | Call `Agent` with `subagent_type` = `agent`, `description` and `prompt` verbatim, and `run_in_background` = `false`. Claude Code may still run it in the background: in the interactive terminal it runs every agent there. Agents listed together go in one message, so they run in parallel. If one runs in the background anyway, end your turn and do not run `lmc next` until it has ended: a `[Subagent hand-back]` message is that agent's result and its end, so run `lmc next` then, and wait for no other notice. Do not repeat or summarise a reply: a hook has already recorded the result. |
| `skill` | Call `Skill` with `skill` and `args`. If the skill is missing, run `fallback`. |
| `run` | Run `command` with Bash, exactly as given, with `timeout` = `timeout_ms`. A failing exit is data for the next `lmc next`, not a stop. |
| `open` | Run `command`. If that fails, show `message`. |
| `ask` | Show `intro` verbatim if present. Call `AskUserQuestion` with `questions` exactly as given, and never pass `answers`. A hook records every answer from the human's reply: record nothing yourself, and never reword a question, because an answer counts only for the exact text. |
| `wait_human` | Show `message` verbatim, then end your turn. When the human replies, run the matching entry of `commands` (`change` with their words, or `resume`). That command prints a verdict too: do its `actions` in order, then do what its `after` says. |
| `handoff` | Show `message` verbatim and end your turn. Do not start the build: the human runs `command`. |
| `done` | Report `report`: tasks, returns, `replans` and `changes` when present (how often the plan was changed after approval, and by which changes), reviews, every entry of `findings` (what the reviews left open), sign-offs, every entry of `files` (what changed or is new), of `deleted` (what the change removed) and of `other_files` when present (changed or new files no task lists, such as what a check wrote), of `earlier_files` when present (files that were already uncommitted when this feature began: not its work), `commit` verbatim (nothing is committed for the human), `worktree.message` verbatim when present (where the work is, and what its pre-merge gate said), the ledger and the diagram path. Then end your turn: start nothing else, and never run `lmc init` in the turn that reached `done`. |

When the plan is approved and the human asks to change it, run `.checkpoint/lmc replan '<what they want changed, in their words>'`, or `.checkpoint/lmc replan` when they did not say what. It asks them to confirm. Then do what its `after` says.

When `ok` is false, show `reason` and end your turn. A refused `init` means another feature is active: do not plan, build or finish anything in this turn. Only when the human then says to abandon that feature, run the refusal's `abandon` command; it asks them to confirm.

Rules:
- Never edit under `.checkpoint/`.
- Never answer a question for the human, and never pass `answers` to AskUserQuestion.
- When a hook denies a command, do what its message says; never look for another way to the same effect.
- Run `.checkpoint/lmc` bare: no `cd`, no `$(...)`, no redirect into a file.
