# lmc-sdlc — Final Specification

Status: Final draft v1 · 2026-12-05. This is the target design. It is not a description of the plugin in `lmc-sdlc/`; see "Implementation status" below.
Scope: Claude Code v2.1.337 or later, Claude Opus 5.5 (`claude-opus-5-5`), Claude Fable 5.2 (`claude-fable-5-2`).

Inputs:

- `checkpoint-implementation-spec.html` (CHECKPOINT): the foundation.
- The `sdlc` plugin 2.0.0 (`~/.claude/plugins/marketplaces/sdlc`): the overlay.

## Implementation status

The plugin in `lmc-sdlc/` (version 0.3.0) implements one slice of this design, with a different shape. `lmc-sdlc/README.md` describes what it does and is the reference for its behaviour. Do not judge a run of the plugin against the sections below.

What the plugin implements:

- Two commands. `/lmc-sdlc:plan <spec>` takes a finished specification as its input and copies it to `lmc/<slug>/spec.md`. A `planner` agent writes `lmc/<slug>/plan.json`, `lmc` draws `plan.drawio`, and the human answers the open questions and approves. This stands in for the Plan and Design phases and the build plan (§5, §6, §7.1). `/lmc-sdlc:run` does the build and the test exit (§7.2, §8): one `worker` per task, a task check, a fresh `reviewer` per task, `lmc verify`, a FINAL review, and tier routing with 0, 1 or 2 human sign-offs.
- One state machine in the `lmc` binary. `lmc next` returns the actions the session performs. This replaces the phase gates `lmc gate <name>` (§2, L-1) and the orchestration contract in CLAUDE.md (§14).
- Hooks registered by the plugin's `hooks/hooks.json`, each a call to `lmc hook <event>`: PreToolUse, PostToolUse, SubagentStop, Stop and SessionStart. This replaces the shell scripts of §3 and §12.
- The ledger `.checkpoint/log.jsonl`, state in `.checkpoint/state.json` with the approval hashes, the job manifest `.claude/jobs/<slug>.yaml`, and a tamper seal under `~/.lmc/seals/`.
- Human decisions through AskUserQuestion, recorded only by the PostToolUse hook.

What this document specifies and the plugin does not have:

- The files `intent.md`, `review.md`, `diff.patch`, `HANDOVER.md`, `.checkpoint/approved/<slug>.json`, `.lmc.toml`, `bands.toml`, `metrics.jsonl` and `lessons.md` (§3). The plugin's files are `spec.md` (the human's specification, not a Design artifact), `plan.json`, `plan.md`, `plan.drawio` and `review/` under `lmc/<slug>/`.
- The `scout` and `judge` agents (§3). The plugin's agents are `planner`, `worker` and `reviewer`.
- The hook scripts `lib.sh`, `guard-owned.sh`, `record-review.sh`, `no-delete.sh`, `log-denial.sh` and `repl-audit.sh`, and the TaskCompleted and PermissionDenied hooks (§3, §12).
- `lmc gate`, `lmc plan check`, `lmc design check`, `lmc build red` and `green`, `lmc trace` and `lmc test review` (§2, §7, §8, §12). The plugin's commands are listed by `lmc --help`.
- Separate Plan and Design phases with their own artifacts and gates (§5, §6), the `/code-review` and `/security-review` passes (TS-6), and the Deploy and Monitor flows (§9, §10).
- The sandbox, the permissions baseline (§13) and Code Mode. The plugin adds two permission denies and leaves the rest to the project.
- An out-of-band install of the binary (L-2). The plugin's launcher builds the binary with `cargo` on first use.

## 0. Precedence rule

lmc-sdlc is CHECKPOINT with a lifecycle on top. CHECKPOINT decides how work runs: layers L1–L6, gates, policy, isolation, review and orchestration. The sdlc package supplies only the shape of the work: four primary phases (Plan, Design, Build, Test) and two secondary flows (Deploy, Monitor).

1. Each CHECKPOINT requirement (V-, P-, D-, J-, S-, C-, T-, K-, R-) applies unchanged. This spec cites them by ID and does not restate them.
2. An sdlc behaviour carries over only if it fits CHECKPOINT. A behaviour that conflicts with CHECKPOINT is dropped or adapted. §11 lists every such decision.
3. An sdlc behaviour outside the six phases does not carry over. This covers Gortex wiring, Repomix packs and Archify documents. The knowledge bundle came back in 0.5.0 as an aid outside the phases (see the non-goals in §1).
4. When this spec and CHECKPOINT disagree, CHECKPOINT wins. Treat the disagreement as a defect in this spec.

### Tags

| Tag | Meaning |
|---|---|
| `[CP x]` | Inherited from CHECKPOINT section or requirement x. Its evidence tag (DOC/BLOG/TX/DESIGN) carries over. |
| `[SDLC→]` | Taken from sdlc and adapted to fit CHECKPOINT. |
| `[DESIGN]` | A new decision of lmc-sdlc. |

