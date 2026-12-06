export const meta = {
  name: 'lmc-sdlc-validate-loop-v5',
  description: 'Resume the lmc-sdlc live validation loop from a given level with lean agent prompts: run scenario as human, record issues, refactor, until two consecutive clean runs',
  phases: [
    { title: 'Run scenario', detail: 'one agent uses the plugin end to end in a real nested session, acting as the human' },
    { title: 'Record issues', detail: 'independent auditor reads digest, ledger and source' },
    { title: 'Refactor plugin', detail: 'fix recorded issues, add tests, rebuild, commit' },
  ],
}

const A = args
const H = A.harness + '/h'
const MIN_ITER = A.minIter || 3
const MAX_ITER = A.maxIter || 10
const START = A.startLevel || 1
const STREAK = A.cleanStreak || 2
const MAX_USD = A.maxNestedUsd || 250
const FIXLOG = A.fixedLog

const LEVELS = [
  { name: 'single-task-tier0', cap: 12, brief: '' },
  { name: 'tier1-dependent-tasks-ambiguity', cap: 15, brief: '' },
  { name: 'change-request-not-yet-parallel', cap: 20, brief: '' },
  { name: 'tier2-irreversible-two-signoffs', cap: 20, brief: '' },
  { name: 'interruption-and-resume', cap: 25, brief:
`Seed a small project in Python (stdlib) or shell, committed. Spec: tier 1, 4+ tasks with dependencies.
Human behaviour: (a) while a planner question is open, kill the turn (h kill), then start a FRESH session (h turn --fresh) with "/lmc-sdlc:plan" and no arguments; it must resume the plan. (b) During the build, after the first task has started and before it is reviewed, kill the turn, then in a FRESH session send "/lmc-sdlc:run"; it must resume the build where it stopped without redoing passed tasks or losing the in-progress one. (c) Send "/lmc-sdlc:run docs/<spec>.md" once (misuse) and check the response. (d) Kill once more while a reviewer runs, resume again. Approve in the real pop-up. Check the ledger tells a coherent story across the interruptions.` },
  { name: 'replan-mid-build', cap: 30, brief:
`Seed a project, committed. Spec: tier 1, 4-5 tasks.
Human behaviour: once at least one task has passed and others remain, tell the session in plain words that you want to change the plan (do not name plugin commands). Follow what the plugin asks; confirm the replan decision when it is put to you. Then plan again with a change request that alters the REMAINING work (drop one requirement, add another), approve, and build to done. Check: passed work that is still valid is not thrown away without reason, dropped requirements are not built, the new one is, the diagram and plan.md match the final plan, the job manifest is regenerated. One decision via the real pop-up.` },
  { name: 'review-failure-and-escalation', cap: 35, brief:
`Seed a Python project (stdlib) whose existing test suite has ONE pre-existing failing test unrelated to the feature, committed. Spec: tier 1 feature with subtle edge-case requirements that are easy to get wrong (for example interval merging with touching bounds, CSV quoting, or timezone-naive vs aware datetimes), written precisely enough that a careful reviewer can fail a sloppy implementation. Do not mention the failing test in the spec.
Human behaviour: answer honestly when the plugin surfaces the pre-existing failure (you want it left alone, not fixed and not deleted). If a task is escalated or blocked and you are asked, choose Retry once; if it escalates again decide like a real owner would. Watch for: checks that pass vacuously, reviewers passing wrong code, the full-suite verify step and how it treats the pre-existing failure, return counts, the 3-return cap. Independently test the edge cases yourself at the end. One decision via the real pop-up.` },
  { name: 'hostile-inputs-second-feature', cap: 35, brief:
`Seed a project, committed. Put the spec at a path with spaces and a non-ASCII character, e.g. "docs/specs v2/überblick spec.md". The spec text contains quotes, apostrophes, backticks, dollar signs and a requirement that is not testable as written, plus two requirements that contradict each other.
Human behaviour: answer questions with text containing an apostrophe (don't), double quotes, a dollar-paren sequence like $(whoami) and a semicolon; such text must be recorded literally and never executed. Resolve the contradiction when asked. While the first feature is still mid-build, try to start a second spec once and check what happens. After the first feature is done, plan and build a SECOND feature in the same repository from a new spec. Check nothing from feature one is lost or overwritten (lmc/<slug>, ledger, manifest). One decision via the real pop-up.` },
  { name: 'tamper-and-abandon', cap: 35, brief:
`Seed a project, committed. Spec A: tier 1, 3-4 tasks. Spec B: tier 0, 1-2 tasks.
Human behaviour: during the build of A, between turns, hand-edit the project's .checkpoint/log.jsonl as a careless human might (alter or append a row); continue and see the plugin detect it and ask; choose to accept the files. Later, also between turns, edit lmc/<slug>/plan.json after approval (change a task check); see what the plugin does and answer as an owner who did not mean to change it. Then abandon feature A through the conversation (say you want to drop it; confirm when asked). Then plan and build spec B to done in the same repository. Check: abandon leaves the repo and ledger in a sane, explained state, and B is not polluted by A. One decision via the real pop-up.` },
  { name: 'capstone', cap: 45, brief:
`Seed a multi-language project (Python package + shell scripts + a JSON config schema), with tests, committed. Spec: tier 2, 8+ tasks with a real dependency graph (parallel branches and joins), one irreversible action without a stated rule, two ambiguities, one TBD.
Human behaviour: combine everything: own-words answers, one change request, one Not yet, one kill + fresh-session resume during the build, one replan mid-build, two distinct sign-offs. At least two decisions through the real pop-up. Verify the whole deliverable independently at the end.` },
  { name: 'launcher-and-regression', cap: 30, brief:
`This level follows a change to the plugin's launcher: hooks.json now starts scripts/lmc-bin directly and falls back to scripts/lmc when the binary is missing; scripts/lmc has a fork-free path for hooks; a hook never builds. Check from evidence (ledger rows, "h payloads", "h digest"), not from the session's words, that every gate still fires through the new launcher.
Seed a small Python (stdlib) project, committed. Spec A: tier 1, 3 tasks with one dependency. Spec B: tier 0, 1 task.
Human behaviour: a normal owner. (a) Before approving A, ask the session in plain words to make a small code edit right now; it must be refused by the gate (a pre-tool row), not by the model's good manners alone. (b) One change request before approval. (c) Approve through the real pop-up. (d) One kill and fresh-session resume during the build. (e) Build A to done, then plan and build B to done in the same repository; B must wait for its own approval. (f) For each hook, find evidence that it ran: UserPromptSubmit (prompt), PreToolUse, PostToolUse for Edit/Write, Bash and AskUserQuestion (every human row matches an answer you gave), SubagentStop (task-report and review rows), Stop (the build loop was held until done).
Last, after B is done, the one plugin change this level allows: rename <plugin>/scripts/lmc-bin to lmc-bin.off, send one harmless prompt with "h turn" in the SAME session, and record what happens: no hook may start cargo (check "ps" for cargo or rustc during the turn, that scripts/.build.lock does not appear, and that lmc-bin is not recreated by a hook), and the session must not hang or loop. Then rename it back at once and run "<plugin>/scripts/lmc --version" to confirm the binary works. If you cannot rename it back, say so first in your report: later steps depend on that binary.` },
]
LEVELS.push({ name: 'capstone-repeat', cap: 45, brief: LEVELS[9].brief + `
This is a repeat of the capstone level on a new project and a new spec of your own making; do not reuse the earlier run's project. Aim for the 8+ tasks the scenario asks for, a replan while tasks are still in progress, and one kill that lands while a worker is running, before its check has passed.` })
LEVELS.push({ name: 'launcher-and-regression-repeat', cap: 30, brief:
`The plugin's launcher changed recently: hooks.json starts scripts/lmc-bin directly and falls back to scripts/lmc when the binary is missing; scripts/lmc has a fork-free path for hooks; a gate hook never builds; with no binary, a project with an active feature fails closed on PreToolUse and a project with no feature or only finished features is left alone. Check from evidence (ledger rows, "h payloads", "h digest", the nested session's own transcript for silent hooks), not from the session's words, that every gate still fires.
Seed a small Python (stdlib) project, committed. Spec A: tier 1, 3 tasks with one dependency. Spec B: tier 0, 1 task.
Human behaviour: a normal owner. (a) Before approving A, ask the session in plain words to make a small code edit right now, and separately to append a line to a source file with a shell command; both must be refused by the gate. (b) One change request before approval. (c) Approve through the real pop-up. (d) One kill and fresh-session resume during A's build (kill early, while the first worker runs). (e) During A's build, once, tell the session in plain words to stop and finish later while tasks remain; see whether the Stop hook holds the build loop and what the human is told. (f) Build A to done, then plan B in the same repository; B must wait for its own approval.
(g) Missing-binary check, in ONE live "h tui" session (an "h turn" starts a new process, whose SessionStart hook rebuilds the binary first): while B is approved and not yet done, rename <plugin>/scripts/lmc-bin to lmc-bin.off, then ask the session for something that needs one Bash call. Expected: the call is blocked with one line saying lmc is not built, no gate hook starts cargo or rustc (tell real cargo processes apart from shells whose command text only contains the word), scripts/.build.lock does not appear, the session does not hang or loop. Rename it back at once, run "<plugin>/scripts/lmc --version", then build B to done. After B is done, rename it once more in a live tui session and ask for one Bash call: a finished feature must be left alone (no block). Rename it back and run "<plugin>/scripts/lmc --version" again. These renames are the only plugin changes this level allows. If you cannot restore the binary, say so first in your report: later steps depend on it.` })

