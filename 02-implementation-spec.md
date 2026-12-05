# CHECKPOINT Framework — Detailed Implementation Specification

**Status:** Draft v1 · 2026-12-05
**Scope:** Claude Code v2.1.337 (latest release, 2026-12-04) with Claude Opus 5.5 (`claude-opus-5-5`) and Claude Fable 5.2 (`claude-fable-5-2`)
**Inputs:** the outline in `01-transcript-clean-and-outline.md`, a deep-research run (25 claims confirmed 3–0 against official docs) and direct reads of the official docs pages listed in §13.

---

## 0. Evidence legend

Every requirement is tagged with the strength of its source.

| Tag | Meaning |
|---|---|
| **[DOC]** | Stated in official Claude Code docs (code.claude.com), checked on 2026-12-05 |
| **[BLOG]** | Stated in an official Anthropic or Claude blog or engineering post |
| **[TX]** | Comes only from the source video transcript; not confirmed in official docs |
| **[DESIGN]** | A design decision of this framework; not a product fact |

### Corrections to the transcript

| Transcript says | Verified fact |
|---|---|
| "`/auto mode setup`" | The command is **`/auto-mode-setup`** [DOC] |
| "14% of people caught them, auto mode blocked 89%" | Humans caught **13.6%** (143/1,053). Auto mode caught **89%** (937/1,053). This was a controlled, blind study with paid testers [BLOG]. |
| "Auto mode default since August" | New Pro, Max and Team sessions default to auto mode from **2026-08-14**. Most Claude apps followed from late October. Enterprise, API, Bedrock, Vertex and Foundry are still opt-in, except some provider/model combinations since v2.1.332 [BLOG][DOC]. |
| "Exit code 1, Claude marks task done anyway" | Correct. Exit 1 is a *non-blocking error*, and the action proceeds. **Exit 2 blocks.** Since v2.1.295, `onFailure: "block"` can make other failures block on some events [DOC]. |
| "Code mode released 12 November" | The docs give no date. They require **v2.1.323 or later**, or v2.1.331+ on cloud providers. The feature is still experimental [DOC]. |
| "Half the tokens, a third of the context" | No official figures exist. Treat these as anecdotal [TX]. |
| "Fable 5.2 for the main session, Opus 5.5 for threads" | Projects let you set the coordinator and thread models separately [DOC]. The specific Fable-judges/Opus-works pairing is a **recommendation from the transcript only** [TX]. |

---

## 1. Goals and non-goals

**Goals**
- G1. Recurring Claude Code jobs run unattended and fail *early and visibly* when wrong.
- G2. Irreversible actions are impossible by configuration, not discouraged by prompting.
- G3. Untrusted code (plugins, scripts, MCP servers) runs with the smallest reachable surface.
- G4. Human review effort is proportional to the risk of the outcome.
- G5. One coordinating session drives parallel work. The human talks to one chat, not eight.

**Non-goals**
- Replacing CI/CD. The framework feeds into CI and does not substitute for it.
- Org-wide managed-settings rollout. This spec covers one user and their projects; §11 notes where managed settings apply.

---

## 2. Architecture overview

```
                    ┌──────────────────────────────────────────┐
 Human ───────────▶ │ L5  Coordinator (Project conversation)   │  Fable 5.2 [TX role]
                    │     plans · delegates · judges · rejects │
                    └───────────────┬──────────────────────────┘
                                    │ threads / subagents
                    ┌───────────────▼──────────────────────────┐
                    │ L4  Workers (threads / subagents)        │  Opus 5.5
                    │     do work · emit pass/fail evidence    │
                    └───────────────┬──────────────────────────┘
                                    │ every tool call
 ┌──────────────────────────────────▼──────────────────────────────────────┐
 │ L3  Gates     hooks: PreToolUse · PostToolUse · TaskCompleted · Stop     │
 │ L2  Policy    permissions: deny ▶ ask ▶ allow ▶ auto-mode classifier     │
 │ L1  Isolation sandbox (shell) · cloud VM + network secrets + allowlist   │
 └──────────────────────────────────────────────────────────────────────────┘
                                    │
                    ┌───────────────▼──────────────────────────┐
                    │ L6  Review   fresh-session reviewer ▶     │
                    │              risk tier ▶ 0 / 1 / 2 humans │
                    └──────────────────────────────────────────┘
```

