export const meta = {
  name: 'lmc-sdlc-live-test-fresh-clone',
  description: 'One live end-to-end run of the lmc-sdlc plugin from a fresh GitHub clone of the PR branch, then an audit. No fixes.',
  phases: [{ title: 'Run', detail: 'runner uses the plugin as the human' }, { title: 'Record', detail: 'recorder audits the run' }],
}
const A = args
const H = A.harness + '/h'
const FIXLOG = A.fixedLog
const I = 16
const RUN = 'v7-L16-fresh-clone-terminal'
const LV = { name: 'fresh-clone-terminal', cap: 45, brief:
`The plugin under test is a FRESH CLONE from GitHub of the pull request branch (version 0.4.0). Nothing in it is built: scripts/lmc-bin does not exist. A real user's first session has to build it (the SessionStart hook runs scripts/lmc --version, which runs cargo build --release). Do NOT run scripts/lmc, cargo or anything else inside the plugin folder before the first nested turn has ended. Before the first turn record "ls -la <plugin>/scripts". For the first turn record: how many seconds passed before the session did its first real work, whether scripts/lmc-bin exists afterwards, what the human saw about the build (a message, or silence), whether the first /lmc-sdlc:plan worked with no manual step, and after that turn the output of "<plugin>/scripts/lmc --version" (expected: lmc 0.4.0). Check "git -C ${A.worktree} status --short" at the end: a build must leave no tracked file changed and no untracked file that git does not ignore.

The Stop hook was rewritten in the last two commits and that has had no live run. The interactive terminal starts the plugin's agents in the background. Expected now: (1) while a started agent is still at work, the coordinator's turn ends WITHOUT a block and without a sleep or poll loop, and a "stop" row with result "hold" and why "wait" records it; (2) when an agent has ended and its result is recorded, the Stop hook blocks once and tells the coordinator to run lmc next; (3) with two or more agents started in one turn, the coordinator is NOT sent on to lmc next while one of them is still at work, and no task ever gets two workers or two reviewers at the same time; (4) a pause that the human asks for in plain words gives at most one block, one short line that says the build is paused and how to resume, and one "stop" row with why "stop". Check each from evidence (ledger rows with their detail, the nested session's own transcript files), not from the session's words.

Seed a small Python (stdlib only) project, committed, with a passing unittest suite that the README documents with its exact command. Spec: tier 1, 6 tasks with dependencies, no irreversible action. Make the FIRST task the largest by far (one module with several functions and its own tests, so that its worker runs for more than a minute). At least three later tasks must be able to run in parallel once the first has passed.

Plan and approve as a normal owner with h turn (answer the questions). Give the approval through the real terminal pop-up. Then do the WHOLE build in the real terminal ("h tui"), not with h turn.

Human behaviour during the build, in this order:
(a) Kill while the FIRST worker runs. From the moment you send /lmc-sdlc:run, look at the ledger every 3 to 5 seconds. As soon as a row shows that the first worker was started, kill the terminal session at once (within 15 seconds; do not wait for anything else). Record the seconds between that row and the kill, and whether the worker was really still at work (no check row for the task yet). Start a new terminal session and resume with /lmc-sdlc:run. Expected: the task is started again once, nothing is lost or done twice, and the ledger explains what happened.
(b) While the parallel tasks run (two or more workers at work at once) only watch: every "stop" row, whether the coordinator ended its turn and was woken by a notification, whether lmc next ran before every started agent had handed back, whether any task got a second worker or reviewer.
(c) After at least two tasks have passed and while at least two have not, type in plain words that you want to stop for now and go on later. Check the expected result of (4). Then leave the session idle for 3 minutes: nothing must be started in that time. Resume in the same session with /lmc-sdlc:run.
(d) Let the build finish. Sign off in the terminal pop-up. Verify the deliverable yourself.

Evidence to collect for the recorder: the first-build facts above; for every task, whether its worker report and its review verdict are in the ledger and where they came from (final message or handback); every "stop" row with its detail (why, tasks) and what was happening at that time; every "interrupt" and "session" row with what the human really typed; whether the coordinator ran sleep or wait loops; whether any agent was started twice; whether agents ran in the foreground or the background.` }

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
15 iterations ran before this one; none was clean. Their fixes are listed in ${FIXLOG} (id | title). This run is not followed by a fix step: report what you see.
`
phase('Run')
const rr = await agent(runnerPrompt(I, LV, RUN, HIST), { label: 'runner L16', phase: 'Run', schema: RUN_SCHEMA })
if (!rr || !rr.ran) return { run: RUN, ran: false, runner: rr }
log(`run ended: done=${rr.reachedDone} deliverable=${rr.deliverableOk} cost=${rr.costUsd}`)
phase('Record')
const rec = await agent(recorderPrompt(I, LV, RUN, rr), { label: 'recorder L16', phase: 'Record', schema: ISSUES_SCHEMA })
return { run: RUN, ran: true, runner: rr, record: rec }
