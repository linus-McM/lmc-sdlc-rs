# lmc-sdlc

A Claude Code plugin that implements a specification using the CHECKPOINT framework (`../checkpoint-implementation-spec.html`). This README describes what the plugin does today. `../03-lmc-sdlc-spec.md` is the target design; its opening section lists what the plugin implements and what it does not yet. You give it a specification. It plans the work and draws the plan in draw.io. It then asks you every open question and ambiguity. Once you approve the plan, it builds it task by task until the work is complete. Gates (hooks) decide pass or fail; the model is never asked to decide that.

```
spec.md ─▶ /lmc-sdlc:plan ─▶ plan.json ─▶ draw.io diagram ─▶ open questions ─▶ approval
                                        ▲               │                 │
                                        └── planner revises with your answers
approval ─▶ /lmc-sdlc:run ─▶ for each ready task: worker ▶ check gate ▶ fresh reviewer
                            (a step the plan gives to you: you do it ▶ check gate ▶ fresh reviewer)
        ─▶ verify (all checks) ─▶ FINAL review ─▶ tier routing: 0 / 1 / 2 human sign-offs ─▶ done
```

## Install

```sh
claude plugin marketplace add ~/lmc-sdlc-rs
claude plugin install lmc-sdlc@lmc-sdlc-rs
```

To try it without installing, run `claude --plugin-dir ~/lmc-sdlc-rs/lmc-sdlc`.

The plugin needs `git` and Rust 1.80 or later (`cargo`). `lmc` lays out the plan diagram itself, deterministically, at no cost to the session's context. To have the `drawio` skill (`~/.claude/skills/drawio`) draw it, set `LMC_DIAGRAM=skill` in the session's environment; that cost about 10,000 tokens of context for one drawing in a measured run, and after two drawings that fail `lmc diagram --check` the plugin uses its own layout. The draw.io desktop app is optional; it opens the diagram and exports it.

No build step: `scripts/lmc` is a launcher that builds the Rust binary (`scripts/lmc-bin`) on first use, and again whenever a file under `cli/` is newer than it. A SessionStart hook runs it, so the first build (about a minute, then seconds) happens when the session opens. If cargo is missing, an existing binary still runs. The gate hooks never build: their 10-second timeout is shorter than a release build, so they start `scripts/lmc-bin` directly; a stale binary is rebuilt by the next `.checkpoint/lmc` call or session start. If the binary is missing, a hook in a project without an active feature (none started, or the last one done or abandoned) does nothing; with an active feature, the PreToolUse hook blocks every gated tool call, `.checkpoint/lmc` calls included, with one line that says so, and the other hooks stay silent, until a new session builds lmc.

## Use

```
/lmc-sdlc:plan docs/my-feature-spec.md     # plan, diagram, questions, approval; stops at approval
/lmc-sdlc:plan                             # resume the plan in progress
/lmc-sdlc:run                              # build the approved plan until done; resumes where it stopped
/lmc-sdlc:run status
```

`/lmc-sdlc:plan` drives `lmc next --stage plan`. Once you approve, it returns a `handoff` action and ends; it never starts the build. `/lmc-sdlc:run` drives `lmc next --stage build`. Before approval it refuses, points back to `/lmc-sdlc:plan` and changes nothing: an open approval question stays open, and `/lmc-sdlc:plan` asks it again. If you withdraw approval during the build (`replan`), planning goes back to the plan stage: the session that asked you pauses with "Say what to change" (unless you said the change with your request: `lmc replan '<change>'` shows it in the confirmation and records it once you confirm), records your change with `lmc change`, and goes on with `lmc next --stage plan` until you approve again; a later `/lmc-sdlc:run` before that approval is refused as always. A task that ran when you replanned is pending again, with a `task-reset` row in the ledger. The new approval question says what the new plan removed, added and changed against the plan you approved before, and which passed tasks stay passed. It names every passed task that is built again, and, when a changed requirement is the cause, which tasks cite it: ask for the change as a new requirement to keep them passed. A passed task stays passed when the new plan asks of it exactly what the old one did (same requirements with the same text, files, order, check and notes) and every task it builds on stays passed too. A global rule is no part of a task: a new or changed one sends no passed task back, and the final checks and the FINAL review test it; every other pass is discarded with a `task-reset` row, and the task is built again. Nothing is committed, so the tree still holds the work of the tasks that came after it: the worker and the reviewer of a task are told which other tasks already have work in its files (`keep_work_of`), and that work stays. `lmc verify` still runs every task check, and the FINAL review reads the whole change. `lmc` stores the stage, so every `lmc next` keeps it. `/lmc-sdlc:run status` says, before approval, how many tasks the plan has and how many open questions wait for your answer.