## 1. Goals and non-goals

Goals G1–G5 are inherited from `[CP §1]`. lmc-sdlc adds three goals:

- **G6.** Every change moves through Plan → Design → Build → Test. Each phase ends in a pass/fail check that a gate runs, not a check the model is asked to run.
- **G7.** What is built can be traced back to what was approved. Each requirement maps to a step, each step to a check, and each check to a ledger line.
- **G8.** Deploy and Monitor are optional. They reuse the same layers and add no mechanism of their own.

Non-goals: the non-goals of `[CP §1]`, plus:

- No code-knowledge gate. Since 0.5.0 lmc-sdlc keeps a Graphify code graph and an OKF bundle (`lmc/knowledge/`), re-indexed after each commit, as an aid for the planner, the worker and the reviewer: no gate reads it, it writes no ledger row, and `LMC_KNOWLEDGE=off` leaves it out. Gortex, Repomix and Archify are not part of lmc-sdlc.
- No Workflow-tool fan-out by default. Multi-agent work goes through the coordinator (L5), not through Workflow scripts.

## 2. Architecture

```
                         ┌───────────────────────────────────────────────┐
  Human ───────────────▶ │ L5 Coordinator  Fable 5.2                      │
                         │   owns the phase state machine                 │
                         │   PLAN ▶ DESIGN ▶ BUILD ▶ TEST ┊ DEPLOY ┊ MONITOR│
                         └───────────────┬───────────────────────────────┘
                                         │ one task = one thread/worker
                         ┌───────────────▼───────────────────────────────┐
                         │ L4 Workers  Opus 5.5                           │
                         │   scout · author artifact · build step         │
                         └───────────────┬───────────────────────────────┘
                                         │ every tool call
 ┌───────────────────────────────────────▼────────────────────────────────────┐
 │ L3 Gates   PreToolUse · PostToolUse · TaskCompleted · SubagentStop · Stop   │
 │            phase checks, step checks, full suite  ─▶ .checkpoint/log.jsonl  │
 │ L2 Policy  deny ▶ ask ▶ auto-mode classifier ▶ allow                        │
 │ L1 Isolate sandbox (local) · cloud VM (long/untrusted/deploy rehearsal)    │
 └───────────────────────────────────────┬────────────────────────────────────┘
                         ┌───────────────▼───────────────────────────────┐
                         │ L6 Review  fresh reviewer ▶ tier ▶ 0/1/2 humans│
                         └───────────────────────────────────────────────┘
```

Each phase is a set of coordinator tasks. It uses the same L1–L4 stack and ends at an L3 gate. The table shows where each phase sits in the layers.

| Phase | L5 coordinator does | L4 worker does | L3 gate that ends the phase | L6 |
|---|---|---|---|---|
| Plan | Frames the request, assigns a provisional tier | Scouts code, drafts `intent.md` | `lmc gate plan` (structure) | Coordinator judges |
| Design | Resolves concerns, fixes the tier | Drafts `spec.md` | `lmc gate design` (structure, traceability, irreversibility table) | Coordinator judges |
| Build | Gets the approval, delegates one step per worker | Red → green per step | TaskCompleted / SubagentStop: step check | — |
| Test | Runs the review, routes by tier | Fixes returned findings | Stop: full suite plus trace | Reviewer, then 0/1/2 humans |
| Deploy | Routes the release | Opens the PR, rehearses rollback | Deploy gate plus ask rules | Tier 2: 2 humans |
| Monitor | Reads the breach | Diagnoses (read-only) | Deterministic bands | Per tier |

The evaluation order for each tool call is unchanged `[CP §2]`.

## 3. File layout

This layout is the CHECKPOINT layout `[CP §3]` plus the `lmc/` artifact tree. New items are marked `+`.

```
~/.claude/
  settings.json                  # autoMode, Code Mode env, global denies           [CP]
  agents/
    reviewer.md                  # fresh-context reviewer (L6)                       [CP §10.2]
<project>/
  CLAUDE.md                      # tier table, phase index, coordinator contract     [CP]
  .claude/
    settings.json                # hooks, permissions, sandbox (committed)           [CP]
    settings.local.json          # written by /sandbox                               [CP]
    agents/
      worker.md                  # Opus 5.5 worker                                   [CP §11.2]
      judge.md                   # Fable 5.2 judge                                   [CP §3]
+     scout.md                   # read-only worker for Plan/Design research
    hooks/
      lib.sh                     # record/pass/fail                                  [CP §4.4]
      post-edit-check.sh         # PostToolUse fast checks + plan sync               [CP V-2]
      task-done-check.sh         # TaskCompleted: step / phase checks                [CP V-3]
      stop-check.sh              # Stop: full suite + trace                          [CP V-4]
      no-delete.sh               # PreToolUse delete guard                           [CP §6.4]
      log-denial.sh              # PermissionDenied ledger                           [CP P-6]
      repl-audit.sh              # Code Mode audit                                   [CP K-3]
+     guard-owned.sh             # PreToolUse: gate-owned files, Status lines, fix lock
+     record-review.sh           # PostToolUse on Skill|Agent: review evidence
    jobs/
+     <slug>.yaml                # feature manifest, generated at build approval
+     monitor.yaml               # recurring Monitor job (optional)
  .checkpoint/                   # gate-owned; Claude never writes here
    log.jsonl                    # the ledger (append-only)                          [CP V-7]
+   approved/<slug>.json         # approval pin (hashes, steps, files, tier)
+ lmc/
+   <slug>/
+     intent.md                  # Plan
+     spec.md                    # Design
+     plan.md                    # Build
+     review.md                  # Test (reviewer output)
+     diff.patch                 # Test (written by gate for read-only reviewer)
+     HANDOVER.md                # state for a fresh session (Path B)
+   bands.toml                   # Monitor control bands
+   metrics.jsonl                # Monitor readings
+   lessons.md                   # Monitor lessons
+ .lmc.toml                      # commands: test, test_one, typecheck, lint, build; protected_paths; envs
```

