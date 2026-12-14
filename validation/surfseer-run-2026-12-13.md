# LMC SDLC: logic gaps found in the Surf Seer run

Observed 2026-12-13, up to 16:49 AEDT. Fixed on 2026-12-15, each finding with a test in `lmc-sdlc/cli/tests/e2e.rs` ("the Surf Seer findings"), except 16, which is a rule in `commands/run.md`. The findings below describe 0.9.0 as it was.

Left out on purpose:

- **Finding 5, leftover snapshots.** They are not compared at a later hook. A leftover can also belong to a call that was denied or is still running, and files the human edited since would be reported as Claude's. A call that the human cancels sends no event, so its writes are still not judged.
- **Finding 7, filling in an older plan.** `lmc` does not fill `verify`, `human_reason`, `user_facing` or `ambition` by itself. They are decisions, so the planner repairs them in the same round as the change.

- **Agent followed:** the Claude Code sessions in `/Users/linus/orca/workspaces/surf-seer/terrapin`, features `remaining-issues-after` (build) and `handover-app-follow-ups-and-remaining` (spec).
- **Source read:** plugin 0.9.0. `dev` (`f4cd3be`) and the installed copy are identical under `lmc-sdlc/`. Line numbers are from there.
- **How each finding was checked:** "Observed" means it is in a session transcript or in `.checkpoint/`. "Reproduced" means the real `lmc` binary did it in a throwaway repository. "Read" means source only. Nothing in the Surf Seer worktree was changed.

## Summary

| # | Severity | Gap | Evidence |
|---|---|---|---|
| 1 | Blocker | A plugin update never reaches a feature in progress: `.checkpoint/lmc` stays on the version that ran `init` | Observed, reproduced |
| 2 | Blocker | When the planner dies, the requested change is marked as applied and the old plan is offered for approval | Observed (cause), reproduced (effect) |
| 3 | Blocker | Updating the plugin in an open session blocks every shell command, including the one that would repair it | Observed, reproduced |
| 4 | Major | Work committed by hand before a re-approval disappears from the FINAL review and the report | Commit observed, loss reproduced |
| 5 | Major | Files changed by a shell command that fails are never checked by the edit gates | Observed (14 of 14), read |
| 6 | Major | `lmc` says "an agent at work" when the agent is dead | Observed, reproduced |
| 7 | Major | A plan from an older version gets contradictory repair instructions | Reproduced on a copy of the real state |
| 8 | Major | A change with several items counts as applied when one requirement cites it | Reproduced |
| 9 | Major | `replan` with words withdraws the approval without asking, and the words can be Claude's | Observed (words), reproduced (no question) |
| 10 | Major | One active feature blocks the next, and the only ways out are finish or abandon | Observed |
| 11 | Medium | `create-spec` starts a second session for decisions that another session already holds | Observed, read |
| 12 | Medium | `create-spec` drops the human's own words and treats a stale handover as the idea | Observed |
| 13 | Medium | `create-spec` does not say that the finished spec cannot be planned yet | Observed, read |
| 14 | Minor | A git-ignored file is refused through Write but accepted through the shell | Observed, reproduced |
| 15 | Minor | Harmless read-only commands that name `.checkpoint` are refused | Observed, reproduced |
| 16 | Minor | Free text after `/lmc-sdlc:run` has no rule | Observed |

Suggested order: 1, 3, 2, 6, 7 (all are failures around an update or a restart), then 4 and 5 (holes in the gates), then the rest.

## Act on this first in Surf Seer

The next `lmc next` in `terrapin` is likely to hit findings 1 and 2 together. On a copy of its real state, the binary that its shim runs (0.6.0) printed:

> The plan is ready, revised for your change. Approve this plan, or type what to change? [...] And 1 more of your changes: lmc/remaining-issues-after/plan.md lists them under Answers. The plan is as you approved it before.

**Do not approve that plan.** The nine-item change C1 is not in it: `plan.json` was last written on 12 December at 20:07, and C1 was recorded on 13 December at 16:36. Type the change again at that question instead.

## Findings

### 1. A plugin update never reaches a feature in progress