One feature is active at a time. `/lmc-sdlc:plan <spec>` while another feature is being planned or built is refused: the refusal names that feature and says to finish it (`/lmc-sdlc:plan` or `/lmc-sdlc:run`) or to tell Claude to abandon it, and the turn ends there; it does not go on with the other feature's build. `/lmc-sdlc:plan` with the active feature's own spec is not refused: its plan loop goes on. After a feature is done, the next one starts clean: every decision, review, return count and report reads only the ledger rows of its own feature, from its own `init` on, and decision ids count on across features (`approve-1` is asked once per repository), so an answer you gave for one feature is never taken for another.

Every open point of the plan and every decision is a question in Claude Code (AskUserQuestion). You never leave the session, and nothing needs a restart. Open points come at most four to a pop-up, and each pop-up says where it is in the count ("Questions 1 to 4 of 12"). Each open point is headed by the planner's short name for its subject. The planner's assumptions are not open points, and the count leaves them out. An option's label is a short phrase; when the planner's wording is longer than the label, the full wording is its description. The approval question itself lists the plan's tasks with their files, each check of 60 characters or fewer (a longer one is in `plan.md`), any irreversible action with its rule and the task that performs it, the plan's assumptions, and the path of `plan.md`. The assumptions come under the heading "Assumptions (<n>), approved with the plan", each in full on a line of its own; the one approval covers them all. Above eight, the question shows the first eight and says how many more are in `plan.md`, which lists every one. To reject an assumption, do not approve: type what to change, as for any change. The planner revises the plan, and the next approval question shows the new list. The `approve` row in the ledger counts the assumptions (`assumptions`), and its `hash` pins the plan that holds them. A task that is your own step is marked "(your step, no agent)". After a change you asked for, the count of open points starts again at 1, and the approval question says which requirements and tasks carry the change. The count also starts again when the planner has revised the plan for your answers ("Question 1 of 1 after your answers").

The first sign-off question says what you sign, as a short list: how many tasks passed and how often one was returned (counted from the ledger over the whole feature, as in `status` and the final report: a Retry or a new approval does not reset the count), how often the plan was changed after its first approval and by which of your changes, the verify result, each review verdict, who ran each irreversible action, and the review findings that were not fixed, each in full, once, with its file and line. The question prints the first six of them; when there are more, it says how many more each task has and tells you to read them in `lmc/<slug>/signoff.md` before you sign. That file holds the same brief with every finding, whatever their number. A later sign-off question (the second signer, or after "Not yet" or a refused name) is short: it says how many sign-offs are still needed and from whom, and points at that file. What you must know to answer is in the question itself, never only in the line above it: which tasks are stuck and why, why the build cannot continue, and that a name was refused. A question you have not answered stays open: `lmc next` returns the same question, with the same id, until you answer it. Only "Not yet" pauses; the pause message says where the plan is (`plan.md`, or `signoff.md` once the sign-off was asked), and the ledger gets a `resume` row when you continue.

**Interruptions.** You can stop a build at any point (Esc, close Claude Code, or ask Claude to stop) and go on later with `/lmc-sdlc:run`, in the same session or a new one. The ledger says that it happened:

- A `stop` row (`hold`) is written when a turn ends while the build still has work: the Stop hook blocks the end of a turn, to keep the loop going; when the turn tries to end again and nothing was built since that block (the ledger has no new row), it lets it end and records where the build stood. A turn that did build since is blocked again. A coordinator whose agent runs in the background ends its turn the same way and is woken by the agent's notification.

- A `session` row is written when another Claude Code session than the one before goes on with the feature (its first `lmc next`; `lmc status` alone takes nothing over). It names both sessions, the tasks that were in progress and the question that was open when the session before ended.
- An `interrupt` row is written when you send a message in the same session while a task is in progress or a question is open: the turn before did not end by itself. A background agent's notification or message, which Claude Code delivers as a prompt, is not a message from you and writes no row.
- A worker that was cut off before its check passed is started again. The ledger gets a `task-resume` row, and no return is counted: an interruption is not a failed attempt. Without a `session` or `interrupt` row, a worker that ends with no passing check still counts as a return.
- A worker that was cut off after its check passed left no report. If the task's files are as that check saw them, the review goes on, and the reviewer and the workers of dependent tasks read a `task-report` row written by `lmc` (`"by": "lmc"`) that says so. If the files have changed since, `lmc` has the check run again first.
- A question that was open is asked again, with the same id.