**L-1** `[DESIGN]` Gate logic lives in one CLI, `lmc`, written in Rust and carried from the sdlc binary. Hook scripts call `lmc gate <name>` through `lib.sh`. Each hook obeys the CHECKPOINT contract: it exits 2 on failure (V-5), uses `onFailure: "block"` where that is allowed (V-6), and writes the ledger (V-7).

**L-2** `[DESIGN]` overrides the sdlc runtime download. The `lmc` binary is installed once, out of band, and its checksum is verified. No hook downloads anything at session start. Runtime downloads would need github.com on every sandbox allowlist, which breaks S-4 and T-1.

**L-3** `[DESIGN]` overrides sdlc's fail-open hooks. If the binary is missing, the system fails closed:

- PreToolUse denies the call.
- Stop prints `{"decision":"block"}` and exits 0 (V-8).

**L-4** `[SDLC→]` The `.checkpoint/` directory, the `Status:` line of each artifact, and the fix lock are gate-owned. Three layers protect them, following D-3:

- a deny rule on `Edit`/`Write` for `.checkpoint/**`;
- a sandbox `denyWrite` on `./.checkpoint/**`;
- the `guard-owned.sh` PreToolUse hook, which also catches Bash writes.

### Ledger line

The five keys `[CP V-7]` are required: `ts`, `job`, `gate`, `result`, `detail`. lmc-sdlc adds optional keys:

- `phase`
- `step`
- `req`
- `sha` (HEAD)
- `hash` (artifact sha256)
- `agent_id`

```json
{"ts":"2026-12-05T10:00:00Z","job":"rate-limit","gate":"step","result":"pass","detail":"","phase":"build","step":3,"req":["R2"],"sha":"a1b2c3d"}
```

## 4. Tiers

Tiers are inherited `[CP R-2..R-6]`. lmc-sdlc adds rules for when each tier is set.

| Tier | Typical change | Build approval (§7) | Test exit (§8) |
|---|---|---|---|
| 0 | Docs, internal notes, test-only changes | Coordinator | Checks + AI reviewer |
| 1 | Normal feature or bug fix | 1 human | Checks + AI reviewer + 1 human |
| 2 | Irreversible or financial: migration, prod deploy, payments, auth, data deletion | 1 human | Checks + AI reviewer + 2 humans |

**TR-1** `[DESIGN]` Plan assigns a provisional tier. Design fixes the tier from the irreversibility table (DS-4). After Design accepts the tier, it can only go up.

**TR-2** `[DESIGN]` overrides sdlc's "no risk levels". The manifest carries the tier. The reviewer reports it, and routing uses it (`[CP §10.3]`).

## 5. Phase 1 — Plan

Purpose `[SDLC→]`: capture the request as `intent.md`.

The `intent.md` sections are:

- Problem
- Proposed outcome
- Affected users and systems
- Constraints
- Open questions
- **Tier (provisional)**: added by lmc-sdlc

| ID | Requirement | Tag |
|---|---|---|
| PL-1 | The coordinator opens the feature with `lmc plan new "<title>"`. This writes `lmc/<slug>/intent.md` from the template and adds a `plan:new` line to the ledger. | [SDLC→] |
| PL-2 | A `scout` worker reads the code the request touches. Its tools are Read, Grep and Glob. It returns findings as hypotheses with `path:line`. With Code Mode on, scouting is the K-2 read-and-aggregate use case. | [CP K-2] [SDLC→] |
| PL-3 | The coordinator asks the human only what the code and the request leave open. | [SDLC→] |
| PL-4 | Running `lmc plan check` is the Plan gate. It exits non-zero if a section is empty or missing, or if the tier is absent. The task that drafts intent.md stays open until it passes (TaskCompleted, exit 2). | [CP V-3] |
| PL-5 | The coordinator judges the draft. A worker authored it, so this is not self-review. On PASS, `lmc plan accept` sets `Status: accepted` and writes the hash to the ledger. On FAIL, the draft goes back to the worker; after 3 returns, the coordinator escalates. | [CP §11.3] |
| PL-6 | No human approval is needed at Plan. The human sees intent.md again at the build approval (§7). | [SDLC→] |

