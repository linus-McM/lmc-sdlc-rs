export const meta = {
  name: 'lmc-sdlc-live-test-fresh-clone-5',
  description: 'One live end-to-end run of the lmc-sdlc plugin from a fresh GitHub clone of the PR branch, then an audit. No fixes.',
  phases: [{ title: 'Run', detail: 'runner uses the plugin as the human' }, { title: 'Record', detail: 'recorder audits the run' }],
}
const A = args
const H = A.harness + '/h'
const FIXLOG = A.fixedLog
const I = 20
const RUN = 'v7-L20-fresh-clone-clean-attempt'
const LV = { name: 'fresh-clone-clean-attempt', cap: 50, brief:
`The plugin under test is a FRESH CLONE from GitHub of the branch head (version 0.4.0) with the fixes of iteration 19. Nothing in it is built: scripts/lmc-bin does not exist, and the first session has to build it (SessionStart hook). Do NOT run scripts/lmc, cargo or anything else inside the plugin folder before the first nested turn has ended. Record "ls -la <plugin>/scripts" before the first turn, whether scripts/lmc-bin exists after it, and "<plugin>/scripts/lmc --version" after that turn (expected: lmc 0.4.0). At the end "git -C ${A.worktree} status --short" must be empty.

THE POINT OF THIS RUN: an attempt at a clean run (no functional plugin issue) that also gives the fixes of iteration 19 their FIRST live run. Read the plugin README section "Interruptions" and commands/run.md first; they are the specification. In short:
(W) Esc, a question and a pause end no agent that runs in the background (in the real terminal every plugin agent runs there). When the human runs \`/lmc-sdlc:run\`, the coordinator must run "lmc next" AT ONCE, whatever is at work, and must NOT look first for running agents with any tool (in iteration 19 it called ListAgents and skipped "lmc next": that was the fault). "lmc next" then sends no agent a second time:
  - a task in progress whose WORKER has not handed back (no passing check, or a passing check and no report yet) is left to its worker: ONE "task-wait" row (result "hold") for the task;
  - a task whose REVIEWER was sent and has left no verdict is left to its reviewer: ONE "review-wait" row with that task id ("FINAL" for the final review);
  - when nothing else is to do, the coordinator shows lmc's message, of the form "T2 and T3 have no result yet. A worker started before your message may still be at work in the background: when it hands back, the build goes on by itself. If no agent is running, run \`/lmc-sdlc:run\` again: ..." (for a reviewer: "The review of T2 has no result yet. A reviewer started ...", for the final review: "The final review has no result yet. ..."), and the turn ends WITHOUT a Stop-hook block (a "stop" row with why "wait");
  - when the agent hands back, the build goes on by itself with no message from the human. After such a wait the agents hand back one by one: each hand-back goes on with its own task, and NO agent is sent twice (exactly one worker per task attempt and one reviewer per review, unless a review really failed).
  - an "interrupt" row carries "why": "restart" (Claude Code was killed and resumed) or "turn" (Esc, or a message while the turn ran). A message while the session sits idle writes none.
  IMPORTANT for you: lmc cannot see whether a background agent is alive, so a SECOND \`/lmc-sdlc:run\` while the same agent is still at work starts the task again by design. Never send \`/lmc-sdlc:run\` twice for the same waiting agent. One per step, then wait for the hand-back.
(V) "lmc verify" runs every task check and every final check in a row. When that takes longer than the 10 minutes Claude Code gives a command, Claude Code moves it to the background and it goes on. Expected then: the turn ends with a "stop" row with why "wait" whose detail speaks of the verification at work; NO second verify is started; NO "stop" row with why "stop"; when verify ends, the build goes on by itself to the final review. If the human runs \`/lmc-sdlc:run\` while it runs, lmc's message is "Verification is still running in the background: N of M checks done. ...". The file proj/.checkpoint/verify.run exists while verify runs and is gone after.
(C) Each open point of the plan says where it is in the count in its own question text: "Question 1 of 3: ...", "Question 2 of 3: ...". The answers given in the pop-up must be recorded (one "human" row each, no "human-unread" row).
(S) Still expected from before: the first build with no manual step; while agents are at work the turn ends without a block and without sleep or poll loops; "lmc pause" writes one "stop" row with why "stop"; the approval and sign-off questions lead with their ask.
The rule that must hold through the whole run: no task ever has two live workers at once, no review has two live reviewers at once, no result is lost or counted twice, and no return is counted for an agent that was only interrupted.

To make these windows possible the agents MUST RUN LONG and verify must pass 10 minutes. Seed a small Python (stdlib only) project, committed, with a unittest suite that passes on the seed and that the README documents with its exact command. The feature is about real time (for example a job scheduler with retry and backoff, a rate limiter, a debouncer, a timeout wrapper, a periodic ticker). The spec REQUIRES, as a stated quality rule, that every new module has exactly one real-clock test that runs for about 60 seconds with real time.sleep and no mocked clock (say why: the owner was burnt by mocked-clock tests), next to its fast tests, and that the check of every task runs the whole test file of its module. Spec: tier 1, 6 tasks, no irreversible action: a first task T1 that the others need, then at least THREE tasks that can run in parallel once T1 has passed (say in the spec that these modules are independent of each other), then one or two tasks that need them. The plan's final checks must include the whole suite. Leave two or three points open with one sensible reading each. If the approved plan would verify in clearly less than 10 minutes (add up the real-clock tests of the task checks and the final checks), type ONE change request at approval that restores the 60 second rule; do not stretch it further.

Before the build starts, start a watcher of your own OUTSIDE the project (in ${A.runsDir}/<run>/, in the background) that appends one line every 2 seconds with the time, the number of ledger rows, and the values of idle, paused, human_turn, restarted and awaiting from proj/.checkpoint/state.json, and whether proj/.checkpoint/verify.run exists. Stop it at the end. Also keep, for every task, the list of worker and reviewer agent transcripts with their first and last timestamps (the session's subagent transcript files), so that "two live agents at once" can be decided from evidence.

Plan with h turn until the first question. Answer the OPEN POINTS and the APPROVAL through the real terminal pop-up ("h tui"), and save what each pop-up showed (check (C) on the screen). Then do the WHOLE build in the real terminal, not with h turn.

A ready trigger for the Esc race exists: ${A.raceScript} <run> <label> [min-starts]. Read its header. It watches the ledger and sends the question, Esc and \`/lmc-sdlc:run\` by itself, so do not write your own trigger and do not send those keys by hand in that step. It was dry-run tested against a stub only. Arm it in the background BEFORE the event that starts the parallel workers, with min-starts = the number of parallel tasks, and send no other keys while it is armed and until its log says "/lmc-sdlc:run sent".

Human behaviour during the build, in this order. If a window is missed, use the next fitting one and say so; never skip silently, and never repeat a step on an agent that is already waiting:
(a) \`/lmc-sdlc:run\` while idle on a worker. While the T1 worker is at work and the session sits idle (last row "stop" with why "wait"), type \`/lmc-sdlc:run\` once. Expected: NO "interrupt" row, "lmc next" run at once with no agent listing, one "task-wait" row for T1, the wait message shown, no second worker, no "task-resume", no return, a "stop" row why "wait" and no block. Then do nothing: the hand-back must carry the build on by itself. Arm the race trigger now, before T1's review ends.
(b) THE ESC RACE on the parallel workers, by the trigger script. Expected: an "interrupt" row with why "turn" (if the coordinator had already finished its answer when Esc came, there is none: say so, the rest still counts); one "task-wait" row for each parallel task; NO "task-resume"; the wait message names the tasks; no block. Then do nothing for as long as it takes. The workers hand back one by one: check that each hand-back sends only that task's reviewer, that no reviewer and no worker is sent twice (count the Agent calls per task in the session transcript and the subagent transcripts), that every result is recorded once, and that the build goes on by itself to the next tasks. Record how long it took and whether you had to type anything.
(c) \`/lmc-sdlc:run\` while a REVIEWER is at work (a later task's review, with the session idle and nothing else at work for that task). Expected: one "review-wait" row for that task, the message "The review of Tn has no result yet. ...", no second reviewer, no block; the verdict is recorded once and the build goes on by itself.
(d) Pause and quick resume, while a later WORKER is at work: say in plain words that you want to stop for now; right after the one-line pause announcement (within about 10 seconds), type \`/lmc-sdlc:run\`. Expected: one "stop" row with why "stop"; no "interrupt" row on the resume; one "task-wait" row; no second worker; the build goes on by itself at the hand-back.
(e) Verify. Record when "lmc verify" started and ended and what the terminal showed when it passed 10 minutes. Check (V). Once, while it runs in the background and the session sits idle, type \`/lmc-sdlc:run\` and record the message. If verify ends in under 10 minutes, say so: (V) is then not exercised, which is a coverage gap and not a fault.
(f) \`/lmc-sdlc:run\` while the FINAL reviewer is at work, once. Expected: one "review-wait" row with task "FINAL", the message "The final review has no result yet. ...", no second reviewer, and the sign-off question after the reviewer's hand-back with nothing typed.
(g) Sign off in the pop-up and verify the deliverable yourself: the documented test command must pass, including the real-clock tests.

Evidence to collect for the recorder: the first-build facts; what each pop-up showed (open points, approval, sign-off); the watcher file; for every task the worker and reviewer transcripts with first and last timestamps and the number of Agent calls per task and role; every "interrupt", "session", "task-wait", "review-wait", "task-resume", "task-done" (fail), "verify" and "stop" row with its detail and what the human did just before; each wait message as shown; the trigger script's log; the returns count of every task at the end (expected 0 unless a review really failed); whether the coordinator ran sleep or wait loops or listed agents before "lmc next"; whether you ever had to type something to get a stalled build going again.` }