`/lmc-sdlc:run <spec-path>` builds the plan that is already approved: the command takes no spec path, says so, and goes on with the build. `/lmc-sdlc:run status` shows the status; while the build has work it can do, the session then goes on with the build.

The feature has one name: the spec's first heading. The planner's `title` in `plan.json` is not shown.

`lmc` never commits. The final report lists every changed or new file that a task lists in `files`, every file the change removed in `deleted`, and every other changed or new file in `other_files` (what a check wrote, such as bytecode), and says that committing is left to you. A file that was already uncommitted when the feature began, and that no task lists, is in `earlier_files`: it is an earlier feature's work or your own, not this one's.

The feature's slug is the spec's file name (`docs/slugify-spec.md` gives `slugify-spec`). When the file name says nothing (`spec.md`, `README.md`), it is the spec's first heading. It is at most 24 characters and is cut at a word. An accent is dropped and its letter kept (`überblick spec.md` gives `uberblick-spec`).

## How it maps to CHECKPOINT

| CHECKPOINT | lmc-sdlc |
|---|---|
| L5 coordinator (§11.3) | The session running the commands. It plans, delegates, judges and routes, and never edits code. |
| L4 workers | The `planner` agent (writes plan.json) and the `worker` agent (one task each); both run on Opus 5.5. |
| L3 gates (§4) | PreToolUse: no code edits before approval (a denied Edit, Write or NotebookEdit leaves a `pre-approval-edit` row; a retry of the same denial adds none); `.checkpoint/` is gate-owned; pre-filled AskUserQuestion answers, stale lmc questions and forged hook calls denied; from approval until the feature ends, a tool call that an irreversible action's `deny` rule names is denied, and one an `ask` rule names is handed to you (Bash and connector calls, `mcp__*`). PostToolUse: flags files outside the plan. A Bash command names no file, so the tree is compared before and after it: a project file it changed before approval is a `pre-approval-edit` failure, and one outside the plan during the build is a `plan-sync` failure, as for Edit and Write; the caller is told to take the change back. SubagentStop: a worker cannot stop until its task check passes, and its closing note is kept as a `task-report` row; a planner's, worker's or reviewer's final message over its limit (300, 600 and 2,000 characters) is sent back, at most twice, with a `reply-size` row in the ledger; and the reviewer's verdict is written to the ledger from the hook payload, with the project's absolute path taken out of every finding; a PASS with a failed criterion or a finding that is not a nit is recorded as a FAIL. Stop: a turn cannot end while the build has work it can do, unless it tries twice in a row with nothing recorded in between (you asked to stop, or the coordinator waits for an agent in the background); the ledger then gets a `stop` row. UserPromptSubmit and PreToolUse: record an interruption as a `session` or `interrupt` row (see "Interruptions" under Use). |
| Ledger (V-7) | `.checkpoint/log.jsonl`, append-only and written only by `lmc`. A `rule` row records each irreversible rule that came into force at approval, and each tool call a rule denied (`fail`) or handed to you (`ask`); `rule-end` records that the rules went out of force. A `pre-approval-edit` row (`fail`) records a code edit before approval: its detail is the file, `tool` names the tool, and `denied: true` marks an Edit, Write or NotebookEdit that was refused and never ran; a Bash row has no `denied`, as its write happened and was taken back. The same denial twice in a row is one row. A `human` row records your answer to an lmc question, with the question's `kind`: a "Not yet" is `hold`, any other answer `pass`. An `irreversible` row records that an irreversible action's task passed: the action, the task, the rule, who performed it (`human` or `agent`), the `task-check` row that verified it and, for your own step, the row of your "Done". A `signoff` row records a sign-off: `pass` with the typed name and its `evidence` (see Tiers), or `fail` for a refused name. A `done` row closes a completed feature with its tier and signers; `abandon` closes an abandoned one with the phase it stopped in and each task's status. The confirmation says beforehand that the files it built stay uncommitted in the working tree. |
| Job manifest (§7) | `.claude/jobs/<slug>.yaml`, generated at approval. It lists each irreversible action with its rule and task. |
| Irreversibility test (§6.1) | Each irreversible action in the plan needs a rule, `deny <permission rule>` or `ask <permission rule>`, and names the task that performs it (or none). The permission rule is a Claude Code tool rule such as `Bash(python3 -m app migrate:*)` or `mcp__claude_ai_Gmail__send_message`; `lmc` rejects a rule it cannot enforce. If the plan names no rule, Deny or Ask is a question for you, and the planner's rule must start with your choice. At approval `lmc` adds each rule to `permissions.deny` or `permissions.ask` of `.claude/settings.json`, and the PreToolUse hook enforces it as well, in every permission mode. When the feature completes, is abandoned or is replanned, `lmc` takes out the rules it added. See "Steps you do yourself". |
| Never guess (J-4) | Placeholder checks and `TBD`/`TODO` text become questions. The planner never guesses silently. Where the spec and the code leave open something you can observe, it asks a question when there are two or more real options; when there is one sensible reading, it takes it and states it as an assumption. The approval question lists every assumption, and the approval covers them; to reject one, you type what to change. A choice of implementation goes in the task's notes. A state written when each assumption was asked on its own still reads: a rejected one the plan still holds goes back to the planner. A requirement no task cites is a planner error and goes back to the planner, unless it is marked `"global": true`: a rule that limits the whole change is shown to every worker and reviewer as a constraint, tested once in the final checks and judged by the FINAL review. You are never asked whether to drop a spec rule. An answer to a planner's question goes back to the planner before approval; a choice the answer left open comes back to you as an assumption in the approval question. |
| Review (§10) | The `reviewer` agent runs on Fable 5.2 with Read/Grep/Glob only and fresh context. It judges each task, then the whole change, against the plan's requirements and against `spec.md` itself: a spec rule the work breaks fails the review even when the plan dropped it. Your answers, above all a change you asked for before approval, outrank the spec text where the two differ; answers are kept in time order (`seq`), and where two disagree the later one wins. A task passes when it meets its requirements, the spec and your answers: an edge case that none of them names is a `nit`, which you read before sign-off, unless ordinary use loses data or, at tier 2, it can lose data, money or access. On a retry the reviewer is shown what the earlier reviews returned (`earlier_findings`) and judges those fixes first. |
| Return cap (§11.3) | After 3 failed reviews a task is escalated and waits for you. The question lists each stuck task and why it is stuck: every failed requirement and every finding of the review that made it stuck, each whole. If a task waits for your decision, type it in place of an option: `lmc` then asks once how to use your words. "Retry with it" starts the stuck tasks again and gives the words to each worker and reviewer as `decision`, which closes a finding they settle; "Replan with it" withdraws the approval and records them as a change (`C<n>`) for the planner. After your Retry the worker still gets that failure (`last_failure`); a failure from before the task passed, or from before a new approval, is not shown again. |
| Tiers (R-3..R-5) | Tier 0 completes on a PASS. Tier 1 needs 1 human sign-off and tier 2 needs 2 sign-offs under different names (you type your name when asked). Names are compared without case, spacing and punctuation, so `dana  okafor.` does not count beside `Dana Okafor`; a refused name is said in the next question. `lmc` cannot verify who typed a name: a name is typed text, and "different people" means different names. One person can still type two different names, so two sign-offs are two people only if your team makes them so: the tier rests on the honesty of the people who sign. As evidence, not as proof, each sign-off row in the ledger also records `evidence`: `git_user`, the project's `git config user.name` (left out when there is none), and `os_user`, the operating-system user that runs `lmc`. No e-mail address is recorded. Nothing is refused because of the evidence: two sign-offs from one machine carry the same evidence. The first sign-off question says this in one sentence. |