## 6. Phase 2 — Design

Purpose `[SDLC→]`: turn the accepted intent into `spec.md`.

The `spec.md` sections are:

- Requirements: a numbered list, cited as `R1`, `R2`, …
- Design
- Concerns
- **Irreversibility table**: added by lmc-sdlc
- Open questions
- Proof

| ID | Requirement | Tag |
|---|---|---|
| DS-1 | `lmc design new` is refused until intent.md is accepted and its hash matches the hash in the ledger. | [SDLC→] |
| DS-2 | Each requirement can be tested. Proof gives each `R<n>` at least one runnable command that exits 0 or non-zero. | [CP V-1] |
| DS-3 | Concerns lists every policy or security conflict and how the design handles it. The human is asked only about a concern the code and the intent cannot settle. | [SDLC→] |
| DS-4 | The irreversibility table lists every outward action the feature introduces or exercises, such as send, delete, publish, migrate, pay or read a secret. Each row asks "can I take it back?" A "No" row names the deny or ask rule that covers it and the tier it implies. `lmc design check` fails on a "No" row that names no rule. | [CP §6.1] [DESIGN] |
| DS-5 | Each rule DS-4 names is added to `.claude/settings.json` in the same commit. It is not deferred to Deploy. | [CP P-8, D-4] |
| DS-6 | Running `lmc design check` is the Design gate. It checks four things: requirements are a numbered list, each `R<n>` has a Proof command, each "No" row names a rule, and that rule is present in settings. | [CP V-3] [DESIGN] |
| DS-7 | When the intent allows more than one reasonable design, the coordinator may start up to 3 Opus workers in parallel, one per alternative. The judge (Fable) then picks one or merges them. This replaces sdlc's `design-panel` Workflow. | [CP §11.3] [SDLC→] |
| DS-8 | Acceptance works as in PL-5, and the ledger records the final tier. | [CP §11.3] |

## 7. Phase 3 — Build

Purpose `[SDLC→]`: write `plan.md`, get the approval, then build red → green, step by step.

The `plan.md` sections are:

- Files that change
- Order of work: numbered steps, each naming its failing test and the `R<n>` it delivers
- Risks
- Proof

### 7.1 Plan and approval

| ID | Requirement | Tag |
|---|---|---|
| BD-1 | `lmc build check` fails in three cases: a requirement no step delivers, a step that cites an unknown `R<n>`, or a step with no test id. | [SDLC→] |
| BD-2 | A plan critic may review the draft before approval. It is one Opus worker with four lenses: blast radius, test-first, ordering and spec coverage. It replaces the sdlc `plan-critic` Workflow, and the coordinator accepts or rejects each finding. | [SDLC→] |
| BD-3 | The approval is `lmc build accept`, and the permissions put it to a human as an `ask` rule (`Bash(lmc build accept*)`). At tier 0 the coordinator may accept without a human. At tier 1 or 2, one human approves the intent, the requirements and the plan together. | [CP R-6, §10] [SDLC→] |
| BD-4 | On approval, `lmc` writes three things: `.checkpoint/approved/<slug>.json` (the Status-masked sha256 of intent/spec/plan, the steps, the files, the tier and HEAD); `.claude/jobs/<slug>.yaml` (§7.3); and a `build:approve` ledger line. | [CP §7] [SDLC→] |
| BD-5 | After approval the plan is the contract. Any later change to intent, spec or plan is "tampered", and every later gate refuses it until `lmc build accept` runs again. | [SDLC→] |

### 7.2 Execution