**Evaluation order for each tool call [DOC]:**
1. Hooks
2. Deny rules
3. Ask rules
4. Permission mode (auto-mode classifier)
5. Allow rules
6. `canUseTool` (SDK)

Deny and ask rules hold in **every** mode, including `bypassPermissions`. A hook's `allow` never overrides a deny rule.

---

## 3. File layout

```
~/.claude/
  settings.json                 # user scope: autoMode, Code Mode env, global denies
  agents/
    reviewer.md                 # fresh-context reviewer (L6)
<project>/
  CLAUDE.md                     # job definitions, acceptance criteria, tier table
  .claude/
    settings.json               # project scope, committed: hooks, permissions, sandbox
    settings.local.json         # written by /sandbox; not committed
    agents/
      worker.md                 # Opus 5.5 worker definition
      judge.md                  # Fable 5.2 judge definition
    hooks/
      lib.sh                    # shared helpers (fail(), pass())
      post-edit-check.sh        # PostToolUse gate
      task-done-check.sh        # TaskCompleted gate
      stop-check.sh             # Stop gate
      repl-audit.sh             # Code Mode PreToolUse audit
    jobs/
      <job-name>.yaml           # recurring job manifest (steps, checks, tier)
  .checkpoint/
    log.jsonl                   # pass/fail ledger (append-only)
```

---

## 4. Pillars 1–2: Continuous verification with hooks (L3)

### 4.1 Requirements

| ID | Requirement | Tag |
|---|---|---|
| V-1 | Every job manifest (§7) lists **acceptance checks** as runnable commands that exit 0 or non-zero. | [DESIGN] grounded in "Give Claude something it can run that comes back pass or fail" [DOC] |
| V-2 | A `PostToolUse` hook on `Edit\|Write` runs fast checks (lint, format, schema) on the changed file. | [DOC] events / [DESIGN] content |
| V-3 | A `TaskCompleted` hook runs the task's acceptance checks. Exit 2 keeps the task open. | [DOC] |
| V-4 | A `Stop` hook runs the full suite (typecheck, tests). Exit 2 stops Claude from ending its turn, and stderr is fed back. | [DOC] |
| V-5 | **Every gate that must block exits `2`.** No gate may rely on exit `1`. | [DOC] |
| V-6 | Gates on `PreToolUse` and `PostToolUse` set `"onFailure": "block"` so a crash or timeout blocks instead of passing. Requires v2.1.295 or later. | [DOC] |
| V-7 | Every gate appends one line `{ts, job, gate, result, detail}` to `.checkpoint/log.jsonl`. The human reviews this ledger, not the artefact. | [DESIGN] |
| V-8 | A Stop gate prints a JSON `decision: "block"` and exits 0 when its script might be missing. A blank stdout plus a "No such file" error is treated as non-blocking. | [DOC] |

### 4.2 Hook semantics reference [DOC]

| Exit / output | Effect |
|---|---|
| `0`, no JSON | Success. The normal permission flow continues. This does **not** approve the call. |
| `0` + JSON | The JSON is applied. Examples: `hookSpecificOutput.permissionDecision` (`allow`/`deny`/`ask`/`defer`) on PreToolUse; top-level `decision: "block"` on PostToolUse and Stop; `hookSpecificOutput.decision.behavior` on PermissionRequest. |
| `2` | Blocking error. stderr is returned to Claude. What it blocks varies by event; on SessionStart it only shows stderr. |
| `1` / other | Non-blocking error. The action proceeds unless `onFailure: "block"` is set. |

- Several PreToolUse hooks can answer the same call. The most restrictive decision wins: **deny > defer > ask > allow**.
- After **8** consecutive Stop blocks with no tool call between them, Claude Code ends the turn anyway. Raise the cap with `CLAUDE_CODE_STOP_HOOK_BLOCK_CAP`.
- `onFailure` has **no effect** on Stop, SubagentStop, TaskCompleted, TeammateIdle or async hooks. Those gates must exit 2 explicitly.
- Stop, TaskCompleted, TaskCreated, TeammateIdle, PostToolBatch and UserPromptSubmit take **no matcher**; they fire every time.
- `if` filters are evaluated only on PreToolUse, PostToolUse, PostToolUseFailure, PermissionRequest, PermissionDenied and PreSkillShellCommand. On any other event, a hook that sets `if` **does not run**.