## Mechanical, not prose

The procedure lives in the `lmc` binary (Rust, `cli/`), not in the command markdown. `lmc next` is the state machine: it returns the exact `actions` the session performs. Each action is one of these kinds:

- `agent`: spawn this agent with this prompt, in the foreground (`run_in_background` is false): the loop goes on when its result is back
- `skill`: invoke `drawio` with these args (only with `LMC_DIAGRAM=skill`)
- `ask`: these questions, with these options
- `run`: run this command
- `open`
- `wait_human`
- `handoff`: the plan is approved; `/lmc-sdlc:run` builds it
- `done`

The commands only execute them and call `lmc next` again. Prompts, question options, retry caps, the diagram, review routing and tier routing are all code.

The session's context stays small because the actions point at work and do not carry it. A worker's prompt names its task, and the worker reads it with `lmc task show <id>`. A reviewer's prompt names three files: the task file and the changes file that `lmc` wrote under `lmc/<slug>/review/`, and the spec. The task file holds the requirements, the constraints, the answers, the recorded check and the worker's closing note, so a reviewer reads neither `plan.md` nor the ledger. A reviewer replies with one JSON object, which a hook records: the ids of the requirements that pass, and detail only for what fails. A planner replies with one line, the task count, and a worker with at most three short sentences (400 characters is the aim, 600 the limit); a hook sends a longer reply back. A sign-off brief is sent once: a second sign-off question points at `signoff.md`. The planner is sent only the answers the plan does not hold yet, and revises `plan.json` with Edit. `lmc verify` names a final check by its number (`F1`, as in `plan.md`) and prints a command only when it fails, with the last 8 lines of its output (the ledger keeps 20). The worker agent declares the six tools it needs and inherits no others.

