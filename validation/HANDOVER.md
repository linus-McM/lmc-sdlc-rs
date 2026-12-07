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
| Branch | `worktree-lmc-validate-loop`, pushed to the private GitHub repository `linus-McM/lmc-sdlc-rs`; pull request #1 was merged by the owner at `fd1444d` (2026-12-07); draft pull request #2 carries the commits after it into `main` (the owner merges, nobody else) |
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

Updated 2026-12-06 08:00 AEDT by a second session (cwd `/Users/linus`), which now owns the loop.

The first workflow (`wf_1fc265d4-b6f`, task `w1s720vjv`, in background job `f69fde03`) is **stopped**
and must not be resumed. A `/clear` in that session at 07:06 interrupted its "record L8" step, so the
script skipped the L8 record and the L8 refactor. L8 was then recorded and fixed by hand, outside the
workflow, and merged before L9.

L9 and L10 ran in workflow run `wf_a9c9257a-ceb` (finished, not validated). The launcher fix was
then made by hand (`0fc8743`), and iteration 11 runs in workflow run `wf_6b80d65a-f00`, task id
`w9ak313ur`, started from the second session. Script: `validation/validate-loop.workflow.js` (now
with an eleventh level, `launcher-and-regression`). Args: `stamp: "v4"`, `order: [11]`,
`startLevel: 11`, `maxIter: 11`, `priorNestedUsd: 49.51`, `maxFails: 3`, the same paths as before,
and `prior` holding L1 to L10 as not clean. Journal:
`/Users/linus/.claude/projects/-Users-linus/f35d9376-4d4c-4fbd-b328-16717f38664a/subagents/workflows/wf_6b80d65a-f00/journal.jsonl`.
Resume works from that session only.