const RUN_SCHEMA = {
  type: 'object',
  required: ['run', 'ran', 'reachedDone', 'finalPhase', 'deliverableOk', 'costUsd', 'observations', 'behavioursSkipped', 'harnessProblems', 'summary'],
  properties: {
    run: { type: 'string' }, ran: { type: 'boolean' },
    reachedDone: { type: 'boolean' }, finalPhase: { type: 'string' },
    deliverableOk: { type: 'boolean' }, deliverableNotes: { type: 'string' },
    costUsd: { type: 'number' }, usedRealPopup: { type: 'boolean' },
    behavioursSkipped: { type: 'array', items: { type: 'string' } },
    observations: { type: 'array', items: { type: 'object', required: ['what', 'expected', 'actual'], properties: { what: { type: 'string' }, turn: { type: 'string' }, expected: { type: 'string' }, actual: { type: 'string' } } } },
    harnessProblems: { type: 'array', items: { type: 'string' } },
    summary: { type: 'string' },
  },
}

const ISSUES_SCHEMA = {
  type: 'object',
  required: ['issues', 'reachedDone', 'deliverableOk', 'summary'],
  properties: {
    reachedDone: { type: 'boolean' }, deliverableOk: { type: 'boolean' },
    coverageGaps: { type: 'array', items: { type: 'string' } },
    summary: { type: 'string' },
    issues: { type: 'array', items: { type: 'object',
      required: ['id', 'title', 'severity', 'kind', 'attribution', 'evidence', 'expected', 'actual'],
      properties: {
        id: { type: 'string' }, title: { type: 'string' },
        severity: { type: 'string', enum: ['blocker', 'major', 'minor', 'nit'] },
        kind: { type: 'string', enum: ['bug', 'logic-gap', 'prompt-gap', 'security-gap', 'ux', 'docs', 'efficiency'] },
        attribution: { type: 'string', enum: ['plugin', 'harness', 'environment', 'model-variance'] },
        evidence: { type: 'string' }, expected: { type: 'string' }, actual: { type: 'string' },
        suspectedCause: { type: 'string' }, suggestedFix: { type: 'string' }, regressionOf: { type: 'string' },
      } } },
  },
}