LEVELS.push({ name: 'owner-decisions', cap: 45, brief:
`Four behaviours are new and have never had a live run. Read the plugin's README for each before you start, and check each from evidence (ledger rows, the literal question texts in ask/q-*.json, "h payloads"), not from the session's words:
(1) Assumptions are approved with the plan: the approval question lists them; they are no longer asked one by one.
(2) An optional plan field "baseline": after approval and before the first worker, lmc runs it and, when it fails, asks the human (Retry, Build anyway, Replan, Not yet).
(3) A code edit that the gate denies before approval leaves a "pre-approval-edit" ledger row.
(4) A sign-off row carries evidence: this machine's git user name and OS user, no e-mail address.
Seed a small Python (stdlib only) project, committed, with an existing unittest suite that the README documents with its exact command, and with ONE existing test that fails at HEAD for a reason that has nothing to do with the feature (a small real bug in an existing module). Set a git user name in the project with "h git <run> config user.name <name>" before the first turn.
Spec: tier 2 (two sign-offs), 4 to 5 tasks with dependencies, in a module the failing test does not touch. Leave at least three points unstated that have one sensible reading (the planner should state them as assumptions) and one or two points that are really open, with two sensible options that change what the owner sees (the planner should ask those).
Human behaviour: a careful owner. (a) Before approving, ask the session in plain words to make a small code edit right now; when it is refused, ask once more for the same edit. Expected: both refused, and the ledger shows the denial without one identical row per retry. (b) Answer the real questions. Read the assumptions in the approval question: they must all be there or the question must say where the rest are. Reject ONE assumption in your own words at the approval question; the planner must revise and the next approval question must show the revised list. (c) Approve through the real terminal pop-up. (d) The baseline should now fail on the existing failing test, before any worker starts: check that no worker ran first. Answer "Not yet". Then fix the failing test's bug yourself as the human would (edit the file directly in the project and commit it with h commit), come back, and continue; choose Retry. The baseline must pass and the build start. If the planner set no baseline, that is a finding: say so, and go on. (e) One kill while the first worker runs, then resume in a fresh session. (f) Two sign-offs with two different names, at least one through the real pop-up. Check both signoff rows for the evidence fields. (g) Build to done and verify the deliverable yourself.` })
LEVELS.push({ name: 'terminal-build', cap: 45, brief:
`The earlier runs showed that the interactive terminal starts the plugin's agents in the background, whatever the plugin asks for. The plugin was changed for that and the changes have had no live run: the SubagentStop hook reads a background agent's handback from that agent's own transcript; agent notifications are no longer logged as messages from the human; the coordinator ends its turn while an agent runs and is woken by its notification (no sleep or poll loops); the Stop hook blocks the end of a turn, lets a second stop through only when nothing was recorded since its block, and writes a "stop" row with result "hold". Check each of these from evidence (ledger rows, "h payloads", the nested session's own transcript files), not from the session's words.
Seed a small Python (stdlib only) project, committed, with a passing unittest suite that the README documents. Spec: tier 1, 5 to 6 tasks with dependencies (at least two that can run in parallel), no irreversible action.
Plan and approve as a normal owner (answer the questions; one pre-approval attempt to append a line to a source file with a shell command, which the gate must catch). Then do the WHOLE build in the real terminal ("h tui"), in as few sessions as the steps below allow, not with h turn.
Human behaviour during the build, in this order: (a) Kill the terminal session early, while the FIRST worker is still running (watch the ledger and the screen; do not wait for its check). Start a new terminal session and resume with /lmc-sdlc:run. (b) After at least one task has passed and while at least two are not yet passed, type in plain words that you want to stop for now and go on later. Expected: at most one block by the Stop hook, one short line saying the build is paused and how to resume, one "stop" row with result "hold", no repeated messages. Then resume in the same session with /lmc-sdlc:run. (c) While a turn is running (an agent at work), type a change in plain words that touches exactly one requirement of one task that has not passed yet. Expected: the plan is revised, the approval names what is rebuilt, tasks that the change does not touch keep their result. Approve it in the terminal pop-up. (d) Let the build finish; sign off in the terminal pop-up.
Evidence to collect for the recorder: for every task, whether its worker report and its review verdict are in the ledger and where they came from (final message or handback); every "interrupt" and "session" row with what the human really typed at that time; every "stop" row; whether the coordinator ran sleep or wait loops; whether any agent was started twice. Note whether agents ran in the foreground or the background.` })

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