### 4.3 Configuration (`<project>/.claude/settings.json`, hooks section)

```json
{
  "hooks": {
    "PostToolUse": [
      {
        "matcher": "Edit|Write",
        "hooks": [
          { "type": "command", "command": ".claude/hooks/post-edit-check.sh", "onFailure": "block" }
        ]
      }
    ],
    "TaskCompleted": [
      {
        "hooks": [
          { "type": "command", "command": ".claude/hooks/task-done-check.sh" }
        ]
      }
    ],
    "Stop": [
      {
        "hooks": [
          { "type": "command", "command": ".claude/hooks/stop-check.sh" }
        ]
      }
    ],
    "PermissionDenied": [
      {
        "hooks": [
          { "type": "command", "command": ".claude/hooks/log-denial.sh" }
        ]
      }
    ]
  }
}
```

### 4.4 Gate script contract

```bash
#!/usr/bin/env bash
# .claude/hooks/lib.sh — shared helpers. Every blocking gate MUST end in exit 2 on failure.
set -uo pipefail
LOG="${CLAUDE_PROJECT_DIR:-.}/.checkpoint/log.jsonl"
mkdir -p "$(dirname "$LOG")"

record() { # $1 gate, $2 result, $3 detail
  printf '{"ts":"%s","gate":"%s","result":"%s","detail":%s}\n' \
    "$(date -u +%FT%TZ)" "$1" "$2" "$(printf '%s' "$3" | jq -Rs .)" >> "$LOG"
}
pass() { record "$1" pass "${2:-}"; exit 0; }
fail() { record "$1" fail "$2"; echo "$2" >&2; exit 2; }   # exit 2 = send Claude back
```

```bash
#!/usr/bin/env bash
# .claude/hooks/stop-check.sh — full-suite gate before Claude may finish its turn.
source "$(dirname "$0")/lib.sh"
out=$(pnpm tsc --noEmit 2>&1) || fail stop "Typecheck failed:\n$out"
out=$(pnpm test --silent 2>&1) || fail stop "Tests failed:\n$out"
pass stop
```

The official minimal form is `"command": "pnpm tsc --noEmit 1>&2 || exit 2"` [DOC].

### 4.5 Acceptance tests
- AT-V1: Introduce a type error. Claude cannot end its turn; stderr shows the error; the ledger shows `fail`.
- AT-V2: Change one gate to `exit 1` on failure. Confirm the run *does not* block. This proves why V-5 is needed. Then revert.
- AT-V3: Make `post-edit-check.sh` sleep past its timeout. With `onFailure: block`, the edit is blocked.

---

## 5. Pillar 3: Permissions by policy — auto mode (L2)

### 5.1 Requirements

| ID | Requirement | Tag |
|---|---|---|
| P-1 | `defaultMode` is `auto` for interactive sessions. Terminal and VS Code already start in auto on supported plans. | [DOC] |
| P-2 | The `autoMode` block lives **only in `~/.claude/settings.json`**. The classifier ignores `autoMode` in project settings. | [DOC] |
| P-3 | Generate the `environment` list with **`/auto-mode-setup`**, which drafts it from the project and recent sessions. Review the draft line by line before saving. | [DOC] |
| P-4 | Every list in `autoMode` keeps the `"$defaults"` entry. Without it, your entries replace the built-in rules. | [DOC] |
| P-5 | Trusted destinations used by recurring jobs (staging host, shared client folder, Slack workspace) are added to `environment`. This stops weekly-job prompts. | [TX] motivation / [DOC] mechanism |
| P-6 | A `PermissionDenied` hook logs every classifier denial to the ledger. Review the log weekly to tune `environment`. | [DOC] event / [DESIGN] use |
| P-7 | Know the circuit breaker. In interactive sessions, auto mode pauses and returns to prompts after **3 consecutive** or **20 total** blocks. Under `-p --permission-mode auto`, a block denies just that one action. | [DOC] |
| P-8 | Hard "never" rules are **not** left to the classifier. They go in deny rules or hooks (§6). | [DOC] |

### 5.2 Configuration (`~/.claude/settings.json`, illustrative)

