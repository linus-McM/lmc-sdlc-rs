# Bug: the plan approval question can exceed the pop-up limit

Found 2026-12-21 while planning `tablet-phone-proportions` in the SurfSeer app (lmc-sdlc 0.9.0).

## What happened

`lmc next --stage plan` returned the approval `ask` with a question of 2,128 characters, tag included. `QUESTION_MAX` is 1,900. Claude Code's `AskUserQuestion` refused it:

> InputValidationError: A question, label or description (about 2,000 characters at most) ... is too long to show whole, so the user was not shown the question.

The coordinator may not shorten the question: the post-ask hook records an answer only against the exact text. lmc has no other approve path. The feature is stuck at `phase: ready`. Each `lmc next` builds the same question, so retries fail the same way.

The plan: 24 requirements, 11 tasks, 7 assumptions, 1 irreversible line, a baseline. No change requests, no piles. Most tasks list 3 to 9 files with long paths, for example `src/ui/screens/CompassGuide/compassGuideLayout.ts`.

## Root cause

`brief` in `lmc-sdlc/cli/src/flow.rs` (called from the approval path near line 1615 with `room = QUESTION_MAX - TAG_ROOM - ask.len() - 1`) fits the text by dropping only three things, in order:

1. assumptions shown in full (`ASSUMPTIONS_SHOWN` down to 0),
2. the change notes,
3. the piles.

The rest is fixed and never cut:

- the head (title, tier, counts, routing),
- the replan note,
- up to `TASKS` (6) task lines, each with up to `FILES` (4) paths and the check,
- the irreversible lines, keep rule, stretch line and baseline,
- the closing pointers to plan.md.

When that fixed part alone is over `max`, the loop runs out of tries and returns the last, still too long, `text`. Nothing after it checks the length. With `auto` on, `deliver::promise` also lengthens `ask` (about 160 characters here), which shrinks `room` further.

The same pattern ("cut what you can, then return whatever is left") should be checked at the other callers of `QUESTION_MAX`: `flow.rs` near lines 2636, 2858 and 3137, and `steps.rs` near line 279.

## Required behaviour

- R1: Every question that lmc hands to an `ask` action is at most `QUESTION_MAX` characters, tag included, whatever the plan holds.
- R2: The approval question still begins with "Approve this plan, or type what to change?". It still names the irreversible actions, because the approval covers them. It still points to plan.md for everything it leaves out.
- R3: A plan that fits today produces the same question as today: existing e2e expectations stay unchanged.

## Suggested fix

Extend the cut sequence in `brief` after the existing cuts, so the fixed part can shrink too. Keep the cheapest losses first:

1. Drop the per-task check text: "check in plan.md" only, or nothing.
2. Drop the file lists, keeping the task id and title.
3. Show fewer task lines (`TASKS` down to 0), with the existing "And N more." and plan.md doing the rest.
4. Use the short baseline form ("lmc runs the command in plan.md").

Make `TASKS` and `FILES` parameters of `compose` instead of constants inside `brief`.

As a last resort, add a single guard where the `ask` is built (`decide::ask`, or a helper all callers share). If the question is still over `QUESTION_MAX`, cut the text at a word boundary and end it with " ... the rest is in <plan.md>." Fit the cut so the result plus the tag is within the limit. The question is then always askable, and the hook records the exact text lmc produced. Add a `debug_assert!`, or an `ok:false` in tests, so an over-long question from any new caller fails a test instead of a live session.

## Tests to add

- An e2e case modelled on the existing approval tests (`cli/tests/e2e.rs` near lines 2879 and 7198). Use a plan with 11 tasks, about 6 long file paths per task, 7 assumptions, one irreversible action, a baseline and `auto` on. Assert that `question.chars().count() <= QUESTION_MAX`, that it starts with the approve sentence, and that it contains "Irreversible:".
- A unit test that feeds `brief` a `max` smaller than the head plus the irreversible lines. It must still return text within `max`.

## Reproduce

The plan that triggered it is in the SurfSeer worktree `/Users/linus/orca/workspaces/surf-seer/dorado`, at `lmc/tablet-phone-proportions/plan.json`. Run `.checkpoint/lmc next --stage plan` there and measure `actions[].questions[0].question.length` of the `ask`: it is 2,128.

## Unblocking the stuck feature

After the fix ships in the plugin cache, the coordinator in that worktree runs `.checkpoint/lmc next --stage plan` again. The new, shorter question is asked and recorded as usual. No state under `.checkpoint/` needs editing.