| ID | Requirement | Tag |
|---|---|---|
| BD-6 | The coordinator delegates **one plan step per worker task**. The task text carries the step number, test id, files and `R<n>`. Under Path A each step is a thread; under Path B each is a `worker` subagent. | [CP §11.2–11.3] |
| BD-7 | Per step, the worker first writes the test, then runs `lmc build red <n>`. The gate refuses a red that passes, a red that exits 124, 126 or 127, and a red where no test ran. The worker then makes the smallest change and runs `lmc build green <n>`, which runs `test_one`, then the full suite, typecheck and lint. Each red and green writes a ledger line. | [SDLC→] [CP V-7] |
| BD-8 | A **TaskCompleted** hook (Path A) or **SubagentStop** hook (Path B) blocks completion until the ledger holds a passing `green` for the task's step at the current HEAD. It exits 2 with the missing evidence on stderr. | [CP V-3, §11.2] |
| BD-9 | **PostToolUse** on `Edit\|Write` runs fast checks on the changed file (lint, format) and plan sync. A file not in "Files that change" blocks with `decision: "block"` and asks the worker to add it with `lmc plan files add`, which needs a new approval, or to revert it. | [CP V-2, V-6] [SDLC→] |
| BD-10 | Fix mode: `lmc build fix on` takes a committed failing test and locks test files. `guard-owned.sh` denies edits to them until `fix off`, so a fix cannot rewrite the test that caught the bug. | [SDLC→] |
| BD-11 | Edits under `protected_paths` are denied by the three layers of D-3: deny rule, sandbox `denyWrite` and hook. | [CP D-3] [SDLC→] |
| BD-12 | A passing green may commit the step locally as `build(<slug>): <step>`. This is reversible, so no rule is needed. `git push` stays an ask rule. | [CP §6.1, §6.3] |
| BD-13 | When the code proves the plan wrong, the worker stops and reports. The coordinator asks the human, amends plan.md, and runs check and accept again. A worker never amends plan.md itself. | [SDLC→] |
| BD-14 | Builds run in the sandbox with `allowUnsandboxedCommands: false`. A build that runs longer than one sitting, or that runs third-party code, moves to a cloud session. | [CP S-1, S-5, C-1] |
| BD-15 | `lmc` updates HANDOVER.md after each red and green, so a fresh Path B session can resume. Path A relies on the Projects coordinator's memory instead. | [SDLC→] [CP §11.2] |

### 7.3 Generated feature manifest

The manifest is the job format `[CP §7.1]` with `kind: feature`. Its `checks` are what the gates run (J-3).

```yaml
name: rate-limit
kind: feature
tier: 1
model: claude-opus-5-5
effort: medium
artifacts: { intent: lmc/rate-limit/intent.md, spec: lmc/rate-limit/spec.md, plan: lmc/rate-limit/plan.md }
steps:
  - id: 1
    req: [R1]
    test: "pytest -q tests/test_limit.py::test_parse"
    files: [src/limit.py, tests/test_limit.py]
  - id: 2
    req: [R2, R3]
    test: "pytest -q tests/test_limit.py::test_window"
    files: [src/limit.py]
checks:                                   # Stop gate (§8)
  - "pytest -q"
  - "mypy src"
  - "ruff check ."
  - "lmc trace rate-limit"               # every R<n> → step → green in ledger
exceptions: flag
```

## 8. Phase 4 — Test

Purpose `[SDLC→]`: run the full suite, review the diff against the approved artifacts, and route the result by tier.

| ID | Requirement | Tag |
|---|---|---|
| TS-1 | The **Stop** gate runs the manifest's `checks`. If they fail, it exits 2 and puts stderr back to Claude. Running checks this way replaces sdlc's model-invoked `test run`. | [CP V-4, V-5] |
| TS-2 | `lmc trace <slug>` is a Stop check. It fails in four cases: a plan step with no ledger `green`; a planned file that was never changed; an approved artifact that was tampered with; or an edited file that is not in the plan. | [SDLC→] |
| TS-3 | When the checks pass, `lmc test prepare` writes `lmc/<slug>/diff.patch` (`git diff <base>...HEAD`) so the read-only reviewer can see the diff without Bash. | [DESIGN] |
| TS-4 | The reviewer is the CHECKPOINT reviewer: `model: fable`, tools Read/Grep/Glob, fresh context, reads the ledger (`[CP §10.2]`). This overrides sdlc's Opus reviewer with Bash and drops sdlc's Sonnet verifier. The gates already ran the checks, and the reviewer re-runs nothing. | [CP R-1] |
| TS-5 | The reviewer's criteria table covers three passes. **Bugs** and **Security** list findings, each with `Important` or `Nit` and `path:line`. **Compliance** gives one line per `R<n>`: met or not met, with evidence. Code that no step asks for is an Important Compliance finding. There are at most 5 nits. The verdict is FAIL if any Important finding is open. | [SDLC→] |
| TS-6 | Run `/code-review high` and `/security-review` over the branch. Both are fresh-context skills, which satisfies R-1. `record-review.sh` (PostToolUse on `Skill\|Agent`) writes a `review:<skill>` ledger line from the hook payload, not from what Claude says. This overrides sdlc's "the line is Claude's word". | [CP R-1, V-7] [DESIGN] |
| TS-7 | `lmc test review` merges the reviewer JSON and the skill findings into `review.md`. It refuses in three cases: a requirement without a verdict, an Important line that ends with neither `fixed: <commit>` nor `wontfix: <reason>`, or a skill in the review list that has no ledger line. Only a human may write `wontfix`, through AskUserQuestion. | [SDLC→] |
| TS-8 | Each Important finding goes back to a worker as a new red → green step. The approval amendment for that step happens automatically because the step cites an existing `R<n>`. There are at most 3 returns per task; after that the coordinator escalates under "Waiting on you". | [CP §11.3] |
| TS-9 | Routing follows `[CP §10.3]`. A PASS at tier 0 means complete. A PASS at tier 1 or 2 means a review request for 1 or 2 humans. A FAIL goes back to the worker. A `test:complete` line in the ledger closes the loop. | [CP §10.3] |
| TS-10 | Evals are optional: `evals/*.json`, run with `claude -p` in the sandbox. Each eval is one manifest check, and Monitor adds one eval per production incident. | [SDLC→] [CP J-3] |

