---
description: Build an approved CHECKPOINT plan task by task until done. Resumes the build where it stopped. Plan and approve first with /lmc-sdlc:plan.
argument-hint: "[<slug>|status|waiting|shelve|unshelve <slug>|signals|ladder [set <key> <value>]|revert <slug>|decide <slug>|impossible [show <id>|rerun <id> [input]|export]]"
allowed-tools: Bash(.checkpoint/lmc *), Bash(open *), AskUserQuestion, Agent, Skill
---
Arguments: $ARGUMENTS

- `status`: run `.checkpoint/lmc status` and show its `message`. Then stop. If a hook then says the build loop is not complete, say in one line that the build goes on, and do the loop.
- `signals`: run `.checkpoint/lmc signals` and show what it prints. Then stop.
- `revert <slug>`: run `.checkpoint/lmc revert <slug>`, do its `actions`, then do what its `after` says.
- `decide <slug>`: run `.checkpoint/lmc decide <slug>`, then do what its `after` says.
- `shelve`, or words that ask to set the feature aside for now: run `.checkpoint/lmc shelve`, do its `actions`, then do what its `after` says: the human confirms, and the next verdict sets it aside. When `ok` is false, show `reason`. Add `--stopped` only when every agent you started has ended or the human stopped it.
- `unshelve <slug>`: run `.checkpoint/lmc unshelve <slug>` and show its `message` or `reason`. Then stop.
- `waiting`, `ladder …`, `impossible …`: run `.checkpoint/lmc` with the same words. Show what it prints; if it has `actions`, do them, then do what its `after` says.
- The slug of an active feature: the loop for that feature, with `--feature <slug>` at the end of every `.checkpoint/lmc` command.
- Nothing: the loop. It starts the build of the approved plan, or resumes it where it stopped.
- A question or a request in the human's own words, with or without a file: run `.checkpoint/lmc status` and `.checkpoint/lmc waiting`, read what the question needs, and answer it. Change nothing, start nothing and ask no question of your own. Then run `.checkpoint/lmc pause` alone, show its `message`, and end your turn: the build waits until they run `/lmc-sdlc:run`.
- A spec path: `/lmc-sdlc:run` takes none. Say in one line that it builds the plan that is already approved and that `/lmc-sdlc:plan <spec-path>` plans a spec. Then do the loop: it resumes the build, or its `reason` says why there is nothing to build. Never tell the human to run the command again when you go on with the loop.

## Loop
Run `.checkpoint/lmc next --stage build` with Bash `timeout` = 600000, and `lmc resume` too: before the first task and after each batch of tasks, it runs the project's baseline itself. It prints one JSON verdict. The human approved the plan and waits for a pull request: never stop to ask whether to go on. Do every entry of `actions` in order, then run `.checkpoint/lmc next --stage build` again. Stop only at `wait_human` or `done`. Run `lmc next` alone: never in the same message as another tool call, and only after the result of every action is back.

When the human runs `/lmc-sdlc:run`, run `lmc next` at once, whatever is at work: after Esc, after a pause, and while an agent or the verification still runs in the background. Do not look first for what is running, with any tool. `lmc next` knows what it sent: it starts no agent a second time, and its verdict says what to show.

| `kind` | Do |
|---|---|
| `agent` | Call `Agent` with `subagent_type` = `agent`, `description` and `prompt` verbatim, and `run_in_background` = `false`. Claude Code may still run it in the background: in the interactive terminal it runs every agent there. Agents listed together go in one message, so they run in parallel. A reply that says an agent was launched in the background is not its result: in the turn that launched it, and in a turn its hand-back began, do not run `lmc next` until every agent you launched has ended (it would send the agent a second time). End your turn instead, and never sleep or poll for the agent: its hand-back or its notification wakes you. A `[Subagent hand-back]` message is that agent's result and its end. When every agent you started has handed back, run `lmc next`, and wait for no other notice; while one is still at work, end your turn again. Do not repeat or summarise a reply: a hook has already recorded the result. |
| `skill` | Call `Skill` with `skill` and `args`, and do what it says to its end. Then go on with the next action. If the skill is missing or fails, run `fallback`; when `fallback` is empty, go on with the next action. |
| `run` | Run `command` with Bash, exactly as given, with `timeout` = `timeout_ms`. A failing exit is data for the next `lmc next`, not a stop. If Claude Code moves the command to the background because it ran past the timeout, it is still running: never start it a second time. End your turn; its notification wakes you, and then you run `lmc next`. |
| `open` | Run `command`. If that fails, show `message`. |
| `ask` | Show `intro` verbatim if present. One pop-up can hold several questions: ask them in one call. When a question says a step is the human's to do, do not do the step yourself, and do not tick it in `your-steps.md`. Call `AskUserQuestion` with `questions` exactly as given, and never pass `answers`. A hook records every answer from the human's reply: record nothing yourself, and never reword a question, because an answer counts only for the exact text. |
| `wait_human` | Show `message` verbatim, then end your turn. When the human replies, run the matching entry of `commands` (`resume`, `replan`, `abandon`, or `change` with their words). That command prints a verdict too: do its `actions` in order, then do what its `after` says. |
| `handoff` | Show `message` verbatim and end your turn. |
| `done` | Report `report`: tasks, returns, `replans` and `changes` when present (how often the plan was changed after approval, and by which changes), `baseline` when present (the build began on a baseline that failed), reviews, every entry of `findings` (what the reviews left open), sign-offs, every entry of `files` (what changed or is new), of `deleted` (what the change removed) and of `other_files` when present (changed or new files no task lists, such as what a check wrote), of `earlier_files` when present (files that were already uncommitted when this feature began: not its work), `commit` verbatim (where the work is committed, and the pull request to review), `map` when present (the Floorplan page that shows the change, or why there is none), every entry of `decided` when present (what `lmc` decided without asking), `worktree.message` verbatim when present (where the work is, and what its pre-merge gate said), the `message` and `files` of every entry of `repos` when present (the work in a second repository), every entry of `open_steps` when present (steps the human left open), `notes` when present (what the human typed during the build), the ledger and the diagram path. Then end your turn: start nothing else, and never run `lmc init` in the turn that reached `done`. |

When `ok` is false, show `reason` and stop. If `.checkpoint/lmc` is missing, no feature is planned: say to run `/lmc-sdlc:plan <spec-path>` first.

When the human asks to change the plan during the build, at any point, run `.checkpoint/lmc replan '<what they want changed, in their words>'`, or `.checkpoint/lmc replan` when they did not say what. It asks them to confirm. Then do what its `after` says: the next verdict says how their change is recorded (`change`), and the loop goes on in the stage each `after` names until a `handoff`.

Rules:
- `lmc deliver` makes the commit, pushes the branch and opens the pull request. Do none of the three yourself, and never merge.
- Never edit under `.checkpoint/`.
- When the human asks in words to stop or pause for now, run `.checkpoint/lmc pause` alone, show its `message` in one line, then end your turn. It records the pause; `lmc next` then starts nothing until the human writes again, and a hand-back that wakes you is answered with the one line `lmc next` gives. Never run `lmc pause` unless the human asked: it refuses when the human has written nothing since the last `lmc next`.
- Never answer a question for the human, and never pass `answers` to AskUserQuestion.
- A turn that an agent's hand-back or a notification began does the loop and nothing else. A message of the human that they cut off with Esc, or that their `/lmc-sdlc:run` followed, is withdrawn: never go back to answer it in a later turn.
- When a hook denies a command, do what its message says; never look for another way to the same effect.
- Run `.checkpoint/lmc` bare: no `cd`, no `$(...)`, no redirect into a file.