| Level | Scenario | Run dir | Result | Commit |
|---|---|---|---|---|
| L1 | single-task-tier0 | `v1-L01-...` | done, 15 plugin issues fixed | `e4ca32a` |
| L2 | tier1-dependent-tasks-ambiguity | `v1-L02-...` | done, 16 fixed, 1 part deferred | `a63e72a` |
| L3 | change-request-not-yet-parallel | `v1-L03-...` | done, 20 fixed | `8fd355a` |
| L4 | tier2-irreversible-two-signoffs | `v1-L04-...` | done, 17 fixed | `d880a75` |
| L6 | replan-mid-build | `v2-L06-...` | done, 14 fixed | `a6fb805` |
| L7 | review-failure-and-escalation | `v2-L07-...` | done, 6 fixed, 1 deferred | `b8ce7ec` |
| L8 | hostile-inputs-second-feature | `v2-L08-...` | done, 2 blockers and 2 majors found; 9 fixed (2 in part), 4 deferred | `e1cd0de` |
| L5 | interruption-and-resume | `v2-L05-...` | done, 6 fixed, 1 deferred | `8b63225` |
| L9 | tamper-and-abandon | `v3-L09-...` | done, 7 fixed | `25f5d2b` |
| L10 | capstone | `v3-L10-...` | done, 7 fixed, 1 deferred | `722c14e` |
| (launcher) | hook review findings H-01 to H-03 | none | 3 fixed, no live run yet | `0fc8743` |
| L11 | launcher-and-regression | `v4-L11-...` | done, 3 minor functional issues; 5 fixed, 1 deferred | `eb06904` |
| L12 | capstone-repeat | `v5-L12-...` | done, 3 majors, 1 minor functional issue and 2 UX points; 6 fixed | `8a40b61` |
| L13 | launcher-and-regression-repeat | `v5-L13-...` | done, 1 major, 1 minor functional issue and 2 polish points; 4 fixed | `702f193` |
| (review) | Stop hook let a turn end after one block even when it had built since | none | tightened by hand, no live run yet | `76f543c` |
| (owner) | four deferred items decided by the owner | none | applied, reviewed, repaired | `e3d6943` to `6c78585` |
| L14 | owner-decisions | `v6-L14-...` | done, 1 major and 1 UX point; 2 fixed | `9645908` |
| L15 | terminal-build | `v6-L15-...` | done, 1 major and 3 minor functional issues, 3 polish; 6 fixed, 1 deferred | `338816a` |
| (review) | Stop hook sent the coordinator to `lmc next` while a second background agent still ran | none | fixed by hand, no live run yet | `54fde1b` |
| L16 | fresh-clone-terminal | `v7-L16-...` | done, 3 minor functional issues, 1 UX point, 1 docs nit; 5 fixed | `7d23fc1` |
| (review) | plan text could imitate an answer pair once questions kept double quotes | none | fixed by hand, no live run yet | `7ea0cbf` |
| L17 | fresh-clone-pause-and-kill | `v7-L17-...` | done, every targeted behaviour held; 1 latent minor functional issue and 3 nits; 2 fixed, 1 covered, 1 by design | `c48a0fa` |
| L18 | fresh-clone-idle-esc-baseline | `v7-L18-...` | done, clean by the bar (no functional plugin issue); 2 minor and 3 nit wording points, all fixed; one hazard found beside the run (a second worker after Esc), fixed | `d11c713` |
| L19 | fresh-clone-esc-race | `v7-L19-...` | done, not clean: 2 majors and 1 minor (the coordinator skipped `lmc next` while agents ran, so the new wait path never ran; verify outlived its time limit); 3 fixed | `6fc8c30` |
| L20 | fresh-clone-clean-attempt | `v7-L20-...` | done, not clean: 0 majors, 3 minors and 4 nits in the plugin (a failed final check lost its reason; the planner's final check was wider than its rule; no `interrupt` row for open points); 7 fixed | `6897592` |
| L21 | small-fix-proof (short run, runner only) | `v7-L21-...` | done; the 4 checks on the iteration 20 fixes pass; 1 new bug (continue after "Not yet" at a failed final check ran nothing), fixed | `26fdb9f` |

Iterations 12 and 13 ran in workflow run `wf_d808f387-d03` (finished), with the script now in
`validation/validate-loop.workflow.js` (levels 12 and 13 repeat L10 and L11 with their coverage gaps
closed). Args: `stamp: "v5"`, `order: [12, 13]`, `startLevel: 12`, `maxIter: 13`,
`priorNestedUsd: 53.84`.

**Update, 2026-12-06 14:00 AEDT.** The owner decided four deferred items, and they were applied in
workflow run `wf_937b54e8-4a2` (four implementers in sequence, an independent review, a repair), in
commits `e3d6943` to `347c9be` plus one follow-up by the second session:

- I11-05: an Edit, MultiEdit, Write or NotebookEdit that the gate denies before approval leaves a
  `pre-approval-edit` row (`denied: true`); a retry of the same denial writes no second row.
- I2-03: each passing `signoff` row carries `evidence` (`git_user`, `os_user`, no e-mail); the first
  sign-off question says that lmc cannot verify who typed the name.
- I5-09 and I10-09: assumptions are no longer asked one by one. The approval question lists them
  (the first 8, the rest in `plan.md`) and the `approve` row records their count. A real open point
  with two or more options stays a question.
- I7-04 and I8-06: optional plan field `baseline` (`{"check", "timeout"}`). lmc runs it after
  approval and before the first worker, probes each final check for exit 126 or 127, and on a
  failure asks Retry, Build anyway, Replan or Not yet. The review found two real faults (time limits
  that did not hold and a rerun loop; "Build anyway" not carried to verify); both are fixed.

143 tests pass. None of this has had a live run. Iterations 14 (`owner-decisions`) and 15
(`terminal-build`) are the live runs for it; see the workflow script. Still deferred: I8-10 (by
design) and I8-14 (measure only).

**State after iterations 14 and 15 (2026-12-06 15:20 AEDT).** Workflow run `wf_e8f6541e-ae1`
finished. No workflow is running. **The plugin is not validated**: no run of the 15 was clean.
Functional or major plugin issues in L14 and L15: 1 and 4. Both reached `done` with a correct
deliverable. Nested-session spend by `h cost`: 67.02 USD in all (terminal legs not counted).

- L14 showed the four owner decisions working live: only the 2 real open points were asked, 7
  assumptions were listed at approval and 6 after one was rejected; the baseline failed before any
  task started, "Not yet" held, Retry passed; two identical denied Writes left one row; both
  sign-off rows carry the evidence. New fault: reviewers were not given the approved assumptions
  and reported them as unsupported (I14-01, fixed).
- L15 was the first build done wholly in the terminal. The background-agent fixes held: every
  report and verdict came from a hand-back, no notification was logged as a human message, the
  coordinator ran no sleep loops. New faults: an 8-minute stall after the replan planner handed
  back (I15-01), a Stop block and a `stop` row for every routine wait (I15-04, 21 rows), and a
  pause announced twice (I15-03). All fixed in `338816a`, which rewrote the Stop hook: a turn that
  ends to wait for agents it started is let through with `why: wait`; an agent that has ended and
  is not yet taken by `lmc next` blocks the end of the turn (`State.ended`).
- The second session then found that this block also fired when one of two background agents had
  ended and the other still ran, and `lmc next` would have started that one a second time. Fixed
  with a count (`State.ended_n` against the `Agent` calls in the transcript).
- Checked at the last commit: 149 tests pass, clippy clean, `lmc-bin` rebuilt, plugin validates.
- The last two fix commits have had no live run. The no-block wait depends on the Stop event's
  `transcript_path` and on the coordinator's calls being named `Agent`; only a live terminal run
  shows whether it holds.
- Still not shown live: a kill while a worker runs (workers finish in 20 to 40 seconds, so every
  kill so far hit a reviewer), and a foreground build in the terminal.
- New deferred item, I15-06: after a replan started from `/lmc-sdlc:run`, the new approval ends in
  a handoff and the human must type `/lmc-sdlc:run` again. Letting the plan stage go on into the
  build changes the documented split between the two commands.

The paragraphs below describe the state after iteration 13 and are kept for the record.

**The loop is finished. No workflow is running. The plugin is not validated**: no run of the 13 was
clean. Functional or major plugin issues per run, in the order run: 15, 16, 20, 17, 14, 6, 6 (L8),
6 (L5), 4 (L9), 5 (L10), 3 (L11), 4 (L12), 2 (L13). Every run reached `done` with a correct deliverable. 135 issues are fixed and 8
entries are deferred (fixed-issue log). The last two commits have had no live run.

What L12 and L13 found that the earlier runs could not, because they were the first to build in the
real terminal for more than one step:

- **Background agents (I12-01, I12-02, I13-02).** The interactive terminal started every agent in
  the background although the plugin asks for the foreground. Reviews and worker reports were lost,
  agent notifications were logged as messages from the human, and the coordinator waited in
  90-second sleep loops. Fixed: the SubagentStop hook now reads the agent's `SubagentHandback`
  message from that agent's own transcript, UserPromptSubmit skips `<task-notification>` and
  `<agent-message>` prompts, and the coordinator ends its turn and is woken by the notification.
  This closes deferred I8-02. None of it has had a live run.
- **Stop hook (I13-01).** A plain-words "stop" made the Stop hook block 9 times until Claude Code
  overrode it. The L13 refactor let the second stop of a turn through, always. That gave up the hold
  for a coordinator that goes on after a block, builds, and then drifts off. The second session
  tightened it after the workflow: the second stop is let through only when the ledger has no new
  row since the last block (`State.stop_seq`); a turn that did build since is blocked again. Test:
  `stop_holds_again_after_work_since_its_last_block`.
- **Replan (I12-03, I12-04, I12-07).** A replan that edited a shared requirement would have rebuilt
  five passed tasks; the approval now names every rebuilt task and the requirement it cites.

Checked by the second session at the last commit: `cargo test` 127 passed, clippy with
`-D warnings` clean, rustfmt clean, `scripts/lmc-bin` rebuilt, `claude plugin validate` passed.

Still not shown live: a foreground build in the real terminal (the host ran every agent in the
background; the runner suspected the attached remote session, so this may be the host and not the
plugin), a replan sent while a turn runs, a kill while the first worker runs, and a stop request
while tasks remain (L13's came with only the FINAL review left).

The L8 fix was made on branch `lmc-l8-fix` (worktree `.claude/worktrees/lmc-l8-fix`), rebased onto
the L5 fix and fast-forwarded into this branch. The L8 issue list is in
`runs/v2-L08-hostile-inputs-second-feature/issues.md` and `issues.json`.

Ignore these run directories: `v1-L06-replan-mid-build` (aborted) and `v2-L09-tamper-and-abandon`
(an empty seed repository left when the first workflow was stopped).

## State after the first push and iteration 16 (2026-12-06 17:50 AEDT)

**Pushed.** The owner asked for a pull request. Before the first push every commit was rewritten to
the GitHub no-reply author address (the trees are unchanged; every hash changed, and the hashes in
this file and the fix log were updated). The version went from 0.3.0 to 0.4.0. The repository is
`linus-McM/lmc-sdlc-rs` (private). `main` holds the initial commit only. Draft pull request #1
carries this branch. The repo-local `user.email` is the no-reply address. Push with
`git -c credential.helper='!gh auth git-credential' push`.

**Iteration 16** (`v7-L16-fresh-clone-terminal`, workflow run `wf_470a462d-fd1`: a runner and a
recorder, no fix step) ran against a fresh clone of the pushed branch at
`/Users/linus/.claude/jobs/f69fde03/tmp/clone-pr1`, with the live harness `config.json` pointed at
the clone (the earlier config is saved beside it as `config.json.pre-clone-test`). Not clean.

- Shown live for the first time: the first build from a clean download (the SessionStart hook built
  `lmc-bin` in about 24 s with no manual step, and the clone stayed clean); the Stop hook's wait
  without a block (12 `why: wait` rows, no sleep loops); three workers and three reviewers at work at
  once with no early `lmc next` and no agent started twice; nothing started in three idle minutes
  after a pause.
- Faults, all fixed in `7d23fc1`: the pause was announced three times (the Stop block asked for a turn
  with no message, which Claude Code rejects); the pause turn was logged as a wait; the resume after
  a pause wrote an `interrupt` row; the approval question rewrote double quotes as single quotes;
  `run.md` said agents run in the foreground.
- The pause is now an explicit state: `lmc pause`, accepted only after a real human prompt since the
  last `lmc next`. While paused the Stop hook holds no turn and writes no row, and `lmc next` starts
  nothing until the human writes again. Known limits: any human message ends the pause at the next
  `lmc next`; a `lmc next` already under way when the stop message arrives clears the flag, and the
  pause then falls back to the Stop hook's `why: stop` row.
- Review of that fix found that plan text could imitate an answer pair once questions kept double
  quotes; fixed in `7ea0cbf`.
- Coverage gaps of L16: the kill came 3 s after `task-start`, before the worker was launched, so a
  worker cut off mid-work is still not shown; the pause came with one agent at work, not in the
  parallel phase; "Build anyway" on a failed baseline has never run live.

## State after iteration 17 (2026-12-06 18:35 AEDT)

**Iteration 17** (`v7-L17-fresh-clone-pause-and-kill`, workflow run `wf_ec343d53-4ef`, a runner and a
recorder) ran against a second fresh clone, of the pushed iteration 16 fixes
(`/Users/linus/.claude/jobs/f69fde03/tmp/clone-pr1-r2`). It reached done with a correct deliverable,
and every behaviour it targeted held: the first build from a clean download; double quotes shown in
the approval pop-up exactly as `plan.md` has them, and that approval recorded; a kill 10 s after the
first worker was launched (a `session` row, one `task-resume`, no return counted); a plain question
mid-build answered with no `lmc pause` and no stall; a pause with two agents at work (one
`lmc pause`, one `why: stop` row, one announcement, no block, no empty reply, verdicts recorded
during the pause, nothing started for 3.5 minutes); a resume with no `interrupt` row.

Still not clean by the bar: one minor functional issue, latent (it was not triggered in the run).

- I17-01, fixed in `c48a0fa`: a message typed while background agents were at work wrote an `interrupt`
  row, and a later real worker failure would then have been excused as a cut-off. The Stop hook now
  marks the session idle when it lets a turn end; a human message while idle writes no row. A new
  `lmc hook session-start` clears the mark when Claude Code starts or resumes, so a killed and
  resumed process still counts as a cut-off. The SessionStart command builds first, then calls it.
- I17-03, fixed in `c48a0fa`: decision questions now start with the sentence the human answers and stay
  at or under 1900 characters (the real pop-up cut the end of a 2062-character question).
- I17-02 (interrupt rows for a question and a pause looked the same) is covered by I17-01. I17-04
  (`signoff-2` with no `signoff-1`) is by design; the README now says ids are one sequence per
  feature.
- No live run yet for `c48a0fa`. Open points to watch in the next one: whether a hand-back that wakes
  the coordinator fires UserPromptSubmit; what Esc does to background agents; whether 1900
  characters is under the pop-up's real limit.
- The live harness `config.json` points at the worktree plugin again.

Clean-run count is still 0. The harness reports 0.00 USD for both runs (it does not count the
terminal leg or a killed turn), so the spend of iterations 16 and 17 is not known from it.

## State after iteration 18 (2026-12-07 09:05 AEDT)

**Iteration 18** (`v7-L18-fresh-clone-idle-esc-baseline`, workflow run `wf_6e873f51-eb8`, a runner and
a recorder) ran against a third fresh clone, of `fd1444d`
(`/Users/linus/.claude/jobs/f69fde03/tmp/clone-pr1-r3`). It reached done in 25 minutes with a correct
deliverable (126 tests, including the owner's acceptance test, which failed before the build).

It is the first run with no functional plugin issue, so by the bar it is clean run 1 of the 2 that
validation needs. Shown live for the first time:

- A baseline that fails before the build: the build did not start, the question named the command
  and the end of its output, "Build anyway" was recorded from the real pop-up, and the sign-off,
  `lmc status` and the final report all say the baseline failed.
- A kill 36 s into the first worker, with one file written, then `claude --resume` of the same
  session: one `interrupt` row, no `session` row, one `task-resume` with no return counted. The new
  worker kept the file and wrote the tests.
- A plain question while the session sat idle on a worker: no `interrupt` row, no pause, the worker
  went on (the I17-01 fix). The runner's watcher shows `idle` true at each turn end and cleared by
  each prompt, hand-backs included: a hand-back does fire UserPromptSubmit.
- A pause with a worker (not a reviewer) at work: one `stop` row, one announcement, nothing started
  for over 3 minutes, no `interrupt` row on the resume.
- The approval question at 1850 and 1831 characters, ask first, tag visible in the pop-up.

What it found, all fixed in `d11c713`:

- I18-01, I18-02: only the approval question led with its ask; the failed-baseline and sign-off
  questions did not, although `c48a0fa` was reported as covering all three. They do now.
- I18-03: the approval question and `plan.md` said the baseline "must pass" next to an assumption
  that it fails. They now say that lmc asks when it fails.
- I18-05: a worker started after a cut was told "This is a retry". I18-07: a check that prints
  nothing left an empty ledger detail.
- I18-04 (planner left one open point unasked) and I18-06 (one stray `ListAgents` call) are model
  variance.

**The Esc hazard (not a recorder issue; found from the run evidence and the code).** Esc does not end
a worker that runs in the background: both parallel workers kept running and handed back 27 s later.
Until `d11c713`, `lmc next` took every `interrupt` row as proof that the worker was gone and would
have started a second worker on the same files; the run missed that by about 4 s. Now:

- the `interrupt` row says `why: restart` (SessionStart saw Claude Code start or resume) or
  `why: turn` (Esc, or a message while the turn ran), and only a `session` row or a restart is a
  cut-off;
- the first `lmc next` of a turn the human began leaves a task in progress with no passing check to
  its worker (`task-wait` row, a `wait_human` message, the Stop hook lets the turn end as a wait);
  the human's next `/lmc-sdlc:run` starts it again with no return counted;
- the same rule covers `/lmc-sdlc:run` typed while idle and a resume right after a pause, which had
  the same double start and had never been run live.

Known limits of that fix: a reviewer is not covered (a second, read-only reviewer can still be
sent); after Esc with no agent alive the human has to run `/lmc-sdlc:run` twice; a worker that ends
with no passing check while its task is in the waiting state is started again with no return
counted.

Not exercised in iteration 18: the Esc race itself; a pause with two or more workers; a worker that
runs over 2 minutes. No live run yet for `d11c713`. The next run should force the Esc race (Esc,
then `/lmc-sdlc:run` at once, with a worker that runs for minutes) and check `task-wait`.

The harness reports 0.00 USD (the build ran in the terminal). The live harness `config.json` points
at the worktree plugin again.

The owner merged pull request #1 at `fd1444d` just before iteration 18 started, so `d11c713` was
pushed to the branch of a merged pull request. Draft pull request #2 was opened for it. A results
comment also went to #1 before the merge was noticed.

## State after iteration 19 (2026-12-07 11:05 AEDT)

**Iteration 19** (`v7-L19-fresh-clone-esc-race`, workflow run `wf_ebd8606b-ab2`, a runner and a
recorder) ran against a fresh clone of `a2e6407`
(`/Users/linus/.claude/jobs/f69fde03/tmp/clone-pr2`). The scenario made every module carry one
30-second real-clock test, so workers stay at work long enough to interrupt. It reached done in 59
minutes with a correct deliverable (89 tests, 5 of them real-clock, the acceptance test passes).

It is **not a clean run**: two major plugin issues. The count of clean runs is 0 again.

Held live:

- A kill 20 s into the first worker and `claude --resume` of the same session: `interrupt` with
  `why: restart`, one `task-resume`, one new worker with no overlap, no return counted. The same
  mark showed in the plan stage, when the approval question was handed from the harness to the
  terminal.
- The Esc race, on the third try: Esc 14 s into three parallel workers (T7 to T9, added by a replan
  at the first sign-off), `/lmc-sdlc:run` 3 s later. `interrupt` with `why: turn`, the turn ended as
  a wait, one worker per task, no `task-resume`, no return, and the build went on by itself (all
  three done 77 s after Esc).
- A replan at sign-off with two typed changes, re-approval, and a second verify and sign-off.
- A real review failure (T4, one return) and its rework.
- The I18 wordings in the real pop-ups, and the row "the check printed nothing (exit 0)".

What it found, all fixed in `6fc8c30`:

- **I19-01 (major).** In every turn the human began while an agent was at work, the coordinator
  called `ListAgents` and did not run `lmc next`, because `commands/run.md` still said not to run it
  until the agent had ended. So the `task-wait` path of `d11c713` never ran: the race was safe by
  the model's own guard, not by the gate. `run.md` now says that `/lmc-sdlc:run` runs `lmc next` at
  once, whatever is at work. That made three more cases real, and they are covered: a reviewer at
  work is left to its work (`review-wait` row; task reviews and FINAL); a worker whose check passed
  and that has not reported is left the same way; and after such a wait the agents hand back one by
  one, so an agent sent in that time waits too and is not sent again at another agent's hand-back.
- **I19-02 (major).** `lmc verify` took 10 min 11 s and 11 min 44 s, more than the 600 s a command
  gets. Claude Code moved it to the background; `lmc next` then asked for a second verify and the
  ledger recorded a `stop` nobody asked for. Verify now marks that it runs
  (`.checkpoint/verify.run`): `lmc next` waits, a second verify starts nothing, the Stop hook
  records a wait, and verify reads the state again before it writes.
- **I19-03 (minor).** The count of open points was only in `intro`, which the coordinator did not
  print. Each question now carries it ("Question 2 of 5: ...").
- I19-04 (nit, environment): `ListAgents` in the nested session lists the owner's other sessions.
  Not a plugin fault; nothing changed.

Known limits after `6fc8c30`:

- A second `/lmc-sdlc:run` while the agent is still at work starts the task again: `lmc` cannot see
  whether a background agent is alive, so the message tells the human to run it again only when no
  agent is running.
- An agent that dies while its task waits is not noticed until nothing else is left to do; then the
  human is told and runs `/lmc-sdlc:run`.
- A single check that runs longer than 10 minutes in a session that kills a command at the limit
  (not seen: the terminal moves it to the background) would start verify again each time.

Not exercised in iteration 19: the `task-wait`, `review-wait` and verify-wait paths (they have
end-to-end tests only); a pause with a worker at work. No live run yet for `6fc8c30`. The next run
should repeat the Esc race and check for `task-wait` rows, run `/lmc-sdlc:run` during a review and
check for `review-wait`, and keep the slow suite so verify passes 10 minutes.

The runner's own trigger for the race fired late twice. A ledger-driven trigger was written for a
retry and not used: `/Users/linus/.claude/jobs/f69fde03/tmp/esc-race.sh` (untested). It waits for a
`task-start` row followed by the `stop` row with `why: wait`, then sends the question, Esc and
`/lmc-sdlc:run`.

`validation/live-test.workflow.js` is now the iteration 19 script. The harness reports 0.00 USD
(terminal legs are not counted). The live harness `config.json` points at the worktree plugin again.

## State after iteration 20 and the short run 21 (2026-12-07 13:45 AEDT)

PR #2 and PR #3 are merged (`83eed87` on `main`, version 0.4.1 with the iteration 20 fixes). The
fix of the short run 21 came after that merge: it is on the same branch, in the pull request that
follows PR #3, as version 0.4.2.

**Iteration 20** (`v7-L20-fresh-clone-clean-attempt`, workflow run `wf_be2f8767-8f7`, a runner and
a recorder) ran against a fresh clone of `136b232`
(`/Users/linus/.claude/jobs/f69fde03/tmp/clone-pr2-r2`). Every module carried one 60-second
real-clock test, so verify ran for 18 minutes. It reached done in 82 minutes with a correct
deliverable (44 tests, 6 of them real-clock).

It is **not a clean run**: no blocker and no major, but one minor functional plugin bug (I20-01).
The count of clean runs is 0.

Held live, for the first time (the fixes of `6fc8c30`):

- `/lmc-sdlc:run` ran `lmc next` at once every time, with no agent listing.
- The Esc race on three parallel workers, fired by `esc-race.sh` on its first window: `interrupt`
  with `why: turn`, three `task-wait` rows, no `task-resume`, one worker and one reviewer per task.
- `/lmc-sdlc:run` while idle on a worker (`task-wait`), during a task review and during the final
  review (`review-wait`), and 14 s after a pause (`stop` with `why: stop`, then `task-wait`).
- Verify past 10 minutes, twice: `stop` with `why: wait` "verification at work", no second verify,
  and the build went on by itself. The message during verify said "7 of 10 checks done".
- "Question N of 3" in each open point of the real pop-up, each answer recorded.
- 18 agent calls in all, 0 returns, nothing typed to get a stalled build going.

What it found, fixed in `6897592`:

- **I20-01 (minor, bug).** The failed `verify` row lost the reason the check printed to stdout:
  stderr was appended after stdout and only the tail kept. Output is now one stream in the order
  written. The Blocked question names each failing check and shows the end of its output.
- **I20-02 (minor, planner).** A final check banned `mock` in every test file; the spec banned it
  in real-clock tests only. Every task passed, verify failed after 18 minutes, and a replan and a
  second verify followed. `planner.md` now says a global rule's check tests the rule in the scope
  the spec states.
- **I20-03 (minor, logic gap).** A restart with the open-points question open wrote no `interrupt`
  row. Unanswered open points now count as an open question (`points` in the row).
- I20-04 (nit): the verify wait message ended with an order for Claude. I20-05 (nit): the Blocked
  question put its ask last. I20-06 (nit): README and `run.md` differed on hand-backs after a
  wait. I20-07 (nit): the coordinator answered a question the human had cut off with Esc.
- Not changed: I20-08 (the nested session compacted once; environment), I20-09 (harness notes: the
  switch from `h turn` to the terminal needs `h kill`; `h cost` shows 0 for terminal legs).

**Short run 21** (`v7-L21-small-fix-proof`, one runner agent, no recorder, 22 minutes) ran against
a copy of the fixed plugin (`/Users/linus/.claude/jobs/f69fde03/tmp/copy-l21`, version 0.4.0, the
same sources as `6897592` apart from the version). Two tasks, fast checks, a seeded audit script
that the runner made fail at verify. It reached done. Its four checks pass:

1. I20-03: `interrupt` row with `why: restart` and `points: ["Q1","Q2"]` after a kill and resume
   with the open-points pop-up open.
2. I20-02: the planner's check for "library modules under textkit/ must not call print()" greps
   `textkit/` only. One sample of a model's behaviour: weak evidence.
3. I20-07: after the Esc race the coordinator ran the loop only and never went back to the
   cancelled question. One sample; the hand-back was queued into the `/lmc-sdlc:run` turn.
4. I20-01 and I20-05: the `verify` row ends with the audit's stdout reason, and the pop-up begins
   "Replan or abandon? The build cannot continue as approved. Final check F2 fails while every
   task check passes." followed by "- F2 `sh tools/audit.sh` printed:" and six lines of output.
   The coordinator ran no search before it asked.

It found one more bug, fixed in `26fdb9f`:

- **L21-01 (minor, logic gap).** After "Not yet" at that Blocked question, continue asked the old
  question again and ran no check: `verify_escalated` was cleared only by a new approval or a
  passing verify. The option text "fix it outside, then say continue" was false, and the only way
  out was to replan and approve the same plan again. `lmc resume` after such a pause now runs
  verify again; a new failure asks again. End-to-end test only: no live run of this fix yet.

Seen in run 21 and not changed (both follow from that forced replan): the sign-off said "The plan
was changed 1 time after its first approval" although the same plan was approved again, and the
re-approval question still named the baseline step while T1 and T2 stayed passed.

Not exercised live: the verify wait message without its last sentence (needs a verify past 10
minutes; test only); one-by-one hand-backs after a wait (the workers ended within 20 s of each
other); a worker with a passing check and no report; a review failure after a wait; a kill and
resume during the build.

The next full run should be a normal clean attempt on the branch head. The bar is still two clean
runs in a row.

`validation/live-test.workflow.js` is the iteration 20 script. `esc-race.sh` is tested live and
fires on the first window. It is kept in `validation/harness/esc-race.sh`; the copy the live runs
use is `/Users/linus/.claude/jobs/f69fde03/tmp/esc-race.sh <run> <label> [min-starts]`. The live harness `config.json` points at the worktree plugin again.

## Deferred: needs the owner's decision

- **I2-03 (part), signer identity.** Any typed text is accepted as a signer's name and tier 2
  "two distinct humans" is string inequality. lmc has no identity source to check against.
- **I7-04, no baseline check.** A plan can approve a check that already fails before the build. A fix
  needs either a new plan field (a baseline command that must pass, shown at approval) or a planner
  that may run tests. Both change what approval authorises.

- **I5-09, assumption questions.** 6 of 10 planner questions were "The planner assumed ... Is that
  right?" confirmations. Whether to ask fewer is a product decision.
- **I8-02 (part), background agents.** No longer deferred: L12 gave the live evidence, and
  `8a40b61` records a background agent's handback (I12-01). It has had no live run yet.
- **I8-06.** The same as I7-04.
- **I8-10.** Decision pop-ups show the internal tag (`[lmc approve-1]`); the hook matches on it.

## Done in `0fc8743`: launcher findings from the hook review

Reported 2026-12-06 by another session that ran `/rust-hooks` (it changed nothing here). Findings 1
and 2 were checked against `lmc-sdlc/scripts/lmc` at `89d0b91` and hold. Timings are that session's.

1. **Wrapper forks before its hook fast path.** Line 4 (`here=$(cd "$(dirname "$0")" && pwd)`) runs
   before the `[ "$1" = hook ] && [ -x "$bin" ]` test on line 13. A hook costs about 9.5 ms through
   the wrapper against 2.2 ms for `lmc-bin` alone, on every prompt, every MCP call and twice per
   Bash call, in every project with the plugin on. Options, measured on `hook pre-tool`:
   a. first statement of `scripts/lmc`:
      `case "$1" in hook) b="${0%/*}/lmc-bin"; [ -x "$b" ] && exec "$b" "$@" ;; esac` (7.2 ms);
   b. in `hooks.json`, exec `lmc-bin` directly and fall back to `scripts/lmc` when it is missing
      (4.5 ms; the fallback half was not run);
   c. exec form in `hooks.json`, no shell (2.2 ms; not verified: `${CLAUDE_PLUGIN_ROOT}` in exec
      form, and what a missing binary does under `onFailure: "block"`).
2. **A hook can start a build.** The comment on line 10 says a hook never builds, but with no
   `lmc-bin` and `$1 = hook` the script falls through to `stale` and runs `cargo build --release`
   under the 10 s hook timeout. Not tested by either session.
3. **Small:** `hooks::run` parses the whole payload before the `has_state` check (about 3.4 ms on a
   1 MB Write payload). The path with an active feature was not timed.

Fixed as H-01, H-02 and H-03: hooks.json starts `lmc-bin` directly and falls back to `scripts/lmc`
(9.4 ms to 4.7 ms per hook, measured); a hook never builds (no state: exit 0; state: `pre-tool` exits
2, other hooks exit 1). L11 is the live run for it.

- **I11-05.** A gate deny before approval leaves no ledger row. The README promises deny rows only
  for irreversible rules; logging every deny is a new audit feature.

## Agents with the session's MCP tools (2026-12-07 15:50 AEDT, version 0.4.3)

Not from a live run. The owner ran the plugin in a project of their own whose hook denies the
built-in Read and sends Claude to an MCP code index. The worker listed six built-in tools
(I2-13, added for context growth), so it could read nothing and task T1 stayed blocked.

**Change (O-01 in `fixed-log.md`).** No agent file lists `tools`. Each inherits the session's
tools and lists what it never gets: planner `Bash, NotebookEdit, Agent, AskUserQuestion`; worker
`Agent, AskUserQuestion`; reviewer `Edit, Write, NotebookEdit, Bash, Agent, AskUserQuestion`. The
gates no longer lean on a tool list:

- `pre-tool` keeps the tree before a connector call (`mcp__*`) and the new `post-mcp` hook
  compares it, as for Bash: `pre-approval-edit` before approval, `plan-sync` during the build.
- `pre-tool` denies a connector call whose input names `.checkpoint/` or `.lmc/seals`.
- `pre-tool` denies a reviewer's Edit, Write, MultiEdit, NotebookEdit and Bash in every phase.
- A file of the plan that changes while a reviewer's connector call runs is a `review-write`
  row, unless its task's worker may still be at work. `subagent-stop` records that reviewer's
  verdict as FAIL; a final review then reopens the tasks that own the files.

**Proof.** 177 tests (four new, one replaced). One probe in a nested headless session with the
Gortex server and the plugin from the worktree: the worker and the reviewer each listed the 21
`mcp__gortex__*` tools and called `mcp__gortex__capabilities`; the reviewer had no Edit, Write or
Bash; neither had Agent or AskUserQuestion. MCP tool definitions were deferred (loaded by tool
search), so the inherited tools cost little context.

**Not proven.** No full live run on 0.4.3, and none with an MCP server in the build: the harness
starts Claude with `--strict-mcp-config`. Open risks to watch in such a run: two agents at once
make the tree comparison blame the caller for another agent's file outside the plan (the message
tells a caller whose call wrote nothing to go on, but a `plan-sync` row is written); permission
prompts of background agents for MCP tools that the owner has not allowed.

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

- Nested sessions (`h cost`): about 63.91 USD in all. About 24 USD for L1 to L4 (estimate), then
  8.66 (L6), 2.23 (L7), 6.64 (L8), and 22.38 for L5 and L9 to L13 together (L12 3.88, L13 6.19).
  `h cost` leaves out the terminal (`h tui`) legs, so L12 and L13 cost more than it shows. The
  workflow stops if this passes 250 USD.
- Workflow agents: about 94 to 96 USD through L4, from a local price table that was not verified.
  Not measured for v2.
- The owner has set no spend cap.

## Leftovers outside the repository

- `~/.lmc/seals/`: 17 new entries from test projects (19 in all). The two that existed before this work are
  `27e7ca2a1746535e` and `e70460cd099033aa`; the others can be deleted once the loop is over.
- `~/.claude.json`: folder-trust entries for the scratch projects under the job tmp directory.
- A tmux server `lmc-harness` may hold a session if a run was interrupted:
  `tmux -L lmc-harness ls`.