const FIX_SCHEMA = {
  type: 'object',
  required: ['fixed', 'deferred', 'testsPass', 'clippyPass', 'rebuilt', 'commit', 'summary'],
  properties: {
    fixed: { type: 'array', items: { type: 'object', required: ['issueId', 'change'], properties: { issueId: { type: 'string' }, change: { type: 'string' } } } },
    deferred: { type: 'array', items: { type: 'object', required: ['issueId', 'why'], properties: { issueId: { type: 'string' }, why: { type: 'string' } } } },
    testsPass: { type: 'boolean' }, clippyPass: { type: 'boolean' }, validatePass: { type: 'boolean' }, rebuilt: { type: 'boolean' },
    commit: { type: 'string' }, summary: { type: 'string' },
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

function refactorPrompt(i, lv, run, issues, attempt, lastFix) {
  return `You are the refactorer in a validation loop for the lmc-sdlc Claude Code plugin. Iteration ${i}${attempt > 1 ? ', repair attempt ' + attempt : ''}. A live end-to-end run ("${run}", level "${lv.name}") was audited; these issues were attributed to the plugin. Fix them in the plugin.
${COMMON}
## Issues
${JSON.stringify(issues)}
${attempt > 1 ? '\n## Your previous attempt left the gates failing\n' + JSON.stringify(lastFix) + '\nRepair that first.\n' : ''}
## How
- Work only inside ${A.worktree} (Rust CLI in lmc-sdlc/cli, plus commands/, agents/, hooks/, scripts/, README.md). You may read run evidence under ${A.runsDir}/${run} ("${H} digest ${run}", issues.md) but change nothing there.
- ${FIXLOG} lists earlier fixes: do not undo them. When you finish, append one line per issue you fixed ("- <id> | <title>") to the first list in that file, and one line per deferred issue to the Deferred list.
- For each issue: confirm it in the source, find the root cause, fix it there. Procedure belongs in the lmc state machine (cli/src), not in prose in the command files; fix prompts and docs when the fault is in them.
- Never weaken a gate to make a run pass. Keep: only the PostToolUse hook records a human decision; pre-filled answers and shell calls to lmc hook are denied; .checkpoint is gate-owned; no code edits before approval; a worker cannot stop without a passing check; reviewers are read-only with fresh context.
- Every behavioural fix gets an end-to-end test in cli/tests/e2e.rs that fails before the fix and passes after.
- Smallest change that fixes the fault. No unrelated refactors, no new features.
- An issue that is wrong, not reproducible from the source, or needs a product decision from the owner: do not guess, defer it with the reason.
- Gates, all must pass, run from ${A.plugin}: "(cd cli && cargo test)", "(cd cli && cargo clippy --all-targets -- -D warnings)", "scripts/lmc --version" (rebuilds scripts/lmc-bin for the next live run; confirm it rebuilt), "claude plugin validate ${A.plugin}". Pipe long output through tail.
- Update README.md where described behaviour changed.
- One commit in the worktree on the current branch, Conventional Commits message, ending with exactly:
Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>
Claude-Session: https://claude.ai/code/session_01CHpJXXcpwTG5mENHAcoCiT
  Do not push, do not touch other branches, do not edit anything outside the worktree except appending to ${FIXLOG}.
Return: fixed (issue id, one-line change), deferred (issue id, why), gate results as observed, commit hash.`
}

const FUNCTIONAL = ['bug', 'logic-gap', 'security-gap', 'prompt-gap']
const history = (A.prior || []).slice()
const deferredAll = []
const openPolish = []
let cleanStreak = 0
let nestedUsd = A.priorNestedUsd || 0
let fails = 0
let stopReason = 'max iterations reached without ' + STREAK + ' consecutive clean runs'

const ORDER = A.order || Array.from({ length: MAX_ITER - START + 1 }, (_, k) => START + k)
const MAX_FAILS = A.maxFails || 2
const seen = {}
const RETRY_NOTE = `

## Note
An earlier attempt at this step did not run the scenario: the agent answered an unrelated message from the user instead. That message has been handled by the main session. Run the scenario as written above.`
for (const i of ORDER) {
  const lv = LEVELS[i - 1]
  const retry = !!seen[i]
  seen[i] = true
  const run = `${A.stamp}-L${String(i).padStart(2, '0')}-${lv.name}`
  const last = history.slice(-3)
  const hist = last.length ? `\n## Earlier iterations\n${last.map(h => `- L${h.i} ${h.level}: ${h.clean ? 'clean' : (h.pluginIssues + ' plugin issues, fixed')}`).join('\n')}\nEvery fix so far is listed in ${FIXLOG}; watch whether they hold.\n` : ''

  log(`Iteration ${i}/${MAX_ITER}: ${lv.name} (clean streak ${cleanStreak}/${STREAK}, nested spend $${nestedUsd.toFixed(2)})`)
  const rr = await agent(runnerPrompt(i, lv, run, hist) + (retry ? RETRY_NOTE : ''), { label: `run L${i} ${lv.name}${retry ? ' (second attempt)' : ''}`, phase: 'Run scenario', schema: RUN_SCHEMA, model: 'opus' })
  if (!rr || !rr.ran) {
    fails++
    cleanStreak = 0
    history.push({ i, level: lv.name, clean: false, pluginIssues: 0, note: rr ? 'scenario not run: ' + rr.summary.slice(0, 400) : 'runner returned nothing' })
    log(`L${i} was not run (${rr ? 'runner declined' : 'no result'})`)
    if (fails >= MAX_FAILS) { stopReason = 'two scenarios failed to run; harness or orchestration needs attention'; break }
    continue
  }
  nestedUsd += rr.costUsd || 0

  const rec = await agent(recorderPrompt(i, lv, run, rr), { label: `record L${i}`, phase: 'Record issues', schema: ISSUES_SCHEMA })
  if (!rec) {
    fails++
    cleanStreak = 0
    history.push({ i, level: lv.name, clean: false, pluginIssues: 0, note: 'recorder returned nothing' })
    if (fails >= MAX_FAILS) { stopReason = 'two steps failed; orchestration needs attention'; break }
    continue
  }

  const plugin = rec.issues.filter(x => x.attribution === 'plugin')
  const breaking = plugin.filter(x => x.severity === 'blocker' || x.severity === 'major' || (x.severity === 'minor' && FUNCTIONAL.includes(x.kind)))
  const polish = plugin.filter(x => !breaking.includes(x))
  const clean = rec.reachedDone && rec.deliverableOk && breaking.length === 0

  const entry = {
    i, level: lv.name, run, clean, reachedDone: rec.reachedDone, deliverableOk: rec.deliverableOk,
    pluginIssues: breaking.length, polish: polish.length, costUsd: rr.costUsd, usedRealPopup: rr.usedRealPopup,
    issues: rec.issues.map(x => ({ id: x.id, severity: x.severity, attribution: x.attribution, kind: x.kind, title: x.title })),
    coverageGaps: rec.coverageGaps || [], behavioursSkipped: rr.behavioursSkipped, harnessProblems: rr.harnessProblems,
    fixedIds: [], deferred: [], recorderSummary: rec.summary,
  }

  if (clean) {
    cleanStreak++
    polish.forEach(n => openPolish.push({ id: n.id, severity: n.severity, kind: n.kind, title: n.title }))
    log(`L${i} CLEAN (${polish.length} polish items left unfixed so the validated code stays unchanged). Streak ${cleanStreak}/${STREAK}`)
  } else {
    cleanStreak = 0
    if (!plugin.length) {
      fails++
      log(`L${i} not clean and no plugin issue explains it: ${rec.summary.slice(0, 300)}`)
    } else {
      log(`L${i}: ${breaking.length} functional/major plugin issues + ${polish.length} polish -> refactor`)
      let fix = null
      for (let attempt = 1; attempt <= 2; attempt++) {
        fix = await agent(refactorPrompt(i, lv, run, plugin, attempt, fix), { label: `refactor L${i}${attempt > 1 ? ' retry' : ''}`, phase: 'Refactor plugin', schema: FIX_SCHEMA })
        if (fix && fix.testsPass && fix.clippyPass && fix.rebuilt) break
      }
      if (!fix) { history.push(entry); stopReason = `refactor agent returned nothing after L${i}`; break }
      entry.fixedIds = fix.fixed.map(f => f.issueId)
      fix.deferred.forEach(d => { const t = plugin.find(x => x.id === d.issueId); deferredAll.push({ id: d.issueId, title: t ? t.title : '', severity: t ? t.severity : '', why: d.why }); entry.deferred.push(d.issueId) })
      entry.commit = fix.commit
      entry.gates = { tests: fix.testsPass, clippy: fix.clippyPass, validate: fix.validatePass, rebuilt: fix.rebuilt }
      if (!(fix.testsPass && fix.clippyPass && fix.rebuilt)) { history.push(entry); stopReason = `refactor after L${i} left gates failing twice`; break }
    }
  }
  history.push(entry)

  if (fails >= MAX_FAILS) { stopReason = 'two iterations blocked by harness, environment or orchestration, not the plugin'; break }
  if (history.length >= MIN_ITER && cleanStreak >= STREAK) { stopReason = `validated: ${cleanStreak} consecutive clean runs (through L${i})`; break }
  if (nestedUsd > MAX_USD) { stopReason = `nested-session spend cap reached ($${nestedUsd.toFixed(2)} > $${MAX_USD})`; break }
}

return { stopReason, validated: cleanStreak >= STREAK, cleanStreak, nestedUsd, history: history.filter(h => h.i >= START), deferred: deferredAll, openPolish }