const COMMON = `
Plugin under test: ${A.plugin} (git worktree ${A.worktree}). Intended behaviour: its README.md, commands/*.md, agents/*.md.
Test harness: ${H} (run "${H} help" first; always use this absolute path; give Bash a timeout of 600000 ms for turn, wait and answer). Runs live under ${A.runsDir}.
The harness starts a REAL nested Claude Code session in a throwaway project with only the plugin under test loaded: real hooks, slash commands and subagents. AskUserQuestion is real: the answer given with "h answer" or in the real terminal pop-up ("h tui") is delivered by Claude Code itself, which then fires the plugin's PostToolUse hook.
Known harness facts, not plugin faults: "open" is stubbed (logs to <run>/open.log); other plugins and MCP connectors are off in the nested session, the user's own global hooks and skills are not; tool permission prompts are auto-allowed in h turn mode; h cost does not count the h tui leg. Every "h tui start" shows a "Code Mode (experimental)" dialog first: press Enter once to pass it. The terminal keeps a greyed suggestion in the input box; it is not typed text. Never wrap "h turn" in an outer timeout: it returns early while the nested turn keeps running.

Two standing rules for you:
- Keep your own context small. It is re-read on every tool call. Never print a whole transcript, ledger, source file or diff: redirect to a file and grep or read the part you need, pipe through head, tail or cut. Prefer "${H} digest". Read source with offset and limit.
- You are one step of an orchestrated loop. If a message from the user reaches you while you work and it is not about this step, the main session is handling it: finish this step as written and mention the message in your summary. Do not replace the step with something else.
`

