# Six Rules the Claude Code Team Says to Stop Following — Clean Transcript and Framework Outline

Source: `/Users/linus/transcript.md`. Timecodes, the sponsor segment (Swamp Club), self-promotion ("my Max video", "links in the description") and the sign-off have been removed. Chapter headings are kept. Wording is otherwise lightly edited for flow only.

---

## Part A — Clean Transcript

### Chapter 1: Stop checking Claude's work only at the end

Lydia from the Claude Code team gave a simple example of why checking Claude's work at the end is a bad idea. Say you ask Claude to move your app's login over to a new system, and you run the exact same prompt three times. You can end up with three completely different outcomes:

- One moves all customers over but leaves the old login system running alongside it.
- Another only moves people who sign up from today onwards, so existing users are stuck on the old system.
- The third moves all customers but logs every user out on the way, causing chaos.

To Claude, each one looks like a finished job when you glance at it. You would only find the problem when a customer cannot log in. That is the first of six rules the Claude Code team now says to stop following.

A business example: a weekly client report generated from a CRM export. The same brief produces three different outcomes, but you would only spot that if you read the whole thing. By the tenth report you are no longer reading the whole thing, because you want it to work unsupervised. That is exactly the kind of mistake that ends up being sent to a client.

The fix: set checkpoints along the way that return a pass or a fail.

### Chapter 2: Use hooks for validation

You then check the pass/fail log, which is much quicker to review than the whole job. If a run starts going wrong, it fails early against the checks, and that forces Claude to find a solution.

For checks that must run every time, use hooks: scripts that Claude Code runs automatically at set moments. You can run them:

- every time Claude edits a file,
- every time it marks a task as done,
- before it finishes a session.

One thing catches a lot of people out. Most check scripts exit with code 1 when they fail, and with code 1 Claude Code marks the task as done anyway. The script must exit with code 2 to send Claude back to fix it.

We are not only bad at spotting problems at the end. We are also bad at spotting them when Claude asks us for validation, which leads to the next rule.

### Chapter 3: Stop approving every command — manage safety with auto mode

Previously you either clicked "allow" on every command or turned permission checks off and hoped for the best. The defaults have now caught up, with auto mode.

Anthropic built this because people are poor judges of these decisions. In August they tested auto mode against real people approving commands. People were given a list of commands with clearly dangerous ones mixed in — the kind that delete your files or leak your keys. Only about 14% of people caught them. Claude's auto mode blocked 89%. Approving every step yourself was never improving safety; you are the one most likely to let a dangerous command through just to get the job done.

Auto mode has been the default permission mode since August. One thing still trips it up. Lydia's example: asking Claude to ship something to a staging environment. Auto mode blocks it, because by default it only trusts the folder you are working in. The same applies to the client report: if it must save into a shared client folder and post into Slack, auto mode will sometimes stop and ask you to approve both.

The fix: run `/auto mode setup`. It drafts a list of folders, sites and tools it is allowed to use, based on your recent sessions, so you are not starting from a blank page.

### Chapter 4: Make recurring workflows deterministic

*(Sponsor segment removed.)* The underlying point: a recurring, multi-step job (for example, monthly matching of every transaction to a receipt, categorising it, and flagging anything missing) should run as fixed steps in the same order every time. The model should only step in where judgement is needed (for example, reading a receipt). Credentials should come from a vault and never appear in the chat.

### Chapter 5: Optimise tool usage with code mode

Every time Claude calls a tool, such as a Notion search or a Gmail lookup, the whole result lands in its context. Ten calls means ten full results, most of which it does not need. That is where your usage limit goes, and with many connectors it adds up quickly.

Code mode is a new Claude Code setting, released on 12 November. It is still experimental and terminal-only. Instead of calling tools one at a time, Claude writes a short script that makes all the calls, filters the results, and returns only what it needs. Claude does the digging elsewhere and brings back only the answer.

Jared Blue ran the same connector task both ways. Code mode used about half the tokens and a third of the context. It was better at reading and combining data, and weaker when it had to make changes. So for now, use it for jobs that gather information (research, reporting), not jobs that edit many files.

A personal test: pull every Notion card going live this month and list those with no script. With code mode, the task used 18% of the context instead of 29%.

Because it is terminal-only, it does not yet work in the desktop app, VS Code or cloud sessions. It could become the default way Claude uses tools, because it is cheaper and keeps context clean. Importantly, your rules and hooks still check every single call inside that script.

### Chapter 6: Enforce safety with deny rules, not prompts

When Claude writes its own scripts and auto mode still lets roughly one in ten dangerous commands through, what stops the irreversible action? Not a better prompt. A model mostly does what you tell it, but as Lydia says, that is not a guarantee.

Her test for every rule: **if Claude gets this wrong once, can I take it back?**

- A bad draft can be undone, so leave that to the model.
- Sending an email, deleting a client's files, or reading a key that then sits in your chat history cannot be undone. Those become **deny rules**: a line in your settings that blocks the command outright.

This is where you still need to be involved: decide up front what can never happen, rather than watching every step.

A deny rule is checked before auto mode looks at the command, so the classifier never sees it. By default, auto mode is fine with Claude reading a `.env` file, which is where your API keys live. If you have not written a deny rule for it, do it today.

