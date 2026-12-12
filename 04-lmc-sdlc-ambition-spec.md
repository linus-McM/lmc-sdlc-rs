# lmc-sdlc — Ambition Extension Specification

Status: Draft v1 · 2026-12-12. This is a target design for the increments after plugin 0.6.0. It describes nothing the plugin does today; `lmc-sdlc/README.md` is the reference for that.
Scope: Claude Code v2.1.337 or later, Claude Opus 5.5 (`claude-opus-5-5`), Claude Fable 5.2 (`claude-fable-5-2`), as in `03-lmc-sdlc-spec.md`.

Inputs:

- Addy Osmani, "Your Ambition is your Agent's Bottleneck.", X article, 2026-12-02 (https://x.com/addyosmani/article/2128026328871952420). Called "the article" below. x.com refused the fetch (HTTP 402), so the text was read on 2026-12-12 through the `api.fxtwitter.com` proxy. The article's six tables and its prompt block are images; they were read from the images.
- `03-lmc-sdlc-spec.md` ("03"): the target design this document extends.
- `lmc-sdlc/README.md`, plugin 0.6.0 ("0.6"): what exists.
- `checkpoint-implementation-spec.html` (CHECKPOINT): the foundation.

## How to use this document

- §1 reviews the article. §2 says where lmc-sdlc stands against it. §3–§5 set the rules, goals and data. §6–§15 are the requirements. §16 lists every article idea and its fate. §18 holds the acceptance tests and §19 the rollout.
- Each increment in §19 is one input for `/lmc-sdlc:plan`. Give the planner this file and name the increment; the sections an increment covers are listed there.
- Every requirement is one testable statement. The IDs (`AM-1`, `SG-3`, …) belong to this document, so the planner numbers its own requirements `P1`, `P2`, … and cites these.
- A requirement marked **prompt rule** changes an agent's instructions and has no gate. Every other requirement is decided by code in `lmc`.

## 1. Review of the article

### 1.1 The argument

Building is now cheap. A team that keeps its old plan and only asks an agent to do it faster gets a small gain, as factories did when they put electric motors on a floor laid out for a steam engine. The gain comes from changing the layout. Once building is cheap, three things limit a team, and none of them is the model:

1. **Verifying** that the work is right.
2. **Deciding** whether it ships.
3. **Killing** what should not ship.

The target is therefore not ten times the output but ten times the *validated* output. The same fall in cost that makes good work cheap makes bad work cheaper still, because nobody checks it. The article's test: of fifty reasonable-looking features an agent wrote, the number you could ship on Friday and stand behind is your real speed.

### 1.2 The frameworks it gives

| # | Section of the article | Framework | Content, condensed |
|---|---|---|---|
| A1 | The engine and the motor | Layout before speed | A plan made when building was expensive is the old factory floor. Ask whether you would still make that plan today. |
| A2 | You're usually the limiting factor | The task sets the ceiling | An agent given only small tasks is only ever seen to do small tasks. Give the larger goal, guardrails and a clear definition of done; do not script the steps; let a real check decide. A model's own estimates of time and scope repeat human habits and are too modest. |
| A3 | Slop also scales | Four layers of validation | Automated rejection (tests, evals, types, visual diffs, performance budgets). Safe exposure (preview environments, flags, staged rollouts, a kill switch). Real signal (telemetry you trust, a short loop to real users). A spec written first: what "good" means, agreed before anything is built. |
| A4 | The ladder | 2x, 5x, 10x, 100x | 2x: the same thing faster; tools change; the bottleneck moves from typing to reviewing. 5x: several streams in parallel; process changes; reviewing to coordinating. 10x: different things; verification changes; coordinating to checking. 100x: different questions; decisions change; checking to judgment. You can skip rungs but not checks. Most teams are at 2x and think they are at 10x. |
| A5 | Why not tomorrow? | Divide by 30, three piles | Divide an estimate by 30 and ask what would have to be true. The answers fall in three piles. Real constraints (legal review, a 40-hour migration, customer notice): start them today, in parallel, before building. Inherited constraints (a design review "we always do", "QA needs a week", the agent's own estimate): question each one. Verification constraints ("we would not know if it worked"): invest there; it is the real ceiling. Speed is a property of the plan, not of the people. |
| A6 | Clear the backlog | Risk × verifiability grid | Low risk, easy to verify: batch it, gate it with automated checks, ship behind flags, no meetings. Low risk, hard to verify: ship small to a subset, watch, keep or roll back. High risk, easy to verify: build with agents, then review the evidence yourself. High risk, hard to verify: spend your human time here. Verification carries the 45 routine items so judgment goes to the 5 that need it. |
| A7 | Experiment 20 times | The funnel | When building takes less time than the meeting, do not hold the meeting. Build about ten real prototypes, dogfood them (expect to cut half), run five-user tests, put two or three in front of a small cohort, A/B test one. Thresholds are set first. "The prototype is your spec. The learning log becomes your PRD." |
| A8 | Build what you don't know | Learn versus maintain | Cheap to build is not cheap to maintain. Anything built to learn carries: a metric and threshold written before launch, a kill date after which it is removed by default, a small blast radius (flag, cohort, labelled experimental), and a culture that rewards the kill. |
| A9 | The next product | The new-team question | Ask what a new team with today's tools would build against you. Internal tools and customers' workarounds are half-built products. Distribution, trust and judgment stay hard. |
| A10 | What stops you at 10x and 100x | What agents do not fix | Customer attention (ship coherent releases; prune). Decision cadence (move decisions to the work; agree cut-off criteria first). The rest of the company (draft docs and support material with the feature). Collisions (explicit ownership and interfaces; integration checks constantly, not at the end). Taste. Finished work that has not shipped is inventory. |
| A11 | Earning each zero | Prerequisites and three signals | Each rung has prerequisites and an arrival test (see §13). One signal per constraint: revert rate for verifying, time from evidence to decision for deciding, the share of missed-threshold experiments killed on time for killing. Revert rate is watched first. If it climbs, go back a level and build the checks you skipped. |
| A12 | Keep an impossible list | `IMPOSSIBLE.md` | For each thing the agent failed at, record the task, the prompt, the context and the check that failed. Re-run the list when models or checks improve. Many "impossible" tasks were underspecified. The article also gives prompts for pushing a roadmap (see §15). |
| A13 | Move the machines | The method | Pick one large task. Divide its estimate by 30. Write down what is in the way. Drop the obstacles that exist only because building was slow. Build the missing checks first. Give the goal, the guardrails, the definition of done and a way to check. If it fails, find which of three causes applies: a vague goal, a missing check, or a model that cannot do it yet. The author adds that this is not a call to spend tokens freely. |

### 1.3 Assessment

- The argument fits lmc-sdlc well. CHECKPOINT already holds that a gate, not a model, decides pass or fail. The article gives the reason to extend that rule from "is the code right" to "does it ship" and "is it removed".
- The article is written for product teams. Flags, cohorts, telemetry and user tests are things a project owns. lmc-sdlc can require that they are declared, run the checks around them, and decide in code from readings; it cannot supply them.
- The article gives no numbers for its signals ("climbs", "on time"). §13 proposes defaults and marks them as such.
- The article accepts changes that merge with no line-by-line review. CHECKPOINT keeps a human for tier 1 and tier 2. §16 records how the two are reconciled: the human signs evidence, not lines.
- Three points are advice with no mechanical form: taste, the courage argument of A1, and most of A9. They become part of an advisory brief (§15) and nothing more.

## 2. Where lmc-sdlc stands

By the article's ladder, 0.6 is a strong 2x tool with the verification habits of a higher rung. It has automated rejection and a spec written first. It has nothing for safe exposure, real signal, deciding or killing, and it runs one feature at a time.

| What the article asks | 0.6 today | Gap | Closed by |
|---|---|---|---|
| A spec first; "good" agreed before building | Spec copy, plan, open questions, one approval, hash pin | None | — |
| Automated rejection | Task check, final checks, baseline, pre-merge gate, fresh reviewer per task and FINAL | A check can pass while its requirement is unmet; nothing says how a requirement is proven | §7 |
| Give the goal, not the steps; do not narrow the ask | Planner never narrows, widens or drops a rule | Nothing surfaces the larger checkable version or sorts the obstacles | §6 |
| Real constraints start first | A human step is asked when the agents have no work left | Long-lead human steps start last | §6 |
| Risk × verifiability routing | Tier 0/1/2 by irreversibility | No second axis; human time is not steered to hard requirements | §8 |
| Several streams, no waiting on handoffs | One active feature; a worktree per feature | No parallel features, no ownership, no "what am I waiting on" | §9 |
| Batch the routine backlog | One stuck task stops the build at a question | No batch form; no way to carry on past one bad item | §10 |
| Experiment instead of arguing | Every open point is a question to the human | No variants, no funnel, no learning log | §11 |
| Safe exposure | None (03 defers it to Deploy) | No flag-off proof | §12 |
| Keep rule and kill date before launch | None | Nothing is ever removed by plan | §12 |
| Three signals; earn each rung | Ledger holds the raw rows | No signals, no rung, no cap | §13 |
| Impossible list | Stuck tasks end in Replan or Abandon; the record stays in the ledger | No list, no re-run | §14 |
| Prompts that push a roadmap | None | No front door before a spec exists | §15 |
| Docs and support with the feature | Whatever the spec asks | Nothing asks | §15 |

## 3. Precedence rule

1. CHECKPOINT wins over 03, and 03 wins over this document. A disagreement is a defect in this document.
2. An idea of the article carries over only where code can decide it. No model decides pass or fail, keep or kill, a rung, or a ranking.
3. The limits of 0.6 stay: `lmc` merges nothing, commits nothing, deploys nothing, removes no worktree and changes no tracked file of its own accord.
4. Every human decision is a question through AskUserQuestion, and only the PostToolUse hook records the answer (0.6, "Human-only decisions").
5. Everything agreed before the build is pinned by the approval hash. A change after approval is a replan with a new approval.

### Tags

| Tag | Meaning |
|---|---|
| `[A n]` | From section An of the article (§1.2). |
| `[CP x]` | Inherited from CHECKPOINT section or requirement x. |
| `[03 x]` | Inherited from, or changes, 03 section or requirement x. |
| `[0.6]` | Reuses behaviour the plugin already has. |
| `[DESIGN]` | A new decision of this document. |

## 4. Goals and non-goals

Goals G1–G8 are inherited `[03 §1]`. This document adds:

- **G9. Validated output.** Each step up in parallelism or autonomy is unlocked by checks that exist and is capped by measured signals.
- **G10. Ambition without guessing.** Planning shows the larger checkable version of the request and sorts what is in the way. It never narrows or widens the request without the human's answer.
- **G11. Human time goes where checks cannot.** Requirements that a check proves need no human reading. Requirements that only judgment can settle are put to the human one by one.
- **G12. Decisions are visible and fast.** Every decision the human owes is listed with its age. Criteria agreed before the build decide outcomes in code.
- **G13. Killing is planned.** Anything built to learn carries its keep rule, its decide-by date and its removal before it is built.
- **G14. Limits are remembered.** What the agents could not do is recorded and tried again.

Non-goals, added to those of `[03 §1]`:

- No feature-flag system, telemetry pipeline, preview environment, user-test tooling or deploy mechanism. The project supplies them; lmc-sdlc requires their declaration and runs checks.
- No scheduled or unattended run. A human approves every plan of tier 1 or 2.
- No time or effort estimate, anywhere.
- No Workflow-tool fan-out `[03 §1]`. Variants and streams go through coordinator sessions.
- No goal of spending more tokens `[A13]`. Every fan-out has a cap.

## 5. Concepts and data

### 5.1 Terms

| Term | Meaning |
|---|---|
| Kind | What a plan is: `feature` (0.6), `batch` (§10) or `experiment` (§11). The human chooses it at `lmc init`. |
| Pile | Where an obstacle belongs: `real`, `inherited` or `verification` `[A5]`. |
| Verify mode | How one requirement is proven: `check`, `exposure`, `signal` or `human` (§7). |
| Easy / hard | A requirement is easy to verify when its mode is `check`, and hard otherwise. |
| Risk | Low is tier 0 or 1. High is tier 2 `[CP R-2..R-6]`. |
| Quadrant | Risk × verifiability, computed by code (§8). |
| Stream | One active feature in its own worktree (§9). |
| Claim | The files an approved plan may touch: the union of its tasks' `files`. |
| Exposure | The declared flag, cohort, flag-off check, flag-on check and kill command (§12). |
| Keep rule | A metric, a threshold, a decide-by date and a removal plan (§12). |
| Watching | The state of a finished feature whose keep rule is not yet decided. |
| Signal | One of three numbers read off the ledger and git (§13). |
| Rung | 2, 5, 10 or 100: what the repository's checks and signals allow (§13). |
| Impossible list | The record of tasks the agents could not finish (§14). |

### 5.2 Additions to `plan.json`

Fields of 0.6 are unchanged. New fields are optional for `kind: feature` unless a requirement below says otherwise.

```json
{
  "kind": "feature",
  "user_facing": true,
  "ambition": {
    "ask": "what the spec asks for, in one sentence",
    "piles": [
      {"pile": "real", "text": "Legal reviews the consent copy", "task": "T6"},
      {"pile": "inherited", "text": "The spec asks for two design-review rounds", "question": "Q2"},
      {"pile": "verification", "text": "No sandbox identity provider to test against", "task": "T1"}
    ]
  },
  "requirements": [
    {"id": "R1", "text": "…", "spec": "…", "verify": "check"},
    {"id": "R4", "text": "…", "spec": "…", "verify": "human", "judged_by": "You open the settings page; the three options fit on one screen at 375 px."},
    {"id": "R5", "text": "…", "spec": "…", "verify": "signal"}
  ],
  "tasks": [
    {"id": "T6", "by": "human", "lead": true, "…": "…"},
    {"id": "T3", "evidence": ["build/shots/settings.png"], "…": "…"}
  ],
  "exposure": {
    "flag": "settings_v2",
    "cohort": "internal staff",
    "off_check": "FLAG_SETTINGS_V2=0 pytest -q",
    "on_check": "FLAG_SETTINGS_V2=1 pytest -q tests/settings",
    "kill": "scripts/flag off settings_v2"
  },
  "keep": {
    "metric": "share of requesters who use it weekly",
    "threshold": ">= 0.15",
    "read": "scripts/metric settings_v2_weekly_share",
    "decide_by": "2027-01-31",
    "removal": {"tasks": [{"id": "X1", "title": "remove settings v2", "files": ["…"], "check": "…"}]}
  }
}
```

A `batch` adds `triage` (§10). An `experiment` adds `variants` and `funnel` (§11).

### 5.3 Files

```
lmc/
  <slug>/
    release.md          # batch: one line per shipped item                       §10
    ejected.md          # batch: items taken out, with the reason                §10
    learning.md         # experiment and watching: what each cut or kill taught  §11, §12
    winner-spec.md      # experiment: the input for the feature that follows     §11
  impossible/<id>.json  # one entry per task the agents could not finish        §14
  IMPOSSIBLE.md         # the readable list, written by lmc                      §14
  stretch/<date>-<name>.md        # advisory brief                               §15
  stretch/<date>-<name>-batch.md  # candidate batch spec                         §15
.checkpoint/
  ladder.json           # attestations, declared guards and limits; gate-owned   §13
```

All of these are local and untracked, as `lmc/` and `.checkpoint/` are in 0.6.

### 5.4 Ledger rows

The five keys of `[CP V-7]` stay. New values of `gate`:

| Row | Written when | Section |
|---|---|---|
| `asked` | A tagged decision is first put to the human | §13 |
| `claim` | A plan's files are claimed at approval, or the claim is refused | §9 |
| `integration` | The feature's files are tested against the base branch | §9 |
| `item-park`, `item-eject` | A batch item is set aside, or taken out | §10 |
| `reading` | A metric or criterion value is recorded | §11, §12 |
| `cut`, `advance` | A variant leaves or passes a funnel stage | §11 |
| `watch` | A feature starts waiting for its keep decision | §12 |
| `keep`, `kill`, `override` | The keep rule is decided, the removal is done, or the human keeps it anyway | §12 |
| `revert` | A finished feature is found reverted | §13 |
| `ladder` | An attestation, a guard or a limit changes | §13 |
| `impossible` | An entry is added, re-run, solved or still open | §14 |

## 6. Ambition pass (AM)

Purpose `[A2, A5, A13]`: the plan states what stands between the spec and a finished build, and puts each obstacle where it belongs. The planner proposes; the human decides; `lmc` checks the structure.

| ID | Requirement | Tag |
|---|---|---|
| AM-1 | Every plan has `ambition.ask` and `ambition.piles`. Each pile entry has a `pile` of `real`, `inherited` or `verification` and a `text`. `lmc` rejects a plan without `ambition` and an entry with another pile. An empty `piles` list is allowed. | [A5] [DESIGN] |
| AM-2 | A `real` entry names a task with `"by": "human"` and `"lead": true`. `lmc` rejects a `real` entry that names no task, a task that is not a human step, or a lead task that depends on a worker's task. | [A5] |
| AM-3 | `lmc` asks every lead step at the first build-stage `lmc next`, in the same verdict that starts the first workers. A lead step blocks only the tasks that depend on it. Human steps without `lead` are asked as in 0.6, when the agents have no work left. | [A5] [0.6] |
| AM-4 | An `inherited` entry names a question whose options are `Keep` and `Drop`, and `Replace with a check` when the entry names one. `lmc` rejects an `inherited` entry with no question. After the answer, the entry holds the answer, and a dropped step is cited by no requirement. | [A5] [CP J-4] |
| AM-5 | **Prompt rule.** An inherited constraint is a process step that the spec or the project's documents require and that changes nothing a user can observe: a review round, a waiting period, a phase split, a deferral for effort. A CHECKPOINT gate, a tier sign-off and a rule for an irreversible action are never inherited constraints, and the planner never lists one. | [A5] [CP R-2..R-6] |
| AM-6 | `lmc` rejects an `inherited` entry whose question would drop an `irreversible` rule, a requirement marked `global`, or a final check. | [CP §6.1] [DESIGN] |
| AM-7 | A `verification` entry names a task that builds the missing check. `lmc` rejects the entry when it names no task, and when neither another task depends on that task nor a final check runs what it builds. | [A5, A13] |
| AM-8 | The planner may ask one stretch question per plan: a larger version of the request that the plan could still prove with checks. Its first option is `As specified`. `lmc` rejects a second stretch question. A requirement that comes from the stretch names it in `spec` (`Stretch S1`), and the approval question lists those requirements. | [A2] [CP J-4] |
| AM-9 | **Prompt rule.** The plan holds no time or effort estimate. The planner never splits, defers or drops scope because of expected effort. Spec text that defers work for effort alone ("later", "phase 2", "if time allows") becomes a question with the options `Build now` and `Leave out`. | [A2, A5] |
| AM-10 | **Prompt rule.** A worker task's `notes` state the goal, the limits and what done means. They hold no step-by-step procedure. A human step's `notes` still hold the exact command, as in 0.6. | [A2] [0.6] |
| AM-11 | The approval question lists the piles under three headings: "Starts now, yours", "Process steps dropped" and "Checks built first". The list obeys the 1,900-character limit of 0.6; what does not fit is in `plan.md`, and the question says so. | [0.6] |

## 7. Verification layers (VF)

Purpose `[A3]`: each requirement says how it is proven, so that a passing check is not taken for a met requirement.

| Mode | The article's layer | Proven by |
|---|---|---|
| `check` | Automated rejection | The task's check, or a final check for a `global` requirement |
| `exposure` | Safe exposure | The flag-off and flag-on checks of the `exposure` block |
| `signal` | Real signal | A reading compared with the keep rule's threshold, after release |
| `human` | Judgment | The human's answer to one question at sign-off |

| ID | Requirement | Tag |
|---|---|---|
| VF-1 | Every requirement has `verify`. `lmc` rejects a plan with a requirement that has none, or another value. | [A3] |
| VF-2 | A `check` requirement is cited by a task that has a check, or is `global` with a final check. | [0.6] |
| VF-3 | A plan with an `exposure` requirement has an `exposure` block (§12). | [A3] |
| VF-4 | A plan with a `signal` requirement has a `keep` block (§12). | [A3, A8] |
| VF-5 | A `human` requirement has `judged_by`: one sentence that says what the human looks at and what counts as good. `lmc` rejects one without it. The approval covers the sentence. | [A3] |
| VF-6 | At sign-off, before the name is asked, `lmc` asks one tagged question per `human` requirement, with its `judged_by` text and the options `Pass` and `Fail`. A `Fail` returns the tasks that cite the requirement, with the human's words as `decision`, and counts as a return. | [A6] [0.6] |
| VF-7 | **Prompt rule (reviewer).** For a `check` requirement, a recorded check that can pass while the requirement is unmet is an `important` finding. The finding names an input or a state for which the check passes and the requirement fails. | [A3] [CP R-1] |
| VF-8 | A task may list `evidence`: files its check writes, such as a screenshot or a report. After a passing check, `lmc` fails the task-check row when an evidence file is missing or older than the start of the check. Evidence files are not plan-sync failures. The sign-off brief lists them by path. | [A11] [0.6] |
| VF-9 | A feature is hard to verify when one of its requirements is hard. `lmc status` and the approval question name the count of each mode. | [A6] |

## 8. Routing grid (RT)

Purpose `[A6]`: route by risk and by verifiability. Tiers are unchanged `[CP R-2..R-6]`; the grid adds what each quadrant must carry.

| | Easy to verify | Hard to verify |
|---|---|---|
| **Low risk** (tier 0, 1) | *Batch.* May be planned as a batch (§10). Sign-off as the tier says, on the evidence brief. | *Ship small.* Needs `exposure` with a named cohort and a `keep` rule. Goes to watching after the build. |
| **High risk** (tier 2) | *Review evidence.* The brief shows, per requirement, the check, its result, the hash of the files it ran on and the evidence files. Two sign-offs. | *Human time.* Each hard requirement is `human`. Never a batch, never an experiment. |

| ID | Requirement | Tag |
|---|---|---|
| RT-1 | `lmc` computes the quadrant from the tier and the verify modes. No agent sets it. The approval question, `plan.md` and `lmc status` name it. | [A6] [DESIGN] |
| RT-2 | Low risk, hard to verify: `lmc` rejects the plan without an `exposure` block whose `cohort` is set, or without a `keep` block. | [A6, A8] |
| RT-3 | High risk, easy to verify: the sign-off brief has one line per requirement with the check command, its result, `files_sha` and the evidence paths. | [A6] [0.6] |
| RT-4 | High risk, hard to verify: `lmc` rejects the plan when a hard requirement has a mode other than `human`, and refuses `kind: batch` and `kind: experiment`. | [A6] [CP R-5] |
| RT-5 | The sign-off brief lists hard requirements first, then open findings, then one line that counts the requirements proven by checks. The limits of 0.6 on the question's length still hold; `signoff.md` holds the whole brief. | [A6] [0.6] |
| RT-6 | The number of human sign-offs is the tier's, in every quadrant. No quadrant lowers it. | [CP R-3..R-6] |

## 9. Parallel streams (PS)

Purpose `[A4 5x, A10 collisions]`: several features at once, each in its own worktree, with ownership decided by code and an answer to "what am I waiting on?".

| ID | Requirement | Tag |
|---|---|---|
| PS-1 | Up to `streams.max` features are active at once. The value is 1 below rung 5, and 3 from rung 5 on; the human may set it up to 5 (SG-9). `lmc init` beyond it is refused, and the refusal names each active feature and what it waits on. | [A4, A11] [0.6] |
| PS-2 | A second active feature needs a worktree of its own. `lmc init` refuses it with `LMC_WORKTREE=off`, with `--no-worktree`, or when no worktree can be made. | [0.6] |
| PS-3 | A session is bound to one feature: the one it ran `lmc init` for, or the one named in `/lmc-sdlc:plan <slug>` or `/lmc-sdlc:run <slug>`. With several active features and no slug, the verdict is `ok: false` and lists them. `lmc next` in a bound session returns actions for that feature only. | [DESIGN] |
| PS-4 | At approval `lmc` records the plan's claim. When the claim shares a file with the claim of another active feature, `lmc` does not ask for approval: it writes a failed `claim` row and asks the human to `Wait` for the other feature or to `Replan`. The question names the files and the other feature. | [A10] |
| PS-5 | A claim ends when its feature is done, abandoned or replanned. | [0.6] |
| PS-6 | The edit gates judge a write by the worktree it lands in, against that feature's plan. A write in the worktree of feature A by a session bound to feature B is denied. | [0.6] |
| PS-7 | After every passing task check, and before `lmc verify`, `lmc` tests whether the feature's changed files conflict with the tip of the base branch. The test creates no commit and moves no ref. A conflict writes a failed `integration` row and stops the stream at a question: `Continue` (after the human updated the worktree), `Replan` or `Not yet`. `lmc` does not merge or rebase. | [A10] [0.6] |
| PS-8 | `lmc waiting` lists every active and every watching feature with what it waits on (a decision and its id, a human step, an agent at work, a decide-by date), who owes it, and since when. Decisions the human owes come first, oldest first. | [A4 "What am I waiting on?"] |
| PS-9 | The SessionStart hook prints one line when the human owes a decision: how many, and the age of the oldest. | [A10 decision cadence] |
| PS-10 | Ledger rows from sessions that run at the same time are appended one at a time, and the seal stays valid. Decision ids stay unique in the repository. | [0.6] |
| PS-11 | A feature's decisions, returns, reviews and reports read only that feature's rows. | [0.6] |

## 10. Batch (BT)

Purpose `[A6]`: clear the agreed, routine part of a backlog in one plan, with one approval and one sign-off, and without stopping for one bad item.

A batch spec is a Markdown file whose top-level list items are the backlog items. One item is one line of work.

| ID | Requirement | Tag |
|---|---|---|
| BT-1 | The human chooses the kind: `lmc init <spec> --kind batch`. The planner never changes the kind. `lmc init` refuses it below rung 10 and names what is missing (SG-7). | [A6, A11] |
| BT-2 | `lmc` counts the items as the top-level list items of `spec.md`. It rejects a batch plan in which an item is neither built nor triaged out, or appears twice. At most `batch.max` items (default 50). | [A6] [DESIGN] |
| BT-3 | A built item is one requirement and one task that cites it, with a check of its own. The task has `item`: the line of the spec. | [A6] |
| BT-4 | A triaged-out item is an entry of `triage.out` with its line, a `reason` and its quadrant. The reasons are `hard-to-verify`, `high-risk`, `irreversible`, `vague`, `conflict` (it contradicts another item) and `collision` (its files are claimed by another active feature). The planner asks no question about a triaged-out item. | [A6] |
| BT-5 | `lmc` rejects a batch plan of tier 2, with an `irreversible` entry, with a requirement whose mode is not `check`, or with a human step. | [A6] [CP R-5] |
| BT-6 | The approval question gives the counts first: how many items are built, how many are left out for each reason, and the path of the full list in `plan.md`. | [A6] |
| BT-7 | A task that reaches the return cap is parked: `lmc` writes an `item-park` row, parks every task that depends on it, asks no question, and goes on with the rest. | [A6 "no meetings"] [0.6] |
| BT-8 | When no task is left to run and at least one is parked, `lmc` asks one question that lists the parked items and why: `Ship without them`, `Retry them` or `Replan`. | [A6] |
| BT-9 | `Ship without them` ejects each parked item. `lmc` restores every file of an ejected item to its content at the latest passing check of another item, or at the approved commit when there is none, and deletes files only that item created. It writes an `item-eject` row per item, lists the item in `ejected.md` and adds it to the impossible list (IM-1). `lmc verify` then runs on what remains. | [A6, A12] |
| BT-10 | At `done`, `lmc` writes `release.md`: one line per shipped item, the text of its requirement, in spec order. No model writes it. The report names its path. | [A10 customer attention] |
| BT-11 | Sign-off follows the tier: none at tier 0, one human at tier 1, on a brief that gives the counts, the ejected items and the open findings. | [CP R-3, R-4] |

## 11. Experiments (EX)

Purpose `[A7]`: when a question can be settled by building the answers, build them and let thresholds agreed first decide.

```json
{
  "kind": "experiment",
  "variants": [
    {"id": "V1", "hypothesis": "A checklist gets more accounts to a first project than a tour."},
    {"id": "V2", "hypothesis": "A sample project gets more accounts to a first project than a checklist."}
  ],
  "funnel": [
    {"stage": "dogfood", "due": "2026-12-19", "advance": 2, "users": false,
     "criteria": [{"id": "C1", "text": "A new account reaches a first project without help", "type": "pass"}]},
    {"stage": "cohort", "due": "2027-01-09", "advance": 1, "users": true, "rank_by": "C2",
     "criteria": [{"id": "C2", "text": "Share of new accounts with a project in 7 days", "type": "number", "threshold": ">= 0.30", "read": "scripts/metric first_project_7d --variant {variant}"}]}
  ]
}
```

| ID | Requirement | Tag |
|---|---|---|
| EX-1 | The human chooses the kind: `lmc init <spec> --kind experiment`. `lmc init` refuses it below rung 100 and names what is missing. | [A7, A11] |
| EX-2 | A plan has 2 to `variants.max` variants (default 5; the human may set up to 10). Each has an id and a `hypothesis` of one sentence. Each task names its `variant`. | [A7] [A13 tokens] |
| EX-3 | The requirements are shared. `lmc` rejects a plan in which a variant has no task for a requirement that is not `global`. | [A7] |
| EX-4 | `lmc` rejects an experiment of tier 2 or with an `irreversible` entry. | [A8 blast radius] |
| EX-5 | Each variant is built in a worktree of its own, on branch `exp/<slug>-<variant>`, by the stream machinery of §9. Variants count against `variants.max`, not against `streams.max`. | [A7] [0.6] |
| EX-6 | A variant whose task reaches the return cap, or whose verify fails, is cut: `lmc` writes a `cut` row with the reason and asks no question. When every variant is cut, the experiment ends with no winner (EX-13). | [A7] |
| EX-7 | `funnel` is an ordered list of stages. Each stage has a name, a `due` date, `advance` (how many variants go on), `users` (whether people outside the team see it) and at least one criterion. A criterion is `pass` (the human answers Pass or Fail) or `number` (a threshold, and optionally a `read` command). `lmc` rejects a number criterion with no threshold, due dates that do not increase, an `advance` that grows, a last stage whose `advance` is above 1, and a stage that can leave more variants than `advance` without a `rank_by` number criterion. | [A7] |
| EX-8 | The funnel is part of the approved plan and pinned by its hash. A change to a threshold, a date or `advance` after approval is a tamper, as for any plan field, and needs a replan. | [A8 "before launch"] [0.6] |
| EX-9 | A plan with a stage where `users` is true has an `exposure` block. Before the first such stage, `lmc` runs the tier's sign-off on the variants still in the funnel. | [A3, A8] [CP R-4] |
| EX-10 | At each stage, for each variant still in and each criterion, `lmc` runs the `read` command or asks the human, at most four questions to a pop-up. A `read` command must print one number and exit 0; otherwise the human is asked. Each value is a `reading` row, and only the PostToolUse hook records a human's value. | [A7] [0.6] |
| EX-11 | Code decides the stage. A variant that fails a criterion is cut. When more variants remain than `advance`, the highest by `rank_by` go on. A tie at the boundary is a question that names the tied variants. Each result is a `cut` or `advance` row. No agent ranks or judges a variant. | [A7, A10] [CP J-1] |
| EX-12 | At each `cut` and `advance`, `lmc` appends to `learning.md`: the variant, its hypothesis, the stage, the readings, and the criterion that decided. With each cut the human may type one line on why; it is stored as typed. No model writes this file. | [A7 "learning log"] |
| EX-13 | The experiment ends with one winner or none. Both close the feature with a passing `done` row. The report names the winner, every worktree left on disk (the human removes them), and `learning.md`. | [A7, A8 "celebrate the kill"] [0.6] |
| EX-14 | With a winner, `lmc` writes `winner-spec.md`: the original spec, the winner's hypothesis and the learning log. The report says to plan it with `/lmc-sdlc:plan` as a feature. `lmc` does not start that plan. | [A7 "the prototype is your spec"] |
| EX-15 | A plan question may carry `"testable": true` when each option is behaviour the plan could build and a criterion could tell apart. At rung 100, `lmc` adds the option `Build each and compare` to such a question. Choosing it is a change request that turns the plan into an experiment with one variant per option; the planner then adds the funnel, and the plan goes to approval as usual. | [A7 "don't have the meeting"] |

## 12. Exposure, keep and kill (KL)

Purpose `[A3, A8]`: what ships to learn is small in reach, has its keep rule written first, and is removed by default.

### 12.1 Exposure

| ID | Requirement | Tag |
|---|---|---|
| KL-1 | An `exposure` block has `flag`, `cohort`, `off_check`, `on_check` and `kill`. `lmc` rejects a block with one missing, and applies the rules for a task's check to both checks (no placeholder, no command a `deny` rule stops). | [A3] [0.6] |
| KL-2 | `lmc verify` runs `off_check` and `on_check` after the final checks, as `X1` and `X2`. A failure is a failed `verify` row that names the check. | [A3] |
| KL-3 | When the plan has a baseline, `off_check` must pass wherever the baseline passed: a baseline that passed before the build and an `off_check` that fails is a failed verify with the id `X1`. | [A3 kill switch] |
| KL-4 | `lmc` never runs `exposure.kill`. The sign-off brief and the kill question show it as the human's command. | [03 MN-5] [0.6] |

### 12.2 Keep rule

| ID | Requirement | Tag |
|---|---|---|
| KL-5 | A `keep` block has `metric` (text), `threshold` (`>=`, `>`, `<=` or `<` and a number), `decide_by` (a date after the day of approval) and `removal`. `read` is optional. `lmc` rejects a block that breaks one of these. | [A8] |
| KL-6 | `removal.tasks` holds tasks in the plan's task format, each with files and a check. `lmc` validates them as tasks and does not build them during the build. The approval question names their count. | [A8 "killing is cheap if you planned for it"] |
| KL-7 | The keep rule is pinned by the approval hash. A change after approval is a tamper and needs a replan; the `approve` row of the new plan follows the old one in the ledger. | [A8] [0.6] |
| KL-8 | A feature with a `keep` block goes to watching when its build is done and signed: `lmc` writes a `watch` row. A watching feature holds no stream slot and no claim. | [A8] |
| KL-9 | A decision is due on `decide_by`. The human may ask for it earlier with `lmc decide <slug>`, which is refused unless the human wrote a message since the last `lmc next`, as `lmc pause` is in 0.6. `lmc status`, `lmc waiting` and the SessionStart line name every decision that is due. | [A8] [0.6] |
| KL-10 | For the decision, `lmc` runs `read`, which must print one number and exit 0, or asks the human to type the number. The value is a `reading` row. | [03 MN-1] |
| KL-11 | Code compares the reading with the threshold. Met: a `keep` row, and the feature closes as kept. Not met, or no reading by `decide_by` plus `kill.grace_days` (default 3): the verdict is kill. No agent takes part. | [A8 "by default it gets killed"] [CP J-1] |

### 12.3 Kill

| ID | Requirement | Tag |
|---|---|---|
| KL-12 | On a kill verdict `lmc` asks one tagged question that gives the reading, the threshold, the kill command for the human, and the options `Remove now` and `Keep anyway`. | [A8] |
| KL-13 | `Keep anyway` needs a typed reason. `lmc` writes an `override` row with it. The feature closes as kept by override, and the signal of SG-5 counts it as not killed. | [A11] |
| KL-14 | `Remove now` builds the removal tasks as any build: a worktree, a worker per task, the task's check, a fresh reviewer, verify, the FINAL review and the tier's sign-off. No new approval is asked, because the approved plan held the removal. | [A8] [CP R-1] |
| KL-15 | A finished removal writes a `kill` row with the result `pass` and closes the feature as killed. A kill decided by `decide_by` plus the grace days is on time. | [A8 "celebrate the kill"] |
| KL-16 | At a kill, `lmc` asks the human for one line on what was learned and appends it to `learning.md`. The feature's concept in the knowledge base gets the state `killed` and that line, so a later planner reads it. | [A8, A10 "what you choose not to build"] [0.6] |

## 13. Signals and the ladder (SG)

Purpose `[A4, A11]`: read three signals off the ledger and git, and let them, with the checks that exist, set how much the repository may run at once.

### 13.1 Signals

| ID | Requirement | Tag |
|---|---|---|
| SG-1 | `lmc signals` prints the three signals and the inventory, each with its sample size, over the last `signals.window` finished features (default 20). `--json` prints them as JSON. It reads the ledger and git only: no model, no network. | [A11] |
| SG-2 | When a tagged decision is first put to the human, `lmc` writes an `asked` row with its id and kind. Asking the same decision again writes none. | [A11] |
| SG-3 | **Revert rate** is the share of finished features that were reverted. A feature is reverted when, on the base branch, every file of its claim again has the content it had at the approved commit after the feature's work had been there; or when a commit that git records as the revert of the feature's commit is on the base branch; or when the human confirms `lmc revert <slug>`. Each writes one `revert` row. A killed feature (KL-15) is not a revert. | [A11 "slop meter"] |
| SG-4 | **Decision latency** is the time from a decision's `asked` row to its `human` row. A pause does not stop the clock. `lmc signals` gives the median and the 90th percentile, in all and per kind of decision. | [A11] |
| SG-5 | **Kill discipline** is the share of features with a kill verdict (KL-11) that were killed on time (KL-15). An override and a late kill count against it. | [A11] |
| SG-6 | **Inventory** is the count and the oldest age of: features verified and not signed; features done whose work is not on the base branch; and watching features past `decide_by`. | [A10 "inventory"] |
| SG-7 | When the inventory reaches `inventory.max` (default: `streams.max`), `lmc init` first asks the human whether to start anyway. The question lists what is waiting and for how long. | [A10] |

### 13.2 The ladder

A rung is what the repository may do. It is computed each time from two things: the prerequisites that hold, and the cap the signals set. Prerequisites are checks and attestations, not time served: a repository whose checks exist may start at any rung `[A4 "skip rungs but not checks"]`.

| Rung | Unlocks | Prerequisites checked by code | Prerequisites the human attests | Arrival test of the article |
|---|---|---|---|---|
| 2 | One feature at a time (0.6) | None | None | You trust the agent's diffs for simple, well-defined tasks. |
| 5 | `streams.max` above 1 | Feature worktrees are in use; the last finished feature had a passing baseline; its pre-merge gate ran and was not `skip` | CI runs on every agent branch; each change gets a preview environment | Three to five things at once, and almost nothing reverted. |
| 10 | `kind: batch` | Rung 5; at least one guard is declared (SG-10) and every plan's final checks run it | Feature flags and staged rollouts exist; success criteria for product quality are written | Most changes merge without line-by-line review, and the revert rate does not climb. |
| 100 | `kind: experiment`, `Build each and compare` | Rung 10; one keep rule has been decided on time (KL-11) | Cohorts and trusted metrics exist; decisions are made weekly | Experiments hit their preset thresholds and nobody argues. |

| ID | Requirement | Tag |
|---|---|---|
| SG-8 | `lmc ladder` prints the rung, each prerequisite as met or missing with what would meet it, and the cap with its reason. `--json` prints the same as JSON. | [A11] |
| SG-9 | `lmc ladder set <key> <value>` changes an attestation, a guard or a limit (`streams.max`, `variants.max`, `batch.max`, `inventory.max`, `signals.window`, `revert.max`, `latency.max_days`, `kill.grace_days`). It asks the human to confirm with a tagged question and writes a `ladder` row. No agent can change `.checkpoint/ladder.json`. | [0.6] [CP D-3] |
| SG-10 | A guard is a command in one of the classes `eval`, `visual`, `perf` and `contract`. `lmc` rejects a guard that fails the rules for a check. Once a guard is declared, `lmc` rejects a plan whose final checks do not include its command. | [A3, A11] |
| SG-11 | **Cap by revert rate.** With at least `revert.min_sample` finished features (default 5) and a revert rate above `revert.max` (default 0.10), the rung is capped one rung below what the prerequisites give. The cap ends when the rate is at or below `revert.max`. | [A11 "go back a level"] |
| SG-12 | **Cap by latency.** With a median decision latency above `latency.max_days` (default 7), the rung is capped at 10. | [A11 "weekly rather than quarterly"] |
| SG-13 | `lmc init` refuses a kind or a stream that the rung does not allow. The refusal lists each missing prerequisite and each cap. Features already active go on. | [A11] |
| SG-14 | When `lmc revert` is confirmed, `lmc` asks one question: what check would have caught it. The answer is stored in the `revert` row, and `lmc ladder` lists the answers of the window under "Checks to build". | [A11 "build the checks you skipped"] |
| SG-15 | `lmc status` ends with one line: the rung, the revert rate, and the count of decisions the human owes. | [A11] |

The defaults in SG-11 and SG-12 are proposals; the article gives no numbers. §20 item 1 covers how to set them.

## 14. Impossible list (IM)

Purpose `[A12, A13]`: keep what the agents could not do, with enough to try it again, and try it again.

| ID | Requirement | Tag |
|---|---|---|
| IM-1 | `lmc` adds an entry when a task that reached the return cap leaves the plan unfinished: its feature is abandoned, a replan removes or changes it, a batch ejects it (BT-9), or its variant is cut (EX-6). A stuck task that a retry then finishes adds none. | [A12] [0.6] |
| IM-2 | An entry holds: the task as the worker read it (the output of `lmc task show`), the text of its requirements, a copy of `spec.md` and its hash, the approved commit, the plan's `model` and `effort`, the version of `lmc`, the check with its exit code and the end of its output, the review findings that returned it, and the count of returns. | [A12 "task, prompt, context, failing check"] |
| IM-3 | When an entry is added, `lmc` asks the human for the cause: `Vague goal`, `Missing check` or `Model limit`. The answer is stored. At most four entries go in one pop-up. | [A13] |
| IM-4 | `lmc` writes `lmc/IMPOSSIBLE.md` from the entries: one section per entry with its state (`open`, `solved`), its cause, and its history of runs with date, model and result. No model writes it. | [A12] |
| IM-5 | `lmc impossible` lists the entries. `lmc impossible show <id>` prints one. `lmc impossible export` copies the list to `IMPOSSIBLE.md` at the repository root; it is refused while a feature is active and when the human did not ask for it. | [A12 "in your repo"] [0.6] |
| IM-6 | `lmc impossible rerun <id>` writes a spec from the entry (the requirements, the check, and what the human typed as better input) and starts it as a feature through `lmc init`. It is planned, approved and built as any feature. | [A12 "re-run with better input and a better check"] |
| IM-7 | When that feature is done, the entry becomes `solved`, with the date, the model and what changed: the input, the check, or neither. When its task reaches the return cap again, the entry stays `open` with one more run in its history. Both write an `impossible` row. | [A12] |
| IM-8 | The SessionStart hook prints one line when open entries exist whose last run used another plan `model` than the current default, or an older version of `lmc`: how many, and the command to list them. | [A12 "models change every few months"] |
| IM-9 | The planner's prompt names `lmc/IMPOSSIBLE.md` when it exists. **Prompt rule:** the planner reads the open entries that touch the spec's files and gives such a task a check and notes that answer the recorded cause. | [A12] |

## 15. Stretch brief and collateral (ST, RL)

### 15.1 Stretch brief

Purpose `[A5, A9, A12 prompts]`: a front door before a spec exists. It is advice. No gate reads it, and nothing is built from it until the human gives a file to `/lmc-sdlc:plan`.

| ID | Requirement | Tag |
|---|---|---|
| ST-1 | `/lmc-sdlc:stretch <file>` takes a roadmap or a backlog: a Markdown file whose top-level list items are the items. It runs while features are active and changes no feature's state. | [A12] |
| ST-2 | A `stretcher` agent writes `lmc/stretch/<date>-<name>.md`. It has no Bash, Agent, AskUserQuestion or NotebookEdit, and a hook denies its writes outside `lmc/stretch/`. | [0.6] [CP R-1] |
| ST-3 | The brief has these sections, in this order: **Rewritten roadmap** (building costs a tenth; review capacity, user attention and the decision process are unchanged); **What would have to be true** (per item, the obstacles to a much earlier date, in the three piles); **Test instead of debate** (each open decision with its cheapest test, its success criterion and its decide-by date); **Checks to build** (what is missing to ship safely at that pace); **Stop doing**; **The new team** (where a two-person team would start against this product, what it would not build, what users put up with today, and what of that could be built in two weeks); **Grid** (every item in one quadrant of §8). | [A5, A6, A9, A12] |
| ST-4 | `lmc stretch check <file>` fails when a section is missing or empty, when an item of the input is in no quadrant or in two, or when an entry of "Test instead of debate" lacks a test, a criterion or a date. The command that wrote the brief runs the check and sends a failing brief back, at most three times. | [CP V-1, §11.3] |
| ST-5 | `lmc` writes `<date>-<name>-batch.md` from the Grid: the low-risk, easy-to-verify items as a batch spec (§10). The command's last line names both files and says that `/lmc-sdlc:plan` plans one. It starts no plan. | [A6] |
| ST-6 | **Prompt rule.** The stretcher gives no time or effort estimate, and does not shrink an answer to fit the present pace. | [A5, A12] |

### 15.2 Collateral

Purpose `[A10 "the rest of the company"]`: what users and support need arrives with the feature.

| ID | Requirement | Tag |
|---|---|---|
| RL-1 | Every plan has `user_facing`, true or false. `lmc` rejects a plan without it. | [A10] |
| RL-2 | A plan with `user_facing: true` has a requirement for what users or support must be told (documentation, a change note, a support reply), cited by a task; or an assumption that starts with `No collateral:` and gives the reason. `lmc` rejects a plan with neither. The approval covers the assumption, as it covers every assumption. | [A10] [0.6] |

## 16. Conflict register: what carries over from the article

| Idea of the article | Fate | Decided by |
|---|---|---|
| The bottleneck is verifying, deciding and killing | **Kept** as G9–G13 | — |
| Give the goal, guardrails and definition of done; do not script the steps | **Adapted**: tasks keep their files and checks, because the gates need them; only `notes` stop scripting (AM-10) | CP V-2 (plan sync) |
| Pretend the agent is a superintelligence; push past what the model suggests | **Adapted**: one stretch question; the human chooses; never a silent widening (AM-8) | CP J-4; planner rule "never widen" |
| Divide the estimate by 30 | **Adapted**: no estimates exist to divide; the three piles carry the result (AM-1..AM-9) | DESIGN |
| Real constraints start today, in parallel | **Kept** (AM-2, AM-3) | — |
| Question inherited constraints | **Adapted**: each is a question; a CHECKPOINT gate, a tier or an irreversible rule is never one (AM-4..AM-6) | CP R-2..R-6, §6.1 |
| Build the missing checks first | **Kept** (AM-7, SG-14) | CP V-1 |
| Four layers of validation | **Kept** as verify modes (§7) | — |
| Flags, previews, staged rollouts, telemetry | **Adapted**: declared and checked, never supplied (KL-1..KL-4) | 03 G8; non-goals |
| Risk × verifiability grid | **Kept**, beside the tiers (§8) | CP R-2..R-6 |
| Most changes merge without line-by-line review | **Adapted**: the human signs an evidence brief; the count of sign-offs stays the tier's; `lmc` merges nothing (RT-5, RT-6) | CP R-3..R-6; 0.6 |
| Fifty backlog items in a month; a nightly habit | **Adapted**: a batch with one approval and one sign-off; no scheduled run | CP R-4; non-goals |
| Ship in coherent releases | **Adapted**: `release.md` per batch (BT-10) | DESIGN |
| Several streams, explicit ownership, constant integration checks | **Kept** (§9), capped at 5 streams | A4 "three to five" |
| Twenty experiments; ten prototypes | **Adapted**: 5 variants by default, 10 at most | A13 token note; A10 collisions |
| Dogfood, five-user tests, cohorts, A/B | **Adapted**: `lmc` records readings and applies thresholds; it runs no test and ships nothing | non-goals; CP J-1 |
| Let experiments decide | **Kept**: thresholds compared in code (EX-11, KL-11) | CP J-1 |
| Metrics up front, a kill date, kill by default | **Kept** (KL-5..KL-11); the removal still passes every gate and the tier's sign-off (KL-14) | CP R-1 |
| Celebrate the kill | **Kept**: a kill and a no-winner experiment are passing rows (KL-15, EX-13) | — |
| Three signals; revert rate first | **Kept** (§13.1) | — |
| Earn each zero; go back a level | **Kept** as the rung and its caps; thresholds are proposals (SG-11, SG-12) | DESIGN |
| `IMPOSSIBLE.md` in the repository | **Adapted**: `lmc/IMPOSSIBLE.md`, local; the root file only on `export` (IM-4, IM-5) | 0.6: `lmc` changes no tracked file |
| Prompts that push a roadmap; the two-person startup | **Adapted**: an advisory brief with a structure check (§15.1) | CP V-1 |
| Draft docs and support material with the feature | **Kept** (RL-1, RL-2) | — |
| Taste; knowing what not to build | **Not carried** as a mechanism. Killed features are visible to the planner (KL-16) | Precedence rule 2 |
| Internal tools and customer workarounds as products | **Not carried**, except as a section of the brief | Precedence rule 2 |

## 17. Commands, agents and hooks

| Surface | Change | Section |
|---|---|---|
| `lmc init` | `--kind feature\|batch\|experiment`; refuses by rung, stream count and claim; asks at the inventory limit | §9–§11, §13 |
| `lmc next` | Lead steps at build start; park and eject; funnel stages; watching; the kill question | §6, §10–§12 |
| `lmc verify` | Runs `X1`, `X2`; integration test first | §9, §12 |
| `lmc status` | Quadrant, verify modes, the rung line | §7, §8, §13 |
| `lmc waiting` | New | §9 |
| `lmc decide <slug>` | New | §12 |
| `lmc signals`, `lmc ladder [set]`, `lmc revert <slug>` | New | §13 |
| `lmc impossible [show\|rerun\|export]` | New | §14 |
| `lmc stretch check` | New | §15 |
| `/lmc-sdlc:plan`, `/lmc-sdlc:run` | Take an optional slug | §9 |
| `/lmc-sdlc:stretch` | New command | §15 |
| `planner` | Rules AM-5, AM-9, AM-10, IM-9; fields of §5.2 | §6, §14 |
| `reviewer` | Rule VF-7 | §7 |
| `stretcher` | New agent | §15 |
| SessionStart hook | One line each: decisions owed, decisions due, open impossible entries | §9, §12, §14 |
| PreToolUse hook | Session binding; `.checkpoint/ladder.json` protected as the rest of `.checkpoint/` | §9, §13 |

## 18. Acceptance tests

Every test is an end-to-end test of the `lmc` binary, in the manner of `cli/tests/e2e.rs`: a human's answer replays the hook event.

| ID | Test | Expect |
|---|---|---|
| AT-AM1 | Plan with no `ambition` | Plan rejected; the reason names the field |
| AT-AM2 | `real` entry names a worker's task | Plan rejected |
| AT-AM3 | Plan with a lead human step and two worker tasks; first build `lmc next` | One verdict holds the "Your step" question and both workers |
| AT-AM4 | `inherited` entry whose question drops an `irreversible` rule | Plan rejected |
| AT-AM5 | `verification` entry whose task nothing depends on and no final check uses | Plan rejected |
| AT-AM6 | Two stretch questions | Plan rejected |
| AT-VF1 | Requirement with no `verify` | Plan rejected, naming the requirement |
| AT-VF2 | `human` requirement; answer `Fail` at sign-off | Its tasks are pending again; one return counted; the words are in `decision` |
| AT-VF3 | Task lists `evidence`; the check passes and writes no file | `task-check` row fails, naming the file |
| AT-RT1 | Tier 1, one `signal` requirement, no `exposure` | Plan rejected |
| AT-RT2 | Tier 2 plan, `--kind batch` | Refused |
| AT-RT3 | Tier 2, all `check` | The brief has one evidence line per requirement; two sign-offs asked |
| AT-PS1 | Rung 2; second `lmc init` | Refused; names the active feature and what it waits on |
| AT-PS2 | Rung 5; two plans that share a file; approve the second | Failed `claim` row; question with `Wait` and `Replan`; no approval asked |
| AT-PS3 | A session bound to A edits a file in B's worktree | Denied |
| AT-PS4 | Base branch gains a commit that conflicts with a task's file; the task check passes | Failed `integration` row; the stream stops at the question; no commit, no ref moved |
| AT-PS5 | Two sessions append rows at once | Every row is in the ledger; the seal is valid |
| AT-PS6 | A waits on a sign-off, B on an agent; `lmc waiting` | A first, with the decision id and its age |
| AT-BT1 | Batch spec of 6 items; the plan builds 4 and triages 1 | Plan rejected: one item unaccounted |
| AT-BT2 | One task reaches the return cap | `item-park` row; no question; the other tasks go on |
| AT-BT3 | `Ship without them` | The item's files have their earlier content; `item-eject` row; an impossible entry; verify passes on the rest |
| AT-BT4 | Batch done | `release.md` has one line per shipped item and none for the ejected one |
| AT-EX1 | Funnel with a number criterion and no threshold | Plan rejected |
| AT-EX2 | Threshold edited after approval | `tamper` row; the build stops |
| AT-EX3 | Three variants; one fails a `pass` criterion; `advance` is 1; two numbers differ | One `cut` for the failure, one `cut` and one `advance` by rank; no agent was sent |
| AT-EX4 | Two variants tie on `rank_by` at the boundary | A question names both |
| AT-EX5 | Every variant cut | `done` row passes; the report says no winner; `learning.md` holds each cut |
| AT-EX6 | Stage with `users: true` and no `exposure` | Plan rejected |
| AT-KL1 | `off_check` fails at verify, baseline passed | Failed `verify` row with id `X1` |
| AT-KL2 | `decide_by` passed; `read` prints 0.09; threshold `>= 0.15` | `reading` row; the kill question shows both numbers and the kill command |
| AT-KL3 | No reading by `decide_by` plus the grace days | Kill verdict |
| AT-KL4 | `Keep anyway` with no reason typed | Not accepted; asked again |
| AT-KL5 | `Remove now` | Removal tasks run with worker, check and reviewer; `kill` row passes; the feature is killed; no approval was asked |
| AT-KL6 | An agent runs `lmc decide` with no message from the human | Refused |
| AT-SG1 | Ledger with 10 finished features, 2 reverted | `lmc signals` gives 0.20 with sample 10 |
| AT-SG2 | A commit on the base branch returns a feature's files to their approved content | One `revert` row; a second `lmc signals` adds none |
| AT-SG3 | Prerequisites of rung 10 hold; revert rate 0.20 | `lmc ladder` gives rung 5 and the cap's reason; `--kind batch` is refused |
| AT-SG4 | An agent edits `.checkpoint/ladder.json` | Denied |
| AT-SG5 | A guard is declared; a plan's final checks lack it | Plan rejected |
| AT-SG6 | Inventory at the limit; `lmc init` | The question lists what waits; no feature starts before the answer |
| AT-IM1 | A feature with a stuck task is abandoned | One entry with the task, the check output and the returns; the cause is asked |
| AT-IM2 | A stuck task passes after `Retry` | No entry |
| AT-IM3 | `lmc impossible rerun <id>`; the feature is done | The entry is `solved` with date and model |
| AT-IM4 | `lmc impossible export` while a feature is active | Refused |
| AT-ST1 | A brief that leaves one input item out of the Grid | `lmc stretch check` fails and names the item |
| AT-ST2 | The stretcher writes outside `lmc/stretch/` | Denied |
| AT-RL1 | `user_facing: true`, no collateral requirement, no `No collateral:` assumption | Plan rejected |

## 19. Rollout

Each increment is one `/lmc-sdlc:plan` input and one release. The order follows the article: watch the revert rate first, build checks before adding parallel work, and add a rung only when its checks exist `[A4, A11]`.

| # | Increment | Sections | Exit |
|---|---|---|---|
| 1 | Signals: `asked` rows, `lmc signals`, `lmc revert`, the status line | §13.1 (SG-1..SG-6), SG-14, SG-15 | AT-SG1, AT-SG2; the signals of this repository's own ledger are printed |
| 2 | Ambition pass and verify modes | §6, §7, RL-1, RL-2 | AT-AM1..6, AT-VF1..3, AT-RL1 |
| 3 | Routing grid and the evidence brief | §8 | AT-RT1..3 |
| 4 | Impossible list | §14 | AT-IM1..4 |
| 5 | Ladder and parallel streams | §13.2 (SG-7..SG-13), §9 | AT-SG3..6, AT-PS1..6; two features built at once on one repository with no revert |
| 6 | Exposure, keep and kill | §12 | AT-KL1..6; one feature kept and one killed on time |
| 7 | Batch | §10 | AT-BT1..4; a batch of at least 10 items done with at most one sign-off |
| 8 | Experiments | §11 | AT-EX1..6; one experiment run to a winner or to none |
| 9 | Stretch brief | §15.1 | AT-ST1, AT-ST2 |

Increments 2, 3, 4 and 9 change no limit on parallel work and may be built in any order after 1.

## 20. Open items

| # | Item | Proposed handling |
|---|---|---|
| 1 | The article gives no thresholds. `revert.max` 0.10, a window of 20, a minimum sample of 5 and a latency of 7 days are guesses. | Run increment 1 on real ledgers for a month and set the defaults from what it prints. Until then the caps warn and do not refuse. |
| 2 | Linking a finished feature to the base branch by file content (SG-3, SG-6) misses a feature that was changed before it was merged. | Fall back to the commit that the worktree's branch points at, and to `lmc revert`. Measure how often content matching fails. |
| 3 | A partial revert or a fix-forward is slop that SG-3 does not count. | Report the returns per task and the count of replans beside the revert rate. They do not cap the rung. |
| 4 | `lmc` does not know the model id an agent resolved to; the plan's `model` field is the only record (IM-2, IM-8). | Probe whether the SubagentStop payload or the transcript names it. Record it when it does. |
| 5 | The integration test of PS-7 needs the uncommitted work as a tree. | A temporary index and `git merge-tree`. Probe that it leaves no object a later `git gc` would mistake for work. |
| 6 | Restoring an ejected item's files (BT-9) needs the file content at each passing check. | Store each file as a git blob at a passing check; no commit, no ref. Confirm that the blobs survive until the batch ends. |
| 7 | One state file and one seal serve one feature in 0.6. | State per feature under `.checkpoint/`, one ledger, one seal, one lock. Decide in the plan of increment 5. |
| 8 | An attestation is a typed "yes" (SG-9). Nothing proves that CI or a preview environment exists. | Accepted, as the tier rests on the honesty of the signers in 0.6. Where a command can prove it, make it a guard instead. |
| 9 | Fifty items mean fifty fresh reviews. The cost is not measured. | Measure tokens per item in increment 7 before raising `batch.max`. |
| 10 | A watching feature needs someone to open a session on the decide-by date. | The SessionStart line is the only reminder. A scheduled reminder is the human's to set up; `lmc` starts none. |
| 11 | Variants on separate branches can each pass and still disagree on shared files when the winner is planned as a feature. | `winner-spec.md` is planned from the base branch, not from the variant's branch. The prototype is evidence, not the code that ships. |
| 12 | Several features may need one sign-off as one release `[A10]`. | Not specified. Take it up after increment 7 shows how `release.md` is used. |