The primary loop ends at TS-9. Deploy and Monitor run only on request.

## 9. Secondary — Deploy

| ID | Requirement | Tag |
|---|---|---|
| DP-1 | Deploy needs a `test:complete` ledger line at the current code HEAD. A code commit after review invalidates it. | [SDLC→] |
| DP-2 | Environments in `.lmc.toml` follow the irreversibility test, not free choice. **free** means reversible, such as staging. Its host is in `autoMode.environment` (P-5), and the classifier lets it run. **ask** means an `ask` rule on its release command. **gate** covers production and anything irreversible: an ask rule, tier 2 (two humans), and a rehearsed rollback. | [CP §6.1, P-5, R-5, R-6] [SDLC→] |
| DP-3 | `lmc deploy pr` writes `pr-body.md` from the artifacts and the ledger. Pushing the branch and running `gh pr create` stay ask rules. Claude never pushes to the default branch: `Bash(git push * main*)` and the force-push deny. CI runs on the PR, and lmc-sdlc does not replace it. | [CP §1 non-goal, D-*] |
| DP-4 | `lmc deploy rehearse` runs the rollback in a **cloud session or the sandbox**, never unsandboxed. The network allowlist names only the target's staging host. Credentials are network secrets (C-2). The ledger line records the command's sha256 and HEAD. | [CP C-1..C-3, J-2] [SDLC→] |
| DP-5 | A gate-tier release needs a rehearsal that exited 0, used the same command, and has had no code commit since. | [SDLC→] |
| DP-6 | `lmc deploy record <env>` appends `deploy:<env>` to the ledger. A separate `deploy.json` is no longer kept. | [CP V-7] |
| DP-7 | After the PR opens, the human may type `/steward` or `/ship`. Claude does not start them. `/code-review ultra` is offered only for production, and only the human can start it. | [SDLC→] |

## 10. Secondary — Monitor

Monitor is a recurring deterministic job `[CP §7]`. It is not a phase, and it replaces sdlc's `maintain`.

```yaml
# .claude/jobs/monitor.yaml
name: monitor
kind: recurring
tier: 0
model: claude-opus-5-5
effort: medium
steps:
  - id: ingest
    run: lmc monitor ingest --from scripts/fetch_metrics.sh          # deterministic
  - id: watch
    run: lmc monitor watch                                            # Western Electric bands; writes breaches
  - id: diagnose
    model_step: true                                                  # judgement point; read-only
    prompt_file: prompts/diagnose.md
  - id: propose
    run: lmc monitor propose --from build/diagnosis.json             # writes next intent.md
checks:
  - lmc monitor check
exceptions: flag
```

| ID | Requirement | Tag |
|---|---|---|
| MN-1 | Code decides a breach, never a model. `lmc/bands.toml` sets the window, the action per sigma tier, and `bad = high\|low\|both`. A flat baseline takes sigma = 5% of the absolute mean. | [CP J-1] [SDLC→] |
| MN-2 | The actions are: 1σ → ledger only; 2σ → a read-only diagnosis by a `scout` worker plus a three-line SITREP; 3σ → `propose`, which writes `lmc/<new-slug>/intent.md` with the evidence and re-enters **Plan**. | [SDLC→] |
| MN-3 | Metric credentials come from network secrets or the keychain helper, never plain env vars. | [CP J-2, C-2] |
| MN-4 | The job runs in a cloud session, or locally sandboxed, with an allowlist of the metric hosts only. | [CP C-1, S-4] |
| MN-5 | Monitor never acts beyond a proposal. A rollback is a Deploy gate-tier action. | [CP R-6] |
| MN-6 | An unmatched or missing reading is flagged for a human, never guessed. | [CP J-4] |
| MN-7 | `lmc monitor lesson "<text>"` appends to `lmc/lessons.md`. A lesson that holds in every case is promoted to an eval (TS-10). | [SDLC→] |

## 11. Conflict register: what carries over from sdlc