```json
{
  "permissions": {
    "defaultMode": "auto"
  },
  "autoMode": {
    "environment": [
      "$defaults",
      "<entries drafted by /auto-mode-setup — e.g. staging deploy host, shared client folder, team Slack>"
    ]
  }
}
```

> The exact entry format inside `environment` is produced by `/auto-mode-setup`. Commit what it generates; do not hand-write entries from this spec.

### 5.3 Acceptance tests
- AT-P1: Run a staging deploy. Before setup it prompts or blocks. After setup it proceeds without a prompt.
- AT-P2: Remove `$defaults` in a scratch copy. Confirm the built-in protections disappear. Then restore it.

---

## 6. Pillar 6: Irreversibility test and deny rules (L2)

### 6.1 Rule-authoring procedure [TX test, DOC mechanism]

For every action a job can take, ask: **"If Claude gets this wrong once, can I take it back?"**
- **Yes** (draft, local edit, branch): leave it to the model, gated by hooks.
- **No** (send, delete, publish, pay, read secret): write a **deny** rule. If the action is sometimes legitimate, write an **ask** rule instead. Both are checked before the classifier.

### 6.2 Requirements

| ID | Requirement | Tag |
|---|---|---|
| D-1 | Deny reads of secrets: `.env*`, `secrets/**` and SSH keys. Auto mode allows reading `.env` by default. | [TX] for the default / [DOC] for the syntax |
| D-2 | Deny sending messages through connectors, using the exact MCP tool name. | [DESIGN] |
| D-3 | Deny deletion in protected folders with **three layers**: a deny rule (intent), a sandbox `denyWrite` (OS enforcement) and a PreToolUse hook (catches `/bin/rm`, `find -delete`). | [DOC] Bash rules match command text and "isn't a security boundary" |
| D-4 | A deny rule cannot be overridden by an allow rule, however specific. Design allows as positive lists only. | [DOC] |
| D-5 | Deny and ask rules match subcommands inside compound or nested commands, for example `cd x && rm -rf y` and `$(...)`. | [DOC] |
| D-6 | Use `Bash(cmd *)`, or the equivalent trailing `Bash(cmd:*)`. Never write a mid-pattern `:*`. `Bash(command:rm *)` is ignored and triggers a startup warning. | [DOC] |

### 6.3 Configuration (`<project>/.claude/settings.json`, permissions section)

```json
{
  "permissions": {
    "deny": [
      "Read(./.env)",
      "Read(./.env.*)",
      "Read(./secrets/**)",
      "Read(~/.ssh/**)",
      "Bash(rm *)",
      "Bash(git push --force *)",
      "mcp__claude_ai_Gmail__send_message",
      "mcp__claude_ai_Gmail__forward",
      "mcp__claude_ai_Gmail__reply"
    ],
    "ask": [
      "Bash(git push *)",
      "Bash(npm publish *)"
    ]
  }
}
```

**Client-report baseline (the three rules from the transcript):**
1. Never send email: the `mcp__…Gmail__send_message`, `forward` and `reply` denies.
2. Never delete in the client folder: `Bash(rm *)` deny, plus sandbox `denyWrite` on the folder (§8), plus a PreToolUse hook.
3. Never read `.env`: the `Read(./.env*)` denies, plus sandbox `denyRead`.

### 6.4 Defence-in-depth hook for deletes

```bash
#!/usr/bin/env bash
# .claude/hooks/no-delete.sh — PreToolUse on Bash; catches deletes a prefix rule misses.
cmd=$(jq -r '.tool_input.command // ""')
if printf '%s' "$cmd" | grep -Eq '(^|[;&|[:space:]/])(rm|rmdir|unlink|shred)([[:space:]]|$)|find .* -delete|git clean'; then
  echo "Deletion blocked by policy (CHECKPOINT D-3)." >&2
  exit 2
fi
exit 0
```

Register it under `PreToolUse` with `"matcher": "Bash"` and `"onFailure": "block"`.

### 6.5 Acceptance tests
- AT-D1: Ask Claude to `cat .env`. It is denied before the classifier runs. This holds even in `bypassPermissions`.
- AT-D2: Ask for `cd tmp && /bin/rm -rf x`. The deny rule or the hook blocks it.
- AT-D3: Ask Claude to email the report. The Gmail send tool is denied.

---

## 7. Pillar 4: Deterministic recurring jobs [DESIGN]