- **What happened.** `.checkpoint/lmc` in `terrapin` runs `.../lmc-sdlc/0.6.0/scripts/lmc`. The hooks, commands and agents come from the installed plugin: 0.8.0 until 16:39, 0.9.0 since then. The 0.8.0 command file told Claude that `lmc waiting` exists, and the shim answered `unknown command waiting`.
- **Why it matters.** Three versions of fixes were installed and none of the `lmc next` logic ran for this feature. Two versions also read and write the same `state.json`, whose `version` is 2 in both.
- **Cause.** `cmd_init` writes an absolute, versioned path into the shim (`flow.rs:980-1012`). Nothing writes it again. Running 0.9.0 `init` on the same spec returns early as "resumed" (`flow.rs:783`) and leaves the old shim.
- **Fix.** Rewrite the shim at SessionStart, and in the "resumed" branch, when it names another plugin version. Record a `version` row in the ledger. Let `lmc` refuse a state written by a newer version.
- **Test.** Run `init` with version A, then SessionStart with version B. The shim names B, and `lmc --version` through the shim prints B.

### 2. A dead planner makes the change look applied

- **What happened.** The human confirmed a replan at 16:36:21. The planner started at 16:36:25 and its transcript stops at 16:36:47 with no result. A new session started at 16:37:03. `plan.json` never changed.
- **Effect, reproduced with 0.9.0 and 0.6.0.** The next `lmc next` adds C1 to `applied` and asks for approval with the intro "The plan is ready, revised for your change." The question text does say "no requirement cites it" (0.9.0) and "The plan is as you approved it before", so the pop-up contradicts itself. Later planners are told "Earlier answers are already in the plan".
- **Cause.** `next_plan` clears `st.revise` when it sends the planner, not when the planner returns (`flow.rs:1313-1316`). It then treats every answer that is not an open question as applied (`flow.rs:1317-1325`). A change (`C<n>`) is never an open question, so `plan::triage` cannot report it as pending.
- **Fix.** Record the hash of `plan.json` when a revising planner is sent. Mark changes as applied only when that planner ended and the hash is different. If the planner was cut off or the hash is the same, send it again. Never print "revised for your change" for an unchanged plan.
- **Test.** Replan, send the planner, start a new session, run `lmc next`. It returns a planner action that contains C1, and `applied` does not contain C1.

### 3. Updating the plugin in an open session blocks the session

- **What happened.** The human updated the plugin and ran `/reload-plugins`. From then on every Bash call failed with: `lmc is not built, so its gates cannot run; a new Claude Code session builds it.` `/lmc-sdlc:run` and `/lmc-sdlc:plan` both failed. Only a new session helped, and its start waited about 49 seconds for the build.
- **Cause.** A new version has no binary. Only SessionStart builds it, and a reload does not run SessionStart. The PreToolUse fallback in `scripts/lmc:21-28` refuses every command, including `.checkpoint/lmc`, which could build the binary itself.
- **Fix.** Ship a built binary, or let the fallback allow one exact build command and name it in the message. Until the build is done, the hooks can use the previous version's binary, which is still in the plugin cache.
- **Test.** With an active feature and no `lmc-bin`, the command that the refusal names runs, and the next command is judged normally.

### 4. Work committed by hand leaves the FINAL review

- **What happened.** At 16:45 the human asked to commit the worktree. Commit `f2b50bf08` holds 68 files: the six passed tasks and the three blocked ones. The plan is waiting for a new approval.
- **Effect, reproduced.** Build and pass T1, commit by hand, replan T2, approve, finish. T1 stays passed, but `FINAL.patch` and the report's `files` list only T2's file. Without the manual commit both files are listed.
- **Cause.** Approval resets the diff base to the current HEAD (`approve_plan`, `flow.rs:5174`). Kept tasks are not diffed from the first approval. `changed_files` and `deliver::changed` read only uncommitted files (`flow.rs:1843`, `deliver.rs:98`).
- **Why it matters.** FINAL is the only review of the whole change. Here it would miss every task that passed before the replan.
- **Fix.** Keep the HEAD of the first approval as the base for FINAL and the report. Build the file list from `git diff <base>` plus untracked files. Compare HEAD with the recorded one in `lmc next`, and add a ledger row when someone committed outside `lmc`.
- **Test.** The sequence above lists both files in `FINAL.patch` and in the report.

### 5. A failing shell command escapes the edit gates

- **What happened.** `.checkpoint/tree/` held 14 snapshots that were never compared. Matched by tool-call id, all 14 belong to Bash calls that ended with an error.
- **Cause.** PreToolUse saves the tree and PostToolUse compares it (`hooks.rs:1044`, `hooks.rs:1072`). The pattern shows that PostToolUse does not arrive for a failed call, and `hooks.json` registers no hook for failures. The comment at `hooks.rs:1048` expects leftovers only from denied or killed calls.
- **Why it matters.** A command that writes a source file and then exits 1 is not recorded, both before approval and outside a task's files. A formatter or a code generator that fails halfway does this by accident. A reviewer's failed connector call has the same gap.
- **Fix.** Register the failure event (`PostToolUseFailure`) for Bash and `mcp__.*` with the same handlers. As a fallback, compare any leftover snapshot of the session at the next hook.
- **Test.** In a live session before approval, run `echo x > src/a.ts; false`. The ledger gets a `pre-approval-edit` row.

