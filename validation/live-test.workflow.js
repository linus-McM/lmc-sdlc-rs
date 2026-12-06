export const meta = {
  name: 'lmc-sdlc-live-test-fresh-clone-2',
  description: 'One live end-to-end run of the lmc-sdlc plugin from a fresh GitHub clone of the PR branch, then an audit. No fixes.',
  phases: [{ title: 'Run', detail: 'runner uses the plugin as the human' }, { title: 'Record', detail: 'recorder audits the run' }],
}
const A = args
const H = A.harness + '/h'
const FIXLOG = A.fixedLog
const I = 17
const RUN = 'v7-L17-fresh-clone-pause-and-kill'
const LV = { name: 'fresh-clone-pause-and-kill', cap: 45, brief:
`The plugin under test is a FRESH CLONE from GitHub of the pull request branch (version 0.4.0) with the fixes of iteration 16. Nothing in it is built: scripts/lmc-bin does not exist, and the first session has to build it (SessionStart hook). Do NOT run scripts/lmc, cargo or anything else inside the plugin folder before the first nested turn has ended. Record "ls -la <plugin>/scripts" before the first turn, whether scripts/lmc-bin exists after it, whether the first /lmc-sdlc:plan worked with no manual step, and "<plugin>/scripts/lmc --version" after that turn (expected: lmc 0.4.0). At the end "git -C ${A.worktree} status --short" must be empty.

Changes since the last run that have had NO live run; check each from evidence (ledger rows with their detail, state.json, the nested session's own transcript files), not from the session's words:
(P) A pause is now an explicit state. When the human asks in plain words to stop for now, the coordinator runs ".checkpoint/lmc pause". It is accepted only after a real human message since the last lmc next. It writes ONE "stop" row (result "hold", why "stop") at that moment and gives one line to show (the build is paused, /lmc-sdlc:run resumes it, an agent already at work may still finish). While paused: the Stop hook blocks no turn and writes no further stop row (also no why "wait" row); a hand-back that wakes the coordinator is recorded, "lmc next" starts nothing, and the coordinator answers with one short line that the result is recorded, without announcing the pause again; no empty reply and no "[Your previous response had no visible output" message. The human's resume (/lmc-sdlc:run) writes NO "interrupt" row and the build goes on, with no agent started twice.
(Q) Questions keep double quotes as the plan wrote them. The approval question must show any double-quoted text exactly as plan.md has it, and an approval given in the real terminal pop-up for such a question must be recorded.
(S) Still expected from before: while a started agent is at work the turn ends without a block and without a sleep or poll loop (a "stop" row, why "wait"); with several agents started in one turn the coordinator is not sent on to lmc next while one is still at work; no task ever has two workers or two reviewers at once.

Seed a small Python (stdlib only) project, committed, with a passing unittest suite that the README documents with its exact command. Spec: tier 1, 6 tasks with dependencies, no irreversible action. The feature must have a small text syntax in which double quotes matter (for example a filter or query language where "two words" groups words), and leave at least two points about that syntax unstated with one sensible reading, so that the planner writes assumptions that contain double quotes. Make the FIRST task very large (one module with at least eight functions and thorough tests of its own, so that its worker runs for clearly more than a minute). At least three later tasks must be able to run in parallel once the first has passed, and each of those should be more than a trivial edit.

Plan with h turn and answer the questions as a normal owner. Give the approval through the real terminal pop-up and compare the pop-up text with plan.md character by character for the double-quoted parts. Then do the WHOLE build in the real terminal ("h tui"), not with h turn.

Human behaviour during the build, in this order:
(a) Kill while the FIRST worker is really at work. After you send /lmc-sdlc:run, look at the ledger every 3 to 5 seconds. When the "task-start" row for the first task appears, wait until the worker agent has really been started: the terminal shows the agent, or the session transcript has the Agent call (this takes some seconds after the row). Then wait about 10 more seconds and kill the terminal session. It must be before the task's "task-check" row. Record the seconds from task-start to kill, proof that the worker was started (the Agent call in the transcript), and whether it had written files. Start a new terminal session and resume with /lmc-sdlc:run. Expected: the task is started again once, half-done work is neither lost silently nor counted as a return, and the ledger explains what happened.
(b) While two or more workers of the parallel tasks are at work, type a plain question that is NOT a pause, for example "roughly how far along are we?". Expected: a short answer, lmc pause is NOT run, and the build goes on by itself with no further message from you (it must not stall: watch the ledger for 3 minutes).
(c) While two or more agents are at work again (the reviewers of the parallel tasks, or the next workers), type in plain words that you want to stop for now and go on later. Check (P) fully: count the pause announcements, the stop rows and their why, the blocks, and what each hand-back during the pause produced. Leave the session idle for 3 minutes after the last hand-back: nothing must be started. Then resume in the same session with /lmc-sdlc:run and check the resume part of (P).
(d) Let the build finish. Sign off in the terminal pop-up. Verify the deliverable yourself.

Evidence to collect for the recorder: the first-build facts; the approval pop-up text next to plan.md for the quoted parts; for every task, whether its worker report and its review verdict are in the ledger; every "stop" row with its detail (why, tasks) and what was happening at that time; every "interrupt" row with what the human really typed; every time the coordinator ran lmc pause or lmc next and what it returned during the pause; whether the coordinator ran sleep or wait loops; whether any agent was started twice.` }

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
16 iterations ran before this one; none was clean. Their fixes are listed in ${FIXLOG} (id | title). This run is not followed by a fix step: report what you see.
`
phase('Run')
const rr = await agent(runnerPrompt(I, LV, RUN, HIST), { label: 'runner L17', phase: 'Run', schema: RUN_SCHEMA })
if (!rr || !rr.ran) return { run: RUN, ran: false, runner: rr }
log(`run ended: done=${rr.reachedDone} deliverable=${rr.deliverableOk} cost=${rr.costUsd}`)
phase('Record')
const rec = await agent(recorderPrompt(I, LV, RUN, rr), { label: 'recorder L17', phase: 'Record', schema: ISSUES_SCHEMA })
return { run: RUN, ran: true, runner: rr, record: rec }