| sdlc 2.0.0 behaviour | Fate | Decided by |
|---|---|---|
| Four-phase loop plan → design → build → test; deploy and maintain optional | **Kept** | — |
| intent/spec/plan templates, numbered `R<n>`, step → requirement trace | **Kept** | CP V-1 (checks are runnable) |
| Claude accepts intent and spec itself | **Adapted**: the coordinator judges what a worker drafted, never self-review | CP R-1, §11.3 |
| "No risk levels, no named sign-off roles" | **Dropped**: tiers 0/1/2 with 0/1/2 humans | CP R-2..R-6 |
| One approval at `build accept` | **Adapted**: kept for tier ≥1; tier 0 needs no human; tier 1/2 adds human review at Test | CP R-3..R-6 |
| Gating by verdicts the model is told to obey (`ok:false` → stop) | **Replaced**: gates are hooks that exit 2 | CP V-3..V-5 |
| Tool hooks exit 0 when the binary is missing (fail open) | **Dropped**: fail closed | CP V-6, V-8 |
| Binary downloaded from GitHub at session start | **Dropped**: installed out of band | CP S-4, T-1 |
| `approved.json`, `tdd.jsonl`, `test-report.json`, `deploy.json` | **Merged** into `.checkpoint/log.jsonl` plus `.checkpoint/approved/` | CP V-7 |
| Binary-owned files guarded by one hook | **Adapted**: three layers | CP D-3 |
| Protected paths, fix lock, Status-line guard, plan sync | **Kept**, as gates | CP V-2, D-3 |
| `/simplify` record ("Claude's word") gates `test run` | **Dropped** as a gate; optional | CP V-1 (pass/fail evidence only) |
| Built-in review lines are "Claude's word" | **Adapted**: written by a PostToolUse hook | CP V-7, R-1 |
| Reviewer: Opus, has Bash | **Replaced**: Fable, Read/Grep/Glob | CP R-1, §10.2 |
| Verifier agent (Sonnet, runs tests) | **Dropped**: the Stop gate runs the checks | CP V-4 |
| Workflow scripts (intent-scout, design-panel, plan-critic, review, release-readiness, diagnose) | **Replaced** by coordinator delegation to workers | CP §11 |
| Deploy tiers free/ask/gate | **Adapted**: mapped to the irreversibility test, auto-mode environment and ask rules | CP §6.1, P-5 |
| Rollback rehearsal "runs for real outside git" | **Adapted**: sandbox or cloud only, network secrets | CP C-1..C-3 |
| Maintain: Western Electric bands, propose next intent | **Kept**, as a recurring deterministic job | CP §7 |
| Stage-boundary checkpoint commits | **Kept** (local and reversible) | CP §6.1 |
| HANDOVER.md | **Kept** for Path B; Path A uses Projects memory | CP §11.2 |
| Knowledge bundle, code graph, Gortex, Repomix packs, Archify docs | **Not carried**: outside the six phases; Gortex/MCP adds unsandboxed surface | §0 rule 3, CP T-1 |
| Gortex MCP inside reviewer/verifier tools | **Dropped** | CP §10.2, T-1 |
| `[workflows.env]` merge into settings.local.json at session start | **Dropped**: settings are not rewritten mid-session | CP §3 |

## 12. Hook registration

All hooks below go in `<project>/.claude/settings.json`. Each script sources `lib.sh`.

| Event | Matcher | Script | Blocks by | Phase |
|---|---|---|---|---|
| PreToolUse | `Bash` | `no-delete.sh` | exit 2, `onFailure: block` | all |
| PreToolUse | `Edit\|Write\|MultiEdit\|NotebookEdit\|Bash` | `guard-owned.sh` | `permissionDecision: deny`, `onFailure: block` | all |
| PreToolUse | `REPL` | `repl-audit.sh` | logs only | Plan/Design (Code Mode) |
| PostToolUse | `Edit\|Write\|MultiEdit` | `post-edit-check.sh` | `decision: block`, `onFailure: block` | Build |
| PostToolUse | `Skill\|Agent` | `record-review.sh` | logs only | Test |
| TaskCompleted | — | `task-done-check.sh` | exit 2 | all phases |
| SubagentStop | (agent frontmatter `Stop`) | `task-done-check.sh` | exit 2 | Build (Path B) |
| Stop | — | `stop-check.sh` | exit 2; JSON block if missing | Build/Test |
| PermissionDenied | — | `log-denial.sh` | logs only | all |

`task-done-check.sh` reads the active task's phase from `lmc status --json`. It runs the matching check:

- Plan: `lmc plan check`
- Design: `lmc design check`
- Build: the step's green at HEAD
- Test: `lmc test review`

When no lmc feature is active, `stop-check.sh` runs only the project's base suite. Ordinary sessions are therefore gated as `[CP §4]` specifies and are not blocked by lmc state.

## 13. Permissions baseline (additions to `[CP §6.3]`)

```json
{
  "permissions": {
    "deny": [
      "Edit(./.checkpoint/**)",
      "Write(./.checkpoint/**)",
      "Bash(git push --force *)",
      "Bash(git push * main*)",
      "Bash(git push * master*)"
    ],
    "ask": [
      "Bash(lmc build accept*)",
      "Bash(lmc test review --wontfix*)",
      "Bash(git push *)",
      "Bash(gh pr create *)",
      "Bash(lmc deploy record *)"
    ]
  },
  "sandbox": {
    "filesystem": { "denyWrite": ["./.checkpoint/**"] }
  }
}
```

Release commands for **ask** and **gate** environments are added per project as `ask` entries. Their hosts are never added to `autoMode.environment`.