There is another risk: when Claude runs a normal script or a plugin you installed, that script runs code you did not write. If any of it has been tampered with, it can open your keys and send them elsewhere. Approving every step would not catch this, because there is nothing visible to say no to. Permissions decide whether something runs, not what it can reach once running.

### Chapter 7: Create secure environments

So limit where it runs instead.

- **On your own machine:** use `/sandbox`. Your operating system decides which files and websites a command can reach, including anything the command starts. It can still read most of your machine by default, so add a rule for your SSH keys too.
- **The sandbox only covers commands.** Connectors and hooks still run on your machine with everything on it.
- **For long jobs:** move them into a cloud session. It gets its own machine with a fresh copy of your folder, so your keys are not there. If it needs an API key, add it as a secret that it can use without ever seeing. It can only reach the sites you have allowed.

For the client report, write three deny rules: never send email, never delete anything in the client folder, never read `.env`.

### Chapter 8: Manage risk in reviews

Once many jobs run without you, you must decide how much of the output you read. At Anthropic, every piece of work is reviewed by Claude first — and not by the session that wrote it. A fresh session, which knows nothing about the job, verifies it independently.

How much a person reviews depends on how risky the outcome is:

- Docs need no human review once the checks have passed.
- Normal work gets one reviewer.
- Risky changes get two reviewers.

Mapped to a creator business: a social caption needs no person; a client report gets one look; an invoice or contract gets more scrutiny.

The action: sort your recurring jobs into three piles. One session can then run on its own, check its own work, and only come to you when it matters.

### Chapter 9: Scale with project sessions

You are still starting every session yourself, and juggling many chats causes context-switching loss. Instead, have one main session that runs everything else.

In Claude Code **projects** (still in beta), you tell the main session what needs doing. It splits the work, starts a thread for each task, and checks what comes back.

- The main session does not do the work itself, so it needs a model that is good at judging, such as **Fable 5.2**.
- The threads need a model that is good at doing the work, such as **Opus 5.5**.
- You can set these separately.
- If a thread comes back not done, the main session sends it back.
- You no longer need to manage context in a project: no compacting, no clearing.

---

## Part B — Outline Framework: Claude Code Implementation Best Practices

Working name: **CHECKPOINT** framework — *verify continuously, constrain the irreversible, isolate the untrusted, orchestrate by judgement.*

### Pillar 1 — Continuous verification (replaces "check at the end")
1.1 Define the outcome as checkable criteria before work starts (acceptance checks per task).
1.2 Insert pass/fail checkpoints at each stage; review the log, not the artefact.
1.3 Fail early: a failing check must stop and redirect the run.

### Pillar 2 — Deterministic enforcement via hooks
2.1 Hook points: after file edit, on task completion, before session end.
2.2 Exit-code contract: `0` = pass, `2` = block and send Claude back; `1` = non-blocking (does **not** stop Claude).
2.3 Keep hook scripts fast, idempotent and version-controlled.

### Pillar 3 — Permissions by policy, not by click (auto mode)
3.1 Use auto mode as the default; do not hand-approve every command.
3.2 Run `/auto-mode-setup` (spoken as "/auto mode setup" in the video) to allowlist known folders, sites and tools from recent sessions.
3.3 Review and commit the generated allowlist per project.

### Pillar 4 — Deterministic recurring workflows
4.1 Encode recurring jobs as fixed ordered steps; model only at judgement points.
4.2 Credentials from a vault or secret store; never pasted into chat.
4.3 Flag exceptions for human attention rather than guessing.

### Pillar 5 — Context-efficient tool use (code mode)
5.1 Use code mode for read/aggregate jobs (research, reporting).
5.2 Avoid it for multi-file edits until it matures.
5.3 Measure: compare token and context usage with and without.

### Pillar 6 — Irreversibility test and deny rules
6.1 For each action ask: "If Claude gets this wrong once, can I take it back?"
6.2 Irreversible actions become deny rules (send email, delete client data, read `.env`, read SSH keys).
6.3 Deny rules are evaluated before the auto-mode classifier.

### Pillar 7 — Isolation of execution
7.1 Local: `/sandbox` for OS-level file and network limits on commands.
7.2 Know the gap: connectors and hooks are not sandboxed.
7.3 Long or untrusted jobs: cloud sessions with secrets and a network allowlist.
7.4 Treat third-party scripts and plugins as untrusted code.

### Pillar 8 — Risk-tiered review
8.1 Every output reviewed first by a fresh Claude session (not the author session).
8.2 Tier 0 (low risk): checks only. Tier 1 (normal): one human. Tier 2 (high risk): two humans.
8.3 Classify every recurring job into a tier.

### Pillar 9 — Orchestrated multi-session work (projects)
9.1 One orchestrator session plans, delegates and judges; it does not do the work.
9.2 Orchestrator model: Fable 5.2 (judgement). Worker model: Opus 5.5 (execution).
9.3 Orchestrator rejects incomplete thread results and sends them back.
9.4 No manual context management inside projects.

### Open questions for research
- Exact hook event names and exit-code semantics in current Claude Code.
- Exact auto mode setup command, settings keys and default trust boundaries.
- Code mode: how to enable, its limits and surfaces.
- Deny-rule syntax in `settings.json`, and precedence against auto mode.
- `/sandbox` configuration and cloud-session secrets and network allowlists.
- Projects: how to set orchestrator and thread models separately.
- Opus 5.5 and Fable 5.2: model IDs, strengths, effort settings and recommended roles.