The SubagentStop hook records a worker's report and a reviewer's verdict from the agent's final message. An agent started in the background (the default of the interactive terminal) hands its report back through `SubagentHandback` instead: when the final message holds no verdict and no `TASK:` or `BLOCKED:` line, the hook reads the message of the agent's last handback from that agent's own transcript, and takes the agent's role from the event. Every agent is still asked to run in the foreground. When two reviews of one task in a row end with no verdict recorded, `lmc next` stops sending the reviewer: it pauses, writes a `review-lost` row, and says what is missing. Say continue to review again. Until then every `lmc next`, in any session, repeats why the build is paused.

## Steps you do yourself

No agent can run an action that a `deny` rule stops. When the plan still needs such a step, for example a migration the spec requires, the planner gives its task `"by": "human"`; a step outside the repo, such as a prune of a server path, lists no files. `lmc` rejects a plan in which a worker's task performs a denied action. For such a task `lmc` sends no worker. When the agents have no work left, it asks you ("Your step") which steps are yours, with the task's notes and the path of `plan.md`. Do the step, then pick "Done": `lmc` runs the task's check itself, and a fresh reviewer then judges the result as for any task. If the check fails, the step is yours again and the next question says what the check printed; no return is counted. "Not yet" pauses, and "Replan" withdraws approval.

## `.checkpoint/` protection

No sandbox. `lmc init` adds two permission denies to `.claude/settings.json`, and three layers do the rest. It also lists its working paths (`.checkpoint/`, `lmc/`, `.claude/jobs/`, and `.claude/settings.json` when it created that file) in `.git/info/exclude`, so `git status` shows only your project and a check such as "no new files outside src/" needs no exemption for them.