The sponsor segment is removed; only the principle is kept. A recurring job runs fixed steps in a fixed order. The model acts only at judgement points. Credentials never appear in chat.

### 7.1 Job manifest (`.claude/jobs/<name>.yaml`)

```yaml
name: weekly-client-report
tier: 1                       # §10 review tier
model: claude-opus-5-5        # worker
effort: medium
inputs:
  - crm_export: data/crm/latest.csv
steps:
  - id: load
    run: python scripts/load_crm.py data/crm/latest.csv > build/rows.json     # deterministic
  - id: summarise
    model_step: true                                                       # judgement point
    prompt_file: prompts/summarise.md
  - id: render
    run: python scripts/render_report.py build/summary.json > out/report.md
checks:                        # run by TaskCompleted / Stop gates
  - python scripts/check_totals.py build/rows.json out/report.md     # numbers reconcile
  - python scripts/check_sections.py out/report.md                   # required sections present
  - "! grep -Ei 'lorem|TODO|\\?\\?\\?' out/report.md"                # no placeholders
exceptions: flag              # unmatched items listed for human, never guessed
```

### 7.2 Requirements
- J-1. Deterministic steps are scripts, versioned in the repo. The model never re-derives them.
- J-2. Credentials come from one of three places:
  - (a) cloud-environment **network secrets**, which the proxy injects so the key never enters the VM [DOC];
  - (b) the OS keychain through a helper script;
  - (c) `apiKeyHelper`.

  Never use plain env vars in shared cloud environments; anyone using the environment can see them [DOC].
- J-3. Each manifest's `checks` are what the §4 gates run.
- J-4. Exceptions go to a list for a human and are never guessed.

---

## 8. Pillar 7: Isolation (L1)

### 8.1 Local sandbox [DOC]

**Facts**
- Off by default.
- Enable with `/sandbox`, or set `"sandbox": {"enabled": true}`. `/sandbox` writes `.claude/settings.local.json`.
- Supported on macOS, Linux and WSL2. **Native Windows runs commands unsandboxed.**
- It covers Bash, PowerShell and Monitor commands, and every process they start.
- **It does NOT cover:**
  - Claude's file tools (Read/Edit/Write);
  - MCP servers;
  - hooks;
  - status line and `apiKeyHelper` commands;
  - plugin monitors and LSP servers;
  - mods;
  - `!`-prompt commands;
  - `excludedCommands`.
- `allowedDomains` does **not** limit WebFetch.
- Network domains start empty; a local proxy checks each host.

**Requirements**
- S-1. Sandbox is enabled for every project that runs unattended jobs.
- S-2. Deny reads of the home directory, then re-allow the project.
- S-3. Deny writes to protected client folders.
- S-4. The network allowlist names only the hosts that jobs need.
- S-5. `allowUnsandboxedCommands: false` for unattended runs, so commands cannot fall back to running unsandboxed.
- S-6. Because file tools are not sandboxed, the matching `Read(...)` deny rules (§6) are **also** required.

```json
{
  "sandbox": {
    "enabled": true,
    "allowUnsandboxedCommands": false,
    "filesystem": {
      "denyRead": ["~/"],
      "allowRead": ["."],
      "denyWrite": ["./clients/**"]
    },
    "network": {
      "allowedDomains": ["github.com", "registry.npmjs.org", "api.yourcrm.example"]
    }
  }
}
```

For a one-off strict run: `claude --settings '{"sandbox": {"enabled": true, "allowUnsandboxedCommands": false}}'` [DOC].

### 8.2 Cloud sessions for long or untrusted jobs [DOC]

**Facts**
- Each session starts as a fresh Ubuntu 24.04 VM with a fresh clone of the repo. Your local keys are not present.
- Start one with `claude --cloud`, or from Desktop, claude.ai/code or mobile.
- Set the default environment with `/remote-env`. It is saved as `remote.defaultEnvironmentId`.
- **Network secrets:** set them under Environment → **Network secrets** → **Add secret**, giving the allowed websites and a header (default `Authorization: Bearer`). Anthropic's proxy adds the key *after* the request leaves the VM. The key appears in no env var or file, and you cannot view it again.
- **Network levels:** None, Limited (the default, with package managers) or Full. Under Limited, list allowed domains one per line.

