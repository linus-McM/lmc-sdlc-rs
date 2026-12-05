# lmc-sdlc

A Claude Code plugin that implements a specification using the CHECKPOINT framework (`../checkpoint-implementation-spec.html`). You give it a specification. It plans the work and draws the plan in draw.io. It then asks you every open question and ambiguity. Once you approve the plan, it builds it task by task until the work is complete. Gates (hooks) decide pass or fail; the model is never asked to decide that.

```
spec.md ─▶ /lmc-sdlc:plan ─▶ plan.json ─▶ draw.io diagram ─▶ open questions ─▶ approval
                                        ▲               │                 │
                                        └── planner revises with your answers
approval ─▶ /lmc-sdlc:run ─▶ for each ready task: worker ▶ check gate ▶ fresh reviewer
        ─▶ verify (all checks) ─▶ FINAL review ─▶ tier routing: 0 / 1 / 2 human sign-offs ─▶ done
```

## Install

```sh
claude plugin marketplace add ~/lmc-sdlc-rs
claude plugin install lmc-sdlc@lmc-sdlc-rs
```

To try it without installing, run `claude --plugin-dir ~/lmc-sdlc-rs/lmc-sdlc`.

The plugin needs `git`, Rust 1.80 or later (`cargo`), and the `drawio` skill in `~/.claude/skills/drawio`. If that skill is missing, the plugin uses its own deterministic layout. The draw.io desktop app is optional; it opens the diagram and exports it.

No build step: `scripts/lmc` is a launcher that builds the Rust binary (`scripts/lmc-bin`) on first use, and again whenever a file under `cli/` is newer than it. A SessionStart hook runs it, so the first build (about a minute, then seconds) happens when the session opens. If cargo is missing, an existing binary still runs. The gate hooks never build: their 10-second timeout is shorter than a release build, so they run the binary that exists, and the next `.checkpoint/lmc` call or session start rebuilds it.

## Use

```
/lmc-sdlc:plan docs/my-feature-spec.md     # plan, diagram, questions, approval; stops at approval
/lmc-sdlc:plan                             # resume the plan in progress
/lmc-sdlc:run                              # build the approved plan until done; resumes where it stopped
/lmc-sdlc:run status
```

`/lmc-sdlc:plan` drives `lmc next --stage plan`. Once you approve, it returns a `handoff` action and ends; it never starts the build. `/lmc-sdlc:run` drives `lmc next --stage build`. Before approval it refuses and points back to `/lmc-sdlc:plan`. If you withdraw approval during the build (`replan`), planning goes back to `/lmc-sdlc:plan`. `lmc` stores the stage, so every `lmc next` keeps it.

Every decision is a question in Claude Code (AskUserQuestion). You never leave the session, and nothing needs a restart.

## How it maps to CHECKPOINT

| CHECKPOINT | lmc-sdlc |
|---|---|
| L5 coordinator (§11.3) | The session running the commands. It plans, delegates, judges and routes, and never edits code. |
| L4 workers | The `planner` agent (writes plan.json) and the `worker` agent (one task each); both run on Opus 5.5. |
| L3 gates (§4) | PreToolUse: no code edits before approval; `.checkpoint/` is gate-owned; pre-filled AskUserQuestion answers and forged hook calls denied. PostToolUse: flags files outside the plan. SubagentStop: a worker cannot stop until its task check passes, and the reviewer's verdict is written to the ledger from the hook payload. Stop: the session cannot end while the build has work it can do. |
| Ledger (V-7) | `.checkpoint/log.jsonl`, append-only and written only by `lmc`. |
| Job manifest (§7) | `.claude/jobs/<slug>.yaml`, generated at approval. |
| Irreversibility test (§6.1) | Each irreversible action in the plan needs a deny or ask rule. If the plan names none, the action becomes a question for you. |
| Never guess (J-4) | Uncovered requirements, placeholder checks, `TBD`/`TODO` text and the planner's assumptions all become questions. |
| Review (§10) | The `reviewer` agent runs on Fable 5.2 with Read/Grep/Glob only and fresh context. It judges each task, then the whole change. |
| Return cap (§11.3) | After 3 failed reviews a task is escalated and waits for you. |
| Tiers (R-3..R-5) | Tier 0 completes on a PASS. Tier 1 needs 1 human sign-off and tier 2 needs 2 distinct humans (you type your name when asked). |