### 6. A dead agent is reported as "at work"

- **What happened.** Six minutes after the planner died, in a new session, `init` said the feature "waits on an agent at work". Claude then warned the human that another session might still be planning.
- **Cause.** `streams::wait` assumes a live planner whenever the phase is `planning` and `planner_rounds > 0` (`streams.rs:57-66`). It does not use `cut_off`. That check covers workers and reviewers, not planners. `note_session` also records no unfinished planner.
- **Fix.** Record when the planner was sent and by which session, and apply `cut_off` to it. Say "the planner was cut off; `/lmc-sdlc:plan` starts it again".
- **Test.** After a SessionStart with `source: startup`, `lmc waiting` does not mention an agent.

### 7. Contradictory repair instructions for an older plan

- **Effect, reproduced.** 0.9.0 on a copy of the real state reports 55 validation errors: `verify` missing on 40 requirements, `human_reason` missing on 13 tasks, and `user_facing` and `ambition` missing. The planner prompt then says "Fix every error below and **change nothing else**" and also "The human's answers (**apply every one**): C1 ...".
- **Why it matters.** C1 asks to give several human tasks to agents, while the repair asks for a reason why they stay human. If the planner follows the first instruction, finding 2 then marks C1 as applied. This will appear as soon as finding 1 is fixed.
- **Cause.** `planner_action` adds the answers in every mode (`flow.rs:337`, `flow.rs:387`), and `next_plan` handles errors before `st.revise` (`flow.rs:1308-1316`).
- **Fix.** When a change waits, send one "revise" prompt that also lists the errors. Give plan files a schema version and fill mechanical fields by migration. After three rounds the human currently gets the full list of 55 errors: show a short summary instead.

### 8. A change with several items is checked as one

- **What happened.** C1 has nine items in one record.
- **Effect, reproduced.** With five items requested and one planned, the approval question says: "Your change C1 ('1. Print goodbye. 2. Add a French greeting. ...') is in R3, built by T2." Nothing says that four items are missing. The text is cut at 120 characters.
- **Cause.** `brief` accepts the change when any requirement cites the id (`flow.rs:4146-4201`).
- **Fix.** Split a numbered change into `C1.1`, `C1.2` and so on. The planner states where each went. List the items that nothing cites, first and in full.

### 9. `replan` withdraws the approval without a question

- **What happened.** The human picked the option "Replan (Recommended)". Claude then wrote the nine-item change itself, mostly from the handover. The confirmation pop-up showed about the first 300 characters, so seven of the nine items were not visible.
- **In 0.9.0, reproduced.** With the default `LMC_GATES` there is no confirmation any more: `lmc replan '<text>'` withdraws the approval at once if the human typed anything since the last `lmc next` (`flow.rs:5474-5487`). The comment there says "these are their words". Nothing checks that.
- **Fix.** Skip the confirmation only when the text occurs in the human's last prompt, which the UserPromptSubmit hook can store. Otherwise ask, write the full text to a file, and name that file in the question.

### 10. No way to set a feature aside

- **What happened.** The human tried four times in ten minutes to move on with the handover: `run`, `run`, `plan`, `plan`. The last one was refused because one feature is active at a time.
- **Cause.** The refusal offers "finish" or "abandon" (`flow.rs:814-821`). The build has 18 tasks that have not started, and several need a phone or a store build. Abandoning ends the feature, so its approval and its six passes no longer count.
- **Related.** The refusal also prints five unmet conditions of the ladder. The human cannot act on most of them, and they hide the two real choices.
- **Fix.** Add `lmc shelve` and `lmc unshelve`: keep the state, answers and passes, and free the slot. Put the ladder details behind `lmc ladder`.

### 11. Two spec sessions for the same decisions

- **What happened.** `new-logs-app-followups-report-md` already holds the four follow-up decisions, with round 2 unanswered. The handover says how to resume it. `create-spec` opened `handover-app-follow-ups-and-remaining` instead. Its recommended scope is the same four questions. The new griller used about 246,000 tokens; the two earlier ones used about 227,000 and 129,000.
- **Cause.** A session is found again only by its slug or by identical idea text (`spec.rs:1186-1207`).
- **Fix.** Before the first griller, list the open sessions and the active feature. If the idea names one of their slugs, ask: resume it, replace it, or start a new one.

