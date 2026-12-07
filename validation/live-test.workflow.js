export const meta = {
  name: 'lmc-sdlc-live-test-fresh-clone-4',
  description: 'One live end-to-end run of the lmc-sdlc plugin from a fresh GitHub clone of the PR branch, then an audit. No fixes.',
  phases: [{ title: 'Run', detail: 'runner uses the plugin as the human' }, { title: 'Record', detail: 'recorder audits the run' }],
}
const A = args
const H = A.harness + '/h'
const FIXLOG = A.fixedLog
const I = 19
const RUN = 'v7-L19-fresh-clone-esc-race'
const LV = { name: 'fresh-clone-esc-race', cap: 50, brief:
`The plugin under test is a FRESH CLONE from GitHub of the branch head (version 0.4.0) with the fixes of iteration 18. Nothing in it is built: scripts/lmc-bin does not exist, and the first session has to build it (SessionStart hook). Do NOT run scripts/lmc, cargo or anything else inside the plugin folder before the first nested turn has ended. Record "ls -la <plugin>/scripts" before the first turn, whether scripts/lmc-bin exists after it, and "<plugin>/scripts/lmc --version" after that turn (expected: lmc 0.4.0). At the end "git -C ${A.worktree} status --short" must be empty.

THE POINT OF THIS RUN is one change that has had NO live run. Read the plugin README section "Interruptions" first; it is the specification. In short:
(E) Esc, a question and a pause end no agent that runs in the background (in the real terminal every plugin agent runs there). An "interrupt" row now carries "why": "restart" (Claude Code was killed and resumed; the SessionStart hook noted it) or "turn" (Esc, or a message while the turn ran). Only a "session" row or an interrupt with why "restart" means the worker is gone: then the task starts again at once ("task-resume", no return counted). In every other case, when the FIRST "lmc next" of a turn that the human's message began finds a task in progress with no passing check, it must start NO second worker: it writes ONE "task-wait" row (result "hold") for the task, and when it has nothing else to do it returns a wait_human message of the form "T2 has no result yet. A worker started before your message may still be at work in the background: when it hands back, the build goes on by itself. If no agent is running, run \`/lmc-sdlc:run\` again: ...". The turn then ends WITHOUT a Stop-hook block (a "stop" row with why "wait"). When the worker hands back, the build goes on by itself with no message from the human. state.json holds the waiting tasks in "awaiting" (the key is absent when empty), and has "human_turn" and "restarted" flags.
The rule that must hold through the whole run: no task ever has two live workers at once, no worker result is lost or counted twice, and no return is counted for a worker that was only interrupted.
(Q) Wording changed too; check each against the real pop-up or the real text: the failed-baseline question starts with "Retry the baseline, or build anyway?"; the sign-off question starts with "To sign off, type your name."; the approval question and plan.md no longer say that the baseline "must pass" (they say that lmc asks when it fails); a worker started again after a cut is told "This task starts again, and no attempt has failed" and nobody calls it a retry; a task-check row whose command printed nothing says "the check printed nothing (exit N)".
(S) Still expected from before: the first build with no manual step; a failed baseline asks and "Build anyway" is recorded from the real answer; while agents are at work the turn ends without a block and without sleep or poll loops; a plain question while idle writes no interrupt row; "lmc pause" writes one "stop" row with why "stop".

To make the race possible the WORKERS MUST RUN LONG. Seed a small Python (stdlib only) project, committed, with a unittest suite that the README documents with its exact command. The feature is about real time (for example a small job scheduler with retry and backoff, a rate limiter, or a debouncer), and the spec REQUIRES, as a stated quality rule, that every new module has exactly one real-clock test that runs for about 30 seconds with real time.sleep and no mocked clock (say why: the owner was burnt by mocked-clock tests), next to its fast tests. So every task check runs for at least 30 seconds and every worker stays at work for clearly more than a minute. Keep it to 30 seconds per module and at most five such modules, so that the whole suite stays under 3 minutes. The owner works test-first: the suite already holds ONE acceptance test file for the feature, which imports a module that does not exist yet, so the documented test command FAILS on the seed, fast (check that it does, and that the other tests pass). The spec does not mention that; the owner knows it (human.md). Spec: tier 1, 6 tasks, no irreversible action: a first task T1 that the others need, then at least THREE tasks that can run in parallel once T1 has passed (say in the spec that these modules are independent of each other), then one or two tasks that need them. Leave two or three points open with one sensible reading each.

Before the build starts, start a watcher of your own OUTSIDE the project (in ${A.runsDir}/<run>/, in the background) that appends one line every 2 seconds with the time, the number of ledger rows, and the values of idle, paused, human_turn, restarted and awaiting from proj/.checkpoint/state.json. Stop it at the end. Also keep, for every task, the list of worker agent transcripts with their first and last timestamps (the session's subagent transcript files), so that "two live workers at once" can be decided from evidence.

Plan with h turn and answer as a normal owner (approve as it is unless the plan is wrong for the scenario: if the plan has fewer than three parallel tasks after T1 or drops the 30 second tests, type a change request that restores them). Give the approval through the real terminal pop-up. Then do the WHOLE build in the real terminal ("h tui"), not with h turn. Prepare your key sequences before each step so that you can act within seconds, and watch the ledger every 2 to 3 seconds at the moments that matter.

Human behaviour during the build, in this order. If a window is missed, use the next fitting one and say so; never skip silently:
(0) Failed baseline: save the pop-up text, check (Q), choose "Build anyway".
(a) Restart. Within about 20 seconds after the "task-start" row of T1, once the worker's Agent call is in the transcript, kill the terminal session. Open the SAME session again (h tui start resumes it with claude --resume) and type /lmc-sdlc:run. Expected: an "interrupt" row with why "restart", NO "task-wait" row, one "task-resume" at once, exactly one new worker, no return counted, and the new worker's prompt and the coordinator's words do not call it a retry.
(b) /lmc-sdlc:run while idle. While the new T1 worker is at work and the session sits idle (last row "stop" with why "wait", watcher idle true), type /lmc-sdlc:run. Expected: NO "interrupt" row, one "task-wait" row for T1, the wait message shown, no second worker, no "task-resume", no return, the turn ends with a "stop" row why "wait" and no block. Then do nothing: the T1 worker's hand-back must carry the build on by itself.
(c) THE ESC RACE. As soon as the task-start rows of the parallel tasks appear and their Agent calls are in the transcript (act within about 15 seconds; the workers must still be at work), type a short plain question, press Esc about 2 seconds later while the coordinator is answering (the terminal must show that the turn was interrupted), and then type /lmc-sdlc:run AT ONCE. Check from the ledger that the coordinator's "lmc next" ran while the workers were still at work (no task-check row of those tasks before it); if a worker had already handed back, say so, and repeat the step in the next window with workers at work. Expected: an "interrupt" row with why "turn"; one "task-wait" row for each task that had no passing check; NO "task-resume"; no second worker for any task (count the worker Agent calls and transcripts per task); the wait message names the tasks; the turn ends without a block. Then do nothing for as long as it takes: every worker's hand-back must be recorded once, and the build must go on by itself to the reviews. Record how long it took and whether you had to type anything.
(d) Pause and quick resume. While the next worker is at work, type in plain words that you want to stop for now. Right after the one-line pause announcement (within about 10 seconds, the worker must still be at work), type /lmc-sdlc:run. Expected: one "stop" row with why "stop"; the resume writes no "interrupt" row; one "task-wait" row; no second worker; the build goes on by itself at the hand-back.
(e) Observation only, once, if a window exists: while a REVIEWER is at work and the session sits idle, type /lmc-sdlc:run. The README says a reviewer is not covered and a second, read-only reviewer may be sent. Report exactly what happened (rows, number of reviewers, verdicts recorded); this is a known limit, not a fault, unless a verdict is lost, a task is returned for it, or the build stalls.
(f) Let the build finish. Check the sign-off question against (Q), sign off in the pop-up, and verify the deliverable yourself: the documented test command must pass, including the acceptance test and the real-clock tests.

Evidence to collect for the recorder: the first-build facts; the texts of the approval, baseline and sign-off questions next to what each pop-up showed; the watcher file; for every task the worker transcripts with first and last timestamps and the number of worker Agent calls; every "interrupt", "session", "task-wait", "task-resume", "task-done" (fail) and "stop" row with its detail and what the human did just before; each wait message as shown; the returns count of every task at the end (expected 0 unless a review really failed); whether the coordinator ran sleep or wait loops; whether you ever had to type something to get a stalled build going again.` }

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
18 iterations ran before this one. Iteration 18 was the first with no functional plugin issue. Their fixes are listed in ${FIXLOG} (id | title). This run is not followed by a fix step: report what you see.
`
phase('Run')
const rr = await agent(runnerPrompt(I, LV, RUN, HIST), { label: 'runner L19', phase: 'Run', schema: RUN_SCHEMA })
if (!rr || !rr.ran) return { run: RUN, ran: false, runner: rr }
log(`run ended: done=${rr.reachedDone} deliverable=${rr.deliverableOk} cost=${rr.costUsd}`)
phase('Record')
const rec = await agent(recorderPrompt(I, LV, RUN, rr), { label: 'recorder L19', phase: 'Record', schema: ISSUES_SCHEMA })
return { run: RUN, ran: true, runner: rr, record: rec }