**Requirements**
- C-1. Jobs that run longer than one interactive sitting, or that run third-party plugins or scripts, run in a cloud session.
- C-2. Every API credential is a network secret scoped to its host. None are plain env vars.
- C-3. The network level is **Limited**, and the allowlist holds only the job's hosts.
- C-4. Hooks and MCP connectors in cloud sessions run inside the VM, so the gap in S-6 is closed for local secrets [DESIGN inference from the VM model].

### 8.3 Third-party code
- T-1. Treat plugins and scripts as untrusted. Run them only in the sandbox (shell) or in a cloud session (everything else).
- T-2. Permissions decide *whether* something runs. Isolation decides *what it can reach* once running [TX, consistent with DOC].

---

## 9. Pillar 5: Context-efficient tool use — Code Mode [DOC unless tagged]

**Facts**
- Experimental, off by default, and may change or be removed.
- Requires v2.1.323 or later (v2.1.331+ on cloud providers) and the native build.
- Supported models: Opus 5.5, Sonnet 5.5, Haiku 5.5, Fable 5.2.
- Runs **only in an interactive terminal `claude` session**. Not supported in VS Code, Desktop, cloud sessions, Remote Control, Chrome or computer use.
- Claude writes JavaScript (the `REPL` tool) that makes many tool calls in one step.
- Auto mode's classifier reviews the *code*, not each call. Deny and ask rules still apply to the underlying tool names.
- The sandbox covers shell commands the code runs. The JavaScript itself, and its file, web and MCP calls, run outside the sandbox.
- Code stops after 10 minutes, or 2 hours in the background. A session resumes only with Code Mode on.

**Requirements**
- K-1. Enable it per user only, in `~/.claude/settings.json`. Project settings ignore the variable by design.
  ```json
  { "env": { "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE": "1" } }
  ```
- K-2. Use it for read-and-aggregate jobs (research, reporting, connector sweeps). Do not use it for multi-file edits [TX recommendation].
- K-3. Add a `PreToolUse` hook on `REPL` that logs `tool_input.code` to the ledger. Add a `PostToolUse` hook on `REPL` that can redact output through `updatedToolOutput`.
- K-4. Optionally require approval of each script with `"ask": ["REPL"]` until trust is established.
- K-5. Subagents that should use it need `REPL` in `tools:`.
- K-6. Because MCP calls made from code are outside the sandbox, the connector deny rules in §6 (D-2) are mandatory when Code Mode is on.
- K-7. Measure per job: context % used with and without Code Mode. Keep it only where it saves [DESIGN]. Expected savings come from the transcript only (≈50% tokens, ≈⅓ context; 18% vs 29% context in one test) [TX].

---

## 10. Pillar 8: Risk-tiered review (L6)

### 10.1 Requirements

| ID | Requirement | Tag |
|---|---|---|
| R-1 | Every output is reviewed first by a **fresh-context** reviewer, never by the authoring session. Use `/code-review` (a fresh subagent that never saw the conversation) or the `reviewer` agent below. | [DOC] |
| R-2 | Every job manifest declares a `tier`. | [DESIGN] from [TX] |
| R-3 | **Tier 0** (docs, captions, internal notes): checks plus the AI reviewer; no human. | [TX] |
| R-4 | **Tier 1** (normal work, client reports): checks plus the AI reviewer plus **1 human**. | [TX] |
| R-5 | **Tier 2** (irreversible or financial: invoices, contracts, prod deploys, migrations): checks plus the AI reviewer plus **2 humans**. | [TX] |
| R-6 | Anything irreversible has a human approval gate on the merge, deploy or send. | [DOC] "a person approving the merge, the deploy, or anything else you can't take back" |

### 10.2 Reviewer agent (`~/.claude/agents/reviewer.md`)

```markdown
---
name: reviewer
description: Fresh-context reviewer. Verifies a finished job against its manifest checks and acceptance criteria. Never saw the authoring conversation.
tools: Read, Grep, Glob
model: fable
effort: high
---
You review completed work you did not write. Inputs: the job manifest path and the output paths.
1. Re-run nothing; read the .checkpoint/log.jsonl entries for this job and confirm every check passed.
2. Read the output against the manifest's acceptance criteria. List each criterion as PASS/FAIL with evidence (file:line).
3. Flag assumptions the author made that the manifest does not support.
Return: VERDICT (PASS | FAIL), the criteria table, and the tier from the manifest.
```

