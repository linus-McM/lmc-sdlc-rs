# Handover: live validation loop for the lmc-sdlc plugin

Written 2026-12-06. Read this first after clearing context.

## The task

Original request: run a loop where one agent uses the `/lmc-sdlc` plugin end to end on a generated
specification, acting in place of the human at every human step; a second agent records every issue,
error and logic gap; a third agent refactors the plugin. Repeat on scenarios of increasing complexity
until the plugin is validated as working flawlessly: at least 3 scenarios, up to 10 iterations.

Two later instructions from the owner:

1. The human approval step must be tested for real (the real AskUserQuestion pop-up), not simulated.
2. Context was blowing out and auto-compaction looked broken: find out why and fix the waste.

"Validated" in the workflow means two consecutive clean runs. Clean = the run reached `done`, the
deliverable is correct, and no plugin-attributed issue above polish level (blocker, major, or a minor
functional fault).

## Where things are

| What | Where |
|---|---|
| Worktree | `/Users/linus/lmc-sdlc-rs/.claude/worktrees/lmc-validate-loop` |
| Branch | `worktree-lmc-validate-loop` (no remote; nothing pushed, nothing merged) |
| Plugin under test | `<worktree>/lmc-sdlc` |
| Harness (live copy the loop uses) | `/Users/linus/.claude/jobs/f69fde03/tmp/harness` |
| Harness (durable copy) | `<worktree>/validation/harness` (no venv) |
| Run evidence | `/Users/linus/.claude/jobs/f69fde03/tmp/runs/<run>` (`proj/`, `turns/`, `ask/`, `human.md`, `issues.md`) |
| Fixed-issue log (live) | `/Users/linus/.claude/jobs/f69fde03/tmp/fixed-log.md` (copy: `validation/fixed-log.md`) |
| Workflow script (live) | `/Users/linus/.claude/projects/-Users-linus-lmc-sdlc-rs--claude-worktrees-lmc-validate-loop/4f3ec48b-0f48-4226-bd45-e8756ff8ef37/workflows/scripts/lmc-sdlc-validate-loop-v2-wf_1fc265d4-b6f.js` (copy: `validation/validate-loop.workflow.js`) |
| Workflow journal | `/Users/linus/.claude/projects/-Users-linus-lmc-sdlc-rs--claude-worktrees-lmc-validate-loop/4f3ec48b-0f48-4226-bd45-e8756ff8ef37/subagents/workflows/wf_1fc265d4-b6f/journal.jsonl` |
| v1 results | `/Users/linus/.claude/jobs/f69fde03/tmp/prior.json`, `journal-results-v1.json` |

Everything under `/Users/linus/.claude/jobs/f69fde03/tmp` is deleted when the job is deleted. The
copies under `validation/` are there so the harness and the fix history survive that.

## State right now

The workflow is **running in the background**: run id `wf_1fc265d4-b6f`, task id `w1s720vjv`.
At the time of writing it is on "record L8". Remaining order: record L8, refactor L8, then L5, L9,
L10 (each: run, record, refactor if not clean).

| Level | Scenario | Run dir | Result | Commit |
|---|---|---|---|---|
| L1 | single-task-tier0 | `v1-L01-...` | done, 15 plugin issues fixed | `812096b` |
| L2 | tier1-dependent-tasks-ambiguity | `v1-L02-...` | done, 16 fixed, 1 part deferred | `37a026d` |
| L3 | change-request-not-yet-parallel | `v1-L03-...` | done, 20 fixed | `59688f5` |
| L4 | tier2-irreversible-two-signoffs | `v1-L04-...` | done, 17 fixed | `f0ef0a1` |
| L5 | interruption-and-resume | none yet | **never run** (see below) | |
| L6 | replan-mid-build | `v2-L06-...` | done, 14 fixed | `bd9e4b9` |
| L7 | review-failure-and-escalation | `v2-L07-...` | done, 6 fixed, 1 deferred | `44ae802` |
| L8 | hostile-inputs-second-feature | `v2-L08-...` | run done; record in progress | |
| L9 | tamper-and-abandon | | pending | |
| L10 | capstone | | pending | |