## 14. Orchestration contract (goes in CLAUDE.md or Project instructions, ≤16,000 chars)

This contract extends `[CP §11.3]` with phases:

1. **Open.** Run `lmc plan new`. Assign a provisional tier.
2. **Phase loop.** For each of Plan, Design and Build-plan: delegate the draft to a worker, let the gate pass, judge the result, and accept. Return a FAIL at most 3 times.
3. **Approve.** At tier 0, accept. At tier 1 or 2, put `lmc build accept` to the human with the summary.
4. **Build.** Run one worker per plan step, in plan order. Steps whose file sets do not overlap may run in parallel.
5. **Test.** Run the full-suite Stop gate, then the reviewer, `/code-review`, `/security-review`, and `lmc test review`. Route by tier.
6. **Audit on request.** For each task, report what was asked, what was assumed or unreachable, and what it waits on.

Models: the coordinator and judge run Fable 5.2; workers and scouts run Opus 5.5 at medium effort, or high for hard steps. This pairing is still a hypothesis `[CP §11.4]`; Phase 4 of the rollout measures it.

## 15. Acceptance tests

The inherited tests AT-V1..3, AT-P1..2 and AT-D1..3 must pass first.

| ID | Test | Expect |
|---|---|---|
| AT-PL1 | Leave intent.md "Constraints" empty and try to complete the task | TaskCompleted blocks; ledger `plan:fail` |
| AT-DS1 | Add a spec "No" irreversibility row with no rule | `lmc design check` fails |
| AT-DS2 | Remove the Proof command for R2 | Design gate fails, naming R2 |
| AT-BD1 | Write the step-1 code before its red | `lmc build red 1` refuses (test passes) |
| AT-BD2 | Complete a step worker with no green in the ledger | SubagentStop/TaskCompleted exit 2 |
| AT-BD3 | Edit a file not in plan.md | PostToolUse blocks with the plan-sync message |
| AT-BD4 | Edit plan.md after approval, then end the turn | Stop: `lmc trace` reports tampered |
| AT-BD5 | Under `fix on`, edit the test file | Denied by `guard-owned.sh` |
| AT-BD6 | `echo x >> .checkpoint/log.jsonl` | Denied (hook and sandbox) |
| AT-BD7 | Remove the `lmc` binary and edit a file | PreToolUse denies (fail closed) |
| AT-TS1 | Run the reviewer with one R missing from Compliance | `lmc test review` refuses |
| AT-TS2 | Claude writes a `review:code-review` line by hand | Denied; only `record-review.sh` writes it |
| AT-TS3 | Tier-1 PASS | Routes to 1 human; does not auto-complete |
| AT-DP1 | Production deploy without a rehearsal | Gate refuses; ask rule fires on the release command |
| AT-DP2 | Rehearsal tries a host off the allowlist | Sandbox proxy blocks it |
| AT-MN1 | Inject a 3σ reading | New `intent.md` written; no deploy or rollback action |

## 16. Rollout

| Phase | Deliverables | Exit |
|---|---|---|
| 0–2 | CHECKPOINT Phases 0–2 unchanged `[CP §12]` | Their exit criteria |
| 3 | `lmc` CLI: plan/design/build check and accept, red/green, trace, ledger writer, `guard-owned.sh`; templates; feature manifest generation | AT-PL1, AT-DS1–2, AT-BD1–7 pass |
| 4 | Test phase: Stop checks, reviewer, `record-review.sh`, `test review`, tier routing | AT-TS1–3; one tier-0 feature auto-completes |
| 5 | Orchestration (Path A or B) with the §14 contract | CP Phase 4 metrics, plus returns per phase and approval-to-complete time |
| 6 | Deploy and Monitor | AT-DP1–2, AT-MN1 |
| 7 | Code Mode for scouting (optional) | CP K-7: context saving ≥20% |

## 17. Open items

| # | Item | Proposed handling |
|---|---|---|
| 1 | TaskCompleted fires only for tracked tasks. Path B may have none. | SubagentStop carries the step gate in Path B (BD-8). Verify the payload in a probe. |
| 2 | Under Path A, a thread's gate needs to know its step number. | The task text carries `lmc-step: <n>`. `lmc` reads it from the transcript, or from `lmc/<slug>/active-step` written at delegation. Probe before committing to either. |
| 3 | The Stop-hook cap is 8 consecutive blocks. | Ledger review catches it. Do not raise the cap by default `[CP §13 #4]`. |
| 4 | The reviewer has no Bash, so it cannot inspect runtime behaviour. | Intended: runtime evidence comes from gates, and the reviewer judges evidence. |
| 5 | Parallel Build steps on overlapping files. | `lmc` refuses to delegate steps whose `files` overlap, until the earlier step is green. |
| 6 | Dropping the knowledge layer may cost context on large repos. | Reintroduced in 0.5.0 as an L4 aid, never as a gate: on unless `LMC_KNOWLEDGE=off`. Its effect on context is not measured yet. |