| Layer | What | Stops |
|---|---|---|
| Permission | `permissions.deny: Edit(/.checkpoint/**)`, `Edit(~/.lmc/**)` | Claude's Edit and Write tools |
| Hook | PreToolUse on Bash | A command that names `.checkpoint` and is not a bare `.checkpoint/lmc ...` call (by the relative path, or by this project's absolute path) or a plain read. `2>&1` and a pipe into a reader such as `tail` are allowed; a redirect into a file is not. The refusal quotes the whole command and says how to run it. |
| Seal | `~/.lmc/seals/<project>` holds a hash of state and ledger and of each ledger row, rewritten only by `lmc` | Anything that slips past both, such as a script that writes there. `lmc` sees the broken seal, records a failed `seal` row, stops, and asks you whether to accept the files as they are or abandon; the question names what changed (state.json, the first edited ledger row, or rows added or removed), and the `reseal` row records what you accepted. |

The seal detects tampering but does not prevent it. For unattended or untrusted jobs, add the CHECKPOINT sandbox yourself (§5).

## Human-only decisions

The plan's open questions, approval, confirming a step you did yourself, sign-off, retrying stuck tasks, replanning, abandoning and accepting a broken seal are all questions `lmc next` asks you through AskUserQuestion. Pick an option, or type your own answer: before approval, typed text is a change request; at sign-off, it is your name; on the question about stuck tasks, it is your decision, and one more question asks whether to retry with it or to replan with it. On a blocked build or a broken seal, typed text is not used: Claude says so and ends the turn, and saying continue asks the question again.

Claude cannot answer for you:

1. Each decision carries a tag `[lmc <id>]`. Only the PostToolUse hook on AskUserQuestion records the answer to it, from the event Claude Code sends after you answer. It reads `tool_response.answers`, then `tool_input.answers`, then `"<question>"="<answer>"` pairs in the result text. If the event names the question but carries no answer, the ledger gets a `human-unread` row listing the event's keys. If it answers a tagged question that `lmc` is not waiting on, the ledger gets a `human-stale` row, nothing changes, and the hook tells Claude that the answer was not used.
2. A plan question carries no tag. The same hook records its answer, matched by the question's exact text, as a `human` row with `kind: answer`: a picked label is stored as the planner's full option, typed words as you typed them. There is no command that records an answer. An answer to a reworded question matches nothing: the ledger gets a `human-unmatched` row and the hook tells Claude to ask the questions exactly as given.
3. The PreToolUse hook denies an AskUserQuestion call that arrives with `answers` already filled in (before approval for every question, afterwards for every tagged one), a tagged question that is not the one `lmc` is waiting on (a stale question never reaches you), and any shell call to `lmc hook` or `lmc-bin hook`.
4. A hook decision holds in every permission mode, including bypass.

Verified live in the interactive terminal UI: after you answer, Claude Code sends a PostToolUse event for AskUserQuestion that carries the same object, keyed by the full question text, in both `tool_response.answers` and `tool_input.answers` (`{"<question> [lmc approve-3]": "Approve"}`), and the hook writes the `human` row from it. The tests replay that event shape and the two older ones.

## Files

| Path | Written by | Holds |
|---|---|---|
| `lmc/<slug>/spec.md` | `lmc init` | A copy of your specification |
| `lmc/<slug>/plan.json` | `planner` agent | The plan, which is the source of truth (pinned at approval). If it or the spec copy changes after approval, a failed `tamper` row records it, the build stops, and the question names the changed fields and offers to restore the approved version (a `restore` row); a passing `tamper` row records a plan put back by hand |
| `lmc/<slug>/plan.md` | `lmc next` | A readable view of the plan: each task as a list with its files, its notes for the worker and its check in a code block; the final checks numbered `F1`, `F2`, … |
| `lmc/<slug>/plan.drawio` | `lmc`, or the `drawio` skill with `LMC_DIAGRAM=skill` | The diagram, recoloured by task status during the build. `lmc` redraws its own layout; in a skill drawing it recolours the task nodes and leaves the rest as drawn. |
| `lmc/<slug>/review/<id>.json`, `<id>.patch` | `lmc next` | What a reviewer reads: the task with its requirements, the global constraints, its recorded check and the worker's closing note, and the diff of its files against the approved commit. A new file is named, not copied. A file the change deletes is named with its line count, and its content is not copied. `FINAL.json` holds every requirement, every task, the verify row and the findings the task reviews left open; `FINAL.patch` holds the whole change. A diff holds the lines a change removed, so `lmc` deletes each `.patch` when its review is recorded, and every one when the feature ends. |
| `lmc/<slug>/signoff.md` | `lmc next` | What is signed: the brief of the first sign-off question |
| `.checkpoint/state.json` | `lmc` | Phase, task states, answers, approval hashes |
| `.checkpoint/log.jsonl` | `lmc` | The ledger. A `task-check` or `verify` row carries `files_sha`, a hash of the files it ran on: nothing is committed during a build, so the commit alone does not identify the code. |
| `.checkpoint/lmc` | `lmc init` | A shim, so agents call the CLI by a fixed path |
| `.claude/jobs/<slug>.yaml` | `lmc` at approval | The CHECKPOINT job manifest |

## What this plugin does not set up

The plugin adds no project policy, isolation or Code Mode. Set up CHECKPOINT §5, §6, §8 and §9 yourself in `.claude/settings.json` and `~/.claude/settings.json`:

- auto mode;
- deny rules for secrets and connector sends;
- the sandbox (§5);
- cloud sessions for long jobs.

## Develop

```sh
(cd cli && cargo test)                     # 77 end-to-end tests; human answers replay the hook event
(cd cli && cargo clippy --all-targets -- -D warnings)
scripts/lmc --version                      # rebuilds scripts/lmc-bin if cli/ changed
claude plugin validate lmc-sdlc
```