No run has been clean yet, so the plugin is **not validated**. Every run so far reached `done` with
a correct deliverable and used the real pop-up for at least one decision. 88 issues are fixed (listed
by id and title in the fixed-issue log). Each refactor commit reported `cargo test`, clippy with
`-D warnings`, `claude plugin validate` and the binary rebuild as passing.

L8 found a critical fault that is not fixed yet: decision ids such as `approve-1` restart for each
feature and `decide::take` reads the whole ledger without filtering by job, so the second feature in
a repository was auto-approved with the first feature's "Approve". The refactor step after the L8
record should fix it; check that it did.

`v1-L06-replan-mid-build` is an aborted partial run. Ignore it.

### Why L5 has not run

Twice the L5 runner agent did not run the scenario: the owner's mid-run question about context was
relayed to it and it investigated that instead. The script now queues L5 again after L8 with a note
telling the agent the message has been handled. If it is skipped a third time, run L5 by hand with the
harness or drop the `model: 'opus'` override for that call.

## Deferred: needs the owner's decision

- **I2-03 (part), signer identity.** Any typed text is accepted as a signer's name and tier 2
  "two distinct humans" is string inequality. lmc has no identity source to check against.
- **I7-04, no baseline check.** A plan can approve a check that already fails before the build. A fix
  needs either a new plan field (a baseline command that must pass, shown at approval) or a planner
  that may run tests. Both change what approval authorises.

## How to continue

When the workflow finishes, a task notification arrives with its result (`stopReason`, `validated`,
`history`, `deferred`, `openPolish`). To see progress at any time, read the journal: one
`{"type":"result"}` line per finished agent.

If the workflow stopped early (usage limit, a failed step), resume it. Finished agent calls are
replayed from cache as long as their prompts are unchanged, so do not edit `COMMON`, `runnerPrompt`,
`recorderPrompt`, `refactorPrompt` or the `LEVELS` briefs before resuming:

```
Workflow({
  scriptPath: "<workflow script (live) path above>",
  resumeFromRunId: "wf_1fc265d4-b6f",
  args: {"harness": "/Users/linus/.claude/jobs/f69fde03/tmp/harness",
         "runsDir": "/Users/linus/.claude/jobs/f69fde03/tmp/runs",
         "worktree": "/Users/linus/lmc-sdlc-rs/.claude/worktrees/lmc-validate-loop",
         "plugin": "/Users/linus/lmc-sdlc-rs/.claude/worktrees/lmc-validate-loop/lmc-sdlc",
         "fixedLog": "/Users/linus/.claude/jobs/f69fde03/tmp/fixed-log.md",
         "stamp": "v2", "startLevel": 5, "minIter": 3, "maxIter": 10, "cleanStreak": 2,
         "maxNestedUsd": 250, "priorNestedUsd": 24, "order": [5, 6, 7, 8, 5, 9, 10], "maxFails": 3,
         "prior": [{"i": 1, "level": "single-task-tier0", "clean": false, "pluginIssues": 15},
                   {"i": 2, "level": "tier1-dependent-tasks-ambiguity", "clean": false, "pluginIssues": 16},
                   {"i": 3, "level": "change-request-not-yet-parallel", "clean": false, "pluginIssues": 20},
                   {"i": 4, "level": "tier2-irreversible-two-signoffs", "clean": false, "pluginIssues": 17}]}
})
```

With the ten-iteration limit (L1 to L4, L6, L7, L8, then L5, L9, L10) there are three runs left.
Validation needs two of them in a row to be clean. If the limit is reached without that, report the
plugin as not validated, with the remaining issues.

Final report still owed:

1. Sanity check on the last commit, from `<worktree>/lmc-sdlc`: `(cd cli && cargo test)` and
   `(cd cli && cargo clippy --all-targets -- -D warnings)`.