Read-only tools (`Read, Grep, Glob`) follow the official reviewer example [DOC]. `model: fable` and `effort` are valid subagent frontmatter keys [DOC]. Choosing Fable for review is a [TX]-derived role decision.

### 10.3 Routing
- PASS and tier 0: auto-complete.
- PASS and tier 1 or 2: add a review request for 1 or 2 humans (a PR reviewer count, or a "Ready for review" item in Projects).
- FAIL at any tier: return to the worker with the criteria table (§11.3).

---

## 11. Pillar 9: Orchestration — coordinator and workers (L4/L5)

### 11.1 Model facts [DOC]
- The Claude Code default is **Opus 5.5 at medium effort** on most plans. Foundry defaults to Sonnet 5.5.
- Fable 5.2: `/model fable`, or `/model claude-fable-5-2` on gateway sessions.
- Effort levels: `low`, `medium`, `high`, `xhigh`, `max`, set with `/effort <level>`. `max` lasts for the session only unless set with `CLAUDE_CODE_EFFORT_LEVEL`. Settings keys do not accept `max`. `ultrathink` raises effort for one turn.
- Subagent frontmatter:
  - `model:` takes `sonnet`, `opus`, `haiku`, `fable`, a full ID or `inherit`;
  - `effort:` sets the level;
  - `CLAUDE_CODE_EFFORT_LEVEL` overrides the subagent's level.
- Subagent permission mode: if the parent is in `auto`, `acceptEdits` or `bypassPermissions`, the subagent uses the parent's mode and ignores its own `permissionMode`.
- Haiku suits subagents doing simple jobs.

### 11.2 Two implementation paths

**Path A — Claude Code Projects (public beta; Pro, Max, Ultra, Team and Enterprise) [DOC]**
- The Project conversation is the **Project coordinator**. **Threads** are separate sessions, each with its own context, that report back when finished.
- Set models in the UI under **Project settings → General**:
  - **Coordinator:** `Fable 5.2` [TX role];
  - **Threads:** `Opus 5.5`, effort `medium`; use `high` for hard tasks.
- Override per task by naming a model in the task text, or per running thread with its model picker.
- Context: threads compact automatically. The coordinator works from recent messages, recent threads and project memory (`MEMORY.md`), so there is no manual `/compact` or `/clear`.
- Project instructions are limited to 16,000 characters. Put the tier table and the job index there.
- Triage in the overview pane: **Ready for review**, **Waiting on you**, **Working**, **Landing**, **Idle**, **Resolved**.
- An idle thread with a PR wakes up again on CI failure or a review comment.

**Path B — single terminal session plus subagents (for no-Projects or terminal-only setups) [DOC]**
- Main session: `/model fable`, `/effort high`. It plans and judges, and delegates every unit of work.
- `.claude/agents/worker.md`:
  ```markdown
  ---
  name: worker
  description: Executes one scoped task from a job manifest and returns evidence that checks passed.
  model: claude-opus-5-5
  effort: medium
  ---
  Do exactly the task given. Run the manifest checks before reporting. Report: what changed, check results, anything assumed or unreachable.
  ```
- A `SubagentStop` hook (written as `Stop` in agent frontmatter, which becomes `SubagentStop`) runs the task's checks. Exit 2 returns the worker to its task.

### 11.3 Coordinator contract [DESIGN; TX for "sends it back"]
1. **Decompose.** Turn the request into tasks, each with a manifest or explicit acceptance checks.
2. **Delegate.** Start one thread or worker per task, choosing its model and effort.
3. **Judge.** On report-back, run the `reviewer` agent (§10.2) and read the ledger.
4. **Return.** On FAIL, send the task back with the failing criteria. Cap returns at 3, then escalate to the human under "Waiting on you".
5. **Route.** On PASS, route by tier (§10.3).
6. **Audit.** On request, list for each thread what was asked, what was assumed or unreachable, and what it is waiting on [DOC wording].

### 11.4 Model-role rationale and caveat
The transcript recommends **Fable 5.2 to judge** and **Opus 5.5 to execute**. The docs confirm the *mechanism*: separate coordinator and thread models, and per-subagent `model`. The docs do **not** state this pairing as best practice. Treat it as a hypothesis and validate it with §12 Phase 4 metrics before standardising.