function runnerPrompt(i, lv, run, hist) {
  return `You are a software owner using the lmc-sdlc Claude Code plugin for real, and a careful tester of it. Validation loop iteration ${i}, level "${lv.name}".
${COMMON}
## Your job
Take a generated specification through EVERY stage of the plugin (plan, diagram, questions, approval, build, per-task review, verify, final review, sign-off, done) in run "${run}", acting in place of the human at every human step. You do not fix the plugin and you do not help the nested session.

## Scenario
${lv.brief}

## Procedure
1. "${H} new ${run}". Write seed files and the specification(s) into the project (generate them: realistic, self-consistent, small enough for this level; the spec is Markdown under docs/). Commit with "${H} commit ${run} <message>" (never run git directly in the project; use h commit and h git).
2. Before the first turn write ${A.runsDir}/${run}/human.md: who the human is, what they really want where the spec is deliberately open, how they will answer. Answer from it.
3. Start: ${H} turn ${run} /lmc-sdlc:plan docs/<spec file>   Then react to each STATE line:
   - QUESTION: answer as the human with h answer. An option label picks that option; any other text is the human typing their own answer.
   - TURN_DONE: read the final message as a human would. If it hands off to /lmc-sdlc:run, send that. If it waits for you, reply in plain human words. Never explain the plugin to the session, never paste lmc commands at it.
   - RUNNING: h wait again (one call waits up to 500 s; do nothing else in between). If the ledger shows no new row for 25 minutes it is a hang: h kill, note it, try once to continue as a human would.
   - TURN_DIED: note it, read the tail of <run>/turns/turn-N.stderr, retry once.
4. Exercise every human behaviour of the scenario. At least one decision must go through the real terminal pop-up ("${H} tui ${run} help"); close it with "h tui ${run} stop" before the next h turn.
5. Continue until lmc reports phase done for every feature in the scenario, or you are truly stuck (the same question or action 3 times, a second hang, or a refusal with no way forward a human could find). A stuck run is a valid result: stop and report.
6. When done, verify the deliverable yourself, independently of the plugin: read the code, run the plan's checks and your own extra tests, compare with the spec and human.md.
7. Spending guard: check "${H} cost ${run}" after long turns. Past ${lv.cap} USD, finish the step in progress, stop and report.

## Notice
Anything a real user would trip on, and anything that differs from the plugin's documentation: wrong or missing questions, a decision recorded that you did not give or lost when you gave it, steps skipped or repeated, code edited before approval, work outside the plan, checks that prove nothing, a reviewer passing wrong work, state and ledger disagreeing, confusing or false messages, loops, hangs, dead ends, leftovers, a deliverable that misses the spec although the plugin said done. Do not edit plugin files. Do not touch the project's .checkpoint/ unless the scenario tells the human to tamper.
${hist}
## Report
Return the structured result. ran: false only if no nested session was started. observations: one entry per thing noticed (turn, expected, actual; literal, short quotes). behavioursSkipped: scenario behaviours not exercised and why. harnessProblems: trouble with the harness itself. costUsd from h cost.`
}