2. A `result:` line on its own line, with: validated or not, the branch and commits, deferred items,
   open polish items, spend, and the leftovers listed below.

## The harness

`h help` lists the commands. The ones that matter: `new`, `turn [--fresh]`, `wait`, `answer`, `kill`,
`status`, `digest`, `transcript`, `payloads`, `cost`, `commit`, `git`, `tui <run> start|screen|keys|stop`.

- `h turn` starts one turn of a real nested Claude Code session through the Claude Agent SDK
  (`driver.py`). AskUserQuestion is answered through the SDK permission callback, so Claude Code fires
  the plugin's real PreToolUse and PostToolUse hooks.
- `h tui` opens the same project in a real interactive terminal under tmux (`tmux -L lmc-harness`)
  for the real pop-up.
- Only the worktree copy of the plugin is loaded. The installed copy and the owner's other plugins
  are switched off in the nested session, and MCP connectors are off (`strict_mcp_config`).
- To rebuild the harness from the durable copy: copy `validation/harness` somewhere, run
  `uv venv venv` and `uv pip install --python venv/bin/python claude-agent-sdk` inside it, and set
  `runs`, `plugin` and `cli` in `config.json`.

Known limits: `h cost` counts `h turn` sessions only, not the `h tui` leg; `h wait` does not track a
turn started in `h tui`; a question already open in `h turn` cannot be taken over by `h tui`
(kill the turn, open the TUI, send `/lmc-sdlc:run` again).

Fixed this session: `h tui` isolation, `h cost` double counting, new `h digest` (about 23 KB for a
whole run, in place of about 250 KB of transcript), and `h kill` failing on a zombie driver process.

## Environment facts that cost time

- The worktree guard refuses compound shell commands (heredocs, `cd x && ...`, several commands with
  git). Run plain separate commands; write scripts with the Write tool and run them by path.
- Agents in the workflow receive user messages sent while they run. The prompts tell them to finish
  their step and leave the message to the main session.
- Usage limit: the L8 recorder died on "You've hit your Fable limit · resets Dec 7 at 11pm
  (Australia/Hobart)". The owner then logged in again on another account. Runner agents use Opus;
  recorder, refactorer and the nested sessions use the session default.
- Commit messages end with `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`. Earlier
  commits also carry a `Claude-Session:` line; the current instruction is the co-author line only.
  The refactor prompt in the workflow still asks for both and cannot be edited without losing the
  resume cache.
- Never push to main, force-push or merge. The repository has no remote.

## Context review (the owner's second instruction)

Findings already reported to the owner:

- A session opens at about 62.6k tokens before any work: skill listing, deferred tool names, MCP
  server instructions, hook output and agent listing from 5 plugins and 9 connectors.
- Auto-compaction does work: `~/.claude/settings.json` sets `autoCompactWindow` to 300000 for
  `claude-fable-5-2`, and workflow agents compacted at 265k to 292k tokens.
- The real waste was in the workflow's own agents: unbounded tool output (one recorder pulled
  339,125 characters of Bash results) and prompts that embedded the full fix history.

Fixes made: `h digest`, prompts that bound tool output, compact history (ids and titles in a file
instead of in the prompt), nested-session isolation. The owner's settings were not changed.

## Spend

- Nested sessions (`h turn` only): about 24 USD for L1 to L4 (estimate), then 8.66 (L6), 2.23 (L7),
  6.64 (L8). About 41.5 USD in all. The workflow stops if this passes 250 USD.
- Workflow agents: about 94 to 96 USD through L4, from a local price table that was not verified.
  Not measured for v2.
- The owner has set no spend cap.

## Leftovers outside the repository

- `~/.lmc/seals/`: 10 new entries from test projects. The two that existed before this work are
  `27e7ca2a1746535e` and `e70460cd099033aa`; the others can be deleted once the loop is over.
- `~/.claude.json`: folder-trust entries for the scratch projects under the job tmp directory.
- A tmux server `lmc-harness` may hold a session if a run was interrupted:
  `tmux -L lmc-harness ls`.