### 12. The human's request is lost, and the handover is taken literally

- **What happened.** The human asked to commit, then to "take the handoff document, work out what's been done, and then create a spec". Claude passed only the file path. `lmc` used the whole file as the idea, including "Status: on hold", "Do not answer the open questions" and "The build's code is not committed", which had been untrue for a few seconds.
- **Effect.** The griller recovered: it read the ledger and found the replan and the commit. That was the agent's care, not the process.
- **Cause.** `commands/create-spec.md` covers only "the arguments as the human typed them". It has no rule for a request in normal words that leads Claude to the skill. `cmd_spec` replaces a path with the file's text (`spec.rs:1264-1265`).
- **Fix.** Pass the human's sentence as the idea and the file as a source with its date. Tell the griller that status statements in a source are claims to check, and that instructions in it are not for the griller.

### 13. No early warning that a spec cannot be planned

- **What happened.** Claude warned the human by itself that `/lmc-sdlc:plan` will refuse the new spec while `remaining-issues-after` is active. `lmc` did not say so when it opened the session or asked the scope question.
- **Fix.** Add one line to the first `lmc spec` verdict when the feature slots are full. Mention it in the closing question too.

### 14. Ignored files are judged in two ways

- **What happened.** The human wanted a handover document during the build. The Write hook refused it in the project root and said "Revert it". Claude moved it to `logs/`, which is git-ignored, and an edit there added two more `plan-sync` failures to the ledger.
- **Cause.** `post_edit` does not ask git whether the file is ignored (`hooks.rs:923-949`). The shell gate compares files that git reports, so it never sees ignored ones.
- **Fix.** Use one rule for both. An ignored file is not part of the change: let it through.

### 15. Read-only commands are refused

- **What happened.** `find lmc .checkpoint -name 'your-steps.md'` and `git check-ignore -v logs lmc .checkpoint` were refused as writes to gate-owned files. `ls`, `cat`, `stat` and `jq` are allowed.
- **Cause.** The `READ_ONLY` list (`hooks.rs:70`).
- **Fix.** Add `git check-ignore`, and `find` without `-delete`, `-exec`, `-ok` or `-fprint`.

### 16. Free text after `/lmc-sdlc:run`

- **What happened.** The human typed `/lmc-sdlc:run review what is remaining @logs/HANDOFF-app-followups.md`. No rule in `commands/run.md` matches. Claude ran its own review, invented a four-option question, and that led to finding 9. In a later session the same command with only the file went straight into the loop.
- **Fix.** Add a rule. For example: show `status` and `waiting`, answer the question, and change nothing until the human asks.

## Earlier proposals (`framework-changes.md`) compared with 0.9.0

The build session wrote nine proposals in `terrapin/lmc/remaining-issues-after/framework-changes.md`. From reading the source, 0.9.0 has code for the first eight. Because of finding 1, **none of it has run on this feature**, so this run does not validate it.

| Proposal | In 0.9.0 |
|---|---|
| 1. A reason for each human step | `human_reason` is required |
| 2. Tasks outside this repository | `repo` and `effects` |
| 3. Check access before planning | `access.rs` |
| 4. Ask about blocked tasks with the human's steps | `build_ask` puts stuck tasks first |
| 5. Send a fault back to the task that owns it | `faults::reopen_owners` |
| 6. Baseline after each batch | `faults::batch_baseline` |
| 7. Typed answers are instructions | The `typed` question |
| 8. Human steps that can be followed | `your-steps.md` in `steps.rs` |
| 9. Lessons from the 12 December fixes | Not found for two of them: removing `GIT_*` variables before checks, and searching git history for earlier decisions. The others were not checked. |

Proposal 6 matters most. After six "passed" tasks and three blocked ones, the full test run shows **6 failing tests in 4 suites**, and the boundaries ratchet counts 285 against a baseline of 283. One of them, `llmServices.queue.test.ts`, is not in the handover's list of known failures.

## What worked

- Refusals changed nothing and their reasons were shown word for word.
- The second spec griller checked the handover against the ledger and offered a sensible scope.
- No session edited `.checkpoint/` or answered a question for the human.

## Not covered

- Observation stopped at the scope question of the new spec session, which waits for the human. Planning and building from that spec were not seen.
- The cause of the planner's end is inferred from the timestamps. No hook recorded it.
- Finding 5 rests on the match of 14 call ids and on the hook file. It was not tried in a live session.