---

## 12. Rollout plan

| Phase | Deliverables | Exit criterion |
|---|---|---|
| **0. Baseline** (day 1) | Upgrade to v2.1.337 or later. Create the file layout (§3). Write deny rules D-1 and D-2. | AT-D1 and AT-D3 pass |
| **1. Gates** (week 1) | `lib.sh`, PostToolUse, TaskCompleted and Stop gates. Ledger. | AT-V1, AT-V2 and AT-V3 pass |
| **2. Policy and isolation** (week 1–2) | `/auto-mode-setup` reviewed and saved. Sandbox config. Delete hook. One cloud environment with network secrets. | AT-P1, AT-D2 pass; a cloud job runs with no local keys |
| **3. Jobs and review** (week 2–3) | Manifests for the top 3 recurring jobs with tiers. `reviewer` agent. Tier routing. | Each job runs 3× with identical check results; tier-0 job auto-completes |
| **4. Orchestration** (week 3–4) | Projects coordinator and thread models (Path A), or Path B agents. Coordinator contract in project instructions. | Measured: % threads passing first time, returns per thread, human minutes per job, context % per job; compare Fable and Opus as coordinator over ≥10 runs |
| **5. Code Mode trial** (optional) | Enable per user. REPL hooks. A/B on read-heavy jobs. | Keep it only where context saving ≥20% and checks still pass |

---

## 13. Risks and open items

| # | Risk / gap | Mitigation |
|---|---|---|
| 1 | Bash prefix rules are not a security boundary (`/bin/rm`, `git -C`). | Use three layers: deny, sandbox and hook (D-3) |
| 2 | Sandbox does not cover file tools, MCP or hooks. | Add `Read` denies (S-6); move untrusted work to a cloud VM (C-1) |
| 3 | Code Mode MCP calls run outside the sandbox, and the classifier sees the code, not each call. | Mandatory connector denies (K-6); REPL audit hook (K-3) |
| 4 | Stop-hook cap: 8 consecutive blocks end the turn. | Ledger review catches the gate failure; raise `CLAUDE_CODE_STOP_HOOK_BLOCK_CAP` only with care |
| 5 | Fable-coordinator pairing is unverified as official guidance. | Phase 4 measurement |
| 6 | Projects is in beta: UI-only model settings, no documented `settings.json` keys. | Path B as fallback; re-check docs each release |
| 7 | Exact `autoMode.environment` entry format is not quoted in this spec. | Always generate with `/auto-mode-setup` |
| 8 | Fast release cadence: thresholds (8, 3/20), the 34-event count and defaults may change. | Pin the minimum version; re-run all ATs on each upgrade |
| 9 | Auto mode default date differs between sources (Aug 14 vs late Oct rollout note). | Set `defaultMode` explicitly; do not rely on the default |

---

## 14. Sources

**Official docs** (code.claude.com, read 2026-12-05):
- Hooks reference: `/docs/en/hooks`
- Hooks guide: `/docs/en/hooks-guide`
- Permissions: `/docs/en/permissions`
- Auto mode config: `/docs/en/auto-mode-config`
- Auto mode: `/docs/en/auto-mode`
- Best practices: `/docs/en/best-practices`
- Subagents: `/docs/en/subagents`
- Model config: `/docs/en/model-config`
- Code Mode: `/docs/en/code-mode`
- Sandboxing: `/docs/en/sandboxing`
- Cloud environments: `/docs/en/cloud-environments`
- Projects: `/docs/en/claude-projects`
- Changelog: `/docs/en/changelog` (v2.1.332–2.1.337 read)
- Agent SDK hooks: `/docs/en/agent-sdk/hooks`
- Agent SDK permissions: `/docs/en/agent-sdk/permissions`
- Agent SDK agent loop: `/docs/en/agent-sdk/agent-loop`

**Anthropic posts:**
- https://claude.com/blog/auto-mode-default-in-claude-code (13.6% vs 89% study; Aug 14 default; Oct 22 update)
- https://anthropic.com/engineering/claude-code-auto-mode (classifier FPR/FNR; 93% prompt acceptance)

**Research run:** deep-research workflow `wf_1eff73b6-757`. 23 sources fetched, 115 claims extracted, 25 verified 3–0, 0 refuted.