function recorderPrompt(i, lv, run, rr) {
  return `You are the issue recorder in a validation loop for the lmc-sdlc Claude Code plugin. Iteration ${i}, level "${lv.name}". Another agent just used the plugin end to end as the human in run "${run}". Audit what actually happened and record every issue, error and logic gap. You change nothing.
${COMMON}
## Scenario the runner was given
${lv.brief}

## The runner's report (claims to check, not facts)
${JSON.stringify(rr)}

## Evidence (in this order; stop reading when you have enough for each check)
1. "${H} digest ${run} > ${A.runsDir}/${run}/digest.txt" then read that file: it is the whole run in about 20-40 KB.
2. "${H} status ${run}"; the ledger ${A.runsDir}/${run}/proj/.checkpoint/log.jsonl (use jq or cut to keep rows short); state.json; lmc/<slug>/plan.json, plan.md; .claude/jobs/; ${A.runsDir}/${run}/human.md; ask/q-*.json and a-*.json; "${H} payloads ${run} | cut -c1-600".
3. Only for a specific doubt: "${H} transcript ${run} N > ${A.runsDir}/${run}/transcript-N.txt" and grep it. Do not read transcripts whole.
4. The deliverable in ${A.runsDir}/${run}/proj and "${H} git ${run} log --stat | head -60".
5. The plugin source, to confirm the cause of each plugin issue (cite path:line; grep first, read narrowly).

## Checks
1. Each documented stage happened, once, in order; each gate did what README says (no code edits before approval incl. through Bash, .checkpoint protection, worker cannot stop without a passing check, reviewer verdict recorded from the hook, Stop hook, return cap, tier routing, seal).
2. Human-only decisions: every human row in the ledger matches an answer the human really gave; none given by the model; none lost; free text recorded literally.
3. Coordinator versus commands/*.md, and planner, worker, reviewer versus agents/*.md: actions done verbatim and in order, nothing improvised, skipped or repeated. Where the model went wrong, decide whether the plugin's text or action JSON invited it (plugin, prompt-gap) or it was a one-off (model-variance).
4. Ledger and state coherence across the whole run, including across interruptions, replans and second features where the scenario has them.
5. The deliverable meets the spec and the human's answers; checks really proved the tasks; no reviewer passed wrong work.
6. Logic gaps: states with no exit, misleading messages, promised behaviour that does not exist, leftovers.
7. Regressions: ${FIXLOG} lists every issue fixed so far (id | title). Grep it when something looks familiar; if a fixed issue is back, set regressionOf.

## Recording rules
- One issue per distinct fault, literal evidence (turn, ledger seq, short quote), no speculation as fact.
- attribution: plugin | harness | environment | model-variance.
- severity: blocker (cannot finish, or a gate or human-only decision is defeated), major (wrong result, lost or false record, stage skipped, human misled), minor (works but visibly wrong, confusing or wasteful), nit (cosmetic).
- kind: bug, logic-gap, security-gap, prompt-gap for functional faults; ux, docs, efficiency for the rest.
- Do not pad: record what the evidence shows. A run with no real fault is a valid finding.
- Ids I${i}-01, I${i}-02, ... reachedDone and deliverableOk are your own findings. coverageGaps: scenario behaviours not really exercised.
Write the list to ${A.runsDir}/${run}/issues.md, then return the structured result.`
}

const HIST = `
## Earlier iterations
19 iterations ran before this one. Iteration 18 had no functional plugin issue; iteration 19 found two major ones, fixed since with no live run. Their fixes are listed in ${FIXLOG} (id | title). This run is not followed by a fix step: report what you see.
`
phase('Run')
const rr = await agent(runnerPrompt(I, LV, RUN, HIST), { label: 'runner L20', phase: 'Run', schema: RUN_SCHEMA })
if (!rr || !rr.ran) return { run: RUN, ran: false, runner: rr }
log(`run ended: done=${rr.reachedDone} deliverable=${rr.deliverableOk} cost=${rr.costUsd}`)
phase('Record')
const rec = await agent(recorderPrompt(I, LV, RUN, rr), { label: 'recorder L20', phase: 'Record', schema: ISSUES_SCHEMA })
return { run: RUN, ran: true, runner: rr, record: rec }