## Mechanical, not prose

The procedure lives in the `lmc` binary (Rust, `cli/`), not in the command markdown. `lmc next` is the state machine: it returns the exact `actions` the session performs. Each action is one of these kinds:

- `agent`: spawn this agent with this prompt
- `skill`: invoke `drawio` with these args
- `ask`: these questions, with these options
- `run`: run this command
- `open`
- `wait_human`
- `handoff`: the plan is approved; `/lmc-sdlc:run` builds it
- `done`

The commands only execute them and call `lmc next` again. Prompts, question options, retry caps, diagram fallback, review routing and tier routing are all code.

## `.checkpoint/` protection

No sandbox. `lmc init` adds two permission denies to `.claude/settings.json`, and three layers do the rest:

| Layer | What | Stops |
|---|---|---|
| Permission | `permissions.deny: Edit(/.checkpoint/**)`, `Edit(~/.lmc/**)` | Claude's Edit and Write tools |
| Hook | PreToolUse on Bash | A command that names `.checkpoint` and is not a bare `.checkpoint/lmc ...` call or a plain read |
| Seal | `~/.lmc/seals/<project>` holds a hash of state and ledger, rewritten only by `lmc` | Anything that slips past both, such as a script that writes there. `lmc` sees the broken seal, stops, and asks you whether to accept the files as they are or abandon. |

The seal detects tampering but does not prevent it. For unattended or untrusted jobs, add the CHECKPOINT sandbox yourself (§5).

## Human-only decisions

Approval, sign-off, retrying escalated tasks, replanning, abandoning and accepting a broken seal are all questions `lmc next` asks you through AskUserQuestion. Pick an option, or type your own answer: before approval, typed text is a change request; at sign-off, it is your name.

Claude cannot answer for you:

1. Each question carries a tag `[lmc <id>]`. Only the PostToolUse hook on AskUserQuestion records the answer to it, from the event Claude Code sends after you answer. It reads `tool_response.answers`, then `tool_input.answers`, then `"<question>"="<answer>"` pairs in the result text. If the event names the question but carries no answer, the ledger gets a `human-unread` row listing the event's keys.
2. The PreToolUse hook denies an AskUserQuestion call that arrives with `answers` already filled in, and any shell call to `lmc hook`.
3. A hook decision holds in every permission mode, including bypass.

Not yet verified live: headless `claude -p` has no AskUserQuestion, so the hook path is covered by tests that replay its event. Run one plan interactively to confirm it.

## Files

| Path | Written by | Holds |
|---|---|---|
| `lmc/<slug>/spec.md` | `lmc init` | A copy of your specification |
| `lmc/<slug>/plan.json` | `planner` agent | The plan, which is the source of truth (pinned at approval) |
| `lmc/<slug>/plan.md` | `lmc check` | A readable view of the plan |
| `lmc/<slug>/plan.drawio` | `drawio` skill or `lmc diagram` | The diagram, recoloured by task status during the build |
| `.checkpoint/state.json` | `lmc` | Phase, task states, answers, approval hashes |
| `.checkpoint/log.jsonl` | `lmc` | The ledger |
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
(cd cli && cargo test)                     # 26 end-to-end tests; human answers replay the hook event
(cd cli && cargo clippy --all-targets -- -D warnings)
scripts/lmc --version                      # rebuilds scripts/lmc-bin if cli/ changed
claude plugin validate lmc-sdlc
```
