//! The CHECKPOINT state machine. `lmc next` decides the coordinator's next action mechanically;
//! the stage commands only execute what it returns.
//!
//! Phases: planning → questions → ready → (human approve) → building → verifying → final_review
//! → signoff → done.

use crate::ctx::*;
use crate::decide;
use crate::diagram;
use crate::plan::{self, Plan, Question};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

pub const PRE_APPROVAL: [&str; 3] = ["planning", "questions", "ready"];
pub const CLI: &str = ".checkpoint/lmc";
const SLUG_MAX: usize = 24;
/// The longest slug of a feature that the human or a spec session named.
const SLUG_GIVEN: usize = 48;
/// Spec file names that say nothing about the feature; the slug then comes from the spec's heading.
const GENERIC_STEMS: [&str; 9] = [
    "spec",
    "specification",
    "feature",
    "readme",
    "index",
    "plan",
    "design",
    "requirements",
    "prd",
];
/// AskUserQuestion takes at most this many questions in one call.
pub(crate) const ASK_MAX: usize = 4;
/// The longest final message of a planner or a worker, in characters. The coordinator keeps every
/// reply in its context, and the ledger already holds the result.
pub const PLANNER_REPLY_MAX: usize = 300;
pub const WORKER_REPLY_MAX: usize = 600;
/// What a worker is told to aim for: three long sentences pass 600 characters, so the prompt
/// names a count well under the limit.
const WORKER_REPLY_AIM: usize = 400;
/// A reviewer's reply names what passed by id and spells out only what failed and what it found.
pub const REVIEWER_REPLY_MAX: usize = 2000;
/// A task check this short is shown whole in the approval question; a longer one is in plan.md.
const BRIEF_CHECK_MAX: usize = 60;

/// What the human types to go on with the feature.
pub fn command(st: &State) -> &'static str {
    if is_pre(st) {
        "/lmc-sdlc:plan"
    } else {
        "/lmc-sdlc:run"
    }
}

pub fn is_pre(st: &State) -> bool {
    PRE_APPROVAL.contains(&st.phase.as_str())
}

// ------------------------------------------------------------------ plan file access

pub fn plan_path(ctx: &Ctx, st: &State) -> PathBuf {
    ctx.work(st).join("plan.json")
}

/// The plan if it exists and parses; `Err(errors)` for a missing or malformed plan.
fn read_plan(ctx: &Ctx, st: &State) -> Result<(Plan, String), Vec<String>> {
    let p = plan_path(ctx, st);
    let text = fs::read_to_string(&p).map_err(|_| vec![format!("{} is missing", ctx.rel(&p))])?;
    let plan = plan::parse(&text).map_err(|e| vec![e])?;
    Ok((plan, text))
}

/// The plan being built: once a kill is decided, its removal tasks (KL-14).
pub fn load_plan(ctx: &Ctx, st: &State) -> Res<Plan> {
    let removing = st.watch.as_ref().is_some_and(|w| w.removing);
    read_plan(ctx, st)
        .map(|(p, _)| if removing { p.removal() } else { p })
        .map(|p| p.without(&st.ejected).handed(&st.handed))
        .or_else(|e| fail(e.join("; ")))
}

fn tampered(ctx: &Ctx, st: &State) -> Option<String> {
    let a = st.approved.as_ref()?;
    let w = ctx.work(st);
    let mut bad = vec![];
    if sha_file(&w.join("plan.json")).as_deref() != Some(a.plan.as_str()) {
        bad.push("plan.json");
    }
    if sha_file(&w.join("spec.md")).as_deref() != Some(a.spec.as_str()) {
        bad.push("spec.md");
    }
    if bad.is_empty() {
        return None;
    }
    // The question names what changed in the plan, so the human need not hunt for it.
    let mut fields = vec![];
    if bad.contains(&"plan.json") {
        let now = fs::read_to_string(w.join("plan.json")).ok();
        let parse = |t: &str| serde_json::from_str::<Value>(t).ok();
        match (
            a.plan_text.as_deref().and_then(parse),
            now.as_deref().and_then(parse),
        ) {
            (Some(was), Some(is)) => json_diff(&was, &is, String::new(), &mut fields),
            (_, None) => fields.push("plan.json is missing or not JSON".to_string()),
            _ => {}
        }
    }
    let mut r = format!("approved {} changed after approval", bad.join(" and "));
    if !fields.is_empty() {
        const MAX: usize = 5;
        let more = fields.len().saturating_sub(MAX);
        fields.truncate(MAX);
        r += &format!(" (changed: {}", fields.join(", "));
        if more > 0 {
            r += &format!(" and {more} more");
        }
        r.push(')');
    }
    Some(r)
}

/// The paths at which two JSON values differ. A list of objects with an `id` pairs them by id.
fn json_diff(was: &Value, is: &Value, at: String, out: &mut Vec<String>) {
    let join = |k: &str| {
        if at.is_empty() {
            k.to_string()
        } else {
            format!("{at}.{k}")
        }
    };
    match (was, is) {
        (Value::Object(a), Value::Object(b)) => {
            let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
            for k in keys {
                let n = Value::Null;
                json_diff(a.get(k).unwrap_or(&n), b.get(k).unwrap_or(&n), join(k), out);
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            let id = |v: &Value| v["id"].as_str().map(str::to_string);
            if a.iter().chain(b).all(|v| id(v).is_some()) {
                let mut ids: Vec<String> = a.iter().filter_map(id).collect();
                ids.extend(
                    b.iter()
                        .filter_map(id)
                        .filter(|i| !a.iter().any(|v| id(v).as_ref() == Some(i))),
                );
                for i in ids {
                    let find =
                        |l: &Vec<Value>| l.iter().find(|v| id(v).as_deref() == Some(&i)).cloned();
                    match (find(a), find(b)) {
                        (Some(x), Some(y)) => json_diff(&x, &y, format!("{at} {i}"), out),
                        (Some(_), None) => out.push(format!("{at} {i} removed")),
                        (None, _) => out.push(format!("{at} {i} added")),
                    }
                }
            } else if a != b {
                out.push(at);
            }
        }
        _ if was != is => out.push(at),
        _ => {}
    }
}

/// Put back the approved plan.json and spec.md, as the human chose.
fn restore_approved(ctx: &Ctx, st: &mut State) {
    let Some(a) = st.approved.clone() else { return };
    let w = ctx.work(st);
    let mut put = vec![];
    for (file, text) in [("plan.json", &a.plan_text), ("spec.md", &a.spec_text)] {
        if let Some(t) = text {
            if fs::write(w.join(file), t).is_ok() {
                put.push(file);
            }
        }
    }
    let back = tampered(ctx, st).is_none();
    if back {
        st.alarm = None;
    }
    ctx.record(
        &st.slug,
        "restore",
        if back { "pass" } else { "fail" },
        &format!("the human restored the approved {}", put.join(" and ")),
        json!({"files": put}),
    );
}

fn guard_tamper(ctx: &Ctx, st: &State) -> Res<()> {
    match tampered(ctx, st) {
        Some(r) => fail(format!(
            "{r}; the human runs `lmc replan` or restores the file"
        )),
        None => Ok(()),
    }
}

// ------------------------------------------------------------------ actions

/// An agent runs in the foreground: the loop goes on only when its result is back. An agent in
/// the background is still at work when `lmc next` runs again, which would start it a second time.
pub(crate) fn agent(agent: &str, description: &str, prompt: String) -> Value {
    json!({"kind": "agent", "agent": format!("lmc-sdlc:{agent}"), "description": description, "prompt": prompt,
           "run_in_background": false})
}

fn run(command: String, timeout_ms: u64) -> Value {
    json!({"kind": "run", "command": command, "timeout_ms": timeout_ms})
}

pub(crate) fn wait_human(message: String, commands: Vec<String>) -> Value {
    json!({"kind": "wait_human", "message": message, "commands": commands})
}

/// The plan stage is over: the plan is approved, and /lmc-sdlc:run builds it.
fn handoff(st: &State) -> Value {
    let started = st.phase != "building" || st.tasks.values().any(|t| t.status != "pending");
    let what = if started {
        "continue the build where it stopped, or say what to change in the plan"
    } else {
        "build it until done"
    };
    // The feature's one name, and no internal phase name: the human reads this.
    json!({"kind": "handoff", "command": "/lmc-sdlc:run",
           "message": format!("The plan for {} is approved. Run /lmc-sdlc:run to {what}.", st.title)})
}

/// `1 task`, `2 tasks`.
pub(crate) fn n(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// An lmc command for the session to run. It names the feature when several are active.
pub fn cli(st: &State, rest: &str) -> String {
    if st.named {
        format!("{CLI} {rest} --feature {}", st.slug)
    } else {
        format!("{CLI} {rest}")
    }
}

/// The `lmc next` call the coordinator makes after the actions, in the stage it is driving.
pub fn next_cmd(st: &State) -> String {
    match &st.stage {
        Some(s) => cli(st, &format!("next --stage {s}")),
        None => cli(st, "next"),
    }
}

/// `plan::triage`, and what the ladder asks of a plan: the guards in its final checks, and the
/// kind the feature began as.
fn triage(ctx: &Ctx, st: &State, plan: &Plan) -> (Vec<String>, Vec<Question>, Vec<Question>) {
    let (mut errors, mut open, pending) = plan::triage(plan, &st.answers);
    errors.extend(crate::ladder::guard_errors(ctx, &plan.checks));
    errors.extend(crate::repos::errors(ctx, plan));
    if plan.is_batch() {
        let spec = fs::read_to_string(ctx.work(st).join("spec.md")).unwrap_or_default();
        let max = crate::ladder::Ladder::load(ctx).limit("batch.max") as usize;
        errors.extend(crate::batch::errors(plan, &spec, max));
    }
    if plan.is_experiment() {
        let max = crate::ladder::Ladder::load(ctx).limit("variants.max") as usize;
        errors.extend(crate::experiment::errors(plan, max));
    }
    crate::experiment::testable(ctx, st, plan, &mut errors, &mut open);
    // The rung allowed the kind `lmc init` was given, and no other (SG-13).
    let (planned, begun) = (plan.kind.as_deref(), st.kind.as_deref());
    if planned.unwrap_or("feature") != begun.unwrap_or("feature") {
        errors.push(format!(
            "kind is `{}`, and this feature began as `{}`: `lmc init --kind` sets the kind",
            planned.unwrap_or("feature"),
            begun.unwrap_or("feature")
        ));
    }
    // The keep rule is decided after the day of approval (KL-5).
    let decide_by = plan.keep.as_ref().filter(|_| is_pre(st));
    if let Some(k) = decide_by.filter(|k| k.due().is_some_and(|d| d <= epoch())) {
        errors.push(format!(
            "keep: `decide_by` {} is not after today",
            k.decide_by
        ));
    }
    (errors, open, pending)
}

pub(crate) fn verdict(st: &State, actions: Vec<Value>) -> Value {
    let terminal = actions
        .iter()
        .any(|a| a["kind"] == "wait_human" || a["kind"] == "done" || a["kind"] == "handoff");
    let mut v = json!({"ok": true, "phase": st.phase, "actions": actions});
    if !terminal {
        v["after"] = json!(format!("run `{}`", next_cmd(st)));
    }
    v
}

/// The ids of the answers the plan does not reflect yet.
fn unapplied(st: &State) -> Vec<&str> {
    let ids = st.answers.keys().filter(|k| !st.applied.contains(*k));
    ids.map(String::as_str).collect()
}

/// The answers the planner still has to apply. An answer the plan already reflects (`st.applied`)
/// is not sent again: every byte of a prompt enters the coordinator's context twice. A plan
/// written from nothing (`all`) gets every answer.
fn answers_block(st: &State, all: bool) -> String {
    let lines: Vec<String> = st
        .answers
        .iter()
        .filter(|(k, _)| all || !st.applied.contains(*k))
        .map(|(k, a)| format!("- {k}: {} → {}", a.question, a.text))
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let earlier = if all || st.applied.is_empty() {
        ""
    } else {
        "Earlier answers are already in the plan; keep what they decided.\n"
    };
    format!(
        "\nThe human's answers (apply every one):\n{}\n{earlier}",
        lines.join("\n")
    )
}

fn planner_action(
    ctx: &Ctx,
    st: &State,
    mode: &str,
    errors: &[String],
    pending: &[Question],
) -> Value {
    let slug = &st.slug;
    // The original is named so the planner knows the copy is the same document, not a second one.
    let origin = ctx.rel(std::path::Path::new(&st.spec));
    let mut p = format!(
        "Feature `{slug}`. Spec: {WORK}/{slug}/spec.md (lmc's copy of {origin}; read the copy only, once). \
         Plan file: {WORK}/{slug}/plan.json.\n{}\n",
        match mode {
            "write" => "Write plan.json from the spec and the code it touches.",
            "fix" if unapplied(st).is_empty() => "plan.json fails validation. Fix every error below and change nothing else.",
            "fix" => "plan.json fails validation. Fix every error below. Of the answers below, apply what the plan does not reflect yet. Change nothing else.",
            _ if !errors.is_empty() => "Revise plan.json with Edit: apply every answer below, remove the questions and assumptions they settle, and fix every error below.",
            _ => "Revise plan.json with Edit: apply every answer below, then remove the questions and assumptions they settle.",
        }
    );
    if !errors.is_empty() {
        p += &format!(
            "\nErrors:\n{}\n",
            errors
                .iter()
                .map(|e| format!("- {e}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    if !pending.is_empty() {
        // Ids only: the answers block below carries each question and its answer once.
        p += &format!(
            "\nAnswered, but still in the plan: {}. Apply each answer, then remove the question or assumption.\n",
            pending
                .iter()
                .map(|q| q.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if let Some(k) = crate::knowledge::concepts_for(ctx, &[]) {
        p += &format!(
            "\nKnowledge base: {} indexes the project's modules, its most connected symbols and its earlier \
             features. Read it before you search the code, and follow a link only where the spec touches that part.\n",
            k["index"].as_str().unwrap_or_default()
        );
    }
    if let Some(list) = crate::impossible::list(ctx) {
        p += &format!(
            "\n{list} lists the tasks no run finished. Read the open entries that touch the spec's files, and \
             give such a task a check and notes that answer the recorded cause.\n"
        );
    }
    p += &crate::access::planner(st);
    if crate::auto::on() {
        p += crate::auto::PLANNER;
    }
    if st.kind.as_deref() == Some("batch") {
        p += crate::batch::PLANNER;
    }
    if st.grilled {
        p += crate::spec::PLANNER;
    }
    p += crate::experiment::planner(ctx, st);
    p += &crate::worktree::note(st, "planner");
    p += &answers_block(st, mode == "write");
    // The task count only: lmc counts the open points itself (it adds a question per undecided
    // irreversible action; an assumption is not a question, the approval covers it).
    p += "\nYour final message is one line, `<n> tasks`, and nothing else.";
    agent("planner", &format!("{mode} plan for {slug}"), p)
}

fn drawio_actions(st: &State, problems: &[String]) -> Vec<Value> {
    let slug = &st.slug;
    let mut args = format!(
        "Flowchart, .drawio only. Write {WORK}/{slug}/plan.drawio from {WORK}/{slug}/plan.json, the single source of truth. \
         Top: a phase strip Spec→Plan → Questions → Approve → Build → Verify → Review → Sign-off → Done with the current \
         phase ({}) highlighted. Below: one node per task labelled '<id> <title>' with its R ids and check command; one edge \
         per depends_on entry, from the dependency to the task; tasks in columns by dependency depth. Right: a note listing \
         each open question by id. Invent nothing that plan.json does not contain. Do not open or export the file.",
        st.phase
    );
    if !problems.is_empty() {
        args += &format!(
            " The previous drawing failed these checks: {}.",
            problems.join("; ")
        );
    }
    vec![
        json!({"kind": "skill", "skill": "drawio", "args": args, "fallback": cli(st, "diagram")}),
        run(cli(st, "diagram --check"), 60_000),
    ]
}

fn open_action(ctx: &Ctx, st: &State) -> Value {
    let path = ctx.rel(&ctx.work(st).join("plan.drawio"));
    json!({"kind": "open", "path": path, "command": format!("open -a draw.io {path} || open {path}"),
           "message": format!("Plan diagram: {path}")})
}

/// The plan's open questions, at most `ASK_MAX` at a time. The action carries no `record`: the
/// PostToolUse hook records each answer (`record_plan_answers`), so no model types one.
fn ask_action(st: &State, open: &[Question]) -> Value {
    let shown = asked(st, open);
    let qs: Vec<Value> = open
        .iter()
        .zip(&shown)
        .map(|(q, text)| {
            let options: Vec<Value> = q
                .options
                .iter()
                .map(|o| json!({"label": o.label, "description": o.description}))
                .collect();
            json!({"header": q.header, "question": text, "multiSelect": false, "options": options})
        })
        .collect();
    let (first, total, after) = ask_count(st, open);
    let last = (first + qs.len()).saturating_sub(1);
    let range = if first == last {
        format!("Question {first} of {total}{after}")
    } else {
        format!("Questions {first} to {last} of {total}{after}")
    };
    json!({
        "kind": "ask",
        "intro": format!("{range}: open points of the plan that need your answer before it can be approved."),
        "remaining": open.len(),
        "questions": qs,
    })
}

/// Where the next pop-up is in the count of open points: the number of its first question, the
/// total, and what the count comes after.
///
/// The count runs within the current round: a change the human asked for starts a new one, so
/// the questions it raises are "1 to 4 of 4", not "8 to 11 of 11". So does a planner revision
/// for the answers: the points it raises are "1 of 1 after your answers", not "9 of 9" after
/// "5 to 8 of 8".
fn ask_count(st: &State, open: &[Question]) -> (usize, usize, &'static str) {
    let answered = answered_questions(st).saturating_sub(st.round_base);
    let after = match st.round_after.as_deref() {
        Some("answers") => " after your answers",
        Some(_) => " after your change",
        None if !changes(st).is_empty() => " after your change",
        None => "",
    };
    (answered + 1, answered + open.len(), after)
}

/// The questions of the next pop-up, at most `ASK_MAX`, as the human reads them: each says where
/// it is in the count ("Question 2 of 5: ..."). The count is in the question, not only in
/// `intro`: a pop-up shows the question, and the line before it only when the coordinator prints
/// it. An answer is matched by this text (`record_plan_answers`).
fn asked(st: &State, open: &[Question]) -> Vec<String> {
    let (first, total, after) = ask_count(st, open);
    open.iter()
        .take(ASK_MAX)
        .enumerate()
        .map(|(i, q)| format!("Question {} of {total}{after}: {}", first + i, q.text))
        .collect()
}

/// How many plan questions the human has answered. Changes they asked for (`C<n>`) are answers
/// too, but not answers to a question. Nor is an assumption confirmed one by one in a state
/// written before the approval covered the assumptions.
fn answered_questions(st: &State) -> usize {
    st.answers
        .iter()
        .filter(|(k, a)| !k.starts_with('C') && !a.question.starts_with(OLD_ASSUMPTION))
        .count()
}

/// How an assumption question began when each assumption was asked on its own.
const OLD_ASSUMPTION: &str = "The planner assumed: ";

/// The numbers in the id of a change: `C<n>`, or `C<n>.<item>` for one item of a numbered list.
fn change_no(id: &str) -> Option<(usize, usize)> {
    let id = id.strip_prefix('C')?;
    let (n, item) = id.split_once('.').unwrap_or((id, "0"));
    Some((n.parse().ok()?, item.parse().ok()?))
}

/// The items of a change that the human wrote as a numbered list, from 1 and in order. A number
/// begins an item at the start of a line or after the end of a sentence: elsewhere it is a value. What
/// stands before the list goes with each of them. A text without such a list is one item.
fn change_items(text: &str) -> Vec<String> {
    static MARK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(\d{1,2})([.)])\s+").expect("a valid pattern"));
    let mut marks: Vec<(usize, usize)> = vec![];
    for m in MARK.captures_iter(text) {
        let Some(mark) = m.get(0).filter(|_| m[1].parse() == Ok(marks.len() + 1)) else {
            continue;
        };
        let lead = &text[..mark.start()];
        let before = lead.trim_end();
        let begins = before.is_empty() || lead[before.len()..].contains('\n');
        // `1) a 2) b`: a text that is a list from its start needs no sentence ends.
        let listed = marks.first().is_some_and(|first| first.0 == 0) && &m[2] == ")";
        let after = if marks.is_empty() { ".!?:" } else { ".!?;" };
        let parted =
            before.len() < lead.len() && (listed || before.ends_with(|c| after.contains(c)));
        if begins || parted {
            marks.push((mark.start(), mark.end()));
        }
    }
    if marks.len() < 2 {
        return vec![text.to_string()];
    }
    let lead = text[..marks[0].0].trim();
    let ends = marks.iter().skip(1).map(|m| m.0).chain([text.len()]);
    marks
        .iter()
        .zip(ends)
        .map(|((_, from), to)| {
            format!("{lead} {}", text[*from..to].trim())
                .trim()
                .to_string()
        })
        .collect()
}

/// True when a requirement or an assumption of the plan names the change `id`.
fn names_change(plan: &Plan, id: &str) -> bool {
    let word = id_pattern(id);
    let cites = |r: &plan::Req| word.is_match(&r.spec) || word.is_match(&r.text);
    plan.requirements.iter().any(cites) || plan.assumptions.iter().any(|a| word.is_match(a))
}

/// How the plan names a change: `Change request C1`, or several ids after those words. The id alone may
/// be a label of the spec.
fn id_pattern(id: &str) -> Regex {
    let others = r"(?:C[\d.]+(?:\s*,\s*|\s+and\s+|\s+))*";
    let id = regex::escape(id);
    Regex::new(&format!(
        r"(?i)\bchanges?(?:\s+requests?)?:?\s+{others}{id}\b"
    ))
    .expect("an id is a valid pattern")
}

/// The changes the human asked for before approval, oldest first: (`C<n>`, their words).
fn changes(st: &State) -> Vec<(&str, &str)> {
    let mut out: Vec<((usize, usize), &str, &str)> = st
        .answers
        .iter()
        .filter_map(|(k, a)| Some((change_no(k)?, k.as_str(), a.text.as_str())))
        .collect();
    out.sort();
    out.into_iter().map(|(_, k, t)| (k, t)).collect()
}

/// What a task asks for, as one hash: the requirements it cites, each with its text, and the
/// task's files, order, check, notes and who does it. The title is a label and not part of it.
fn task_print(plan: &Plan, t: &plan::Task) -> String {
    let sorted = |v: &[String]| {
        let mut v = v.to_vec();
        v.sort();
        v
    };
    // A rule that limits the whole change is no part of it: no task cites it, the final checks
    // and the FINAL review test it, and a new one does not send every passed task back.
    let texts: Vec<(&str, &str)> = plan
        .requirements
        .iter()
        .filter(|r| t.req.contains(&r.id))
        .map(|r| (r.id.as_str(), r.text.as_str()))
        .collect();
    let mut asks = json!({"req": sorted(&t.req), "files": sorted(&t.files), "depends_on": sorted(&t.depends_on),
                "check": t.check, "notes": t.notes, "by": t.by, "texts": texts});
    // Named only when set: the hash of a task in a state of 0.7 stays what it was.
    for (key, value) in [("repo", &t.repo), ("effects", &t.effects)] {
        if value.is_some() {
            asks[key] = json!(value);
        }
    }
    sha_str(&asks.to_string())
}

fn baseline_of(plan: &Plan) -> Baseline {
    Baseline {
        reqs: plan
            .requirements
            .iter()
            .map(|r| (r.id.clone(), r.text.clone()))
            .collect(),
        tasks: plan
            .tasks
            .iter()
            .map(|t| (t.id.clone(), task_print(plan, t)))
            .collect(),
    }
}

/// The passed tasks a new approval keeps: the plan asks of each exactly what the approved plan
/// asked, and every task it builds on is kept too. A later task that edits the same files does
/// not undo a pass, as in any build: `lmc verify` runs every task check again, and the FINAL
/// review reads the whole change.
fn kept_tasks(st: &State, plan: &Plan) -> BTreeSet<String> {
    let mut kept = BTreeSet::new();
    let Some(base) = &st.baseline else {
        return kept;
    };
    loop {
        let before = kept.len();
        for t in &plan.tasks {
            if !kept.contains(&t.id)
                && st.tasks.get(&t.id).is_some_and(|s| s.status == "passed")
                && base.tasks.get(&t.id) == Some(&task_print(plan, t))
                && t.depends_on.iter().all(|d| kept.contains(d))
            {
                kept.insert(t.id.clone());
            }
        }
        if kept.len() == before {
            return kept;
        }
    }
}

/// Ids in the order a human counts them: `R2` before `R10`.
fn by_number(mut ids: Vec<&str>) -> Vec<&str> {
    ids.sort_by_key(|id| {
        let digits = id.trim_start_matches(|c: char| !c.is_ascii_digit());
        (digits.parse::<u64>().unwrap_or(u64::MAX), id.to_string())
    });
    ids
}

/// What the plan changes against the one the human approved before they replanned: the
/// requirements and tasks that went, came or changed, and what happens to the passed tasks. Empty
/// before the first approval.
fn replan_note(ctx: &Ctx, st: &State, plan: &Plan) -> String {
    const REMOVED: usize = 3;
    let Some(base) = &st.baseline else {
        return String::new();
    };
    let new = baseline_of(plan);
    /// The keys that went, came and changed their value.
    type Ids<'a> = Vec<&'a str>;
    fn diff<'a>(
        old: &'a BTreeMap<String, String>,
        now: &'a BTreeMap<String, String>,
    ) -> (Ids<'a>, Ids<'a>, Ids<'a>) {
        let ids = |m: &'a BTreeMap<String, String>, keep: &dyn Fn(&String, &String) -> bool| {
            by_number(
                m.iter()
                    .filter(|(k, v)| keep(k, v))
                    .map(|(k, _)| k.as_str())
                    .collect(),
            )
        };
        (
            ids(old, &|k, _| !now.contains_key(k)),
            ids(now, &|k, _| !old.contains_key(k)),
            ids(now, &|k, v| old.get(k).is_some_and(|o| o != v)),
        )
    }
    let (r_gone, r_new, r_changed) = diff(&base.reqs, &new.reqs);
    let (t_gone, t_new, t_changed) = diff(&base.tasks, &new.tasks);
    let mut parts = vec![];
    if !r_gone.is_empty() {
        // A removed requirement is in no plan file any more: its words are said here.
        let mut said: Vec<String> = r_gone
            .iter()
            .take(REMOVED)
            .map(|id| format!("{id} ('{}')", plain(&base.reqs[*id], 70)))
            .collect();
        if r_gone.len() > REMOVED {
            said.push(format!("{} more", r_gone.len() - REMOVED));
        }
        parts.push(format!("removed {}", said.join(", ")));
    }
    for (what, ids) in [
        ("added", &r_new),
        ("changed", &r_changed),
        ("removed task", &t_gone),
        ("new task", &t_new),
        ("changed task", &t_changed),
    ] {
        if !ids.is_empty() {
            let s = if what.ends_with("task") && ids.len() > 1 {
                "s"
            } else {
                ""
            };
            parts.push(format!("{what}{s} {}", id_list(ids)));
        }
    }
    let mut s = if parts.is_empty() {
        " The plan is as you approved it before.".to_string()
    } else {
        format!(
            " Against the plan you approved before: {}.",
            parts.join("; ")
        )
    };
    let kept = kept_tasks(st, plan);
    let passed: Vec<&str> = st
        .tasks
        .iter()
        .filter(|(_, t)| t.status == "passed")
        .map(|(id, _)| id.as_str())
        .collect();
    let stay = by_number(
        passed
            .iter()
            .copied()
            .filter(|id| kept.contains(*id))
            .collect(),
    );
    let again = by_number(
        passed
            .iter()
            .copied()
            .filter(|id| !kept.contains(*id) && new.tasks.contains_key(*id))
            .collect(),
    );
    if !stay.is_empty() {
        let verb = if stay.len() == 1 { "stays" } else { "stay" };
        s += &format!(" {} {verb} passed.", id_list(&stay));
    }
    if !again.is_empty() {
        // Every task the new plan builds again is named: the human weighs each lost pass.
        let verb = if again.len() == 1 { "is" } else { "are" };
        s += &format!(" {} passed before and {verb} built again.", all_ids(&again));
        // A changed requirement resets every task that cites it, the tasks the change is not
        // about too: say which, and how the human keeps them passed.
        let citing = by_number(
            plan.tasks
                .iter()
                .filter(|t| again.contains(&t.id.as_str()))
                .filter(|t| t.req.iter().any(|r| r_changed.contains(&r.as_str())))
                .map(|t| t.id.as_str())
                .collect(),
        );
        if !citing.is_empty() {
            let reqs: Vec<&str> = r_changed
                .iter()
                .copied()
                .filter(|r| {
                    plan.tasks
                        .iter()
                        .any(|t| citing.contains(&t.id.as_str()) && t.req.iter().any(|x| x == r))
                })
                .collect();
            let (verb, it) = if citing.len() == 1 {
                ("cites", "it")
            } else {
                ("cite", "them")
            };
            s += &format!(
                " {} {verb} the changed {}: to keep {it} passed, ask for the change as a new requirement.",
                all_ids(&citing),
                all_ids(&reqs)
            );
        }
    }
    // A task the replan stopped while it ran starts again, whatever the change is about: the
    // human is told so for each one the plan does not already name as new or changed.
    let led = ctx.ledger_of(&st.slug);
    let from = led.iter().rposition(|r| r["gate"] == "replan").unwrap_or(0);
    let stopped: Vec<&str> = led[from..]
        .iter()
        .filter(|r| r["gate"] == "task-reset" && r["why"] == "replan")
        .filter_map(|r| r["task"].as_str())
        .filter(|id| new.tasks.contains_key(*id) && !t_changed.contains(id) && !t_new.contains(id))
        .filter(|id| st.tasks.get(*id).is_some_and(|t| t.status != "passed"))
        .collect();
    let mut stopped = by_number(stopped);
    stopped.dedup();
    if !stopped.is_empty() {
        let (was, is) = if stopped.len() == 1 {
            ("was", "is")
        } else {
            ("were", "are")
        };
        s += &format!(
            " {} {was} in progress when you replanned and {is} built again.",
            all_ids(&stopped)
        );
    }
    s
}

// ------------------------------------------------------------------ init / settings

pub fn cmd_init(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let Some(spec_arg) = args.first().filter(|a| !a.starts_with("--")) else {
        return fail(
            "usage: lmc init <spec-path> [--kind <feature|batch|experiment>] [--slug <slug>] [--branch <name>] [--no-worktree] [--merged]",
        );
    };
    let spec = {
        let p = PathBuf::from(spec_arg);
        if p.is_absolute() {
            p
        } else {
            std::env::current_dir().unwrap_or_default().join(p)
        }
    };
    let text = match fs::read_to_string(&spec) {
        Ok(t) => t,
        Err(_) => return fail(format!("spec not found: {}", spec.display())),
    };
    let opt = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
    };
    let kind = opt("--kind").map_or("feature", String::as_str);
    let needs = match kind {
        "feature" => 2,
        "batch" => 10,
        "experiment" => 100,
        _ => return fail("--kind is feature, batch or experiment"),
    };
    let mut active = ctx.active();
    // An active feature's own spec is no other feature: the plan loop goes on.
    let same = |a: &str| {
        let a = PathBuf::from(a);
        a == spec
            || fs::canonicalize(&a).is_ok_and(|c| fs::canonicalize(&spec).is_ok_and(|d| c == d))
    };
    if let Some((_, st)) = active.iter().find(|(_, st)| same(&st.spec)) {
        refresh_shim(ctx)?;
        return Ok(json!({"ok": true, "slug": st.slug, "resumed": true,
            "message": format!("{} is the active feature; its plan loop goes on.", st.title)}));
    }
    let standing = crate::ladder::standing(ctx);
    if let Some(why) = standing.refusal(needs, &format!("`--kind {kind}`")) {
        return fail(why);
    }
    if active.len() >= standing.streams() {
        let led = ctx.ledger();
        let waits: Vec<String> = active
            .iter()
            .map(|(c, st)| {
                let on = crate::streams::wait(c, st, &led).what;
                format!("{} waits on {on}", st.title)
            })
            .collect();
        if let [(c, st)] = &mut active[..] {
            // The human asked for another spec, not for this build: the turn ends at the refusal,
            // as after a handoff, and the Stop hook does not send it into the active feature.
            let (doing, with) = if is_pre(st) {
                ("being planned", "/lmc-sdlc:plan")
            } else {
                ("being built", "/lmc-sdlc:run")
            };
            if !is_pre(st) && !st.handoff {
                st.handoff = true;
                c.save(st)?;
            }
            return fail_with(
                format!(
                    "{} is still {doing}, and one feature is active at a time. {}. Finish it with {with}, tell \
                     Claude to set it aside and go on with it later, or tell Claude to abandon it. `lmc ladder` says \
                     when more than one can be active.",
                    st.title, waits[0]
                ),
                json!({"shelve": cli(st, "shelve"), "abandon": cli(st, "abandon")}),
            );
        }
        return fail(format!(
            "{} are active, and that is the limit of the ladder (`streams.max`). {}. Finish one, set one \
             aside or abandon one first.",
            n(active.len(), "feature"),
            waits.join("; ")
        ));
    }
    if let Some(ask) = crate::worktree::found(ctx, args)? {
        return Ok(ask);
    }
    // SG-7: with enough waiting on the human already, they say first whether one more starts.
    let (desk, mut asked) = ctx.desk();
    let call = args.join(" ");
    crate::spec::stage_ready(ctx, &spec, args)?;
    if let Some(ask) = crate::spec::unknown(ctx, (&desk, &mut asked), &spec, &text) {
        desk.save(&asked)?;
        return Ok(json!({"ok": true, "actions": [ask],
            "after": "when the human has answered, run this same command again"}));
    }
    if asked.memo.as_deref() == Some(format!("start {call}").as_str()) {
        asked.memo = None;
        desk.save(&asked)?;
    } else if let Some(waiting) = standing.inventory_full(ctx) {
        asked.memo = Some(format!("init {call}"));
        let a = decide::ask(
            &desk,
            &mut asked,
            "start",
            "Inventory",
            String::new(),
            &format!(
                "Waiting on you: {}. Start another feature anyway?",
                waiting.join("; ")
            ),
            &[
                ("Start", "Start it; what waits stays as it is"),
                ("Not yet", "Start nothing now"),
            ],
        );
        desk.save(&asked)?;
        return Ok(json!({"ok": true, "actions": [a],
            "after": "when the human answers Start, run this `lmc init` again"}));
    }
    // Decision ids go on counting: no question of this feature has the id of an earlier one.
    let decision_seq = ctx
        .features()
        .iter()
        .chain(&ctx.shelved())
        .map(|f| f.1.decision_seq)
        .max()
        .unwrap_or(0);
    let title = text
        .lines()
        .find_map(|l| l.strip_prefix("# ").map(|t| t.trim().to_string()))
        .unwrap_or_else(|| {
            spec.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    // A short, readable slug: the spec's file name, or its heading when the file name says nothing.
    // A spec session gave its spec a name that no other session has: cut short, two could be the same.
    let grilled = crate::spec::settled(ctx, &spec);
    let stem = slugify(
        &spec
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        if grilled { SLUG_GIVEN } else { SLUG_MAX },
    );
    let slug = opt("--slug")
        .map(|s| slugify(s, SLUG_GIVEN))
        .unwrap_or_else(|| {
            if GENERIC_STEMS.contains(&stem.as_str()) {
                slugify(&title, SLUG_MAX)
            } else {
                stem
            }
        });
    // `lmc/knowledge/` is the knowledge bundle, `lmc/impossible/` the impossible list, `lmc/specs/`
    // and `lmc/stretch/` the spec sessions and the stretch briefs, and `desk` the job of the desk's
    // rows: none is a feature.
    let own = |dir: &'static str| dir.strip_prefix("lmc/").unwrap_or(dir);
    let taken = [
        crate::knowledge::BUNDLE,
        crate::impossible::DIR,
        own(crate::spec::DIR),
        own(crate::stretch::DIR),
        DESK_JOB,
    ];
    let slug = if taken.contains(&slug.as_str()) {
        format!("{slug}-feature")
    } else {
        slug
    };
    if active
        .iter()
        .chain(&ctx.watching())
        .chain(&ctx.shelved())
        .any(|(_, st)| st.slug == slug)
    {
        return fail(format!(
            "the feature `{slug}` is active, watched or set aside: name this one with `--slug <slug>`"
        ));
    }
    // The answers were about this start. They go before the worktree: when that is refused, the human
    // is asked again and can answer something else.
    if !asked.setup.is_empty() {
        asked.setup.clear();
        desk.save(&asked)?;
    }
    // The feature's worktree comes first: a refusal leaves nothing of the feature behind.
    let prepared = crate::worktree::prepare(ctx, &slug, &spec, args)?;
    let split = prepared.worktree.as_ref().is_some_and(|w| !w.here);
    if kind == "experiment" && prepared.worktree.is_none() {
        return fail(
            "an experiment builds each variant in a git worktree of its own, and lmc can make none here \
             (LMC_WORKTREE=off, --no-worktree, or no worktree can be made here)",
        );
    }
    if let Some(why) = (!split).then(|| crate::streams::taken(ctx)).flatten() {
        return fail(why);
    }
    if !active.is_empty() && !split {
        return fail(
            "a feature that starts while another is active needs a git worktree of its own, and lmc made none \
             (LMC_WORKTREE=off, --no-worktree, or no worktree can be made here)",
        );
    }
    // A finished stream gives up its place, unless lmc still asks about it.
    let over = |st: &State| st.phase == "done" && !st.lingers();
    for (c, _) in ctx.features().iter().filter(|f| over(&f.1)) {
        c.forget();
    }
    ctx.park()?;
    let slotted = ctx.slot(&slug);
    let treed = slotted.with_tree(
        prepared
            .worktree
            .as_ref()
            .map_or_else(|| ctx.root.clone(), |w| PathBuf::from(&w.dir)),
    );
    let ctx = &treed;
    let work = ctx.root.join(WORK).join(&slug);
    io("create work dir", fs::create_dir_all(&work))?;
    io("copy spec", fs::write(work.join("spec.md"), &text))?;
    let mut st = State {
        version: 2,
        slug: slug.clone(),
        title: title.clone(),
        phase: "planning".into(),
        spec: spec.display().to_string(),
        decision_seq,
        worktree: prepared.worktree.clone(),
        kind: Some(kind.to_string()).filter(|k| k != "feature"),
        named: !active.is_empty(),
        grilled,
        ..State::default()
    };
    // What was uncommitted before this feature began is not its work: the final report names
    // such a file apart.
    st.earlier = changed_files(ctx, &st, &ctx.dirty());
    ctx.save(&st)?;
    write_shim(ctx)?;
    let had_settings = ctx.root.join(".claude").join("settings.json").exists();
    let settings = crate::settings::protect(&ctx.root)?;
    // The session may read and edit the worktree's folder.
    let listed = match st.worktree.as_mut() {
        Some(w) => {
            crate::worktree::list(ctx, w)?;
            w.listed
        }
        None => false,
    };
    if listed {
        ctx.save(&st)?;
    }
    let excluded = exclude_own_paths(ctx, !had_settings);
    ctx.record(
        &slug,
        "init",
        "pass",
        &format!("spec {}", spec.display()),
        json!({"hash": sha_file(&work.join("spec.md")), "worktree": split}),
    );
    // The knowledge layer is an index, not a gate: whatever becomes of it, the feature starts.
    let knowledge = crate::knowledge::bootstrap_at_init(ctx);
    Ok(
        json!({"ok": true, "slug": slug, "title": title, "spec": format!("{WORK}/{slug}/spec.md"),
              "cli": CLI, "settings": settings, "git_excluded": excluded, "knowledge": knowledge,
              "worktree": prepared.report,
              "after": format!("run `{}`", cli(&st, "next --stage plan"))}),
    )
}

/// `.checkpoint/lmc`: it runs the launcher next to this binary. Returns what another version of the
/// plugin had written there, if it was not this.
fn write_shim(ctx: &Ctx) -> Res<Option<String>> {
    let exe = io("locate lmc", std::env::current_exe())?;
    // Point the shim at the launcher next to the binary, so it rebuilds after a source change.
    let launcher = exe.with_file_name("lmc");
    let exe = if exe.file_name().is_some_and(|n| n == "lmc-bin") && launcher.exists() {
        launcher
    } else {
        exe
    };
    let quoted = |s: String| s.replace('\'', "'\\''");
    // A feature in a worktree: a call made from there finds the feature in the session's checkout.
    let split = |f: &(Ctx, State)| crate::worktree::split(&f.1).is_some();
    let home = if ctx.features().iter().any(split) {
        format!(
            "[ -n \"$LMC_ROOT\" ] || LMC_ROOT='{}'\nexport LMC_ROOT\n",
            quoted(ctx.root.display().to_string())
        )
    } else {
        String::new()
    };
    let body = format!(
        "#!/bin/sh\n{home}exec '{}' \"$@\"\n",
        quoted(exe.display().to_string())
    );
    let shim = ctx.gate.join("lmc");
    let before = fs::read_to_string(&shim).ok();
    if before.as_ref() == Some(&body) {
        return Ok(None);
    }
    io("write shim", fs::write(&shim, body))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        io(
            "chmod shim",
            fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)),
        )?;
    }
    Ok(before)
}

/// A plugin update reaches a feature in progress: its shim runs this version from now on, and the
/// state says so, so that a session with the older plugin leaves it alone (`Ctx::newer`).
pub fn refresh_shim(ctx: &Ctx) -> Res<()> {
    if !ctx.gate.join("lmc").exists() {
        return Ok(());
    }
    let Some(before) = write_shim(ctx)? else {
        return Ok(());
    };
    let active = ctx.active().into_iter().next();
    if let Some((c, st)) = &active {
        c.save(st)?;
    }
    let ran = before.lines().find_map(|l| l.strip_prefix("exec "));
    ctx.record(
        active.as_ref().map_or(DESK_JOB, |(_, st)| &st.slug),
        "version",
        "pass",
        &format!(
            "lmc {} runs this project now; before, .checkpoint/lmc ran {}",
            crate::VERSION,
            ran.map_or("something else", |l| l.trim_end_matches(" \"$@\""))
        ),
        json!({}),
    );
    Ok(())
}

/// The planner's name in `State::awaiting`. No task has it.
pub const PLAN: &str = "plan";

/// The planner that `lmc next` sent last and that has not ended.
#[derive(PartialEq)]
pub enum Planner {
    None,
    AtWork,
    /// Its process is gone (`cut_off`).
    Gone,
}

/// `led` holds the rows of the feature only.
pub fn planner(st: &State, led: &[Value]) -> Planner {
    match st.planner_at {
        None => Planner::None,
        at if cut_off(led, at) => Planner::Gone,
        _ => Planner::AtWork,
    }
}

/// lmc's working files are not project files. List them in the clone's `.git/info/exclude`, so
/// `git status`, and any check built on it, does not count them. Nothing is committed and no
/// tracked file changes. `.claude/settings.json` is listed only when lmc created it, and the
/// code graph (`graphify-out/`) only while the knowledge layer is on.
pub fn exclude_own_paths(ctx: &Ctx, own_settings: bool) -> Vec<String> {
    let (Some(file), Some(prefix)) = (
        ctx.git(&["rev-parse", "--git-path", "info/exclude"]),
        ctx.git(&["rev-parse", "--show-prefix"]),
    ) else {
        return vec![]; // not a git repository
    };
    let path = ctx.root.join(file.trim());
    let mut body = fs::read_to_string(&path).unwrap_or_default();
    let mut own = vec![
        format!("{GATE}/"),
        format!("{WORK}/"),
        ".claude/jobs/".to_string(),
    ];
    if own_settings {
        own.push(".claude/settings.json".into());
    }
    if crate::knowledge::enabled() {
        own.push(format!("{}/", crate::knowledge::GRAPH_DIR));
    }
    let added: Vec<String> = own
        .iter()
        .map(|p| format!("/{}{p}", prefix.trim()))
        .filter(|p| !body.lines().any(|l| l.trim() == p))
        .collect();
    if added.is_empty() {
        return added;
    }
    if !body.is_empty() && !body.ends_with('\n') {
        body.push('\n');
    }
    body += "# lmc-sdlc working files (added by `lmc init`)\n";
    for p in &added {
        body += p;
        body.push('\n');
    }
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    match fs::write(&path, body) {
        Ok(()) => added,
        Err(_) => vec![],
    }
}

/// A short hash of the named files as they are now, so a ledger row identifies the code it
/// checked even when nothing is committed and every row carries the same HEAD.
fn files_hash(ctx: &Ctx, files: &[String]) -> String {
    let mut all = String::new();
    for f in files {
        let body = sha_file(&ctx.tree.join(f)).unwrap_or_else(|| "absent".into());
        all += &format!("{f}\0{body}\0");
    }
    sha_str(&all)[..12].to_string()
}

// ------------------------------------------------------------------ next: the state machine

pub fn cmd_next(ctx: &Ctx, args: &[String]) -> Res<Value> {
    if !ctx.has_state() {
        // No feature is active, and a question about the repository may be open.
        if let Some(a) = desk_ask(ctx, ctx.broken_seal())? {
            return Ok(verdict(&State::default(), vec![a]));
        }
    }
    let mut st = ctx.state()?;
    // A question that waits is answered first: the answer may be to abandon the feature.
    if st.pending.is_none() {
        crate::worktree::present(&st)?;
    }
    // The coordinator takes the result of every agent that has ended.
    let took = std::mem::take(&mut st.ended);
    st.ended_n = 0;
    let prompted = std::mem::take(&mut st.prompted);
    st.human_now = prompted && st.human_turn;
    let stored = st.stage.clone();
    match args {
        [] => {}
        [flag, stage] if flag == "--stage" && (stage == "plan" || stage == "build") => {
            st.stage = Some(stage.clone());
            if stage == "plan" {
                st.replanned = false;
            }
        }
        _ => return fail("usage: lmc next [--stage plan|build]"),
    }
    let answered = take_answers(ctx, &mut st)?.is_some();
    if let Some(why) = ctx.broken_seal() {
        let a = seal_ask(
            ctx,
            &mut st,
            &why,
            "state.json",
            ("Abandon", "End the feature"),
        );
        let v = verdict(&st, vec![a]);
        ctx.save(&st)?;
        return Ok(v);
    }
    if std::mem::take(&mut st.aside) {
        note_commits(ctx, &mut st);
        // Work may have come while the question was open.
        if let Some(why) = crate::streams::unready(ctx, &st) {
            ctx.save(&st)?;
            return fail(why);
        }
        let message = crate::streams::set_aside(ctx, st)?;
        return Ok(json!({"ok": true, "actions": [wait_human(message, vec![])]}));
    }
    match st.stage.as_deref() {
        // The human approved: the build goes on in the same session, in the loop of /lmc-sdlc:run.
        Some("plan") if !is_pre(&st) && st.phase != "done" && crate::auto::on() => {
            st.stage = Some("build".into());
            st.handoff = false;
            ctx.save(&st)?;
            let args = if st.named { st.slug.as_str() } else { "" };
            let run =
                json!({"kind": "skill", "skill": "lmc-sdlc:run", "args": args, "fallback": ""});
            return Ok(verdict(&st, vec![run]));
        }
        Some("plan") if !is_pre(&st) => {
            st.handoff = st.phase != "done";
            ctx.save(&st)?;
            return Ok(verdict(&st, vec![handoff(&st)]));
        }
        // The human withdrew the approval in this build: the loop that asked them goes on in the
        // plan stage, where the pause says how to change the plan. Only once: a later
        // /lmc-sdlc:run before approval is refused as always.
        Some("build") if is_pre(&st) && st.replanned => {
            st.replanned = false;
            st.stage = Some("plan".into());
        }
        Some("build") if is_pre(&st) => {
            // A refusal changes nothing: the stage, an open question and the pause flag stay as
            // they were. Only an answer the human already gave is kept.
            if answered {
                st.stage = stored;
                ctx.save(&st)?;
            }
            return fail(format!(
                "the plan for {} is not approved yet; finish it with /lmc-sdlc:plan, then run /lmc-sdlc:run",
                st.title
            ));
        }
        Some("build") => st.handoff = false,
        _ => {}
    }
    note_commits(ctx, &mut st);
    st.unsure = false;
    // The human paused with `lmc pause`. Only a message from them since then ends the pause; a
    // hand-back that wakes the coordinator starts nothing, and the pause is not announced again.
    if st.paused && st.phase != "done" {
        if !prompted {
            let message = if took {
                "The result of the agent that finished is recorded."
            } else {
                "Nothing new is started."
            };
            let mut v = verdict(&st, vec![wait_human(message.into(), vec![next_cmd(&st)])]);
            v["paused"] = json!(
                "the human paused: start nothing, do not say again that it is paused, show `message` in one \
                 line and end your turn"
            );
            ctx.save(&st)?;
            return Ok(v);
        }
        st.paused = false;
    }
    // An open question the human has not answered yet is neither cancelled nor a pause (only
    // "Not yet" pauses). The state machine runs again; when it reaches the same kind of question
    // it keeps the id, so a repeated `lmc next` returns the same ask.
    st.reask = st.close();
    let confirm = |p: &&Pending| CONFIRM.iter().any(|c| c.0 == p.kind);
    if let Some(kind) = st.reask.iter().find(confirm).map(|p| p.kind.clone()) {
        let a = confirm_ask(ctx, &mut st, &kind);
        ctx.save(&st)?;
        return Ok(verdict(&st, vec![a]));
    }
    if let Some(a) = desk_ask(ctx, None)? {
        ctx.save(&st)?;
        return Ok(verdict(&st, vec![a]));
    }
    let cause = (!crate::auto::on())
        .then(|| crate::impossible::cause_ask(ctx, &mut st))
        .flatten();
    if let Some(a) = cause {
        ctx.save(&st)?;
        return Ok(verdict(&st, vec![a]));
    }
    if st.held && st.phase != "done" {
        let commands = if is_pre(&st) {
            vec![cli(&st, "change '<what>'"), cli(&st, "resume")]
        } else {
            vec![cli(&st, "resume"), cli(&st, "replan"), cli(&st, "abandon")]
        };
        let plan_md = ctx.work(&st).join("plan.md");
        let message = match (is_pre(&st), plan_md.exists()) {
            (true, true) => format!(
                "Paused. The plan is in {}. Say what to change, or say continue.",
                ctx.rel(&plan_md)
            ),
            (true, false) => "Paused. Say what to change, or say continue.".to_string(),
            // After approval the pause names where the plan is too: the sign-off file once
            // the sign-off has been asked, plan.md before it.
            (false, _) => {
                let signoff = ctx.work(&st).join("signoff.md");
                let (what, file) = if signoff.exists() {
                    ("The sign-off summary", signoff)
                } else {
                    ("The plan", plan_md)
                };
                // A pause lmc made itself says why again, in every session that finds it.
                let why = st
                    .hold_reason
                    .as_deref()
                    .map_or(String::new(), |r| format!(": {r}"));
                format!(
                    "Paused{why}. {what} is in {}. Say continue, replan or abandon.",
                    ctx.rel(&file)
                )
            }
        };
        ctx.save(&st)?;
        return Ok(verdict(&st, vec![wait_human(message, commands)]));
    }
    let v = if is_pre(&st) {
        next_plan(ctx, &mut st)?
    } else {
        next_build(ctx, &mut st)?
    };
    ctx.save(&st)?;
    Ok(v)
}

fn next_plan(ctx: &Ctx, st: &mut State) -> Res<Value> {
    let unplanned = !plan_path(ctx, st).exists();
    if let Some(v) = crate::access::step(ctx, st, unplanned) {
        return Ok(v);
    }
    let led = ctx.ledger_of(&st.slug);
    let sent = planner(st, &led);
    if sent == Planner::AtWork {
        // A second planner would edit the same plan.json.
        if let Agent::AtWork = agent_state(ctx, st, &led, PLAN, st.planner_at, "plan-wait") {
            st.awaiting.insert(PLAN.into());
            let message = "The planner may still be at work on the plan, so no second one is sent. Its end starts \
                           the next step. If it has stopped, run `/lmc-sdlc:plan`: it is sent again.";
            return Ok(verdict(
                st,
                vec![wait_human(message.into(), vec![next_cmd(st)])],
            ));
        }
    }
    let cut = sent == Planner::Gone;
    if cut {
        // A round that was cut off is none of the planner's tries.
        st.planner_rounds = st.planner_rounds.saturating_sub(1);
    }
    let (plan, text) = match read_plan(ctx, st) {
        Ok(x) => x,
        Err(errs) => {
            if !unplanned {
                // A plan that does not parse is a failed plan-check, like one that does not validate.
                let text = fs::read_to_string(plan_path(ctx, st)).unwrap_or_default();
                record_check(ctx, st, &text, &errs, 0, 0);
            }
            return planner_round(
                ctx,
                st,
                if unplanned { "write" } else { "fix" },
                &if unplanned { vec![] } else { errs },
                &[],
            );
        }
    };
    let (errors, mut open, mut pending) = triage(ctx, st, &plan);
    if errors.is_empty() && crate::auto::on() && crate::auto::answer_points(ctx, st, &open) {
        (_, open, pending) = triage(ctx, st, &plan);
    }
    if !errors.is_empty() {
        st.phase = "planning".into();
        record_check(ctx, st, &text, &errors, 0, 0);
    }
    // The change is in the plan once a planner that was sent for it has ended and left another plan.
    // Without a change to apply (the human only withdrew the approval) one round is enough.
    let key = sha_str(&text);
    // A plan that names the change already has it, also when the planner left that plan as it was.
    let missing = || {
        let lacks = |id: &&str| change_no(id).is_some() && !names_change(&plan, id);
        !pending.is_empty() || unapplied(st).iter().any(lacks)
    };
    let due = cut
        || st
            .revise_from
            .as_ref()
            .is_none_or(|from| *from == key && missing());
    if st.revise && due {
        st.revise_from = Some(key);
        return planner_round(ctx, st, "revise", &errors, &pending);
    }
    if !errors.is_empty() {
        return planner_round(ctx, st, "fix", &errors, &[]);
    }
    st.revise = false;
    st.revise_from = None;
    st.planner_at = None;
    st.awaiting.remove(PLAN);
    // The plan is valid and no change waits: it reflects every answer whose question it no
    // longer holds. Those answers are not sent to the planner again.
    let waiting: BTreeSet<&str> = pending.iter().map(|q| q.id.as_str()).collect();
    st.applied = st
        .answers
        .keys()
        .filter(|k| !waiting.contains(k.as_str()))
        .cloned()
        .collect();
    st.phase = if open.is_empty() && pending.is_empty() {
        "ready"
    } else {
        "questions"
    }
    .into();
    io(
        "write plan.md",
        fs::write(
            ctx.work(st).join("plan.md"),
            plan::render_md(&plan, &st.title, &st.answers),
        ),
    )?;
    record_check(ctx, st, &text, &[], open.len(), pending.len());

    // Diagram: lmc lays it out itself, at no cost to the coordinator's context. With
    // LMC_DIAGRAM=skill the drawio skill draws it; `lmc diagram --check` proves it shows the plan;
    // after DIAGRAM_TRIES failed drawings lmc lays it out.
    let shown: Vec<Question> = open.iter().chain(pending.iter()).cloned().collect();
    let key = sha_str(&format!(
        "{text}|{}|{}",
        st.phase,
        shown
            .iter()
            .map(|q| q.id.as_str())
            .collect::<Vec<_>>()
            .join(",")
    ));
    if st.diagram.key != key {
        let opened = st.diagram.opened;
        st.diagram = DiagramState {
            key,
            opened,
            ..DiagramState::default()
        };
    }
    if !st.diagram.ok {
        if skill_diagram() && st.diagram.attempts < DIAGRAM_TRIES {
            st.diagram.attempts += 1;
            return Ok(verdict(
                st,
                drawio_actions(st, &st.diagram.problems.clone()),
            ));
        }
        write_diagram(ctx, st, &plan, &shown)?;
        st.diagram.ok = true;
    }
    let mut actions = vec![];
    if !st.diagram.opened {
        st.diagram.opened = true;
        actions.push(open_action(ctx, st));
    }
    if !open.is_empty() {
        actions.push(ask_action(st, &open));
        return Ok(verdict(st, actions));
    }
    if !pending.is_empty() {
        return planner_round(ctx, st, "revise", &[], &pending).map(|mut v| {
            if let Some(a) = v["actions"].as_array_mut() {
                a.splice(0..0, actions);
            }
            v
        });
    }
    st.planner_rounds = 0;
    // A file the approved plan of another active feature claims is not approved twice (PS-4).
    if let Some((other, files)) = crate::streams::shared_claim(ctx, st, &plan.files()) {
        let named = files.join(", ");
        if !st.reask.iter().any(|p| p.kind == "claim") {
            ctx.record(
                &st.slug,
                "claim",
                "fail",
                &format!("{named}: claimed by the plan of {other}"),
                json!({"files": files, "with": other}),
            );
        }
        actions.push(decide::ask(
            ctx,
            st,
            "claim",
            "Claim",
            String::new(),
            &format!("This plan changes {named}, and so does the approved plan of {other}. Wait for it, or replan?"),
            &[
                ("Wait", "Pause this plan until that feature is done"),
                ("Replan", "The planner leaves those files alone"),
            ],
        ));
        return Ok(verdict(st, actions));
    }
    let auto = crate::auto::on();
    if auto {
        actions.push(crate::deliver::open_plan(ctx, st));
    }
    let approve = if auto {
        "Build it to the end, as the question says"
    } else if st.stage.as_deref() == Some("plan") {
        "Approve the plan; you then run /lmc-sdlc:run to build it"
    } else {
        "Approve the plan; workers then implement its tasks"
    };
    // The sentence the human answers comes first: a pop-up cuts the end of a long question.
    let mut ask = "Approve this plan, or type what to change?".to_string();
    if auto {
        ask += &format!(" {}", crate::deliver::promise(ctx, st));
    }
    let room = QUESTION_MAX - TAG_ROOM - ask.chars().count() - 1;
    let question = format!("{ask} {}", brief(ctx, st, &plan, room));
    actions.push(decide::ask(
        ctx,
        st,
        "approve",
        "Approve",
        // One line: the question carries the plan, so the intro does not carry it again.
        if changes(st).is_empty() {
            "The plan is ready.".into()
        } else {
            "The plan is ready, revised for your change.".into()
        },
        &question,
        &[
            ("Approve", approve),
            ("Not yet", "Pause; then say what to change"),
        ],
    ));
    Ok(verdict(st, actions))
}

/// The drawio skill draws the plan only when the human opts in; lmc's own layout is the default.
fn skill_diagram() -> bool {
    std::env::var("LMC_DIAGRAM").is_ok_and(|v| v == "skill")
}

/// How many errors of a plan the human is shown when the planner gives up.
const ERRORS_SHOWN: usize = 5;

fn planner_round(
    ctx: &Ctx,
    st: &mut State,
    mode: &str,
    errors: &[String],
    pending: &[Question],
) -> Res<Value> {
    if st.planner_rounds >= PLANNER_CAP {
        let mut detail: Vec<String> = errors
            .iter()
            .cloned()
            .chain(pending.iter().map(|q| format!("{} unresolved", q.id)))
            .collect();
        if detail.is_empty() {
            let missing = unapplied(st).into_iter();
            detail.extend(missing.map(|id| format!("{id} is not in the plan")));
        }
        // The human decides what to change, and needs no list of every field.
        if detail.len() > ERRORS_SHOWN + 1 {
            let more = detail.split_off(ERRORS_SHOWN).len();
            detail.push(format!(
                "and {more} more, in the last `plan-check` row of .checkpoint/log.jsonl"
            ));
        }
        return Ok(verdict(
            st,
            vec![wait_human(
                // The human reads this: plain words, no internal command. What they say is
                // recorded with `lmc change`, which starts a fresh planner round.
                format!("The planner could not finish the plan in {PLANNER_CAP} rounds:\n- {}\nTell me what to change in the plan.", detail.join("\n- ")),
                vec![cli(st, "change '<what>'")],
            )],
        ));
    }
    st.planner_rounds += 1;
    st.awaiting.remove(PLAN);
    st.planner_at = ctx.ledger().last().and_then(|r| r["seq"].as_u64());
    // The planner revises for answers given since the round began: the points its revision
    // raises are a new round, counted from 1.
    let answered = answered_questions(st);
    if answered > st.round_base {
        st.round_base = answered;
        st.round_after = Some("answers".into());
    }
    Ok(verdict(
        st,
        vec![planner_action(ctx, st, mode, errors, pending)],
    ))
}

fn record_check(
    ctx: &Ctx,
    st: &mut State,
    text: &str,
    errors: &[String],
    open: usize,
    pending: usize,
) {
    let key = sha_str(&format!("{text}|{}", st.answers.len()));
    if st.checked.as_deref() == Some(key.as_str()) {
        return;
    }
    st.checked = Some(key);
    let result = if errors.is_empty() { "pass" } else { "fail" };
    ctx.record(
        &st.slug,
        "plan-check",
        result,
        &errors.join("; "),
        json!({"open": open, "pending": pending}),
    );
}

fn write_diagram(ctx: &Ctx, st: &State, plan: &Plan, shown: &[Question]) -> Res<()> {
    io(
        "write plan.drawio",
        fs::write(
            ctx.work(st).join("plan.drawio"),
            diagram::render(plan, st, shown),
        ),
    )?;
    ctx.record(&st.slug, "diagram", "pass", "lmc layout", json!({}));
    Ok(())
}

/// The files `t` works on, each with its variant or its second repository: those hold the same
/// paths in worktrees of their own.
fn seats(t: &plan::Task) -> impl Iterator<Item = (Option<&str>, &str)> {
    let place = t.variant.as_deref().or(t.repo.as_deref());
    t.files.iter().map(move |f| (place, f.as_str()))
}

/// The files of the tasks that run now.
fn busy<'a>(plan: &'a Plan, st: &State) -> BTreeSet<(Option<&'a str>, &'a str)> {
    st.tasks
        .iter()
        .filter(|(_, s)| s.status == "in_progress")
        .filter_map(|(id, _)| plan.task(id))
        .flat_map(seats)
        .collect()
}

fn ready_batch(plan: &Plan, st: &State) -> Vec<String> {
    let mut busy = busy(plan, st);
    let mut batch = vec![];
    for t in &plan.tasks {
        let Some(s) = st.tasks.get(&t.id) else {
            continue;
        };
        let mut first = t.depends_on.iter().chain(&s.waits);
        if s.status != "pending"
            || t.by_human()
            || first.any(|d| !st.tasks.get(d).is_some_and(TaskState::settled))
        {
            continue;
        }
        if seats(t).any(|f| busy.contains(&f)) {
            continue;
        }
        busy.extend(seats(t));
        batch.push(t.id.clone());
    }
    batch
}

/// The steps the human does themselves that can be done now: pending, every dependency passed,
/// and no running task holds one of their files. No worker is sent for them.
fn ready_human(plan: &Plan, st: &State) -> Vec<String> {
    let busy = busy(plan, st);
    plan.tasks
        .iter()
        .filter(|t| t.by_human())
        .filter(|t| st.tasks.get(&t.id).is_some_and(|s| s.status == "pending"))
        .filter(|t| {
            t.depends_on
                .iter()
                .all(|d| st.tasks.get(d).is_some_and(TaskState::settled))
        })
        .filter(|t| !seats(t).any(|f| busy.contains(&f)))
        .map(|t| t.id.clone())
        .collect()
}

fn count(st: &State, status: &str) -> Vec<String> {
    st.tasks
        .iter()
        .filter(|(_, s)| s.status == status)
        .map(|(k, _)| k.clone())
        .collect()
}

/// True when the build has work Claude can do now (the Stop hook blocks only then).
pub fn actionable(ctx: &Ctx, st: &State) -> bool {
    if st.held || st.paused || st.handoff || st.pending.is_some() || tampered(ctx, st).is_some() {
        return false;
    }
    match st.phase.as_str() {
        "building" => {
            let Ok(plan) = load_plan(ctx, st) else {
                return false;
            };
            !count(st, "in_progress").is_empty()
                || !ready_batch(&plan, st).is_empty()
                || !ready_human(&plan, st).is_empty()
                || st.tasks.values().all(TaskState::settled)
        }
        "verifying" => !st.verify_escalated,
        "final_review" | crate::deliver::PHASE => true,
        // The planner has ended and `lmc next` has not taken its plan yet.
        p if PRE_APPROVAL.contains(&p) => st.ended,
        _ => false,
    }
}

/// The ids of the plan's open points the human was asked and has not answered. They are a
/// question that is open, as a decision is (`State::pending`): the hooks name them when the
/// human's message or another session cuts the turn that asked them.
pub fn open_points(ctx: &Ctx, st: &State) -> Vec<String> {
    if st.phase != "questions" {
        return vec![];
    }
    let Ok(plan) = load_plan(ctx, st) else {
        return vec![];
    };
    let (errors, open, _) = triage(ctx, st, &plan);
    if !errors.is_empty() {
        return vec![];
    }
    open.into_iter().map(|q| q.id).collect()
}

/// The tasks an agent is at work on: in progress, and not a step the human does.
pub fn in_flight(ctx: &Ctx, st: &State) -> Vec<String> {
    if st.phase != "building" {
        return vec![];
    }
    let plan = load_plan(ctx, st).ok();
    count(st, "in_progress")
        .into_iter()
        .filter(|id| {
            !plan
                .as_ref()
                .and_then(|p| p.task(id))
                .is_some_and(|t| t.by_human())
        })
        .collect()
}

/// True when the agents were cut off after row `since`: another Claude Code session took over
/// (`session`), or Claude Code was killed and resumed in the same session (`interrupt` with `why:
/// restart`). The hooks record both. An agent that ran before such a row is gone, whatever it had
/// finished. An `interrupt` row with `why: turn` (Esc, or a message while the turn ran) ends no
/// agent in the background, and neither does a message typed while the session sat idle, which
/// writes no row: `State::awaiting` covers both.
fn cut_off(led: &[Value], since: Option<u64>) -> bool {
    led.iter().any(|r| {
        (r["gate"] == "session" || (r["gate"] == "interrupt" && r["why"] != "turn"))
            && since.is_none_or(|a| r["seq"].as_u64().unwrap_or(0) > a)
    })
}

/// What the reviewer and the dependent workers read in place of a report the worker never gave.
const NO_REPORT: &str =
    "No report: the worker stopped after its check passed and before it reported. The task's \
                         files are unchanged since that check.";

pub(crate) fn task_json(ctx: &Ctx, st: &State, plan: &Plan, id: &str) -> Value {
    let t = plan.task(id).cloned().unwrap_or_default();
    let reqs: Vec<&plan::Req> = plan
        .requirements
        .iter()
        .filter(|r| t.req.contains(&r.id))
        .collect();
    let led = ctx.ledger_of(&st.slug);
    let failure = failures(&led, id).last().map(|r| r["detail"].clone());
    // The latest check row of this attempt, so a reviewer does not read the ledger for it.
    let start = st.tasks.get(id).and_then(|s| s.start);
    let check = last(&led, "task-check", id, start).map(row_brief);
    // Rules that limit the whole change. No task cites them, so every worker and reviewer is
    // shown them here; the final checks and the FINAL review test them.
    let constraints: Vec<&plan::Req> = plan.requirements.iter().filter(|r| r.global).collect();
    // What the workers said when they finished: this task's own note for its reviewer (what it
    // assumed, what it changed in its tests), and the notes of the tasks it builds on.
    let depends_on: Vec<Value> = t
        .depends_on
        .iter()
        .filter_map(|d| worker_report(&led, d, None).map(|r| json!({"task": d, "report": r})))
        .collect();
    // The human's decision is a field of its own, said once.
    let mut status = json!(st.tasks.get(id));
    let decision = status
        .as_object_mut()
        .and_then(|m| m.remove("decision"))
        .unwrap_or(Value::Null);
    // The human approved the plan's assumptions with the plan: they are decided, as answers are.
    let mut v = json!({"task": t, "tier": plan.tier(), "status": status, "requirements": reqs, "constraints": constraints,
           "answers": st.answers, "approved_assumptions": plan.assumptions, "check": check, "report": worker_report(&led, id, start),
           "depends_on_reports": depends_on, "last_failure": failure,
           "spec": format!("{WORK}/{}/spec.md", st.slug), "cli": CLI});
    if let Some(w) = crate::worktree::split(&crate::experiment::view(st, plan, id)) {
        v["worktree"] = json!(w.dir);
    }
    if !decision.is_null() {
        v["decision"] = decision;
    }
    let notes = human_notes(&led);
    if !notes.is_empty() {
        v["human_notes"] = json!(notes);
    }
    let keep = work_in_files(&led, plan, id);
    if !keep.is_empty() {
        v["keep_work_of"] = json!(keep);
    }
    // Where the knowledge bundle describes this task's files, when there is a bundle.
    if let Some(k) = crate::knowledge::concepts_for(ctx, &t.files) {
        v["knowledge"] = k;
    }
    v
}

/// What the human typed during the build and asked lmc to note, oldest first.
pub(crate) fn human_notes(led: &[Value]) -> Vec<&str> {
    led.iter()
        .filter(|r| r["gate"] == "note")
        .filter_map(|r| r["detail"].as_str())
        .collect()
}

/// The tasks whose work can already be in the files of `id` although `id` does not build on
/// them: each lists one of its files and was started before (the ledger has its `task-start`).
/// After a replan a passed task is built again on a tree that holds the work of the tasks after
/// it; nothing is committed, so what its worker removes there is lost.
fn work_in_files(led: &[Value], plan: &Plan, id: &str) -> Vec<Value> {
    let Some(t) = plan.task(id) else {
        return vec![];
    };
    let mut before: BTreeSet<&str> = BTreeSet::new();
    let mut todo: Vec<&str> = t.depends_on.iter().map(String::as_str).collect();
    while let Some(d) = todo.pop() {
        if before.insert(d) {
            todo.extend(
                plan.task(d)
                    .into_iter()
                    .flat_map(|x| x.depends_on.iter().map(String::as_str)),
            );
        }
    }
    plan.tasks
        .iter()
        .filter(|o| o.id != id && o.variant == t.variant && o.repo == t.repo)
        .filter(|o| !before.contains(o.id.as_str()))
        .filter(|o| {
            led.iter()
                .any(|r| r["gate"] == "task-start" && r["task"] == o.id.as_str())
        })
        .filter_map(|o| {
            let shared: Vec<&String> = o.files.iter().filter(|f| t.files.contains(f)).collect();
            (!shared.is_empty()).then(|| json!({"task": o.id, "title": o.title, "files": shared}))
        })
        .collect()
}

/// The times `id` came back in its current run of attempts, oldest first: the failed `task-done`
/// rows since the task last passed, since the last approval and since a replan reset it. A
/// failure from before any of these is about work that was accepted or about another plan. A
/// human Retry starts no new run: the next attempt is still a retry of what failed.
fn failures<'a>(led: &'a [Value], id: &str) -> Vec<&'a Value> {
    let base = led
        .iter()
        .rev()
        .find(|r| {
            r["gate"] == "approve"
                || (r["task"] == id
                    && ((r["gate"] == "task-done" && r["result"] == "pass")
                        || (r["gate"] == "task-reset"
                            && !r["detail"].as_str().is_some_and(|d| d.ends_with(RETRIED)))))
        })
        .and_then(|r| r["seq"].as_u64());
    led.iter()
        .filter(|r| {
            r["gate"] == "task-done"
                && r["result"] == "fail"
                && r["task"] == id
                && base.is_none_or(|b| r["seq"].as_u64().unwrap_or(0) > b)
        })
        .collect()
}

/// How often `id` came back over the whole feature, as the ledger has it. The state's counter is
/// the one the return cap reads: a human Retry and a new approval start it again.
pub(crate) fn returns_total(led: &[Value], id: &str) -> usize {
    led.iter()
        .filter(|r| r["gate"] == "task-done" && r["result"] == "fail" && r["task"] == id)
        .count()
}

/// What the earlier reviews of this run of attempts returned, for the next reviewer: it judges
/// first whether each was fixed, and does not start from nothing in every round.
pub(crate) fn earlier_findings(led: &[Value], id: &str) -> Vec<Value> {
    let mut out = vec![];
    for (i, row) in failures(led, id).iter().enumerate() {
        let Ok(v) = serde_json::from_str::<Value>(row["detail"].as_str().unwrap_or("")) else {
            continue;
        };
        let failed = |c: &&Value| {
            !c["result"]
                .as_str()
                .is_some_and(|r| r.eq_ignore_ascii_case("PASS"))
        };
        for c in v["criteria"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(failed)
        {
            out.push(json!({"round": i + 1, "req": c["req"], "evidence": c["evidence"]}));
        }
        for f in v["findings"].as_array().into_iter().flatten() {
            if f["severity"] != "nit" {
                out.push(json!({"round": i + 1, "problem": f["problem"], "path": f["path"], "line": f["line"]}));
            }
        }
    }
    out
}

/// The final message of the worker that finished `task`, as the SubagentStop hook recorded it.
pub(crate) fn worker_report(led: &[Value], task: &str, after: Option<u64>) -> Option<String> {
    last(led, "task-report", task, after)
        .and_then(|r| r["detail"].as_str())
        .filter(|d| !d.is_empty())
        .map(String::from)
}

/// Every file git reports as changed or new, by name, without lmc's own paths and the spec the
/// human gave. A collapsed `dir/` entry is not a file, so untracked files are listed one by one.
///
/// What was committed since the first approval is part of the change too.
fn changed_files(ctx: &Ctx, st: &State, dirty: &[String]) -> Vec<String> {
    let spec = ctx.rel(std::path::Path::new(&st.spec));
    touched(ctx, st, dirty)
        .into_iter()
        .filter(|f| f != &spec && !own_path(f) && !ctx.tree.join(f).is_dir())
        .collect()
}

/// The history that is the feature's own, as diffs from one commit to another: from the first approval
/// on, without what was committed while it was set aside (`State::gaps`). The last one has no end: it goes
/// on to the code as it is now.
fn stretches(st: &State) -> Vec<(&str, Option<&str>)> {
    let Some(first) = st.base() else {
        return vec![];
    };
    let starts = std::iter::once(first.as_str()).chain(st.gaps.iter().map(|g| g.1.as_str()));
    let ends = st.gaps.iter().map(|g| Some(g.0.as_str())).chain([None]);
    starts.zip(ends).collect()
}

/// The last commit of a feature that is set aside. `None` when it committed nothing.
pub(crate) fn last_commit(st: &State) -> Option<&str> {
    stretches(st)
        .into_iter()
        .rev()
        .find_map(|(from, to)| to.or(st.head_seen.as_deref()).filter(|to| *to != from))
}

/// Every file of the change: `dirty`, which is not committed, and what was committed since the first
/// approval, whoever did it. Commits of the base branch that came in meanwhile count too: nothing that
/// an agent can move, such as a remote branch, takes a file out of the final review. Only what was
/// committed while the feature was set aside (`State::gaps`) is not its work.
pub(crate) fn touched(ctx: &Ctx, st: &State, dirty: &[String]) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = dirty.iter().cloned().collect();
    for (from, to) in stretches(st) {
        // A rename is a file that is gone and a new one.
        let names = [
            "diff",
            "--no-renames",
            "--name-only",
            "--relative",
            from,
            to.unwrap_or("HEAD"),
        ];
        out.extend(ctx.names(&names).unwrap_or_default());
    }
    out
}

/// HEAD at the first approval of a feature that an older lmc approved: it is only in the ledger.
fn earliest_head(ctx: &Ctx, st: &State) -> Option<String> {
    let led = ctx.ledger_of(&st.slug);
    led.iter()
        // A `commit` row can come before the approval.
        .filter(|r| r["gate"] != "commit")
        .find_map(|r| r["head"].as_str().map(String::from))
}

/// A commit that lmc did not make leaves a row: the ledger then says why the working tree is clean.
fn note_commits(ctx: &Ctx, st: &mut State) {
    if st.first_head.is_none() {
        st.first_head = earliest_head(ctx, st);
    }
    let (Some(now), Some(seen)) = (ctx.head(), st.head_seen.clone()) else {
        return;
    };
    if now != seen {
        ctx.record(
            &st.slug,
            "commit",
            "pass",
            &format!("HEAD moved from {seen} to {now} outside lmc"),
            json!({"head": now, "before": seen}),
        );
        st.head_seen = Some(now);
    }
}

/// The changed files that are gone from the working tree: git reports a deletion like any change.
fn deleted_files(ctx: &Ctx, files: &[String]) -> Vec<String> {
    files
        .iter()
        .filter(|f| !ctx.tree.join(f).exists())
        .cloned()
        .collect()
}

/// True for a path lmc or Claude Code owns, not the project: `.checkpoint/`, `lmc/`, `.claude/`,
/// and the code graph of the knowledge layer (`graphify-out/`).
pub fn own_path(f: &str) -> bool {
    [GATE, WORK, ".claude", crate::knowledge::GRAPH_DIR]
        .iter()
        .any(|d| f == *d || f.starts_with(&format!("{d}/")))
}

/// A ledger row for a reviewer: what ran, when, on which code, and the end of its output.
pub(crate) fn row_brief(r: &Value) -> Value {
    json!({"seq": r["seq"], "ts": r["ts"], "gate": r["gate"], "result": r["result"], "exit": r["exit"],
           "head": r["head"], "files_sha": r["files_sha"], "tail": tail(r["detail"].as_str().unwrap_or(""), 5)})
}

/// What a FINAL reviewer reads in place of plan.md and the ledger: every requirement, every task
/// with its state, the changed files, and the latest verify row.
fn final_json(ctx: &Ctx, st: &State, plan: &Plan, files: &[String]) -> Value {
    let led = ctx.ledger_of(&st.slug);
    let tasks: Vec<Value> = plan
        .tasks
        .iter()
        .map(|t| {
            json!({"id": t.id, "title": t.title, "req": t.req, "files": t.files, "check": t.check,
                   "repo": t.repo, "status": st.tasks.get(&t.id), "report": worker_report(&led, &t.id, None)})
        })
        .collect();
    let verify = st
        .verify_seq
        .and_then(|seq| led.iter().find(|r| r["seq"].as_u64() == Some(seq)))
        .map(row_brief);
    // What the task reviews found and passed anyway. FINAL sees the whole change, so it is the
    // one review that can act on such a note, and it does not report the same remark again.
    let findings: Vec<Value> = open_findings(&led, st)
        .into_iter()
        .filter(|f| f["task"] != "FINAL")
        .collect();
    let mut v = json!({"task": "FINAL", "title": st.title, "tier": plan.tier(), "requirements": plan.requirements,
           "tasks": tasks, "checks": plan.checks, "files": files, "verify": verify, "answers": st.answers,
           "approved_assumptions": plan.assumptions, "findings": findings,
           "spec": format!("{WORK}/{}/spec.md", st.slug)});
    if let Some(w) = crate::worktree::split(st) {
        v["worktree"] = json!(w.dir);
    }
    if !st.repos.is_empty() {
        let trees = st
            .repos
            .iter()
            .map(|(r, t)| (r.clone(), json!(t.worktree.dir)));
        v["repo_worktrees"] = Value::Object(trees.collect());
    }
    v
}

/// The prompt points at the task instead of carrying it: the coordinator reads this prompt and
/// types it again for the Agent call, so every byte here costs its context twice.
/// How a worker's prompt names a new attempt after a failed one (a return counts), and a new
/// start after a worker that was cut off (no return counts, and nobody calls it a retry).
const RETRY: &str = "This is a retry";
const AGAIN: &str = "This task starts again, and no attempt has failed";

fn worker_action(
    led: &[Value],
    st: &State,
    plan: &Plan,
    id: &str,
    note: Option<(&str, &str)>,
) -> Value {
    let t = plan.task(id).map(|t| t.title.clone()).unwrap_or_default();
    let mut p = format!(
        "Task {id} of feature `{}`: {t}.\nFirst run `{show}`: it prints the task as JSON (requirements, files, \
         check, the human's answers, and `last_failure` on a retry).\nDo exactly this task. Run `{check}` until \
         it passes. Your final message is at most three short sentences, {WORKER_REPLY_AIM} characters or fewer in all, then \
         the line `TASK: {id}`, or `BLOCKED: {id} <reason>` if you need a human decision. A hook refuses more than \
         {WORKER_REPLY_MAX} characters.",
        st.slug,
        show = cli(st, &format!("task show {id}")),
        check = cli(st, &format!("task check {id}")),
    );
    p += &crate::worktree::note(&crate::experiment::view(st, plan, id), "worker");
    if let Some((lead, n)) = note {
        p += &format!("\n\n{lead}: {n}");
    }
    let keep = work_in_files(led, plan, id);
    let ids: Vec<&str> = keep.iter().filter_map(|k| k["task"].as_str()).collect();
    if !ids.is_empty() {
        p += &format!(
            "\n\nYour files already hold the work of {}: keep it, also where your notes say that part comes later \
             (`keep_work_of` in the task JSON).",
            id_list(&ids)
        );
    }
    agent(
        "worker",
        &format!("{id} {}", t.chars().take(40).collect::<String>()),
        p,
    )
}

/// The diff a read-only reviewer reads: tracked files since the first approval (`stretches`). A file
/// git does not track yet is named, not copied: the reviewer reads the file itself, once, with line
/// numbers.
fn patch(ctx: &Ctx, st: &State, files: &[String]) -> String {
    let mut out = String::new();
    for f in files {
        let git = |args: &[&str]| ctx.git_in(&ctx.tree, args);
        let tracked = git(&["ls-files", "--error-unmatch", f]).is_some();
        match (st.base(), tracked) {
            // A file the change deletes is named with its size. Its content is not copied: a
            // deletion must leave no copy of what it removed in lmc's own files.
            (Some(b), true) if !ctx.tree.join(f).exists() => {
                let lines =
                    git(&["show", &format!("{b}:./{f}")]).map_or(0, |body| body.lines().count());
                out += &format!(
                    "--- deleted file {f} ({} at the approved commit): the change removes it; its content is not copied here\n",
                    n(lines, "line")
                );
            }
            (Some(_), true) => {
                for (from, to) in stretches(st) {
                    let range: Vec<&str> = [from].into_iter().chain(to).collect();
                    out += &git(&[&["diff"], &range[..], &["--", f]].concat()).unwrap_or_default();
                }
            }
            _ => match fs::read_to_string(ctx.tree.join(f)) {
                Ok(body) => {
                    out += &format!(
                        "--- new file {f} ({}): every line is new; read the file\n",
                        n(body.lines().count(), "line")
                    );
                }
                Err(_) => out += &format!("--- {f}: absent\n"),
            },
        }
    }
    out
}

/// The diff of each second repository, for FINAL: the files its tasks list and what else changed.
fn repo_patches(ctx: &Ctx, st: &State, plan: &Plan) -> String {
    let mut out = String::new();
    for (repo, tree) in &st.repos {
        let mut tasks = plan.tasks.iter().filter(|t| t.repo.as_ref() == Some(repo));
        let Some(first) = tasks.clone().next() else {
            continue;
        };
        let (ctx, st) = crate::experiment::seat(ctx, st, plan, &first.id);
        let mut files = touched(&ctx, &st, &ctx.dirty());
        files.extend(tasks.by_ref().flat_map(|t| t.files.iter().cloned()));
        let files: Vec<String> = files.into_iter().collect();
        out += &format!(
            "=== repository {repo}, in the worktree {}\n{}",
            tree.worktree.dir,
            patch(&ctx, &st, &files)
        );
    }
    out
}

/// Delete the changes file of a review that has been recorded (`id`), or every one (`None`). A
/// diff holds the lines the change removed, and nothing reads it after its review.
fn drop_patches(ctx: &Ctx, st: &State, id: Option<&str>) {
    let dir = ctx.work(st).join("review");
    match id {
        Some(id) => {
            let _ = fs::remove_file(dir.join(format!("{id}.patch")));
        }
        None => {
            for f in fs::read_dir(&dir).into_iter().flatten().flatten() {
                if f.path().extension().is_some_and(|e| e == "patch") {
                    let _ = fs::remove_file(f.path());
                }
            }
        }
    }
}

fn reviewer_action(ctx: &Ctx, st: &State, plan: &Plan, id: &str) -> Res<Value> {
    let others = if id == "FINAL" {
        repo_patches(ctx, st, plan)
    } else {
        String::new()
    };
    let (ctx, st) = &crate::experiment::seat(ctx, st, plan, id);
    let dir = ctx.work(st).join("review");
    io("create review dir", fs::create_dir_all(&dir))?;
    // What the reviewer must know goes in one file, not in the prompt (the reviewer has no shell
    // to ask lmc for it) and not in plan.md or the ledger, which grow with every task.
    let path = dir.join(format!("{id}.json"));
    let (files, scope, body) = if id == "FINAL" {
        let mut files: BTreeSet<String> = plan.files().into_iter().collect();
        // Every untracked file by name: a collapsed `dir/` entry is not a file the reviewer can read.
        files.extend(changed_files(ctx, st, &ctx.dirty()));
        let files = files.into_iter().collect::<Vec<_>>();
        let body = final_json(ctx, st, plan, &files);
        (
            files,
            "the whole change (task FINAL): every requirement in the task file and every rule in the spec"
                .to_string(),
            body,
        )
    } else {
        let t = plan.task(id).cloned().unwrap_or_default();
        let mut body = task_json(ctx, st, plan, id);
        let earlier = earlier_findings(&ctx.ledger_of(&st.slug), id);
        if !earlier.is_empty() {
            body["earlier_findings"] = json!(earlier);
        }
        (t.files.clone(), format!("task {id}"), body)
    };
    io(
        "write task file",
        fs::write(
            &path,
            serde_json::to_string_pretty(&body).unwrap_or_default() + "\n",
        ),
    )?;
    let changes = dir.join(format!("{id}.patch"));
    io(
        "write patch",
        fs::write(&changes, patch(ctx, st, &files) + &others),
    )?;
    let p = format!(
        "Review {scope} of feature `{slug}`.\nTask: {task}\nChanges: {changes}\nSpec: {WORK}/{slug}/spec.md\n\
         Reply with exactly one JSON object whose \"task\" is \"{id}\", and nothing else: `passed` ids, failed \
         `criteria`, `findings`. A hook refuses more than {REVIEWER_REPLY_MAX} characters.",
        slug = st.slug,
        task = ctx.rel(&path),
        changes = ctx.rel(&changes)
    ) + &crate::worktree::note(st, "reviewer");
    Ok(agent("reviewer", &format!("review {id}"), p))
}

/// What became of an agent that `lmc next` sent and that has given no result.
enum Agent {
    /// Its process is gone (`cut_off`): it starts again.
    Gone,
    /// The human ran the build again after they were told that it had no result: it starts again.
    Again,
    /// It may still be at work in the background: it is left to its work.
    AtWork,
    /// It ended: an agent's hand-back began this turn, and no agent is left at work.
    Ended,
}

/// What became of the agent of `id` (a task, or FINAL) that was sent after row `mark` and has
/// given no result. `gate` is the row that says the agent is left at work: `task-wait` for a
/// worker, `review-wait` for a reviewer, `plan-wait` for the planner.
///
/// The agent is gone for certain only when its process is (`cut_off`). When the human wrote and
/// this is the first `lmc next` of their turn, no agent's end led here: after Esc, a question, a
/// pause or `/lmc-sdlc:run`, the agent may still be at work in the background, and a second
/// worker would write the same files. The agent is left to its work once (one `gate` row), and
/// the human is told so when nothing else is left to do: their next `/lmc-sdlc:run` starts it
/// again. A `lmc next` in a turn that an agent's hand-back began proves that the agent ended,
/// unless the task waits already (`State::awaiting`): then another agent's hand-back led here.
fn agent_state(
    ctx: &Ctx,
    st: &mut State,
    led: &[Value],
    id: &str,
    mark: Option<u64>,
    gate: &str,
) -> Agent {
    if cut_off(led, mark) {
        return Agent::Gone;
    }
    let told = last(led, gate, id, mark).is_some();
    if st.human_now && told {
        return Agent::Again;
    }
    if st.human_now {
        let (who, what) = match gate {
            "task-wait" => ("worker", "the task is not started again"),
            "plan-wait" => ("planner", "no second planner is sent"),
            _ => ("reviewer", "no second reviewer is sent"),
        };
        ctx.record(
            &st.slug,
            gate,
            "hold",
            &format!(
                "the human wrote and the {who} has not handed back; it may still be at work in the background, so {what}"
            ),
            json!({"task": id}),
        );
        return Agent::AtWork;
    }
    if st.awaiting.contains(id) {
        return Agent::AtWork;
    }
    Agent::Ended
}

/// The reviewer of `id` (a task whose check passed, or FINAL), or `None` when the reviewer that
/// `lmc next` sent before is left at work (`agent_state`): `left` then holds `id`.
fn review_step(
    ctx: &Ctx,
    st: &mut State,
    plan: &Plan,
    led: &[Value],
    id: &str,
    left: &mut Vec<String>,
) -> Res<Option<Value>> {
    if st.review_sent.get(id).copied().unwrap_or(0) > 0 {
        let mark = st.review_mark.get(id).copied();
        if let Agent::AtWork = agent_state(ctx, st, led, id, mark, "review-wait") {
            st.awaiting.insert(id.to_string());
            left.push(id.to_string());
            return Ok(None);
        }
    }
    let a = review_or_pause(ctx, st, plan, id)?;
    if a["kind"] == "agent" {
        // The rows of this call come after the mark; an `interrupt` row is the prompt hook's,
        // written before `lmc next` ran.
        let seq = led.last().and_then(|r| r["seq"].as_u64()).unwrap_or(0);
        st.review_mark.insert(id.to_string(), seq);
    }
    Ok(Some(a))
}

/// The agents left at work have no result yet, and nothing else is to do: the human is told.
/// `reviews` are the ids of `left` whose reviewer is the agent at work.
fn wait_verdict(st: &State, left: &[String], reviews: &[String]) -> Value {
    let items: Vec<String> = left
        .iter()
        .map(|id| match (reviews.contains(id), id.as_str()) {
            (true, "FINAL") => "the final review".to_string(),
            (true, _) => format!("the review of {id}"),
            (false, _) => id.clone(),
        })
        .collect();
    let items: Vec<&str> = items.iter().map(String::as_str).collect();
    let (has, it, starts) = if items.len() == 1 {
        ("has", "it", "starts")
    } else {
        ("have", "they", "start")
    };
    let agent = if reviews.is_empty() {
        "A worker"
    } else if reviews.len() == left.len() {
        "A reviewer"
    } else {
        "An agent"
    };
    let list = id_list(&items);
    let mut head = list.chars();
    let list = match head.next() {
        Some(c) => c.to_uppercase().collect::<String>() + head.as_str(),
        None => list,
    };
    verdict(
        st,
        vec![wait_human(
            format!(
                "{list} {has} no result yet. {agent} started before your message may still be at work in the \
                 background: when it hands back, the build goes on by itself. If no agent is running, run \
                 `/lmc-sdlc:run` again: {it} {starts} again, and no return is counted."
            ),
            vec![next_cmd(st)],
        )],
    )
}

/// The verify step: `lmc verify`, or a wait while one still runs. A verify that outlives the
/// session's time limit goes on in the background (`Ctx::verify_running`), and its end wakes the
/// coordinator: a second one would run every check twice at once.
fn verify_step(ctx: &Ctx, st: &mut State) -> Value {
    if let Some(v) = ctx.verify_running() {
        return verdict(st, vec![wait_human(verify_wait(&v), vec![next_cmd(st)])]);
    }
    crate::streams::integrate(ctx, st);
    let action = integration_ask(ctx, st).unwrap_or_else(|| run(cli(st, "verify"), 600_000));
    verdict(st, vec![action])
}

/// The build stops at a conflict with the tip of the base branch until the human answers (PS-7).
fn integration_ask(ctx: &Ctx, st: &mut State) -> Option<Value> {
    let (seq, files) = crate::streams::conflict(ctx, st)?;
    let base = st.worktree.as_ref().map(|w| w.base.clone())?;
    if crate::auto::on() {
        st.integrated = Some(seq);
        let what = format!(
            "{} conflict with the tip of {base}; lmc built on, and the merge settles it.",
            files.join(", ")
        );
        crate::auto::record(ctx, st, "integration", &what, None);
        return None;
    }
    Some(decide::ask(
        ctx,
        st,
        "integration",
        "Integration",
        String::new(),
        &format!(
            "{} of this feature conflict with the tip of {base}: {}. Continue the build?",
            n(files.len(), "file"),
            files.join(", ")
        ),
        &[
            ("Continue", "Build on; the conflict is settled at the merge"),
            ("Replan", "Withdraw the approval and change the plan"),
            ("Not yet", "Pause the build"),
        ],
    ))
}

fn verify_wait(v: &Value) -> String {
    format!(
        "Verification is still running in the background: {} of {} done. When it ends, the build goes on by \
         itself.",
        v["done"].as_u64().unwrap_or(0),
        n(v["total"].as_u64().unwrap_or(0) as usize, "check")
    )
}

/// How often `lmc next` sends the reviewer of one task with no verdict in between.
const REVIEW_TRIES: u32 = 2;

/// The reviewer of `id`, or a pause once `REVIEW_TRIES` reviewers in a row left no verdict: the
/// loop says what is missing and does not send the same review without end.
fn review_or_pause(ctx: &Ctx, st: &mut State, plan: &Plan, id: &str) -> Res<Value> {
    let sent = st.review_sent.get(id).copied().unwrap_or(0);
    if sent < REVIEW_TRIES {
        st.review_sent.insert(id.to_string(), sent + 1);
        return reviewer_action(ctx, st, plan, id);
    }
    st.review_sent.remove(id);
    st.held = true;
    let detail = format!("{sent} reviews of {id} ended and lmc recorded no verdict");
    st.hold_reason = Some(detail.clone());
    ctx.record(
        &st.slug,
        "review-lost",
        "fail",
        &detail,
        json!({"task": id}),
    );
    Ok(wait_human(
        format!(
            "Paused: {detail}. A verdict is recorded when the reviewer ends with its JSON object, as its \
             final message or in its handback; run it in the foreground (`run_in_background` false). Say continue \
             to review {id} again."
        ),
        vec![cli(st, "resume")],
    ))
}

fn next_build(ctx: &Ctx, st: &mut State) -> Res<Value> {
    // The human typed their own answer: it is their instruction, and they say how lmc uses it.
    if let Some(text) = st.typed.clone() {
        let plain = |k: &String| ON_STUCK.iter().chain(&ON_STEPS).any(|on| k == on);
        // Words about a stuck task or a step say what to do with it: nothing is left to ask.
        if !(crate::auto::on() && st.typed_on.iter().all(plain)) {
            return Ok(typed_ask(ctx, st, &text));
        }
        st.typed = None;
        retry_typed(ctx, st, text);
    }
    if let Some(r) = tampered(ctx, st) {
        raise_alarm(ctx, st, "tamper", &r);
        let restore = st.approved.as_ref().is_some_and(|a| a.plan_text.is_some());
        let what = if restore {
            "Restore the approved version, or replan."
        } else {
            "Restore it by hand, or replan."
        };
        return Ok(stop_ask(ctx, st, &format!("{r}. {what}"), "", restore));
    }
    clear_alarm(
        ctx,
        st,
        "tamper",
        "the approved plan.json and spec.md are in place again",
    );
    let plan = load_plan(ctx, st)?;
    if plan.is_experiment() && st.phase == "building" {
        crate::experiment::trees(ctx, st, &plan)?;
    }
    if st.phase == "building" {
        crate::repos::trees(ctx, st, &plan)?;
    }
    if let Some(a) = integration_ask(ctx, st) {
        return Ok(verdict(st, vec![a]));
    }
    if st.phase == "verifying" && st.verify_escalated && crate::auto::on() {
        // A task takes the failure when it can: the phase is `building` again then.
        crate::auto::send_back(ctx, st, &plan);
    }
    match st.phase.as_str() {
        "building" => next_building(ctx, st, &plan),
        crate::deliver::PHASE => match crate::deliver::step(ctx, st, &plan) {
            Some(actions) => Ok(verdict(st, actions)),
            None => {
                finish(ctx, st);
                next_build(ctx, st)
            }
        },
        "verifying" if st.verify_escalated => {
            // What the failing checks printed is in the question itself: the end of each output,
            // fewer lines of it when the question would not fit the pop-up.
            let mut asked = (String::new(), String::new());
            for tail in (0..=6).rev() {
                asked = verify_blocked(ctx, st, &plan, tail);
                if stop_question(&asked.0, &asked.1, false).chars().count()
                    <= QUESTION_MAX - TAG_ROOM
                {
                    break;
                }
            }
            Ok(stop_ask(ctx, st, &asked.0, &asked.1, false))
        }
        "verifying" => Ok(verify_step(ctx, st)),
        "funnel" => match crate::experiment::step(ctx, st, &plan)? {
            Some(a) => Ok(verdict(st, vec![a])),
            None => next_build(ctx, st),
        },
        "final_review" => next_final(ctx, st, &plan),
        "signoff" => signoff_step(ctx, st, &plan),
        _ => {
            let ask = crate::keep::step(ctx, st, &plan);
            if let Some(a) = ask.or_else(|| crate::keep::learned_ask(ctx, st)) {
                return Ok(verdict(st, vec![a]));
            }
            let mut report = report(ctx, st);
            if let Some(line) = crate::keep::line(ctx, st) {
                report["keep"] = json!(line);
            }
            Ok(verdict(st, vec![json!({"kind": "done", "report": report})]))
        }
    }
}

/// Text for a question: one line, cut at a word. Double quotes stay as written: the text form of
/// an answer event is read at the question's tag (see `decide::PAIR`), so they cannot break it.
pub(crate) fn plain(text: &str, max: usize) -> String {
    clip_words(&text.split_whitespace().collect::<Vec<_>>().join(" "), max)
}

/// `text` on one line. Longer than `max` characters, it ends at the last whole sentence that
/// fits; only a text without one is cut at a word.
fn sentences(text: &str, max: usize) -> String {
    let t = plain(text, usize::MAX);
    if t.chars().count() <= max {
        return t;
    }
    let head: String = t.chars().take(max).collect();
    let end = [". ", "! ", "? "]
        .iter()
        .filter_map(|p| head.rfind(p))
        .max();
    match end {
        Some(i) => head[..=i].to_string(),
        None => clip_words(&t, max),
    }
}

/// The longest one finding is shown: a reviewer's `problem` is at most this long.
const WHY_MAX: usize = 300;

/// Why a task came back, in words: every failed requirement and every finding that failed the
/// review (the ledger keeps a review as JSON), each whole, or else the text as it is. The human
/// decides on this text, so it is never one finding of several and never cut inside a sentence.
pub(crate) fn why_text(detail: &str) -> String {
    const SHOWN: usize = 4;
    let Ok(v) = serde_json::from_str::<Value>(detail) else {
        return sentences(detail, WHY_MAX);
    };
    let all: Vec<&Value> = v["findings"].as_array().into_iter().flatten().collect();
    let mut found: Vec<&str> = all
        .iter()
        .filter(|f| f["severity"] != "nit")
        .filter_map(|f| f["problem"].as_str())
        .collect();
    let failed: Vec<&str> = v["criteria"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| {
            !x["result"]
                .as_str()
                .is_some_and(|r| r.eq_ignore_ascii_case("PASS"))
        })
        .map(|c| c["req"].as_str().unwrap_or("?"))
        .collect();
    if found.is_empty() && failed.is_empty() {
        found.extend(all.first().and_then(|f| f["problem"].as_str()));
    }
    let mut parts = vec![];
    match failed.as_slice() {
        [] => {}
        [one] => parts.push(format!("requirement {one} failed")),
        many => parts.push(format!("requirements {} failed", id_list(many))),
    }
    let whole = |p: &str| {
        let mut p = sentences(p, WHY_MAX);
        if !p.ends_with(['.', '…', '!', '?']) {
            p.push('.');
        }
        p
    };
    match found.as_slice() {
        [] => {}
        [one] => parts.push(whole(one)),
        many => {
            let mut list: Vec<String> = many
                .iter()
                .take(SHOWN)
                .enumerate()
                .map(|(i, p)| format!("({}) {}", i + 1, whole(p)))
                .collect();
            if many.len() > SHOWN {
                list.push(format!("And {} more in the ledger.", many.len() - SHOWN));
            }
            parts.push(format!("{} findings: {}", many.len(), list.join(" ")));
        }
    }
    if parts.is_empty() {
        return "the review failed; the ledger has it".into();
    }
    parts.join("; ")
}

/// The sign-off question. The first one carries what is signed, as the approval question carries
/// the plan, and keeps it in `signoff.md`. Once the human has answered one (a name, a refused
/// name, "Not yet"), a later one is short and points at that brief: every byte of a question
/// enters the session's context three times (verdict, tool call, answer).
///
/// What the human must know is in the question, never only in `intro`: how many sign-offs are
/// still needed, from whom, and that a name was refused.
/// The first requirement the human judges that they have not passed at this sign-off.
fn unjudged<'a>(plan: &'a Plan, st: &State) -> Option<&'a plan::Req> {
    let open = |r: &&plan::Req| r.by_human() && !st.judged.contains(&r.id);
    plan.requirements.iter().find(open)
}

/// The sign-off: the human judges each `human` requirement, one question each, and then the
/// names the tier needs are asked.
fn signoff_step(ctx: &Ctx, st: &mut State, plan: &Plan) -> Res<Value> {
    let Some(r) = unjudged(plan, st) else {
        if st.approved.as_ref().map_or(0, |a| a.tier) == 0 {
            signed_off(ctx, st);
            return next_build(ctx, st);
        }
        return signoff_ask(ctx, st, plan);
    };
    let question = format!(
        "{}: {} {} Does it pass? To say what is wrong, type it.",
        r.id,
        plain(&r.text, 400),
        plain(r.judged_by.as_deref().unwrap_or_default(), 600)
    );
    let a = decide::ask(
        ctx,
        st,
        "judge",
        "Your call",
        String::new(),
        &question,
        &[
            ("Pass", "The requirement is met"),
            ("Fail", "Return the tasks that cite it to their workers"),
        ],
    );
    Ok(verdict(st, vec![a]))
}

fn signoff_ask(ctx: &Ctx, st: &mut State, plan: &Plan) -> Res<Value> {
    const HOW: &str = "To sign off, type your name. Otherwise pick an option.";
    const WHAT: &str = "A sign-off is the name you type, recorded with this machine's git and OS \
                        user; lmc cannot verify who typed it.";
    let tier = st.approved.as_ref().map_or(0, |a| a.tier);
    let need = (tier - st.signoffs.len() as i64).max(0) as usize;
    let mut needs = format!(
        "Tier {tier} needs {}",
        n(
            need,
            if st.signoffs.is_empty() {
                "sign-off"
            } else {
                "more sign-off"
            }
        )
    );
    needs += &match (tier > 1, st.signoffs.is_empty()) {
        (false, _) => ".".to_string(),
        (true, true) => " from different people.".to_string(),
        (true, false) => format!(", from someone other than {}.", st.signoffs.join(", ")),
    };
    let file = ctx.work(st).join("signoff.md");
    let (intro, question) = if st.briefed {
        let open = open_findings(&ctx.ledger_of(&st.slug), st).len();
        let refused = st
            .refused
            .as_deref()
            .map(|name| {
                format!(
                    "{} has already signed. A different person must sign. ",
                    plain(name, 80)
                )
            })
            .unwrap_or_default();
        // A refused name is the news, so it leads; then the ask, as in every decision question.
        let question = format!(
            "{refused}{HOW} {needs} What is signed has not changed: {}, {} of {} passed, {}. The full brief is in {}.",
            st.title,
            count(st, "passed").len(),
            n(st.tasks.len(), "task"),
            if open == 0 {
                "no open findings".to_string()
            } else {
                format!("{} not fixed", n(open, "review finding"))
            },
            ctx.rel(&file)
        );
        (String::new(), plain(&question, 1200))
    } else {
        // The file holds every finding. The question holds what fits a pop-up, and names the file.
        let rel = ctx.rel(&file);
        let all = signoff_brief(ctx, st, plan, None, &rel);
        io(
            "write signoff.md",
            fs::write(&file, format!("# Sign-off: {}\n\n{all}\n", st.title)),
        )?;
        // What the human answers comes first: a pop-up cuts the end of a long question. Fewer
        // findings are shown until it fits; the file has every one.
        let ask = format!("{HOW} {needs} {WHAT}");
        let room = QUESTION_MAX - TAG_ROOM - ask.chars().count() - 1;
        let mut brief = String::new();
        for k in (0..=FINDINGS_SHOWN).rev() {
            brief = signoff_brief(ctx, st, plan, Some(k), &rel);
            if brief.chars().count() <= room {
                break;
            }
        }
        (
            "The work passed review.".to_string(),
            format!("{ask}\n{brief}"),
        )
    };
    let a = decide::ask(
        ctx,
        st,
        "signoff",
        "Sign off",
        intro,
        &question,
        &[
            ("Not yet", "Pause the sign-off"),
            ("Replan", "Withdraw approval and change the plan"),
        ],
    );
    Ok(verdict(st, vec![a]))
}

/// How long the session lets `lmc task check` run for a step the human did, in milliseconds.
fn check_timeout(plan: &Plan, id: &str) -> u64 {
    let secs = plan.task(id).and_then(|t| t.timeout).unwrap_or(600);
    (secs * 1000 + 30_000).min(600_000)
}

/// The task check of an irreversible action passed and its review passed: the ledger says that
/// the action ran, who ran it, under which rule, and which check row verified it.
fn record_irreversible(ctx: &Ctx, st: &State, led: &[Value], id: &str, human: bool, chk: &Value) {
    for a in st.rules.iter().filter(|a| a.task.as_deref() == Some(id)) {
        // The human's word that the step is done, and their answer to the Deny-or-Ask question.
        let confirmed = crate::steps::confirmed(led, id)
            .filter(|_| human)
            .map(|r| r["seq"].clone());
        let question = plan::rule_question(&a.action);
        ctx.record(
            &st.slug,
            "irreversible",
            "pass",
            &a.action,
            json!({"task": id, "rule": a.rule, "by": if human { "human" } else { "agent" },
                   "check": chk["seq"], "confirmed": confirmed,
                   "question": st.answers.contains_key(&question).then_some(question)}),
        );
    }
}

/// The longest the baseline may run inside `lmc next`, and the longest a final check runs to
/// show that it can start. `lmc next` runs with a Bash timeout of 600 seconds: the whole step
/// stays under it.
pub(crate) const BASELINE_MAX_SECS: u64 = 480;
const PROBE_SECS: u64 = 15;
const BASELINE_BUDGET_SECS: u64 = 570;

/// True when a task of this feature has started since its `init`: from then on the tree holds
/// work in progress, and the baseline no longer tests the project as it was.
fn any_task_started(led: &[Value]) -> bool {
    led.iter().any(|r| r["gate"] == "task-start")
}

/// True when `cmd` names a file that a task of the plan writes and that does not exist yet: the
/// shell cannot run it before the build (`sh greet.sh` exits 127), and that is expected.
fn names_unbuilt_file(ctx: &Ctx, plan: &Plan, cmd: &str) -> bool {
    let planned: BTreeSet<&str> = plan
        .tasks
        .iter()
        .flat_map(|t| t.files.iter().map(String::as_str))
        .collect();
    cmd.split(|c: char| c.is_whitespace() || ";&|()<>".contains(c))
        .map(|w| w.trim_matches(|c| c == '"' || c == '\''))
        .map(|w| w.trim_start_matches("./"))
        .any(|w| planned.contains(w) && !ctx.tree.join(w).exists())
}

/// The baseline step: after approval, before the first task, lmc runs the plan's `baseline` on
/// the project as it is, and runs each final check once to see that it can start at all (exit
/// 126 or 127 from the shell means it cannot). Each failure is a `baseline` fail row; a passing
/// baseline is a pass row. Returns whether nothing failed.
fn run_baseline(ctx: &Ctx, st: &State, plan: &Plan) -> bool {
    let started = std::time::Instant::now();
    let mut ok = true;
    let base = plan.baseline.as_ref().map(|b| b.check.trim().to_string());
    if let Some(b) = &plan.baseline {
        let secs = b.timeout.unwrap_or(600).min(BASELINE_MAX_SECS);
        let (code, out) = run_shell(&ctx.tree, &b.check, secs);
        let result = if code == 0 { "pass" } else { "fail" };
        ok &= code == 0;
        ctx.record(
            &st.slug,
            "baseline",
            result,
            &if code == 0 {
                String::new()
            } else {
                tail(&out, 20)
            },
            json!({"command": b.check, "exit": code, "head": ctx.head()}),
        );
    }
    for (i, c) in plan.checks.iter().enumerate() {
        // The baseline ran this very command: it can start.
        if base.as_deref() == Some(c.trim()) {
            continue;
        }
        if started.elapsed().as_secs() + PROBE_SECS > BASELINE_BUDGET_SECS {
            break;
        }
        let (code, out) = run_shell(&ctx.tree, c, PROBE_SECS);
        // Any other exit, pass or fail, is expected before the build: no verdict.
        if (code == 126 || code == 127) && !names_unbuilt_file(ctx, plan, c) {
            ok = false;
            ctx.record(
                &st.slug,
                "baseline",
                "fail",
                &tail(&out, 20),
                json!({"command": c, "exit": code, "check": format!("F{}", i + 1)}),
            );
        }
    }
    ok
}

/// The `baseline` fail rows of the latest baseline step.
fn baseline_failures(ctx: &Ctx, st: &State) -> Vec<Value> {
    let Some(run) = &st.baseline_run else {
        return vec![];
    };
    ctx.ledger_of(&st.slug)
        .into_iter()
        .filter(|r| {
            r["gate"] == "baseline"
                && r["result"] == "fail"
                && r["seq"].as_u64().is_some_and(|q| q >= run.since)
        })
        .collect()
}

/// One failure of the baseline step in words: the command, and what went wrong.
fn baseline_failure_line(r: &Value) -> String {
    let cmd = plain(r["command"].as_str().unwrap_or(""), 160);
    let code = r["exit"].as_i64().unwrap_or(1);
    if r["unfinished"] == true {
        return "the baseline step did not finish: `lmc next` was stopped while it ran".into();
    }
    match r["check"].as_str() {
        Some(f) => format!("final check {f} `{cmd}` cannot run (exit {code})"),
        None if code == 124 => format!("the baseline `{cmd}` timed out"),
        None => format!("the baseline `{cmd}` failed (exit {code})"),
    }
}

/// A sentence for the status, the sign-off brief and the report when the human built on a
/// baseline that failed. `None` when it passed, or did not run.
fn baseline_accepted(ctx: &Ctx, st: &State) -> Option<String> {
    if st.baseline_run.as_ref()?.result != "accepted" {
        return None;
    }
    let lines: Vec<String> = baseline_failures(ctx, st)
        .iter()
        .map(baseline_failure_line)
        .collect();
    Some(format!(
        "Before the build, {}; you chose Build anyway.",
        if lines.is_empty() {
            "the baseline failed".to_string()
        } else {
            lines.join("; ")
        }
    ))
}

/// Before the first task of a feature: run the baseline step once, and ask the human when it
/// fails. `None` when the build may go on.
fn baseline_step(ctx: &Ctx, st: &mut State, plan: &Plan) -> Res<Option<Value>> {
    match st.baseline_run.as_ref().map(|b| b.result.as_str()) {
        Some("pass" | "accepted") => return Ok(None),
        Some("fail") => {}
        Some("running") => {
            // An earlier `lmc next` was stopped while the step ran (a Bash timeout): running it
            // again would be stopped again. It is a failure, and the human decides.
            ctx.record(
                &st.slug,
                "baseline",
                "fail",
                "",
                json!({"command": plan.baseline.as_ref().map_or("", |b| b.check.as_str()), "exit": 124, "unfinished": true}),
            );
            if let Some(b) = st.baseline_run.as_mut() {
                b.result = "fail".into();
            }
        }
        _ => {
            // Work in progress may fail the baseline for good reason: once a task has started
            // (an older state, or a replan during the build), the step does not run.
            if any_task_started(&ctx.ledger_of(&st.slug))
                || st.tasks.values().any(|t| t.status != "pending")
            {
                return Ok(None);
            }
            let since = ctx.ledger().len() as u64;
            // Saved before it runs: a call that is killed midway leaves `running`, and the next
            // call asks the human instead of running the step again.
            st.baseline_run = Some(BaselineRun {
                result: "running".into(),
                since,
            });
            ctx.save(st)?;
            let ok = run_baseline(ctx, st, plan);
            st.baseline_run = Some(BaselineRun {
                result: if ok { "pass" } else { "fail" }.into(),
                since,
            });
            if ok {
                return Ok(None);
            }
        }
    }
    // What failed and what it printed are in the question itself: the end of each output, fewer
    // lines of it when the question would not fit the pop-up.
    let failures = baseline_failures(ctx, st);
    // The question is asked again after a resume, when the human may have fixed the project
    // since: it says when the failure was seen, not that the project fails now.
    let seen = failures.first().map_or(String::new(), |r| {
        format!(
            " at {} (ledger row {})",
            r["ts"].as_str().unwrap_or("?"),
            r["seq"].as_u64().unwrap_or(0)
        )
    });
    let lines = |tail: usize| {
        let mut lines = vec![];
        for r in &failures {
            let out: Vec<String> = r["detail"]
                .as_str()
                .unwrap_or("")
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| format!("  {}", plain(l, 160)))
                .collect();
            if out.is_empty() || tail == 0 {
                lines.push(format!("- {}.", baseline_failure_line(r)));
            } else {
                lines.push(format!("- {}. It printed:", baseline_failure_line(r)));
                lines.extend(out[out.len().saturating_sub(tail)..].iter().cloned());
            }
        }
        lines.join("\n")
    };
    // A final check that runs the baseline command fails verify too: Build anyway does not
    // carry the accepted failure past the build.
    let same = same_as_baseline(plan);
    // The choice comes first: a pop-up cuts the end of a long question.
    let mut ask = format!(
        "Retry the baseline, or build anyway? The project failed when lmc ran the baseline{seen}, so no task \
         has run and the build has not started. Fix the project and pick Retry: lmc runs the baseline again. \
         If you have fixed it since, pick Retry now. Or pick Build anyway to accept the failure."
    );
    let mut anyway =
        "Accept the failure; the build starts, and the sign-off and the report say so".to_string();
    if !same.is_empty() {
        let ids = id_list(&same.iter().map(String::as_str).collect::<Vec<_>>());
        ask += &format!(
            " Final check {ids} runs the baseline command: verify runs it after the build and \
             fails until it passes, Build anyway or not."
        );
        anyway += &format!("; {ids} must still pass at verify");
    }
    let mut question = String::new();
    for tail in (0..=8).rev() {
        question = format!("{ask}\n{}", lines(tail));
        if question.chars().count() <= QUESTION_MAX - TAG_ROOM {
            break;
        }
    }
    let a = decide::ask(
        ctx,
        st,
        "baseline",
        "Baseline",
        String::new(),
        &question,
        &[
            (
                "Retry",
                "lmc runs the baseline again: pick it once you have fixed the project",
            ),
            ("Build anyway", anyway.as_str()),
            ("Replan", "Withdraw approval and change the plan"),
            ("Not yet", "Pause"),
        ],
    );
    Ok(Some(verdict(st, vec![a])))
}

/// The final checks (`F1`, …) that run the plan's baseline command.
fn same_as_baseline(plan: &Plan) -> Vec<String> {
    let Some(b) = &plan.baseline else {
        return vec![];
    };
    plan.checks
        .iter()
        .enumerate()
        .filter(|(_, c)| c.trim() == b.check.trim())
        .map(|(i, _)| format!("F{}", i + 1))
        .collect()
}

/// The rows of the final checks that failed in the latest `lmc verify`, in the order they ran:
/// its rows follow one another.
pub(crate) fn last_verify_failures(led: &[Value]) -> Vec<&Value> {
    let Some(end) = led.iter().rposition(|r| r["gate"] == "verify") else {
        return vec![];
    };
    let mut rows: Vec<&Value> = led[..=end]
        .iter()
        .rev()
        .take_while(|r| r["gate"] == "verify")
        .filter(|r| r["result"] == "fail" && r["id"].is_string())
        .collect();
    rows.reverse();
    rows
}

/// Why verify is blocked, for the Blocked question, and what each failing check printed (at most
/// `tail` lines of each). The failing checks are named: the human decides on them, and the
/// session may have printed nothing about them. A failing final check that runs the baseline the
/// human accepted with Build anyway is named too: that acceptance held for the build only.
fn verify_blocked(ctx: &Ctx, st: &State, plan: &Plan, tail: usize) -> (String, String) {
    let led = ctx.ledger_of(&st.slug);
    let rows = last_verify_failures(&led);
    let failed: Vec<&str> = rows.iter().filter_map(|r| r["id"].as_str()).collect();
    // The worktree's pre-merge gate runs only after every check of the plan passed.
    let gate_only = failed == ["GATE"];
    let mut why = match failed.len() {
        _ if gate_only => {
            "The worktree's pre-merge gate (`wt hook pre-merge`) fails while every task check and \
                           every final check passes."
                .to_string()
        }
        0 => "A final check fails while every task check passes.".to_string(),
        1 => format!(
            "Final check {} fails while every task check passes.",
            failed[0]
        ),
        _ => format!(
            "Final checks {} fail while every task check passes.",
            id_list(&failed)
        ),
    };
    why += if gate_only {
        " Fix what it reports (replan) or the environment: lmc skips no gate and changes none."
    } else {
        " Fix the plan's final checks (replan) or the environment."
    };
    if st
        .baseline_run
        .as_ref()
        .is_some_and(|b| b.result == "accepted")
    {
        let all = same_as_baseline(plan);
        let same: Vec<&str> = all
            .iter()
            .map(|f| f.as_str())
            .filter(|f| failed.contains(f))
            .collect();
        if let (false, Some(b)) = (same.is_empty(), &plan.baseline) {
            why += &format!(
                " {} runs the baseline `{}`, which failed before the build; you chose Build anyway, \
                 which let the build start but does not let a final check fail.",
                id_list(&same),
                plain(&b.check, 160)
            );
        }
    }
    let mut printed = vec![];
    for r in &rows {
        let id = r["id"].as_str().unwrap_or("?");
        let cmd = plain(r["check"].as_str().unwrap_or(""), 100);
        let out: Vec<String> = r["detail"]
            .as_str()
            .unwrap_or("")
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| format!("  {}", plain(l, 200)))
            .collect();
        if out.is_empty() || tail == 0 {
            printed.push(format!("- {id} `{cmd}`."));
        } else {
            printed.push(format!("- {id} `{cmd}` printed:"));
            printed.extend(out[out.len().saturating_sub(tail)..].iter().cloned());
        }
    }
    (why, printed.join("\n"))
}

fn next_building(ctx: &Ctx, st: &mut State, plan: &Plan) -> Res<Value> {
    if let Some(v) = baseline_step(ctx, st, plan)? {
        return Ok(v);
    }
    crate::faults::reopen_owners(ctx, st, plan);
    crate::faults::batch_baseline(ctx, st, plan);
    if crate::auto::on() {
        crate::auto::retry_stuck(ctx, st, plan);
    }
    let led = ctx.ledger_of(&st.slug);
    let mut actions = vec![];
    // Tasks left to an agent that may still be at work (`State::awaiting`): all of them, and
    // those of them whose agent is a reviewer. `sent` are the tasks this call sends an agent for.
    let (mut left, mut reviews, mut sent): (Vec<String>, Vec<String>, Vec<String>) =
        Default::default();
    for id in count(st, "in_progress") {
        let s = st.tasks[&id].clone();
        let human = plan.task(&id).is_some_and(|t| t.by_human());
        let latest = last(&led, "task-check", &id, s.start);
        let chk = latest.filter(|r| r["result"] == "pass");
        // A worker that was cut off did not fail: the task starts again and no return is
        // counted. Only once for each cut: the `task-resume` row is the new mark.
        let mark = last(&led, "task-resume", &id, s.start)
            .and_then(|r| r["seq"].as_u64())
            .or(s.start);
        if let Some(chk) = chk {
            match last(&led, "review", &id, chk["seq"].as_u64()) {
                Some(rev) if rev["result"] == "pass" => {
                    st.review_sent.remove(&id);
                    st.review_mark.remove(&id);
                    st.tasks.get_mut(&id).unwrap().status = "passed".into();
                    ctx.record(&st.slug, "task-done", "pass", "", json!({"task": id}));
                    record_irreversible(ctx, st, &led, &id, human, chk);
                    drop_patches(ctx, st, Some(&id));
                }
                Some(rev) => {
                    st.review_sent.remove(&id);
                    st.review_mark.remove(&id);
                    let detail = rev["detail"].as_str().unwrap_or("").to_string();
                    bounce(ctx, st, &id, &detail);
                    drop_patches(ctx, st, Some(&id));
                }
                // The worker's SubagentStop hook records its report. No report after a passing
                // check: the worker was cut off between the two. The pass counts only for the
                // files it saw, so the check runs again when they have changed since; otherwise
                // the review goes on, and a row says why the task has no report.
                //
                // Unless the worker may still be at work (`agent_state`): a check that passed is
                // not its end, and it may run the check again before it reports.
                None if !human && last(&led, "task-report", &id, s.start).is_none() => {
                    let files = plan.task(&id).map(|t| t.files.clone()).unwrap_or_default();
                    if let Agent::AtWork = agent_state(ctx, st, &led, &id, mark, "task-wait") {
                        st.awaiting.insert(id.clone());
                        left.push(id.clone());
                    } else if chk["files_sha"].as_str()
                        == Some(
                            files_hash(&crate::experiment::at(ctx, st, plan, &id), &files).as_str(),
                        )
                    {
                        ctx.record(
                            &st.slug,
                            "task-report",
                            "fail",
                            NO_REPORT,
                            json!({"task": id, "by": "lmc"}),
                        );
                        match review_step(ctx, st, plan, &led, &id, &mut left)? {
                            Some(a) => {
                                sent.push(id.clone());
                                actions.push(a);
                            }
                            None => reviews.push(id.clone()),
                        }
                    } else {
                        actions.push(run(
                            cli(st, &format!("task check {id}")),
                            check_timeout(plan, &id),
                        ));
                    }
                }
                None => match review_step(ctx, st, plan, &led, &id, &mut left)? {
                    Some(a) => {
                        sent.push(id.clone());
                        actions.push(a);
                    }
                    None => reviews.push(id.clone()),
                },
            }
        } else if human {
            match latest {
                // The human said the step is done and its check fails: the step is theirs again,
                // and the next question says what the check printed. No return is counted.
                Some(_) => {
                    let s = st.tasks.get_mut(&id).unwrap();
                    s.status = "pending".into();
                    s.start = None;
                    s.dispatched = false;
                }
                None => actions.push(run(
                    cli(st, &format!("task check {id}")),
                    check_timeout(plan, &id),
                )),
            }
        } else if s.dispatched {
            // The worker has no passing check: what became of it says `agent_state`.
            match agent_state(ctx, st, &led, &id, mark, "task-wait") {
                state @ (Agent::Gone | Agent::Again) => {
                    ctx.record(
                        &st.slug,
                        "task-resume",
                        "pass",
                        if let Agent::Gone = state {
                            "the worker was not started or was cut off before a passing check; the task starts again and no return is counted"
                        } else {
                            "the human ran the build again and the worker had given no result; the task starts again and no return is counted"
                        },
                        json!({"task": id}),
                    );
                    sent.push(id.clone());
                    actions.push(worker_action(
                        &led,
                        st,
                        plan,
                        &id,
                        Some((
                            AGAIN,
                            "an earlier worker of this task was not started or was cut off before its check passed. The \
                             task's files may hold its unfinished work: read them before you write",
                        )),
                    ));
                }
                Agent::AtWork => {
                    st.awaiting.insert(id.clone());
                    left.push(id.clone());
                }
                Agent::Ended => bounce(ctx, st, &id, "the worker ended without a passing check"),
            }
        } else {
            st.tasks.get_mut(&id).unwrap().dispatched = true;
            sent.push(id.clone());
            actions.push(worker_action(&led, st, plan, &id, None));
        }
    }
    st.awaiting.retain(|id| left.contains(id));
    crate::batch::park(ctx, st, plan);
    // A cut takes tasks out of the state, and the plan read before it still has them.
    let pruned;
    let plan = if crate::experiment::cut_stuck(ctx, st, plan)? {
        for ids in [&mut left, &mut reviews, &mut sent] {
            ids.retain(|id| st.tasks.contains_key(id));
        }
        pruned = load_plan(ctx, st)?;
        &pruned
    } else {
        plan
    };
    // The rows this call wrote count from here on: a task returned just now is a retry, and the
    // question about a stuck task quotes the review that made it stuck, not the one before.
    let led = ctx.ledger_of(&st.slug);
    for id in ready_batch(plan, st) {
        // After a human Retry the counter is 0 and the attempt is still a retry.
        let retry = st.tasks[&id].returns > 0 || !failures(&led, &id).is_empty();
        let seq = ctx.record(&st.slug, "task-start", "pass", "", json!({"task": id}));
        let s = st.tasks.get_mut(&id).unwrap();
        s.status = "in_progress".into();
        s.start = Some(seq);
        s.dispatched = true;
        let waited = s.waits.take();
        // What the human decided when the task was stuck goes with the attempt.
        let note = match (retry, s.decision.is_some()) {
            _ if waited.is_some() => Some((
                "This task starts again",
                "it was blocked by a fault in a file of another task, and that task has passed again since. The \
                 task's files may hold unfinished work: read them before you write. `last_failure` and `decision` \
                 in the task JSON, when present, still hold",
            )),
            (true, false) => Some((
                RETRY,
                "the previous attempt failed; `last_failure` in the task JSON says why",
            )),
            (true, true) => Some((
                RETRY,
                "the previous attempt failed; `last_failure` in the task JSON says why, and `decision` is what the \
                 human decided about it: follow it",
            )),
            (false, true) => Some((
                RETRY,
                "the task was stuck; `decision` in the task JSON is what the human decided: follow it",
            )),
            (false, false) => None,
        };
        sent.push(id.clone());
        actions.push(worker_action(&led, st, plan, &id, note));
    }
    // A lead step waits for no agent: the human is asked with the workers this call sends.
    let lead: Vec<String> = ready_human(plan, st)
        .into_iter()
        .filter(|id| plan.task(id).is_some_and(|t| t.lead))
        .collect();
    if !lead.is_empty() {
        actions.push(build_ask(ctx, st, plan, &led, &lead, "lead"));
    }
    // While a task waits for an agent that may be at work, the agents do not hand back together:
    // the hand-back of one wakes the coordinator while the others work on. An agent sent now
    // waits the same way, so that hand-back does not send it a second time.
    if !left.is_empty() {
        st.awaiting.extend(sent);
    }
    write_diagram_quiet(ctx, st, plan);
    if !actions.is_empty() {
        return Ok(verdict(st, actions));
    }
    if !left.is_empty() {
        return Ok(wait_verdict(st, &left, &reviews));
    }
    if st.tasks.values().all(TaskState::settled) {
        return Ok(verify_step(ctx, st));
    }
    if let Some(mut a) = crate::batch::ask(ctx, st, plan, &led) {
        if crate::auto::on() {
            // Only the human can say what to do with a file that lmc cannot put back.
            if let Err(b) = crate::batch::eject(ctx, st, plan) {
                a["intro"] = json!(b.reason);
                return Ok(verdict(st, vec![a]));
            }
            st.close();
            let what = "The parked items are left out of this batch; `ejected.md` lists them.";
            crate::auto::record(ctx, st, "parked", what, None);
            let left = load_plan(ctx, st)?;
            return next_building(ctx, st, &left);
        }
        return Ok(verdict(st, vec![a]));
    }
    // The human's own steps come when no agent has work left: they are asked once for every step
    // that is ready, not once per step while workers still run.
    let mine = ready_human(plan, st);
    // Nothing waits for them any more: the pull request lists them, and the build goes on.
    let only_mine = st
        .tasks
        .iter()
        .all(|(id, s)| s.settled() || mine.contains(id));
    if crate::auto::on() && only_mine && mine.iter().all(|id| crate::steps::leaf(plan, id)) {
        crate::steps::skip(ctx, st, &mine);
        return Ok(verify_step(ctx, st));
    }
    let a = build_ask(ctx, st, plan, &led, &mine, "manual");
    Ok(verdict(st, vec![a]))
}

/// What the build waits for from the human, in one pop-up: the stuck tasks first, because an answer
/// there can start agents again at once, and then their own steps `mine`.
fn build_ask(
    ctx: &Ctx,
    st: &mut State,
    plan: &Plan,
    led: &[Value],
    mine: &[String],
    kind: &str,
) -> Value {
    const STUCK: [(&str, &str); 4] = [
        (
            "Retry",
            "Start each stuck task again; first do what a blocked task waits for",
        ),
        ("Replan", "Withdraw approval and change the plan"),
        ("Abandon", "End the feature"),
        ("Not yet", "Pause"),
    ];
    let stuck = stuck_question(st, led);
    let room = ASK_MAX - usize::from(stuck.is_some());
    let steps = match mine {
        [] => vec![],
        _ => crate::steps::questions(ctx, st, plan, led, mine, kind, room),
    };
    let mut asks = vec![];
    if let Some(prompt) = &stuck {
        asks.push(decide::Ask {
            kind: "stuck",
            about: None,
            header: "Stuck tasks",
            prompt,
            options: &STUCK,
        });
    }
    asks.extend(steps.iter().map(|s| s.ask()));
    decide::popup(ctx, st, &asks)
}

/// The question about the stuck tasks, when there is one. The list is in the question: the human
/// must see which tasks are stuck and why, whatever the session printed before it asked.
fn stuck_question(st: &State, led: &[Value]) -> Option<String> {
    let stuck: Vec<String> = st
        .tasks
        .iter()
        .filter(|(_, s)| s.status == "escalated" || s.status == "blocked")
        .map(|(id, s)| {
            let why = led
                .iter()
                .rev()
                .find(|r| {
                    r["task"] == id.as_str()
                        && (r["gate"] == "task-done"
                            || r["gate"] == "task-blocked"
                            || r["gate"] == "task-return")
                })
                .and_then(|r| r["detail"].as_str())
                .map(why_text)
                .unwrap_or_default();
            let what = if s.status == "blocked" {
                "is blocked".to_string()
            } else {
                // Every return the ledger has: a Retry starts the cap's counter again, not this.
                format!(
                    "was returned {}",
                    n(returns_total(led, id).max(s.returns as usize), "time")
                )
            };
            if why.is_empty() {
                format!("- {id} {what}.")
            } else {
                format!("- {id} {what}: {why}")
            }
        })
        .collect();
    if stuck.is_empty() {
        return None;
    }
    let head = if stuck.len() == 1 {
        "1 task is stuck:".to_string()
    } else {
        format!("{} tasks are stuck:", stuck.len())
    };
    Some(decide::listed(
        &head,
        &stuck,
        "How should the build continue? If a task waits for your decision, type it.",
        QUESTION_MAX - TAG_ROOM,
    ))
}

/// The uses of an answer the human typed in place of an option.
const RETRY_WITH: &str = "Retry with it";
const REPLAN_WITH: &str = "Replan with it";
const NOTE_IT: &str = "Note it and go on";
/// The most of a typed answer its question quotes; lmc keeps and passes on the whole text.
const TYPED_MAX: usize = 400;

/// The kinds of question about stuck tasks, and about the human's own steps.
const ON_STUCK: [&str; 2] = ["stuck", "parked"];
const ON_STEPS: [&str; 3] = ["manual", "lead", crate::steps::STILL];

/// What "Retry with it" does after a typed answer to the questions `on`. `None`: there is nothing to
/// try again.
fn retry_means(st: &State) -> Option<&'static str> {
    let on = |kinds: &[&str]| st.typed_on.iter().any(|k| kinds.contains(&k.as_str()));
    if on(&ON_STUCK) {
        Some("Start each stuck task again; its worker and reviewer get your words as your decision")
    } else if on(&ON_STEPS) {
        Some("Check the steps you name, or all of them; the reviewer gets your words as your decision")
    } else if on(&["baseline"]) {
        Some("Run the baseline again; your words are noted")
    } else if on(&["stop"]) && st.phase == "verifying" {
        Some("Run the final checks again; your words are noted")
    } else {
        None
    }
}

/// The human typed words in place of an option: one question asks how lmc uses them.
fn typed_ask(ctx: &Ctx, st: &mut State, text: &str) -> Value {
    let mut options = vec![
        (
            REPLAN_WITH,
            "Withdraw approval; the planner changes the plan as your words say",
        ),
        (
            NOTE_IT,
            "Every later worker and reviewer reads it, and the question comes again if it is still open",
        ),
        ("Pause", "Change nothing now; lmc keeps your words"),
    ];
    if let Some(does) = retry_means(st) {
        options.insert(0, (RETRY_WITH, does));
    }
    let question = format!(
        "You typed: \"{}\" How should lmc use it?",
        sentences(text, TYPED_MAX)
    );
    let a = decide::ask(
        ctx,
        st,
        "typed",
        "Your answer",
        String::new(),
        &question,
        &options,
    );
    verdict(st, vec![a])
}

/// A failed review or a worker that stopped without a pass: return the task, escalate at the cap.
pub(crate) fn bounce(ctx: &Ctx, st: &mut State, id: &str, detail: &str) {
    let s = st.tasks.get_mut(id).unwrap();
    s.returns += 1;
    s.dispatched = false;
    s.start = None;
    s.status = if s.returns >= RETURNS_CAP {
        "escalated"
    } else {
        "pending"
    }
    .into();
    let returns = s.returns;
    ctx.record(
        &st.slug,
        "task-done",
        "fail",
        detail,
        json!({"task": id, "returns": returns}),
    );
}

/// Show task status in the diagram. A drawing lmc did not lay out (the drawio skill's) is kept
/// and only its task nodes are recoloured; lmc's own layout is redrawn.
fn write_diagram_quiet(ctx: &Ctx, st: &State, plan: &Plan) {
    let path = ctx.work(st).join("plan.drawio");
    let body = match fs::read_to_string(&path) {
        Ok(xml) if !xml.contains(diagram::LMC_HOST) && diagram::check(&xml, plan).is_empty() => {
            diagram::recolour(&xml, plan, st)
        }
        _ => diagram::render(plan, st, &[]),
    };
    let _ = fs::write(path, body);
}

fn next_final(ctx: &Ctx, st: &mut State, plan: &Plan) -> Res<Value> {
    let led = ctx.ledger_of(&st.slug);
    let Some(rev) = last(&led, "review", "FINAL", st.verify_seq) else {
        let mut left = vec![];
        let a = review_step(ctx, st, plan, &led, "FINAL", &mut left)?;
        st.awaiting.retain(|id| left.contains(id));
        return Ok(match a {
            Some(a) => verdict(st, vec![a]),
            None => wait_verdict(st, &left, &left),
        });
    };
    st.awaiting.remove("FINAL");
    st.review_mark.remove("FINAL");
    st.review_sent.remove("FINAL");
    // The review is recorded: nothing reads its diff again.
    drop_patches(ctx, st, Some("FINAL"));
    if rev["result"] == "pass" {
        let tier = st.approved.as_ref().map_or(0, |a| a.tier);
        ctx.record(
            &st.slug,
            "final",
            "pass",
            &format!("tier {tier}"),
            json!({}),
        );
        // The pull request is where the human judges the work: no sign-off comes before it.
        let auto = crate::auto::on() && !plan.is_experiment();
        if auto && crate::deliver::possible(ctx) {
            st.phase = crate::deliver::PHASE.into();
            st.map_at = None;
            st.delivery = None;
        } else if auto || (tier == 0 && !plan.requirements.iter().any(plan::Req::by_human)) {
            finish(ctx, st);
        } else {
            st.phase = "signoff".into();
            st.briefed = false;
            st.refused = None;
            st.judged.clear();
        }
        write_diagram_quiet(ctx, st, plan);
        return next_build(ctx, st);
    }
    let detail = rev["detail"].as_str().unwrap_or("").to_string();
    let mut reopen: Vec<String> = rev["reopen"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .filter(|t| st.tasks.contains_key(t))
                .collect()
        })
        .unwrap_or_default();
    if reopen.is_empty() && crate::auto::on() {
        reopen = crate::auto::reopened(ctx, st, plan, rev);
    }
    // Once per failed review: `lmc next` may run again while the human's decision is open.
    let noted = led
        .iter()
        .any(|r| r["gate"] == "final" && r["seq"].as_u64() > rev["seq"].as_u64());
    if !noted {
        ctx.record(
            &st.slug,
            "final",
            "fail",
            &detail,
            json!({"reopen": reopen}),
        );
    }
    if reopen.is_empty() {
        return Ok(stop_ask(
            ctx,
            st,
            &format!(
                "The final review failed without naming a task to reopen: {}",
                why_text(&detail)
            ),
            "",
            false,
        ));
    }
    for id in &reopen {
        bounce(ctx, st, id, &detail);
    }
    st.phase = "building".into();
    next_building(ctx, st, plan)
}

/// The latest review row of every task and of FINAL, in that order.
fn latest_reviews<'a>(led: &'a [Value], st: &State) -> Vec<&'a Value> {
    st.tasks
        .keys()
        .map(String::as_str)
        .chain(["FINAL"])
        .filter_map(|id| last(led, "review", id, None))
        .collect()
}

/// The findings the latest reviews left open: a review passes with nits, and nobody fixes them.
/// A remark two reviews made about the same file in the same words is listed once.
pub(crate) fn open_findings(led: &[Value], st: &State) -> Vec<Value> {
    let mut out = vec![];
    let mut seen = BTreeSet::new();
    for r in latest_reviews(led, st) {
        for f in r["findings"].as_array().into_iter().flatten() {
            let words: String = f["problem"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect();
            if !seen.insert((f["path"].as_str().unwrap_or("").to_string(), words)) {
                continue;
            }
            out.push(
                json!({"task": r["task"], "severity": f["severity"], "problem": f["problem"],
                            "path": f["path"], "line": f["line"]}),
            );
        }
    }
    out
}

/// The most open findings the sign-off question prints in full. `signoff.md` has no limit.
const FINDINGS_SHOWN: usize = 6;

/// What the human signs: tasks, verify, review verdicts, the irreversible actions that ran, and
/// every open finding once, on a line of its own.
///
/// `shown` is the most findings printed in full: `None` (signoff.md) prints every one. The
/// question prints the first `FINDINGS_SHOWN`; for the rest it says how many each task has and
/// that `full` (signoff.md) holds them, so the human knows what to read before signing.
fn signoff_brief(ctx: &Ctx, st: &State, plan: &Plan, shown: Option<usize>, full: &str) -> String {
    let led = ctx.ledger_of(&st.slug);
    let mut s = format!(
        "{}: {} of {} passed",
        st.title,
        count(st, "passed").len(),
        n(st.tasks.len(), "task")
    );
    // Counted from the ledger: the state's counter starts again at a Retry and at a new approval.
    let returned: Vec<String> = st
        .tasks
        .keys()
        .map(|id| (id, returns_total(&led, id)))
        .filter(|(_, count)| *count > 0)
        .map(|(id, count)| format!("{id} returned {}", n(count, "time")))
        .collect();
    if !returned.is_empty() {
        s += &format!(" ({})", returned.join(", "));
    }
    s.push('.');
    let open: Vec<String> = crate::steps::left_open(st, plan)
        .iter()
        .map(|t| {
            let text = |k: &str| t[k].as_str().unwrap_or("").to_string();
            format!("{} {}", text("id"), plain(&text("title"), 120))
        })
        .collect();
    if !open.is_empty() {
        s += &format!(
            " You left {} open: {}.",
            n(open.len(), "step"),
            open.join("; ")
        );
    }
    if plan.is_batch() {
        s += &crate::batch::signed(ctx, st, plan);
    }
    if plan.is_experiment() {
        s += &crate::experiment::signed(st, plan);
    }
    if let Some(b) = baseline_accepted(ctx, st) {
        s += &format!(" {b}");
    }
    let (replans, changed) = replan_history(&led);
    if replans > 0 {
        s += &format!(
            " The plan was changed {} after its first approval{}.",
            n(replans, "time"),
            match changed.as_slice() {
                [] => String::new(),
                [one] => format!(" (your change {one})"),
                many => format!(" (your changes {})", id_list(many)),
            }
        );
    }
    if let Some(v) = st
        .verify_seq
        .and_then(|seq| led.iter().find(|r| r["seq"].as_u64() == Some(seq)))
    {
        s += &format!(" Verify passed: {}.", v["detail"].as_str().unwrap_or(""));
    }
    let verdicts: Vec<String> = latest_reviews(&led, st)
        .iter()
        .map(|r| {
            format!(
                "{} {}",
                r["task"].as_str().unwrap_or("?"),
                r["result"].as_str().unwrap_or("?").to_uppercase()
            )
        })
        .collect();
    s += &format!(" Reviews: {}.", verdicts.join(", "));
    // The latest `irreversible` row of each task: who ran the action that cannot be undone.
    let ran: Vec<String> = st
        .tasks
        .keys()
        .filter_map(|id| last(&led, "irreversible", id, None))
        .map(|r| {
            format!(
                "{} by {}",
                r["task"].as_str().unwrap_or("?"),
                if r["by"] == "human" {
                    "a human"
                } else {
                    "an agent"
                }
            )
        })
        .collect();
    if !ran.is_empty() {
        s += &format!("\nIrreversible actions done: {}.", ran.join(", "));
    }
    if let Some(x) = &plan.exposure {
        s += &format!(
            "\nTo turn it off, you run `{}`: lmc never runs it.",
            plain(&x.kill, 200)
        );
    }
    // What no check proves comes first: it is what the human's name stands for.
    let hard: Vec<String> = plan
        .requirements
        .iter()
        .filter(|r| r.hard())
        .map(|r| {
            let by = if r.by_human() {
                "you judged it met".to_string()
            } else {
                format!(
                    "{} proves it after the build",
                    r.verify.as_deref().unwrap_or_default()
                )
            };
            format!("\n- {} ({by}): {}", r.id, plain(&r.text, 160))
        })
        .collect();
    if !hard.is_empty() {
        s += &format!(
            "\nNo check proves {}:{}",
            n(hard.len(), "requirement"),
            hard.concat()
        );
    }
    let findings = open_findings(&led, st);
    if findings.is_empty() {
        s += if hard.is_empty() {
            " No open findings."
        } else {
            "\nNo open findings."
        };
    } else {
        s += &format!("\n{} not fixed:", n(findings.len(), "review finding"));
        let shown = shown.unwrap_or(findings.len());
        for f in findings.iter().take(shown) {
            let at = match (f["path"].as_str(), f["line"].as_u64()) {
                (Some(p), Some(l)) => format!(" {p}:{l}"),
                (Some(p), None) => format!(" {p}"),
                _ => String::new(),
            };
            // The finding as the hook stored it, in full: the human reads it before signing.
            s += &format!(
                "\n- [{} {}{at}] {}",
                f["task"].as_str().unwrap_or("?"),
                f["severity"].as_str().unwrap_or("finding"),
                f["problem"].as_str().unwrap_or("").trim()
            );
            if !s.ends_with(['.', '…', '!', '?']) {
                s.push('.');
            }
        }
        if findings.len() > shown {
            // In the order of the list above, each task once.
            let mut rest: Vec<(&str, usize)> = vec![];
            for f in &findings[shown..] {
                let task = f["task"].as_str().unwrap_or("?");
                match rest.iter_mut().find(|(t, _)| *t == task) {
                    Some((_, count)) => *count += 1,
                    None => rest.push((task, 1)),
                }
            }
            let rest: Vec<String> = rest.iter().map(|(t, c)| format!("{t}: {c}")).collect();
            s += &format!(
                "\nAnd {} more ({}), not shown here. Read them in {full} before you sign.",
                findings.len() - shown,
                rest.join(", ")
            );
        }
    }
    s += &format!(
        "\nChecks prove {} of {}.",
        plan.requirements.iter().filter(|r| !r.hard()).count(),
        n(plan.requirements.len(), "requirement")
    );
    // High risk and easy to verify: the human reviews the evidence, one line per requirement.
    if plan.tier() >= 2 && hard.is_empty() {
        let lines = evidence_lines(st, plan, &led);
        let shown = shown.unwrap_or(lines.len()).min(lines.len());
        s += &lines[..shown].concat();
        if lines.len() > shown {
            s += &format!("\nAnd {} more in {full}.", lines.len() - shown);
        }
    } else {
        let evidence: Vec<&str> = plan
            .tasks
            .iter()
            .flat_map(|t| t.evidence.iter().map(String::as_str))
            .collect();
        if !evidence.is_empty() {
            s += &format!("\nEvidence the checks wrote: {}.", evidence.join(", "));
        }
    }
    s + &format!("\nLedger: {}.", ctx.rel(&ctx.ledger_path()))
}

/// One line per requirement: the check that proves it, the check's result, the hash of the
/// files it ran on, and the evidence it wrote. A global requirement is proven by the final checks.
fn evidence_lines(st: &State, plan: &Plan, led: &[Value]) -> Vec<String> {
    let sha = |r: &Value| {
        r["files_sha"]
            .as_str()
            .unwrap_or("?")
            .chars()
            .take(12)
            .collect::<String>()
    };
    let proof = |row: Option<&Value>| match row {
        Some(r) => format!("{}, files {}", r["result"].as_str().unwrap_or("?"), sha(r)),
        None => "not run".to_string(),
    };
    let verify = st
        .verify_seq
        .and_then(|seq| led.iter().find(|r| r["seq"].as_u64() == Some(seq)));
    let of_task = |t: &plan::Task| {
        let check = if t.check.chars().count() <= BRIEF_CHECK_MAX && !t.check.contains('\n') {
            format!("`{}`", t.check)
        } else {
            "check in plan.md".to_string()
        };
        let mut s = format!(
            "{} {check} {}",
            t.id,
            proof(last(led, "task-check", &t.id, None))
        );
        if !t.evidence.is_empty() {
            s += &format!(", evidence {}", t.evidence.join(", "));
        }
        s
    };
    plan.requirements
        .iter()
        .map(|r| {
            let by: Vec<String> = plan
                .tasks
                .iter()
                .filter(|t| t.req.contains(&r.id))
                .map(of_task)
                .collect();
            if by.is_empty() {
                format!("\n- {}: the final checks {}", r.id, proof(verify))
            } else {
                format!("\n- {}: {}", r.id, by.join("; "))
            }
        })
        .collect()
}

/// How often the human withdrew an approval, and the changes they asked for after the first time.
fn replan_history(led: &[Value]) -> (usize, Vec<&str>) {
    let rows: Vec<&Value> = led.iter().filter(|r| r["gate"] == "replan").collect();
    let Some(first) = rows.first().and_then(|r| r["seq"].as_u64()) else {
        return (0, vec![]);
    };
    let changed = led
        .iter()
        .filter(|r| r["gate"] == "change" && r["seq"].as_u64().unwrap_or(0) > first)
        .filter_map(|r| r["question"].as_str())
        .collect();
    (rows.len(), changed)
}

fn report(ctx: &Ctx, st: &State) -> Value {
    let led = ctx.ledger_of(&st.slug);
    let (replans, changed) = replan_history(&led);
    let reviews: Vec<Value> = led
        .iter()
        .filter(|r| r["gate"] == "review")
        .map(|r| json!({"task": r["task"], "result": r["result"]}))
        .collect();
    // lmc commits nothing: the report names what is left in the working tree for the human. A
    // deleted file is named as deleted, not as "changed or new".
    let plan = load_plan(ctx, st).unwrap_or_default();
    let planned: BTreeSet<String> = plan.files().into_iter().collect();
    // A file that was uncommitted when the feature began, and that no task lists, is not this
    // feature's: an earlier feature left it, or the human did.
    let dirty = ctx.dirty();
    let (earlier, all): (Vec<String>, Vec<String>) = changed_files(ctx, st, &dirty)
        .into_iter()
        .partition(|f| st.earlier.contains(f) && !planned.contains(f));
    let deleted = deleted_files(ctx, &all);
    // A file no task lists is not the planned work: a check wrote it (bytecode, a cache), or it
    // was there before. It is named apart, so the list of the work is the work.
    let (files, other): (Vec<String>, Vec<String>) = all
        .iter()
        .filter(|f| !deleted.contains(f))
        .cloned()
        .partition(|f| planned.is_empty() || planned.contains(f));
    let left = |files: &[String]| files.iter().filter(|f| dirty.contains(f)).count();
    let committed = all.len() - left(&all);
    let are = |count: usize, what: &str| {
        if count == 1 {
            format!("1 file is {what}")
        } else {
            format!("{count} files are {what}")
        }
    };
    let commit = if ctx.git(&["rev-parse", "--git-dir"]).is_none() {
        "This folder is not a git repository; nothing was committed.".to_string()
    } else if left(&all) == 0 && earlier.is_empty() {
        match committed {
            0 => "The working tree has no uncommitted change.".to_string(),
            n => format!(
                "{} during the build, and nothing is left to commit.",
                are(n, "committed")
            ),
        }
    } else {
        let mut parts = vec![];
        if left(&files) > 0 {
            parts.push(are(left(&files), "changed or new"));
        }
        if left(&deleted) > 0 {
            parts.push(are(left(&deleted), "deleted"));
        }
        if left(&other) > 0 {
            parts.push(are(
                left(&other),
                "in no task's list (`other_files`: for example what a check wrote)",
            ));
        }
        if !earlier.is_empty() {
            parts.push(are(
                earlier.len(),
                "from before this feature began (`earlier_files`: not its work)",
            ));
        }
        let list = match parts.split_last() {
            Some((last, rest)) if rest.len() > 1 => format!("{} and {last}", rest.join(", ")),
            _ => parts.join(" and "),
        };
        let place = crate::worktree::split(st)
            .map(|w| format!(" They are in the git worktree {}.", w.path))
            .unwrap_or_default();
        let before = match committed {
            0 => "Nothing is committed: lmc never commits.".to_string(),
            n => format!(
                "{} during the build, and not the rest: lmc never commits.",
                are(n, "committed")
            ),
        };
        format!("{before} {list}; review and commit them yourself.{place}")
    };
    let mut v = json!({
        "title": st.title, "abandoned": st.abandoned,
        // Returns as the ledger counts them: the state's counter starts again at a Retry and at
        // a new approval, and would understate the run.
        "tasks": st.tasks.iter().map(|(k, s)| json!({"id": k, "status": s.status, "returns": returns_total(&led, k)})).collect::<Vec<_>>(),
        "reviews": reviews, "findings": open_findings(&led, st), "signoffs": st.signoffs,
        "files": files, "deleted": deleted, "commit": commit,
        "ledger": ctx.rel(&ctx.ledger_path()),
        "diagram": ctx.rel(&ctx.work(st).join("plan.drawio")),
    });
    if let Some(w) = crate::worktree::summary(ctx, st, &led) {
        v["worktree"] = w;
    }
    if !other.is_empty() {
        v["other_files"] = json!(other);
    }
    if !earlier.is_empty() {
        v["earlier_files"] = json!(earlier);
    }
    if replans > 0 {
        v["replans"] = json!(replans);
        v["changes"] = json!(changed);
    }
    if let Some(b) = baseline_accepted(ctx, st) {
        v["baseline"] = json!(b);
    }
    let open = crate::steps::left_open(st, &plan);
    if !open.is_empty() {
        v["open_steps"] = json!(open);
    }
    let notes = human_notes(&led);
    if !notes.is_empty() {
        v["notes"] = json!(notes);
    }
    crate::repos::report(ctx, st, &mut v);
    crate::deliver::report(st, &mut v);
    let decided = crate::auto::decisions(&led);
    if !decided.is_empty() {
        v["decided"] = json!(decided);
    }
    crate::batch::report(ctx, st, &mut v);
    crate::experiment::report(ctx, st, &mut v);
    v
}

// ------------------------------------------------------------------ plan-phase commands

/// PostToolUse on AskUserQuestion, before approval: record the human's answers to the plan's open
/// questions as `human` rows. There is no command for this, so no model types an answer.
///
/// A question is matched by its exact text: an answer counts only for a question the human saw
/// as lmc issued it. A picked option is recorded as the planner wrote it in full; typed text is
/// recorded as typed. Returns whether the state changed, and what Claude must be told when the
/// event answered questions but none of them is an open plan question.
fn record_plan_answers(ctx: &Ctx, st: &mut State, ev: &Value) -> (bool, Option<String>) {
    let Ok((plan, _)) = read_plan(ctx, st) else {
        return (false, None);
    };
    let (errors, open, _) = triage(ctx, st, &plan);
    if !errors.is_empty() || open.is_empty() {
        return (false, None);
    }
    let (mut changed, mut unread) = (false, vec![]);
    // The text the pop-up showed (`asked`), read before an answer moves the count on. The
    // planner's own text counts too: a session that began before the count was in the question
    // asked it that way.
    let shown = asked(st, &open);
    for (i, q) in open.iter().enumerate() {
        let texts = [shown.get(i).map(String::as_str), Some(q.text.as_str())];
        let given = texts
            .iter()
            .flatten()
            .find_map(|t| decide::answer_to(ev, t))
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty());
        let Some(given) = given else {
            if texts.iter().flatten().any(|t| decide::asks(ev, t)) {
                unread.push(q.id.clone());
            }
            continue;
        };
        let text = q
            .options
            .iter()
            .find(|o| o.label == given)
            .map_or(given, |o| o.answer.clone());
        let seq = ctx.record(
            &st.slug,
            "human",
            "pass",
            &text,
            json!({"question": q.id, "kind": "answer"}),
        );
        st.answers.insert(
            q.id.clone(),
            Answer {
                text: text.clone(),
                question: q.text.clone(),
                seq,
                tasks: None,
            },
        );
        if let Some(change) = crate::experiment::compare(q, &text) {
            st.kind = Some("experiment".into());
            add_change(ctx, st, &change);
        }
        changed = true;
    }
    if changed {
        // New answers start the planner's rounds again.
        st.planner_rounds = 0;
    }
    if !unread.is_empty() {
        ctx.record(
            &st.slug,
            "human-unread",
            "fail",
            "the AskUserQuestion event asked these plan questions but lmc found no answer to them in it",
            json!({"questions": unread}),
        );
    }
    // Answers to questions lmc did not issue in these words: nothing is recorded, and without
    // this note the same questions would be asked again with no reason given.
    let untagged = decide::answers_of(ev)
        .iter()
        .filter(|(q, _)| !decide::TAG.is_match(q))
        .count();
    if changed || (untagged == 0 && unread.is_empty()) {
        return (changed, None);
    }
    if unread.is_empty() {
        ctx.record(
            &st.slug,
            "human-unmatched",
            "fail",
            "the answered questions do not have the text of any open plan question",
            json!({"answers": untagged, "open": open.len()}),
        );
    }
    let note = format!(
        "no answer was recorded: lmc matches an answer to a plan question by the question's exact text, and {} still open. \
         Run `{}` and ask its `questions` exactly as given.",
        if open.len() == 1 { "1 question is".to_string() } else { format!("{} questions are", open.len()) },
        next_cmd(st)
    );
    (false, Some(note))
}

pub fn cmd_change(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let text = args.join(" ").trim().to_string();
    if text.is_empty() {
        return fail("usage: lmc change <what the human wants changed>");
    }
    let mut st = ctx.state()?;
    if !is_pre(&st) {
        return fail("the plan is approved; ask the human to replan first (`lmc replan`)");
    }
    st.close();
    let id = add_change(ctx, &mut st, &text);
    ctx.save(&st)?;
    Ok(json!({"ok": true, "id": id, "after": format!("run `{}`", next_cmd(&st))}))
}

/// Record a change the human asked for before approval; the planner revises next.
fn add_change(ctx: &Ctx, st: &mut State, text: &str) -> String {
    let before = st.answers.keys().filter_map(|k| change_no(k)).map(|n| n.0);
    let id = format!("C{}", before.max().unwrap_or(0) + 1);
    let tasks = load_plan(ctx, st).ok().map(|p| baseline_of(&p).tasks);
    let items = change_items(text);
    // Each item of a list has an id of its own, so that the plan says where each one went.
    for (i, item) in items.iter().enumerate() {
        let id = match items.len() {
            1 => id.clone(),
            _ => format!("{id}.{}", i + 1),
        };
        let whole = (items.len() > 1 && i == 0).then_some(text);
        let extra = json!({"question": id, "whole": whole});
        let seq = ctx.record(&st.slug, "change", "pass", item, extra);
        st.answers.insert(
            id,
            Answer {
                text: item.clone(),
                question: "Change the human asked for before approval".into(),
                seq,
                tasks: tasks.clone(),
            },
        );
    }
    st.revise_again();
    st.held = false;
    st.hold_reason = None;
    st.phase = "planning".into();
    // New words from the human start the planner's rounds again.
    st.planner_rounds = 0;
    // The questions this change raises are counted from 1.
    st.round_base = answered_questions(st);
    st.round_after = Some("change".into());
    id
}

fn summary(ctx: &Ctx, st: &State, plan: &Plan) -> Res<String> {
    let humans = ["no human", "1 human", "2 humans"][plan.tier().clamp(0, 2) as usize];
    let mut l = vec![
        format!("{} — tier {} ({humans} at review)", st.title, plan.tier()),
        format!(
            "{}, {}, {}",
            n(plan.requirements.len(), "requirement"),
            n(plan.tasks.len(), "task"),
            n(st.answers.len(), "answered question")
        ),
    ];
    for t in &plan.tasks {
        let dep = if t.depends_on.is_empty() {
            String::new()
        } else {
            format!(" after {}", t.depends_on.join(","))
        };
        l.push(format!(
            "  {} {} [{}]{dep} — check: {}",
            t.id,
            t.title,
            t.req.join(","),
            t.check
        ));
    }
    l.push(format!("Final checks: {}", plan.checks.join("; ")));
    for a in &plan.irreversible {
        l.push(format!(
            "Irreversible: {}",
            plan::irreversible_line(plan, a)
        ));
    }
    l.push(format!(
        "Plan: {}  Diagram: {}",
        ctx.rel(&ctx.work(st).join("plan.md")),
        ctx.rel(&ctx.work(st).join("plan.drawio"))
    ));
    Ok(l.join("\n"))
}

/// The longest decision question, tag included, that the pop-up shows whole (one of 2,062
/// characters lost its last line).
pub(crate) const QUESTION_MAX: usize = 1900;
/// Room for the ` [lmc <id>]` tag that `decide::ask` puts at the end of a question.
pub(crate) const TAG_ROOM: usize = 24;

/// The most assumptions the approval question prints in full. plan.md lists every one.
const ASSUMPTIONS_SHOWN: usize = 8;
/// A baseline command longer than this is named in plan.md, not in the approval question.
const BASELINE_SHOWN_MAX: usize = 120;

/// The key lines of the plan, and its assumptions one per line. The approval question carries them, so the human sees
/// what they approve in the question itself, whatever Claude printed before asking.
fn brief(ctx: &Ctx, st: &State, plan: &Plan, max: usize) -> String {
    /// The longest text of a change that no requirement cites.
    const MISSING_MAX: usize = 400;
    // One name throughout: the spec's heading, as in the status, the sign-off and the report.
    // A batch gives its counts first (BT-6).
    let mut s = match plan.is_batch() {
        true => format!(
            "{}; the full list is in {}. ",
            crate::batch::counts(plan),
            ctx.rel(&ctx.work(st).join("plan.md"))
        ),
        false => String::new(),
    };
    s += &format!(
        "{} (tier {}, {}, {}).",
        st.title,
        plan.tier(),
        n(plan.requirements.len(), "requirement"),
        n(plan.tasks.len(), "task")
    );
    // After a change request the question says where the change went, so the human can check it
    // was applied without opening plan.md.
    let (mut missing, mut changed) = (vec![], vec![]);
    for (id, text) in changes(st) {
        let word = id_pattern(id);
        let cited: Vec<&str> = plan
            .requirements
            .iter()
            .filter(|r| word.is_match(&r.spec) || word.is_match(&r.text))
            .map(|r| r.id.as_str())
            .collect();
        let tasks: Vec<&str> = plan
            .tasks
            .iter()
            .filter(|t| t.req.iter().any(|r| cited.contains(&r.as_str())))
            .map(|t| t.id.as_str())
            .collect();
        let assumed = plan.assumptions.iter().any(|a| word.is_match(a));
        let full = clip_words(text, MISSING_MAX);
        let text = clip_words(text, 120);
        // A change that moves tasks (a split, a merge) need cite no requirement: the tasks it
        // changed show it was applied.
        // Removed, added and changed tasks are named apart: a removed task is not "changed".
        let moved: Vec<String> = st
            .answers
            .get(id)
            // The tasks that changed do not say which item of a list changed them.
            .filter(|_| !id.contains('.'))
            .and_then(|a| a.tasks.as_ref())
            .map(|was| {
                let now = baseline_of(plan).tasks;
                let ids: BTreeSet<&String> = was.keys().chain(now.keys()).collect();
                let pick = |f: &dyn Fn(&String) -> bool| -> Vec<&str> {
                    by_number(ids.iter().filter(|k| f(k)).map(|k| k.as_str()).collect())
                };
                let changed = pick(&|k| {
                    was.contains_key(k) && now.contains_key(k) && was.get(k) != now.get(k)
                });
                let removed = pick(&|k| !now.contains_key(k));
                let added = pick(&|k| !was.contains_key(k));
                [("changed", changed), ("removed", removed), ("added", added)]
                    .into_iter()
                    .filter(|(_, ids)| !ids.is_empty())
                    .map(|(verb, ids)| format!("{verb} {}", id_list(&ids)))
                    .collect()
            })
            .unwrap_or_default();
        if !cited.is_empty() {
            let built = match &tasks[..] {
                [] => String::new(),
                tasks => format!(", built by {}", id_list(tasks)),
            };
            changed.push(format!(
                " Your change {id} ('{text}') is in {}{built}.",
                id_list(&cited)
            ));
        } else if !moved.is_empty() {
            changed.push(format!(
                " Your change {id} ('{text}') {}.",
                moved.join(", ")
            ));
        } else if assumed {
            changed.push(format!(
                " Your change {id} ('{text}') is in the assumptions."
            ));
        } else {
            missing.push(format!(
                " Your change {id} ('{full}'): no requirement cites it; check plan.md before you approve."
            ));
        }
    }
    // What the plan may lack comes first.
    let changed = [missing, changed].concat();
    if let Some(routing) = plan.routing() {
        s += &format!(" {routing}");
    }
    let head = std::mem::take(&mut s);
    let md = ctx.rel(&ctx.work(st).join("plan.md"));
    // After a replan the question says what the new plan removes, adds and builds again: the
    // requirements that cite a change do not show what the change took away.
    let replan = replan_note(ctx, st, plan);
    let stretch: Vec<&str> = plan
        .requirements
        .iter()
        .filter(|r| r.stretch())
        .map(|r| r.id.as_str())
        .collect();
    // The tasks, the irreversible actions and the baseline, with as much of each as `d` shows.
    let body = |d: Detail| {
        let mut s = replan.clone();
        for t in plan.tasks.iter().take(d.tasks) {
            // A step the human does themselves is named as theirs: no agent is sent for it.
            let whose = match (t.by_human(), t.why_human(), &t.repo) {
                (true, "", _) => " (your step, no agent)".to_string(),
                (true, why, _) => format!(" (your step, no agent: {why})"),
                (false, _, Some(repo)) => format!(" (in {repo})"),
                _ => String::new(),
            };
            s += &format!(" {} {}{whose}", t.id, t.title);
            if t.files.is_empty() {
                s += ": no repo file";
            } else if d.files > 0 {
                s += &format!(": {}", t.files[..d.files.min(t.files.len())].join(", "));
                if t.files.len() > d.files {
                    s += &format!(" +{} more", t.files.len() - d.files);
                }
            }
            // A short check is shown whole. A long one is not clipped to a prefix that says nothing
            // (five checks of one plan began `python3 -m unittest -v tests.test_… && python3 -c "…`):
            // it is in plan.md, in full.
            if d.checks {
                s += &if t.check.chars().count() <= BRIEF_CHECK_MAX && !t.check.contains('\n') {
                    format!("; check `{}`", t.check)
                } else {
                    "; check in plan.md".to_string()
                };
            }
            s.push('.');
        }
        if plan.tasks.len() > d.tasks {
            s += &match d.tasks {
                0 => format!(" Every task is in {md}."),
                shown => format!(" And {} more.", n(plan.tasks.len() - shown, "task")),
            };
        }
        if d.name_irreversible {
            for a in &plan.irreversible {
                s += &format!(" Irreversible: {}.", plan::irreversible_line(plan, a));
            }
        } else if !plan.irreversible.is_empty() {
            s += &format!(
                " Irreversible: {}, each in {md}; approving covers them.",
                n(plan.irreversible.len(), "action")
            );
        }
        if let Some(k) = &plan.keep {
            s += &format!(
                " Keep rule: {} {} by {}; if it is not met, {} take the change out.",
                k.metric,
                k.threshold,
                k.decide_by,
                n(k.removal.tasks.len(), "removal task")
            );
        }
        if !stretch.is_empty() {
            s += &format!(" From the stretch: {}.", all_ids(&stretch));
        }
        // The human approves that lmc runs it before the build, so the question names it.
        if let Some(b) = &plan.baseline {
            let cmd = b.check.trim();
            let what = if !d.short_baseline
                && cmd.chars().count() <= BASELINE_SHOWN_MAX
                && !cmd.contains('\n')
            {
                format!("`{cmd}`")
            } else {
                format!("the command in {md}")
            };
            s += &format!(
                " Baseline: lmc runs {what} before the first task, on the project as it is; if it fails, lmc asks you before the build starts."
            );
        }
        s
    };
    // What the ambition pass found, under the heading of each pile.
    let piles: String = plan
        .piles()
        .iter()
        .map(|(heading, lines)| {
            let lines: Vec<String> = lines.iter().map(|x| plain(x, 200)).collect();
            format!("\n{heading}:\n- {}", lines.join("\n- "))
        })
        .collect();
    // The planner's assumptions are not asked one by one: the approval covers them, so the
    // question lists them, each on a line of its own and in full. plan.md has every one.
    let compose = |head: &str, shown_changes: usize, shown: usize, with_piles: bool, d: Detail| {
        let mut t = head.to_string();
        for c in changed.iter().take(shown_changes) {
            t += c;
        }
        if changed.len() > shown_changes {
            let more = changed.len() - shown_changes;
            t += &format!(" And {more} more of your changes: {md} lists them under Answers.");
        }
        t += &body(d);
        if with_piles {
            t += &piles;
        } else {
            t += &format!(
                " {md} lists what starts now, what was dropped and which checks are built first."
            );
        }
        if !plan.assumptions.is_empty() {
            t += &format!(
                "\nAssumptions ({}), approved with the plan. To reject one, do not approve: type what to change.",
                plan.assumptions.len()
            );
            for a in plan.assumptions.iter().take(shown) {
                t += &format!("\n- {}", plain(a, usize::MAX));
            }
            if plan.assumptions.len() > shown {
                let more = plan.assumptions.len() - shown;
                t += &if shown == 0 {
                    format!("\nThey are in {md}.")
                } else {
                    format!("\nAnd {more} more in {md}.")
                };
            }
            t.push('\n');
        } else {
            t.push(if with_piles && !piles.is_empty() {
                '\n'
            } else {
                ' '
            });
        }
        t + &format!("Full plan, with every check: {md}.")
    };
    // A pop-up cuts a long question: fewer assumptions, then fewer changes, until it fits; then
    // the same without the piles, which plan.md holds. Then less of the tasks: no checks, no
    // files, fewer tasks, and the baseline by name only. The approve sentence and the
    // irreversible actions stay: the approval covers them.
    let all = ASSUMPTIONS_SHOWN.min(plan.assumptions.len());
    let cuts: Vec<(usize, usize)> = (0..=all)
        .rev()
        .map(|k| (changed.len(), k))
        .chain((0..changed.len()).rev().map(|c| (c, 0)))
        .collect();
    let with = [true, false]
        .into_iter()
        .take(1 + usize::from(!piles.is_empty()));
    let full = Detail::FULL;
    let lean = Detail {
        checks: false,
        files: 0,
        ..full
    };
    let less = [Detail {
        checks: false,
        ..full
    }]
    .into_iter()
    .chain((0..=full.tasks).rev().map(|tasks| Detail { tasks, ..lean }))
    .chain([Detail {
        tasks: 0,
        short_baseline: true,
        ..lean
    }]);
    let least = Detail {
        tasks: 0,
        short_baseline: true,
        name_irreversible: false,
        ..lean
    };
    // The last of the tries above: without the piles, when there are any.
    let with_piles = piles.is_empty();
    let tries = with
        .flat_map(|p| cuts.iter().map(move |(c, k)| (*c, *k, p, full)))
        .chain(less.chain([least]).map(|d| (0, 0, with_piles, d)));
    let mut text = String::new();
    for (c, k, p, d) in tries {
        text = compose(&head, c, k, p, d);
        if text.chars().count() <= max {
            return text;
        }
    }
    // The title and the counts give way last: what the approval covers stays in the question.
    let over = text.chars().count() - max;
    let head = clip_words(&head, head.chars().count().saturating_sub(over));
    compose(&head, 0, 0, with_piles, least)
}

/// How much of each task and of the baseline the approval question shows.
#[derive(Clone, Copy)]
struct Detail {
    tasks: usize,
    files: usize,
    checks: bool,
    short_baseline: bool,
    name_irreversible: bool,
}

impl Detail {
    const FULL: Detail = Detail {
        tasks: 6,
        files: 4,
        checks: true,
        short_baseline: false,
        name_irreversible: true,
    };
}

/// Every id: `R1`, `R1 and R2`, `R1, R2 and R3`.
pub(crate) fn all_ids(ids: &[&str]) -> String {
    match ids {
        [] => String::new(),
        [a] => a.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `R1`, `R1 and R2`, `R1, R2 and 3 more`.
fn id_list(ids: &[&str]) -> String {
    match ids {
        [a] => a.to_string(),
        [a, b] => format!("{a} and {b}"),
        [a, b, c] => format!("{a}, {b} and {c}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
        [] => String::new(),
    }
}

pub fn cmd_summary(ctx: &Ctx, _args: &[String]) -> Res<Value> {
    let st = ctx.state()?;
    let plan = load_plan(ctx, &st)?;
    Ok(json!({"ok": true, "summary": summary(ctx, &st, &plan)?}))
}

pub fn cmd_diagram(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let mut st = ctx.state()?;
    let plan = load_plan(ctx, &st)?;
    let path = ctx.work(&st).join("plan.drawio");
    if args.iter().any(|a| a == "--check") {
        let xml = fs::read_to_string(&path).unwrap_or_default();
        let problems = diagram::check(&xml, &plan);
        st.diagram.ok = problems.is_empty();
        st.diagram.problems = problems.clone();
        ctx.save(&st)?;
        ctx.record(
            &st.slug,
            "diagram-check",
            if problems.is_empty() { "pass" } else { "fail" },
            &problems.join("; "),
            json!({}),
        );
        if !problems.is_empty() {
            return fail_with(
                "the diagram does not match plan.json",
                json!({"problems": problems, "after": format!("run `{}`", next_cmd(&st))}),
            );
        }
        return Ok(
            json!({"ok": true, "diagram": ctx.rel(&path), "after": format!("run `{}`", next_cmd(&st))}),
        );
    }
    let (errors, open, pending) = triage(ctx, &st, &plan);
    if !errors.is_empty() {
        return fail_with("plan.json has errors", json!({"errors": errors}));
    }
    let shown: Vec<Question> = open.into_iter().chain(pending).collect();
    write_diagram(ctx, &st, &plan, &shown)?;
    st.diagram.ok = true;
    ctx.save(&st)?;
    Ok(json!({"ok": true, "diagram": ctx.rel(&path), "after": format!("run `{}`", next_cmd(&st))}))
}

// ------------------------------------------------------------------ human decisions

/// A blocking problem: the human picks replan or abandon.
/// The stop option that puts back the approved plan.
const RESTORE: &str = "Restore the approved plan";

/// A change outside lmc gets one failed row when lmc finds it, not one per `lmc next`.
fn raise_alarm(ctx: &Ctx, st: &mut State, gate: &str, why: &str) {
    if st.alarm.as_deref() != Some(why) {
        ctx.record(&st.slug, gate, "fail", why, json!({}));
        st.alarm = Some(why.to_string());
    }
}

/// The change outside lmc is resolved: one passing row says so.
fn clear_alarm(ctx: &Ctx, st: &mut State, gate: &str, how: &str) {
    if st.alarm.take().is_some() {
        ctx.record(&st.slug, gate, "pass", how, json!({}));
    }
}

/// The question about a broken seal. It names the edited file or row: the human must see what they
/// accept. `state` is where the state is, under `.checkpoint/`, and `no` the option beside "Accept it".
fn seal_ask(ctx: &Ctx, st: &mut State, why: &str, state: &str, no: (&str, &str)) -> Value {
    raise_alarm(ctx, st, "seal", why);
    decide::ask(
        ctx,
        st,
        "seal",
        "Tampering",
        format!("Look at {GATE}/{state} and {GATE}/log.jsonl before you answer."),
        &format!("{why}. Accept it as it is now?"),
        &[
            (
                "Accept it",
                "Treat the current state and ledger as genuine and continue",
            ),
            no,
        ],
    )
}

/// The text of the Blocked question. The choice comes first: a pop-up cuts the end of a long
/// question. The reason follows in the question itself: the human must see it, whatever the
/// session printed first. `printed` is what a failing command printed, on lines of its own.
fn stop_question(why: &str, printed: &str, restore: bool) -> String {
    let lead = if restore {
        "Restore the approved plan, replan or abandon?"
    } else {
        "Replan or abandon?"
    };
    let mut reason = sentences(why, 1400);
    if !reason.ends_with(['.', '…', '!', '?']) {
        reason.push('.');
    }
    let mut question = format!("{lead} The build cannot continue as approved. {reason}");
    if !printed.is_empty() {
        question.push('\n');
        question += printed;
    }
    question
}

/// A blocking problem: the human picks replan or abandon, or restores the approved plan when
/// `restore` is set.
fn stop_ask(ctx: &Ctx, st: &mut State, why: &str, printed: &str, restore: bool) -> Value {
    let question = stop_question(why, printed, restore);
    let mut options = vec![];
    if restore {
        options.push((
            RESTORE,
            "Put back the approved plan.json and spec.md and go on building",
        ));
    }
    options.extend([
        ("Replan", "Withdraw approval and change the plan"),
        ("Abandon", "End the feature"),
        ("Not yet", "Pause; fix it outside, then say continue"),
    ]);
    let a = decide::ask(
        ctx,
        st,
        "stop",
        "Blocked",
        String::new(),
        &question,
        &options,
    );
    verdict(st, vec![a])
}

/// PostToolUse on AskUserQuestion: record the human's answer and act on it at once.
/// Returns what Claude must be told when an answer could not be used.
pub fn on_answer(ctx: &Ctx, ev: &Value) -> Res<Option<String>> {
    let mut st = ctx.state()?;
    let mut note = decide::record_answer(ctx, &st, ev);
    if is_pre(&st) {
        let (changed, unmatched) = record_plan_answers(ctx, &mut st, ev);
        if changed {
            ctx.save(&st)?;
        }
        note = note.or(unmatched);
    }
    if let Some(unused) = take_answers(ctx, &mut st)? {
        ctx.save(&st)?;
        note = note.or(unused);
    }
    Ok(note)
}

/// Act on every answer the hook has recorded: one pop-up can ask several questions. `None` when
/// there is no answer, else what Claude must be told about one lmc could not use.
///
/// A pause holds the build only when no other answer of the pop-up gives it work: "Not yet" to the
/// human's own steps does not stop the agents that their answer about a stuck task starts again.
fn take_answers(ctx: &Ctx, st: &mut State) -> Res<Option<Option<String>>> {
    let (mut taken, mut note) = (false, None);
    let (mut works, mut paused) = (false, None);
    while let Some((asked, answer)) = decide::take(ctx, st) {
        taken = true;
        st.held = false;
        let phase = st.phase.clone();
        note = note.or(apply(ctx, st, &asked, &answer)?);
        if st.held {
            paused = paused.or(Some(st.hold_reason.clone()));
        } else {
            works = true;
        }
        // The other questions were about a build that this answer ended. Words typed beside a
        // "Replan" are the change.
        if st.phase != phase {
            while let Some((p, words)) = decide::take(ctx, st) {
                if is_pre(st) && !words.is_empty() && !p.labels.contains(&words) {
                    add_change(ctx, st, &words);
                }
            }
            st.close();
            return Ok(Some(note));
        }
    }
    if let Some(reason) = paused {
        st.held = !works;
        st.hold_reason = reason.filter(|_| st.held);
    }
    Ok(taken.then_some(note))
}

/// Act on the human's answer to a decision. Returns what Claude must be told when lmc could not
/// act on it.
fn apply(ctx: &Ctx, st: &mut State, asked: &Pending, answer: &str) -> Res<Option<String>> {
    let kind = asked.kind.as_str();
    if kind == "signoff" {
        // The human has seen the brief; a refusal is said once, in the question that follows it.
        st.briefed = true;
        st.refused = None;
    }
    // What the human typed is used once, by the answer that says how.
    let typed = if kind == "typed" {
        st.typed.take()
    } else {
        None
    };
    // The steps of the human the question was about.
    let steps: Vec<String> = match &asked.about {
        Some(id) => vec![id.clone()],
        None if ON_STEPS.contains(&kind) && st.phase == "building" => asked_steps(ctx, st, kind),
        None => vec![],
    };
    match (kind, answer) {
        ("ladder", "Confirm") => crate::ladder::confirm(ctx, st)?,
        // `lmc init` asked, and runs again: the memo says the human let it start.
        ("start", "Start") => st.memo = st.memo.take().map(|m| m.replacen("init", "start", 1)),
        ("ladder" | "start", _) => st.memo = None,
        ("commit" | "trunk" | "remote", text) => {
            return Ok(crate::worktree::answered(ctx, st, asked, text))
        }
        (crate::spec::YOURS, text) => return crate::spec::claimed(st, asked, text),
        // The desk's: no feature is there to pause or to abandon.
        ("seal", "Not yet") => {
            return Ok(Some(
                "the human did not accept the changed files, and until they do lmc goes on with nothing. Tell them so \
                 and end your turn: `lmc next` asks again when they say continue."
                    .into(),
            ))
        }
        ("claim", "Wait") => st.held = true,
        ("claim", "Replan") => {
            let shared = load_plan(ctx, st)
                .ok()
                .and_then(|p| crate::streams::shared_claim(ctx, st, &p.files()));
            if let Some((other, files)) = shared {
                let text = format!(
                    "Leave {} alone: the plan of {other} changes them.",
                    files.join(", ")
                );
                add_change(ctx, st, &text);
            }
        }
        ("integration", "Continue") => {
            st.integrated = crate::streams::conflict(ctx, st)
                .map(|c| c.0)
                .or(st.integrated)
        }
        ("revert", "Reverted") => {
            if let Some(r) = st.revert.as_mut() {
                r.confirmed = true;
            }
        }
        ("revert", _) => st.revert = None,
        ("caught", check) => crate::signals::reverted(ctx, st, check),
        ("cause", cause) if !cause.is_empty() => crate::impossible::caused(ctx, st, cause),
        ("export", "Export") => crate::impossible::export(ctx, st),
        ("export", _) => {}
        (_, "Not yet") | (crate::steps::STILL, "Pause") => st.held = true,
        ("access", crate::access::SIGNED_IN) => crate::access::answered(ctx, st, true),
        ("access", "Go on without") => crate::access::answered(ctx, st, false),
        (kind @ ("verdict" | "measure" | "tie" | "cutwhy"), text) => {
            if let Some(note) = crate::experiment::answer(ctx, st, kind, text)? {
                return Ok(Some(note));
            }
        }
        ("reading", text) if st.watch.is_some() => {
            let plan = load_plan(ctx, st)?;
            match (plan.keep.as_ref(), text, text.trim().parse::<f64>()) {
                (Some(k), "No reading", _) => crate::keep::judge(ctx, st, k, None),
                (Some(k), _, Ok(v)) => crate::keep::judge(ctx, st, k, Some(v)),
                _ => {
                    return Ok(Some(format!(
                        "lmc did not use the human's answer {text:?}: a reading is one number. Tell the human so;                          the question comes again."
                    )))
                }
            }
        }
        ("kill", "Remove now") if st.watch.is_some() => return remove_now(ctx, st),
        ("kill", text) if st.watch.is_some() && text.starts_with("Keep anyway") => {
            return Ok(crate::keep::keep_anyway(ctx, st, text))
        }
        ("learned", line) if st.learn && !line.is_empty() => crate::keep::learned(ctx, st, line)?,
        ("approve", "Approve") => approve_plan(ctx, st)?,
        ("approve", text) => {
            add_change(ctx, st, text);
        }
        ("seal", "Accept it") => {
            // The row says what the human accepted, so an edited row is not accepted blind.
            let what = ctx
                .broken_seal()
                .and_then(|w| w.split_once(": ").map(|(_, w)| w.to_string()));
            ctx.reseal();
            st.alarm = None;
            ctx.record(
                &st.slug,
                "reseal",
                "pass",
                &match what {
                    Some(w) => format!("the human accepted .checkpoint/ as it is: {w}"),
                    None => "the human accepted .checkpoint/ as it is".into(),
                },
                json!({}),
            );
        }
        ("seal", "Abandon") => {
            ctx.reseal();
            st.alarm = None;
            abandon(ctx, st);
        }
        ("stop", RESTORE) => restore_approved(ctx, st),
        (_, "Replan") if !is_pre(st) => {
            // The words the human said with the request to replan are their change: the planner
            // revises at once, with no pause that asks for them again.
            let words = if kind == "replan" {
                st.replan_with.take()
            } else {
                // Typed at another question of the same pop-up.
                st.typed.take()
            };
            withdraw(ctx, st);
            if let Some(w) = words {
                add_change(ctx, st, &w);
            }
        }
        // The typed words are the change: the planner revises at once, with no pause that asks
        // for them again.
        ("typed", REPLAN_WITH) if typed.is_some() && !is_pre(st) => {
            withdraw(ctx, st);
            add_change(ctx, st, typed.as_deref().unwrap_or_default());
        }
        (_, "Abandon") => abandon(ctx, st),
        ("stuck", "Retry") | ("parked", "Retry them") => retry_stuck(ctx, st, None),
        ("parked", "Ship without them") => {
            let plan = load_plan(ctx, st)?;
            if let Err(b) = crate::batch::eject(ctx, st, &plan) {
                return Ok(Some(format!(
                    "the parked items are still in the batch: {}. Tell the human so; the question comes again.",
                    b.reason
                )));
            }
        }
        // The human fixed the project: the next `lmc next` runs the baseline step again.
        ("baseline", "Retry") if st.phase == "building" => st.baseline_run = None,
        // The human accepts the failure; their `human` row records it, and the build starts.
        ("baseline", "Build anyway") if st.phase == "building" => {
            if let Some(b) = st.baseline_run.as_mut() {
                b.result = "accepted".into();
            }
        }
        ("typed", RETRY_WITH) if typed.is_some() => retry_typed(ctx, st, typed.unwrap_or_default()),
        ("typed", NOTE_IT) if typed.is_some() => note(ctx, st, &typed.unwrap_or_default()),
        // The words stay: the pause says them, and lmc asks again how to use them.
        ("typed", "Pause") if typed.is_some() => {
            st.held = true;
            st.hold_reason = typed
                .as_ref()
                .map(|t| format!("you wrote \"{}\"", plain(t, usize::MAX)));
            st.typed = typed;
        }
        ("manual" | "lead", "Done") if st.phase == "building" => {
            // The ticks of `your-steps.md` say which steps are done; with none, "Done" is all.
            let ticked = crate::steps::ticked(ctx, st);
            let some = steps.iter().any(|id| ticked.contains(id));
            let done: Vec<String> = steps
                .into_iter()
                .filter(|id| !some || ticked.contains(id))
                .collect();
            crate::steps::start(ctx, st, &done, None);
        }
        (crate::steps::STILL, crate::steps::CHECK_AGAIN) => {
            crate::steps::start(ctx, st, &steps, None)
        }
        ("manual", crate::steps::LEAVE_OPEN) | (crate::steps::STILL, crate::steps::SKIP) => {
            crate::steps::skip(ctx, st, &steps)
        }
        (crate::steps::STILL, crate::steps::HAND_OVER) => {
            for id in &steps {
                crate::steps::hand_over(ctx, st, id);
            }
        }
        ("manual" | "lead" | crate::steps::STILL, text)
            if !crate::steps::named_done(text, &steps).is_empty() =>
        {
            let done = crate::steps::named_done(text, &steps);
            crate::steps::start(ctx, st, &done, None);
        }
        ("signoff", name) if st.phase == "signoff" && !name.is_empty() => {
            // Two sign-offs are two people: a name that differs only in case, spacing or
            // punctuation is the same signer. lmc cannot verify who typed a name.
            let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            let key = signer_key(&name);
            let earlier = st.signoffs.iter().find(|s| signer_key(s) == key).cloned();
            if key.is_empty() {
                ctx.record(
                    &st.slug,
                    "signoff",
                    "fail",
                    &format!("{name:?} is not a name"),
                    json!({}),
                );
            } else if let Some(earlier) = earlier {
                ctx.record(
                    &st.slug,
                    "signoff",
                    "fail",
                    &format!("{name} already signed off"),
                    json!({"signed_as": earlier}),
                );
                st.refused = Some(earlier);
            } else {
                st.signoffs.push(name.clone());
                let evidence = signer_evidence(ctx);
                ctx.record(
                    &st.slug,
                    "signoff",
                    "pass",
                    &name,
                    json!({"evidence": evidence}),
                );
                if st.signoffs.len() as i64 >= st.approved.as_ref().map_or(0, |a| a.tier) {
                    signed_off(ctx, st);
                }
            }
        }
        ("judge", answer) if st.phase == "signoff" && !answer.is_empty() => {
            let plan = load_plan(ctx, st)?;
            match unjudged(&plan, st) {
                Some(r) if answer == "Pass" => st.judged.push(r.id.clone()),
                // The tasks that cite the requirement are returned, with the human's words.
                Some(r) => {
                    let said = match answer {
                        "Fail" => r.judged_by.clone().unwrap_or_default(),
                        words => words.to_string(),
                    };
                    let said = format!("The human judged {} as not met: {said}", r.id);
                    let cited = plan.tasks.iter().filter(|t| t.req.contains(&r.id));
                    for t in cited.clone() {
                        bounce(ctx, st, &t.id, &said);
                        st.tasks.get_mut(&t.id).unwrap().decision = Some(said.clone());
                    }
                    if cited.count() > 0 {
                        st.phase = "building".into();
                    } else {
                        // No task cites a global requirement: the human's words change the plan.
                        withdraw(ctx, st);
                        add_change(ctx, st, &said);
                    }
                }
                None => {}
            }
        }
        ("resume", _) => {}
        // Typed words in place of an option: lmc cannot act on them, and Claude must not guess.
        ("seal" | "access", text) if !text.is_empty() => {
            st.held = true;
            return Ok(Some(format!(
                "lmc did not use the human's typed answer {text:?}: only the question's options act on it. \
                 Nothing changed and the feature is paused. Tell the human so, and that saying continue asks \
                 the question again with its options. Then end your turn: do not edit files, read .checkpoint/ \
                 or run other commands to act on the words."
            )));
        }
        // "Change nothing" to a confirmation: the build waits for what the human says next.
        ("replan" | "abandon" | "shelve", "Keep going") => st.held = true,
        ("shelve", "Set it aside") => st.aside = true,
        // Typed text is the human's instruction, not a pause: the next question asks how lmc uses it.
        // Words typed at that question take the place of the ones it asked about.
        (kind, text) if !text.is_empty() && !is_pre(st) && st.phase != "done" => {
            st.typed = Some(match st.typed.take() {
                Some(earlier) => format!("{earlier}\n{text}"),
                None => text.to_string(),
            });
            if kind != "typed" {
                st.typed_on.push(kind.to_string());
            }
        }
        _ => st.held = true, // an answer lmc cannot act on: wait for the human
    }
    if st.typed.is_none() {
        st.typed_on.clear();
    }
    Ok(None)
}

/// The steps of the human that the open question of `kind` lists: the ones that can be done now and
/// are not asked about one by one.
fn asked_steps(ctx: &Ctx, st: &State, kind: &str) -> Vec<String> {
    let Ok(plan) = load_plan(ctx, st) else {
        return vec![];
    };
    let led = ctx.ledger_of(&st.slug);
    ready_human(&plan, st)
        .into_iter()
        .filter_map(|id| plan.task(&id))
        .filter(|t| kind == "manual" || t.lead)
        .filter(|t| !crate::steps::unmoved(&led, t))
        .map(|t| t.id.clone())
        .collect()
}

/// The human's words, kept for every later worker and reviewer and for the final report.
fn note(ctx: &Ctx, st: &State, words: &str) {
    ctx.record(&st.slug, "note", "pass", words, json!({"on": st.typed_on}));
}

/// "Retry with it": what the typed words answered is tried again, and the words go with it.
fn retry_typed(ctx: &Ctx, st: &mut State, words: String) {
    let on: Vec<String> = std::mem::take(&mut st.typed_on);
    let about = |kinds: &[&str]| on.iter().any(|k| kinds.contains(&k.as_str()));
    if about(&ON_STUCK) {
        retry_stuck(ctx, st, Some(words.clone()));
    }
    if about(&ON_STEPS) {
        let mut asked: Vec<String> = vec![];
        if let Ok(plan) = load_plan(ctx, st) {
            asked = ready_human(&plan, st);
        }
        let named = crate::steps::mentioned(&words, &asked);
        let ids = if named.is_empty() { asked } else { named };
        crate::steps::start(ctx, st, &ids, Some(&words));
    }
    if about(&["baseline", "stop"]) {
        note(ctx, st, &words);
        st.verify_escalated = false;
        if st.baseline_run.as_ref().is_some_and(|b| b.result == "fail") {
            st.baseline_run = None;
        }
    }
}

/// The human withdraws the approval: the plan can change, and nothing runs until it is approved
/// again.
fn withdraw(ctx: &Ctx, st: &mut State) {
    // A task at the return cap goes on the impossible list when the new plan drops or changes it.
    if let Ok(plan) = load_plan(ctx, st) {
        st.capped = crate::impossible::stuck(ctx, st, &plan);
    }
    st.phase = "planning".into();
    st.approved = None;
    st.ejected.clear();
    st.handed.clear();
    st.revise_again();
    st.held = true;
    st.diagram = DiagramState::default();
    st.round_base = answered_questions(st);
    st.round_after = None;
    st.briefed = false;
    st.typed = None;
    st.replan_with = None;
    ctx.record(&st.slug, "replan", "pass", "approval withdrawn", json!({}));
    // Before any task started the project is still as it was: the baseline step runs again
    // after the new approval. Once one has, work in progress may fail it for good reason.
    if !any_task_started(&ctx.ledger_of(&st.slug)) {
        st.baseline_run = None;
    }
    // Nothing runs while the plan changes: a task the replan interrupted is pending again, and
    // the ledger closes its task-start row.
    for (id, t) in st.tasks.iter_mut() {
        if t.status == "in_progress" {
            t.status = "pending".into();
            t.start = None;
            t.dispatched = false;
            ctx.record(
                &st.slug,
                "task-reset",
                "pass",
                "the approval was withdrawn while the task ran",
                json!({"task": id, "why": "replan"}),
            );
        }
    }
    // The loop that asked goes on in the plan stage: see `cmd_next`.
    if st.stage.as_deref() == Some("build") {
        st.stage = Some("plan".into());
        st.replanned = true;
    }
    release_rules(ctx, st);
}

/// The human's Retry: each stuck task starts again. With `decision`, their typed words go with
/// the task to its next worker and reviewer; an earlier decision stays in force beside it.
fn retry_stuck(ctx: &Ctx, st: &mut State, decision: Option<String>) {
    let stuck = |s: &TaskState| ["escalated", "blocked", "parked"].contains(&s.status.as_str());
    let ids: Vec<String> = st
        .tasks
        .iter()
        .filter(|(_, s)| stuck(s))
        .map(|(id, _)| id.clone())
        .collect();
    for id in ids {
        retry_task(ctx, st, &id, decision.as_deref(), "human");
    }
}

/// How the reset row of a stuck task that starts again ends, after who started it.
const RETRIED: &str = "retry";

/// Start the stuck task `id` again, with `decision` beside what was decided about it before. `by`
/// is who does: `human` or `lmc`.
pub(crate) fn retry_task(ctx: &Ctx, st: &mut State, id: &str, decision: Option<&str>, by: &str) {
    let Some(t) = st.tasks.get_mut(id) else {
        return;
    };
    let said = match (t.decision.take(), decision) {
        (Some(old), Some(new)) => Some(format!("{old}\n{new}")),
        (old, new) => new.map(String::from).or(old),
    };
    *t = TaskState {
        status: "pending".into(),
        decision: said,
        ..Default::default()
    };
    let extra = json!({"task": id, "decision": decision});
    let detail = format!("{by} {RETRIED}");
    ctx.record(&st.slug, "task-reset", "pass", &detail, extra);
}

fn abandon(ctx: &Ctx, st: &mut State) {
    // The row says where the feature stood: the phase and how far each task got.
    let passed = st.tasks.values().filter(|t| t.status == "passed").count();
    let detail = format!(
        "abandoned while {}; {passed} of {} passed",
        st.phase,
        n(st.tasks.len(), "task")
    );
    let tasks: BTreeMap<&String, &String> =
        st.tasks.iter().map(|(id, t)| (id, &t.status)).collect();
    ctx.record(
        &st.slug,
        "abandon",
        "pass",
        &detail,
        json!({"phase": st.phase, "tasks": tasks}),
    );
    let stuck = match is_pre(st) {
        true => std::mem::take(&mut st.capped),
        false => load_plan(ctx, st).map_or(vec![], |p| crate::impossible::stuck(ctx, st, &p)),
    };
    crate::impossible::keep(ctx, st, stuck);
    st.phase = "done".into();
    st.abandoned = true;
    release_rules(ctx, st);
    crate::worktree::release(ctx, st);
    drop_patches(ctx, st, None);
}

/// A signer's name without case, spacing and punctuation: `dana  okafor.` is `Dana Okafor`.
fn signer_key(name: &str) -> String {
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// What a passing sign-off row records beside the typed name: the project's git user name, left
/// out when there is none, and the operating-system user that runs lmc. This is evidence, not
/// authentication: it names this machine's accounts, not the person who typed the name.
fn signer_evidence(ctx: &Ctx) -> Value {
    let word = |s: String| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    let mut ev = serde_json::Map::new();
    if let Some(name) = ctx.git(&["config", "user.name"]).and_then(word) {
        ev.insert("git_user".into(), json!(name));
    }
    let os = std::process::Command::new("id")
        .arg("-un")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| word(String::from_utf8_lossy(&o.stdout).into_owned()))
        .or_else(|| {
            ["USER", "USERNAME"]
                .iter()
                .find_map(|k| std::env::var(k).ok().and_then(word))
        });
    if let Some(os) = os {
        ev.insert("os_user".into(), json!(os));
    }
    Value::Object(ev)
}

/// Every sign-off the tier needs is in. An experiment goes back to its funnel (EX-9); any other
/// feature is complete.
fn signed_off(ctx: &Ctx, st: &mut State) {
    match st.exp.as_mut().filter(|e| !e.signed) {
        Some(e) => {
            e.signed = true;
            st.phase = "funnel".into();
        }
        None => finish(ctx, st),
    }
}

/// The feature is complete: the ledger gets its closing row, the rules of its irreversible
/// actions come out of force, and the review diffs go.
pub(crate) fn finish(ctx: &Ctx, st: &mut State) {
    let tier = st.approved.as_ref().map_or(0, |a| a.tier);
    let what = match &st.watch {
        Some(w) if w.removing => "removed",
        _ => "complete",
    };
    let detail = if st.delivery.is_some() {
        format!("tier {tier}: {what}, the human reviews the pull request")
    } else if st.signoffs.is_empty() {
        format!("tier {tier}: {what}, no sign-off needed")
    } else {
        format!(
            "tier {tier}: {what}, signed off by {}",
            st.signoffs.join(" and ")
        )
    };
    st.phase = "done".into();
    let plan = load_plan(ctx, st).ok();
    match st.watch.take() {
        // The removal is built and signed: the feature closes as killed (KL-15).
        Some(w) if w.removing => {
            ctx.record(
                &st.slug,
                "kill",
                "pass",
                &detail,
                json!({"tier": tier, "signoffs": st.signoffs, "on_time": w.on_time}),
            );
            st.learn = true;
        }
        _ => {
            ctx.record(
                &st.slug,
                "done",
                "pass",
                &detail,
                json!({"tier": tier, "signoffs": st.signoffs}),
            );
            if let Some(keep) = plan.as_ref().and_then(|p| p.keep.as_ref()) {
                crate::keep::watch(ctx, st, keep);
            }
            if let Some(batch) = plan.as_ref().filter(|p| p.is_batch()) {
                crate::batch::release(ctx, st, batch);
            }
        }
    }
    if let Some(plan) = &plan {
        crate::impossible::solved(ctx, st, plan);
    }
    release_rules(ctx, st);
    crate::worktree::release(ctx, st);
    drop_patches(ctx, st, None);
}

/// At approval the rule of every irreversible action comes into force: the PreToolUse hook
/// enforces it from the state, and Claude Code enforces it from `.claude/settings.json`
/// (`permissions.deny` or `permissions.ask`). Each rule is a `rule` row in the ledger.
pub(crate) fn install_rules(ctx: &Ctx, st: &mut State, plan: &Plan) {
    let parsed: Vec<(&plan::Irreversible, plan::Rule)> = plan
        .irreversible
        .iter()
        .filter_map(|a| Some((a, plan::Rule::parse(a.rule_text()?).ok()?)))
        .collect();
    let wanted: Vec<(&str, String)> = parsed
        .iter()
        .map(|(_, r)| (r.mode.as_str(), r.permission()))
        .collect();
    let (added, problem) = match crate::settings::install(&ctx.root, &wanted) {
        Ok(added) => (added, None),
        Err(b) => (vec![], Some(b.reason)),
    };
    st.rules = parsed
        .iter()
        .map(|(a, r)| ActiveRule {
            rule: a.rule_text().unwrap_or("").to_string(),
            action: a.action.clone(),
            task: a.task_id().map(String::from),
            installed: added
                .iter()
                .any(|(m, p)| *m == r.mode && *p == r.permission()),
        })
        .collect();
    for a in &st.rules {
        let question = plan::rule_question(&a.action);
        ctx.record(
            &st.slug,
            "rule",
            "pass",
            &a.rule,
            json!({"action": a.action, "task": a.task,
                   "question": st.answers.contains_key(&question).then_some(question),
                   "settings": problem.clone().unwrap_or_else(|| ".claude/settings.json".into())}),
        );
    }
}

/// The rules go out of force: approval was withdrawn, or the feature ended. lmc takes back out
/// of `.claude/settings.json` only what it put there.
pub(crate) fn release_rules(ctx: &Ctx, st: &mut State) {
    if st.rules.is_empty() {
        return;
    }
    let parsed: Vec<plan::Rule> = st
        .rules
        .iter()
        .filter(|a| a.installed)
        .filter_map(|a| plan::Rule::parse(&a.rule).ok())
        .collect();
    let mine: Vec<(&str, String)> = parsed
        .iter()
        .map(|r| (r.mode.as_str(), r.permission()))
        .collect();
    let removed = crate::settings::remove(&ctx.root, &mine).unwrap_or(0);
    ctx.record(
        &st.slug,
        "rule-end",
        "pass",
        &format!("{} no longer in force", n(st.rules.len(), "rule")),
        json!({"settings_removed": removed}),
    );
    st.rules.clear();
}

fn approve_plan(ctx: &Ctx, st: &mut State) -> Res<()> {
    if !is_pre(st) {
        return fail(format!("nothing to approve in phase {}", st.phase));
    }
    let plan = load_plan(ctx, st)?;
    let (errors, open, pending) = triage(ctx, st, &plan);
    if !errors.is_empty() || !open.is_empty() || !pending.is_empty() || st.revise {
        return fail("the plan changed before approval landed; `lmc next` will ask again");
    }
    let w = ctx.work(st);
    let head = ctx.head();
    st.approved = Some(Approved {
        plan: sha_file(&w.join("plan.json")).unwrap_or_default(),
        spec: sha_file(&w.join("spec.md")).unwrap_or_default(),
        tier: plan.tier(),
        head: head.clone(),
        plan_text: fs::read_to_string(w.join("plan.json")).ok(),
        spec_text: fs::read_to_string(w.join("spec.md")).ok(),
    });
    st.head_seen = head.clone();
    let first = st.first_head.take();
    st.first_head = first.or_else(|| earliest_head(ctx, st)).or(head);
    // After a replan: a passed task the new plan leaves as it was stays passed. Every other pass
    // is discarded, and the ledger says so.
    let kept = kept_tasks(st, &plan);
    // A task that stuck before the replan, and that the new plan drops or changes, was never
    // finished.
    let unfinished = std::mem::take(&mut st.capped)
        .into_iter()
        .filter(|e| {
            st.baseline.as_ref().and_then(|b| b.tasks.get(e.task_id()))
                != plan
                    .task(e.task_id())
                    .map(|t| task_print(&plan, t))
                    .as_ref()
        })
        .collect();
    crate::impossible::keep(ctx, st, unfinished);
    let old = std::mem::take(&mut st.tasks);
    for (id, was) in &old {
        if was.status == "passed" && !kept.contains(id) {
            let why = if plan.task(id).is_none() {
                "the new plan has no such task"
            } else if st.baseline.as_ref().and_then(|b| b.tasks.get(id))
                == plan.task(id).map(|t| task_print(&plan, t)).as_ref()
            {
                "a task it builds on changed in the new plan"
            } else {
                "the new plan changes the task"
            };
            ctx.record(
                &st.slug,
                "task-reset",
                "pass",
                why,
                json!({"task": id, "why": "replan"}),
            );
        }
    }
    st.tasks = plan
        .tasks
        .iter()
        .map(|t| {
            let state = match old.get(&t.id) {
                Some(was) if kept.contains(&t.id) => was.clone(),
                _ => TaskState {
                    status: "pending".into(),
                    ..Default::default()
                },
            };
            (t.id.clone(), state)
        })
        .collect();
    if plan.is_experiment() {
        crate::experiment::begin(st);
    }
    start_build(ctx, st, &plan)?;
    ctx.record(
        &st.slug,
        "approve",
        "pass",
        &format!("tier {}", plan.tier()),
        // The approval covers the plan's assumptions: the row counts them, and the pinned plan
        // (its hash) holds each one.
        json!({"hash": st.approved.as_ref().map(|a| &a.plan), "kept": kept,
               "assumptions": plan.assumptions.len()}),
    );
    claim(ctx, st, &plan, false);
    Ok(())
}

/// The build of `plan` begins: its tasks are in `st.tasks`.
fn start_build(ctx: &Ctx, st: &mut State, plan: &Plan) -> Res<()> {
    st.baseline = Some(baseline_of(plan));
    st.replanned = false;
    st.phase = "building".into();
    st.verify_seq = None;
    st.verify_escalated = false;
    st.briefed = false;
    st.refused = None;
    write_manifest(ctx, st, plan)
}

/// The files the build of `plan` may change are claimed, and its rules are installed.
fn claim(ctx: &Ctx, st: &mut State, plan: &Plan, removal: bool) {
    let base = st
        .worktree
        .as_ref()
        .map(|w| w.base.clone())
        .filter(|b| !b.is_empty())
        .or_else(|| ctx.branch());
    let files = plan.files();
    let mut extra = json!({"files": files, "head": st.base(), "base": base});
    if removal {
        extra["removal"] = json!(true);
    }
    ctx.record(&st.slug, "claim", "pass", &n(files.len(), "file"), extra);
    install_rules(ctx, st, plan);
}

/// `Remove now` (KL-14): the removal tasks are built as any build, under the approval the plan
/// has. Returns what Claude is told when the removal cannot start.
fn remove_now(ctx: &Ctx, st: &mut State) -> Res<Option<String>> {
    let plan = load_plan(ctx, st)?.removal();
    st.phase = "building".into();
    let alone =
        crate::worktree::split(st).is_some() || ctx.active().iter().all(|f| f.1.slug == st.slug);
    let why = match crate::worktree::present(st) {
        Err(e) => Some(e.reason),
        Ok(()) if !alone => Some(
            "this feature was built in the project folder, where another feature is active now"
                .into(),
        ),
        Ok(()) => None,
    };
    if let Some(why) = why {
        st.phase = "done".into();
        return Ok(Some(format!(
            "lmc cannot start the removal: {why}. Tell the human so; the question comes again."
        )));
    }
    if let Some(w) = st.watch.as_mut() {
        w.on_time = crate::keep::on_time(ctx, w);
        w.removing = true;
    }
    if let Some(a) = st.approved.as_mut() {
        a.head = ctx.head();
        st.first_head = a.head.clone();
        st.head_seen = a.head.clone();
        st.gaps.clear();
    }
    st.tasks = plan
        .tasks
        .iter()
        .map(|t| {
            let state = TaskState {
                status: "pending".into(),
                ..Default::default()
            };
            (t.id.clone(), state)
        })
        .collect();
    st.signoffs.clear();
    st.judged.clear();
    st.baseline_run = None;
    if let Some(w) = st.worktree.as_mut() {
        crate::worktree::list(ctx, w)?;
    }
    start_build(ctx, st, &plan)?;
    claim(ctx, st, &plan, true);
    Ok(None)
}

/// The human asks to continue after "Not yet".
pub fn cmd_resume(ctx: &Ctx, _args: &[String]) -> Res<Value> {
    let mut st = ctx.state()?;
    // The ledger shows that a pause ended and how; a resume with nothing paused is not a row.
    if st.held {
        ctx.record(
            &st.slug,
            "resume",
            "pass",
            "the pause ended with `lmc resume`",
            json!({"phase": st.phase}),
        );
    }
    // "Not yet" at a failed final check means the human fixes the environment outside and says
    // continue: the checks run again, and only a new failure asks again. Without a pause the
    // question is still open and is asked again as it is.
    if st.held && st.phase == "verifying" {
        st.verify_escalated = false;
    }
    st.held = false;
    st.hold_reason = None;
    st.close();
    ctx.save(&st)?;
    cmd_next(ctx, &[])
}

/// `lmc pause`: the human asked in words to stop for now. Only a message the human typed since
/// the last `lmc next` allows it, so the coordinator cannot pause the work on its own. One `stop`
/// row (`why: stop`) records the pause; the Stop hook then lets every turn end, and `lmc next`
/// starts nothing until the human writes again.
pub fn cmd_pause(ctx: &Ctx, _args: &[String]) -> Res<Value> {
    let mut st = ctx.state()?;
    if st.phase == "done" {
        return fail(format!(
            "{} is finished: there is nothing to pause",
            st.title
        ));
    }
    if !st.prompted && !st.paused {
        return fail(format!(
            "lmc pauses only when the human asks, and the human has written nothing since the last `lmc next`. \
             Go on with the loop: run `{}`.",
            next_cmd(&st)
        ));
    }
    let (work, resume) = if is_pre(&st) {
        ("plan", "/lmc-sdlc:plan")
    } else {
        ("build", "/lmc-sdlc:run")
    };
    if !st.paused {
        let done = st.tasks.values().filter(|s| s.status == "passed").count();
        let agents = in_flight(ctx, &st);
        ctx.record(
            &st.slug,
            "stop",
            "hold",
            &format!(
                "the human paused the {work} ({done}/{} tasks, phase {})",
                st.tasks.len(),
                st.phase
            ),
            json!({"session": st.session, "tasks": Some(&agents).filter(|a| !a.is_empty()),
                   "why": "stop"}),
        );
    }
    st.paused = true;
    st.prompted = false;
    ctx.save(&st)?;
    let message = format!(
        "The {work} is paused, and `{resume}` resumes it. An agent already at work may still finish; its result \
         is recorded."
    );
    Ok(verdict(&st, vec![wait_human(message, vec![next_cmd(&st)])]))
}

/// The confirmations `lmc replan`, `lmc abandon`, `lmc shelve` and `lmc impossible export` ask: kind, question,
/// the yes option, what it does.
const CONFIRM: [(&str, &str, &str, &str); 4] = [
    (
        "replan",
        "Withdraw the approval and change the plan? A passed task that the new plan leaves as it is stays passed; a task the plan changes is built again, and so is a task in progress now, which stops.",
        "Replan",
        "Withdraw approval",
    ),
    (
        "abandon",
        "Abandon this feature? lmc ends it and commits nothing: the files it built stay as they are, uncommitted, in the working tree, for you to keep or discard.",
        "Abandon",
        "End the feature now",
    ),
    (
        "shelve",
        "Set this feature aside, so that another can start? Its answers, its approval and its passed tasks stay. Until it goes on, lmc guards nothing of it: no edit gate, and none of its rules for irreversible actions.",
        "Set it aside",
        "Go on with it later",
    ),
    (
        "export",
        "Copy the impossible list to IMPOSSIBLE.md at the project root, where git tracks it?",
        "Export",
        "Write IMPOSSIBLE.md",
    ),
];

/// The desk's question about a broken seal, when no feature is there to ask it, or its open question
/// about a revert or the impossible list, asked again with the next step of any feature. The questions of
/// `lmc ladder set` and `lmc init` come from those commands.
fn desk_ask(ctx: &Ctx, broken: Option<String>) -> Res<Option<Value>> {
    let (desk, mut st) = ctx.desk();
    if let Some(why) = broken {
        let no = ("Not yet", "Look at the files first; nothing goes on");
        let a = seal_ask(&desk, &mut st, &why, "shelved/", no);
        desk.save(&st)?;
        return Ok(Some(a));
    }
    // A feature that began since has asked it.
    if st.pending.as_ref().is_some_and(|p| p.kind == "seal") {
        st.close();
        desk.save(&st)?;
    }
    let a = match st.pending.as_ref().map(|p| p.kind.as_str()) {
        Some("export") => Some(confirm_ask(&desk, &mut st, "export")),
        Some("revert" | "caught") | None => crate::signals::revert_ask(&desk, &mut st),
        Some(_) => None,
    };
    if a.is_some() {
        desk.save(&st)?;
    }
    Ok(a)
}

pub(crate) fn confirm_ask(ctx: &Ctx, st: &mut State, kind: &str) -> Value {
    let (_, prompt, yes, does) = CONFIRM
        .iter()
        .find(|c| c.0 == kind)
        .copied()
        .unwrap_or(CONFIRM[1]);
    // The human confirms the change they asked for too, word for word. Claude may have written it
    // for them, so a long one is in a file they can read whole.
    let prompt = match (kind, &st.replan_with) {
        ("replan", Some(w)) => {
            const SHOWN: usize = 300;
            let mut place = String::new();
            if w.chars().count() > SHOWN {
                let file = ctx.work(st).join("change.md");
                let _ = fs::write(&file, format!("{w}\n"));
                place = format!(" is long; all of it is in {}", ctx.rel(&file));
            }
            format!("{prompt} Your change{place}: '{}'.", plain(w, SHOWN))
        }
        _ => prompt.to_string(),
    };
    decide::ask(
        ctx,
        st,
        kind,
        "Confirm",
        String::new(),
        &prompt,
        &[(yes, does), ("Keep going", "Change nothing")],
    )
}

/// True when `words`, of two words or more, are the human's whole last message or a whole line
/// or sentence of it, whatever its spaces, its capitals and a "please", and not a question. Words
/// picked from inside a sentence ("Why did T3 fail the tests?") are not the human's change.
fn typed_by_human(st: &State, words: &str) -> bool {
    let norm = |s: &str| {
        let s = plain(s, usize::MAX).to_lowercase();
        let s = s.trim_end_matches(['.', '!']);
        let s = s.strip_prefix("please ").unwrap_or(s);
        s.strip_suffix(" please").unwrap_or(s).to_string()
    };
    let words = norm(words);
    if words.split_whitespace().count() < 2 {
        return false;
    }
    let Some(said) = st.said.as_deref() else {
        return false;
    };
    let mut parts = split_sentences(said);
    // The state keeps a long message clipped: its last sentence may be a question cut short.
    // Whole, the message may be one sentence written over several lines.
    if said.ends_with('…') {
        parts.pop();
    } else {
        parts.push(said);
    }
    parts.iter().any(|s| !s.ends_with('?') && norm(s) == words)
}

/// The lines and sentences of `text`. A sentence ends at '.', '!' or '?' before a space or the end
/// of the text, so a dot inside a word (`lib.rs`, `2.0`) ends none.
fn split_sentences(text: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let ends =
            matches!(c, '.' | '!' | '?') && chars.peek().is_none_or(|(_, n)| n.is_whitespace());
        if ends || c == '\n' {
            out.push(text[start..=i].trim());
            start = i + 1;
        }
    }
    out.push(text[start..].trim());
    out.retain(|s| !s.is_empty());
    out
}

/// The human asks to replan or abandon; lmc confirms with them through AskUserQuestion.
pub(crate) fn confirm_cmd(ctx: &Ctx, kind: &str, words: &[String]) -> Res<Value> {
    let mut st = ctx.state()?;
    if st.phase == "done" {
        return fail("the feature is done");
    }
    if kind == "replan" && is_pre(&st) {
        return fail("the plan is not approved yet; tell Claude the change (`lmc change`)");
    }
    if kind == "replan" {
        st.replan_with = Some(words.join(" ").trim().to_string()).filter(|w| !w.is_empty());
        // The human wrote these words since the last `lmc next`: that is the answer. Words that
        // Claude chose are confirmed first.
        if let Some(w) = st
            .replan_with
            .clone()
            .filter(|w| st.prompted && crate::auto::on() && typed_by_human(&st, w))
        {
            withdraw(ctx, &mut st);
            add_change(ctx, &mut st, &w);
            st.close();
            ctx.save(&st)?;
            return Ok(json!({"ok": true, "after": format!("run `{}`", next_cmd(&st))}));
        }
    }
    let a = confirm_ask(ctx, &mut st, kind);
    ctx.save(&st)?;
    Ok(verdict(&st, vec![a]))
}

pub fn cmd_replan(ctx: &Ctx, args: &[String]) -> Res<Value> {
    confirm_cmd(ctx, "replan", args)
}

pub fn cmd_abandon(ctx: &Ctx, _args: &[String]) -> Res<Value> {
    confirm_cmd(ctx, "abandon", &[])
}

// ------------------------------------------------------------------ build-phase commands

pub fn cmd_task(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let (Some(action), Some(id)) = (args.first(), args.get(1)) else {
        return fail("usage: lmc task show|check <id>");
    };
    let st = ctx.state()?;
    guard_tamper(ctx, &st)?;
    let plan = load_plan(ctx, &st)?;
    let Some(t) = plan.task(id).cloned() else {
        return fail(format!("unknown task {id}"));
    };
    match action.as_str() {
        "show" => Ok(json!({"ok": true})
            .as_object()
            .cloned()
            .map(|mut m| {
                if let Value::Object(x) = task_json(ctx, &st, &plan, id) {
                    m.extend(x);
                }
                Value::Object(m)
            })
            .unwrap()),
        "check" => {
            let status = st
                .tasks
                .get(id)
                .map(|s| s.status.clone())
                .unwrap_or_default();
            if st.phase != "building" || status != "in_progress" {
                return fail(format!(
                    "{id} is not running (phase {}, status {status}); `lmc next` starts tasks",
                    st.phase
                ));
            }
            let (ctx, seen) = &crate::experiment::seat(ctx, &st, &plan, id);
            crate::worktree::present(seen)?;
            let began = SystemTime::now();
            let (code, out) = run_shell(&ctx.tree, &t.check, t.timeout.unwrap_or(600));
            let unwritten = if code == 0 {
                stale_evidence(ctx, &t, began)
            } else {
                vec![]
            };
            let passed = code == 0 && unwritten.is_empty();
            let result = if passed { "pass" } else { "fail" };
            // A check that prints nothing still leaves a row that says what was seen.
            let mut seen = tail(&out, 20);
            if !unwritten.is_empty() {
                seen = format!(
                    "the check passed (exit 0) and did not write its evidence: {}",
                    unwritten.join(", ")
                );
            } else if seen.trim().is_empty() {
                seen = format!("the check printed nothing (exit {code})");
            }
            let mut extra = json!({"task": id, "exit": code, "head": ctx.head(), "files_sha": files_hash(ctx, &t.files)});
            if passed && plan.is_batch() {
                extra["blobs"] = crate::batch::blobs(ctx, &t.files);
            }
            ctx.record(&st.slug, "task-check", result, &seen, extra);
            if passed && t.variant.is_none() && t.repo.is_none() {
                crate::streams::integrate(ctx, &st);
            }
            let mut v = json!({"ok": passed, "task": id, "exit": code, "tail": tail(&out, 40)});
            if !unwritten.is_empty() {
                v["reason"] = json!(format!(
                    "{id} check passed and did not write its evidence ({}); the check must write each file again \
                     on every run",
                    unwritten.join(", ")
                ));
            } else if code != 0 && t.by_human() {
                v["reason"] = json!(format!(
                    "{id} check failed (exit {code}); the step is the human's to do, so change nothing and run `{}`",
                    next_cmd(&st)
                ));
            } else if code != 0 {
                v["reason"] = json!(format!(
                    "{id} check failed (exit {code}); fix the code, never the check, and rerun"
                ));
            }
            Ok(v)
        }
        other => fail(format!("unknown task action {other}")),
    }
}

/// The evidence files of `t` its check did not write: missing, or older than the check's start.
fn stale_evidence(ctx: &Ctx, t: &plan::Task, began: SystemTime) -> Vec<String> {
    let secs = |at: SystemTime| at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let stale = |f: &&String| {
        let written = fs::metadata(ctx.tree.join(f)).and_then(|m| m.modified());
        written.map_or(true, |at| secs(at) < secs(began))
    };
    t.evidence.iter().filter(stale).cloned().collect()
}

/// `lmc verify` runs after the build, when every task has passed.
fn verify_ready(st: &State) -> Res<()> {
    if st.phase != "building" && st.phase != "verifying" {
        return fail(format!(
            "verify runs after the build, not in phase {}",
            st.phase
        ));
    }
    if !st.tasks.values().all(TaskState::settled) {
        return fail("every task must pass first: `lmc next`");
    }
    Ok(())
}

/// Removes the mark of the running verify when `cmd_verify` returns, however it returns.
struct VerifyMark<'a>(&'a Ctx);

impl Drop for VerifyMark<'_> {
    fn drop(&mut self) {
        self.0.verify_clear();
    }
}

/// A final check is named by its number (`F1`, as in plan.md); the exposure's checks, with
/// the change off and on, are `X1` and `X2` and run after them (KL-2).
pub(crate) fn finals(plan: &Plan) -> Vec<(String, &String)> {
    plan.checks
        .iter()
        .enumerate()
        .map(|(i, c)| (format!("F{}", i + 1), c))
        .chain(plan.exposure.iter().flat_map(|x| {
            [
                ("X1".to_string(), &x.off_check),
                ("X2".to_string(), &x.on_check),
            ]
        }))
        .collect()
}

pub fn cmd_verify(ctx: &Ctx, _args: &[String]) -> Res<Value> {
    let st = ctx.state()?;
    guard_tamper(ctx, &st)?;
    let plan = load_plan(ctx, &st)?;
    verify_ready(&st)?;
    crate::worktree::present(&st)?;
    // One verify at a time: the one that runs may be in the background, past the session's time
    // limit for a command, and its end wakes the coordinator.
    if let Some(v) = ctx.verify_running() {
        return Ok(
            json!({"ok": true, "running": true, "message": verify_wait(&v),
            "after": format!("end your turn; when the verification ends, run `{}`", next_cmd(&st))}),
        );
    }
    let started = now();
    if plan.is_experiment() {
        ctx.verify_mark(&started, 0, plan.tasks.len());
        let _mark = VerifyMark(ctx);
        return crate::experiment::verify(ctx, &plan);
    }
    // A feature in a worktree ends its verification with the worktree's pre-merge gate.
    let gated = st.worktree.clone().filter(|_| crate::worktree::enabled());
    let finals = finals(&plan);
    // A step the human left open has nothing to check.
    let built: Vec<&plan::Task> = plan
        .tasks
        .iter()
        .filter(|t| st.tasks.get(&t.id).is_none_or(|s| s.status != SKIPPED))
        .collect();
    let total = built.len() + finals.len() + usize::from(gated.is_some());
    ctx.verify_mark(&started, 0, total);
    let _mark = VerifyMark(ctx);
    let mut results = vec![];
    let mut reopened = vec![];
    let mut final_fail = vec![];
    // What the gate said, for the row of a verification that passed.
    let mut gate_said = String::new();
    // The checks run once. They run a second time only when the gate passed after it rewrote
    // files (a formatter): what is proven is then the code as the gate left it.
    for round in 0..2 {
        results.clear();
        reopened.clear();
        final_fail.clear();
        for t in &built {
            let at = crate::experiment::at(ctx, &st, &plan, &t.id);
            let (code, out) = run_shell(&at.tree, &t.check, t.timeout.unwrap_or(600));
            results.push(json!({"check": t.id, "exit": code}));
            ctx.verify_mark(&started, results.len(), total);
            if code != 0 {
                reopened.push(t.id.clone());
                ctx.record(
                    &st.slug,
                    "verify",
                    "fail",
                    &tail(&out, 20),
                    json!({"task": t.id}),
                );
            }
        }
        // A final check's command is printed only when it fails: a passing check's command is
        // text nobody in the session needs again.
        for (fid, c) in &finals {
            let (code, out) = run_shell(&ctx.tree, c, 1800);
            results.push(json!({"check": fid, "exit": code}));
            ctx.verify_mark(&started, results.len(), total);
            if code != 0 {
                // The end of the output only: the coordinator acts on none of it, and the ledger row
                // below keeps more for the question the human is asked.
                final_fail.push(json!({"check": fid, "command": c, "tail": tail(&out, 8)}));
                ctx.record(
                    &st.slug,
                    "verify",
                    "fail",
                    &tail(&out, 20),
                    json!({"check": c, "id": fid}),
                );
            }
        }
        // The gate runs last and only on a change that every check of the plan passes.
        let passes = reopened.is_empty() && final_fail.is_empty();
        let Some(w) = gated.as_ref().filter(|_| round == 0 && passes) else {
            break;
        };
        let g = crate::worktree::gate(ctx, w);
        let facts = json!({"command": g.command, "exit": g.exit, "runs": g.runs, "staged": g.staged,
                           "base": w.base, "behind": crate::worktree::behind(ctx, w, true), "head": ctx.head()});
        match &g.verdict {
            // The gate is a check like a final check: its failure goes to the human, as `GATE`.
            crate::worktree::Verdict::Fail => {
                results.push(json!({"check": "GATE", "exit": g.exit}));
                final_fail
                    .push(json!({"check": "GATE", "command": g.command, "tail": tail(&g.out, 8)}));
                ctx.record(
                    &st.slug,
                    "verify",
                    "fail",
                    &tail(&g.out, 20),
                    json!({"check": g.command, "id": "GATE"}),
                );
                break;
            }
            crate::worktree::Verdict::NoGate(why) => {
                ctx.record(&st.slug, "wt-gate", "skip", why, facts);
                gate_said = format!("; no pre-merge gate ran ({why})");
                break;
            }
            crate::worktree::Verdict::Pass => {
                ctx.record(
                    &st.slug,
                    "wt-gate",
                    "pass",
                    "the worktree's pre-merge gate passed",
                    facts,
                );
                gate_said = ", and the worktree's pre-merge gate".into();
                if g.staged.is_empty() {
                    break;
                }
            }
        }
    }
    // The checks may have run for minutes, and in the background: the hooks and `lmc next` wrote
    // the state meanwhile. It is read again, so nothing they wrote is undone. A build that the
    // human changed in that time (a replan) is not verified by checks of the plan before.
    let mut st = ctx.state()?;
    if verify_ready(&st).is_err() {
        return fail_with(
            "the build changed while the verification ran, so its result does not count",
            json!({"after": format!("run `{}`", next_cmd(&st))}),
        );
    }
    for id in &reopened {
        st.tasks.insert(
            id.clone(),
            TaskState {
                status: "pending".into(),
                ..Default::default()
            },
        );
    }
    if !reopened.is_empty() || !final_fail.is_empty() {
        st.phase = if reopened.is_empty() {
            "verifying"
        } else {
            "building"
        }
        .into();
        st.verify_escalated = reopened.is_empty();
        ctx.save(&st)?;
        results.retain(|r| r["exit"] != 0);
        return fail_with(
            "verification failed",
            json!({"failed": results, "reopened": reopened, "final_failures": final_fail, "after": format!("run `{}`", next_cmd(&st))}),
        );
    }
    st.verify_escalated = false;
    st.phase = "final_review".into();
    let exposed = match plan.exposure {
        Some(_) => ", the exposure's off and on checks",
        None => "",
    };
    let passed = format!(
        "{} and {}{exposed}{gate_said}",
        n(built.len(), "task check"),
        n(plan.checks.len(), "final check")
    );
    st.verify_seq = Some(ctx.record(
        &st.slug,
        "verify",
        "pass",
        &passed,
        json!({"head": ctx.head(), "files_sha": files_hash(ctx, &plan.files())}),
    ));
    ctx.save(&st)?;
    Ok(
        json!({"ok": true, "passed": passed, "phase": "final_review", "after": format!("run `{}`", next_cmd(&st))}),
    )
}

pub fn cmd_status(ctx: &Ctx, _args: &[String]) -> Res<Value> {
    if !ctx.has_state() {
        let mut v = json!({"ok": true, "active": false,
            "message": "No feature is active. Plan one with /lmc-sdlc:plan <spec-path>."});
        crate::signals::status(ctx, 0, &mut v);
        return Ok(v);
    }
    let st = ctx.state()?;
    let done = st.tasks.values().filter(|s| s.status == "passed").count();
    let tampered = tampered(ctx, &st);
    // Before approval the tasks are in the plan, not in the state: count them and the open
    // questions there. `None` when there is no plan yet, or it does not validate.
    let plan = read_plan(ctx, &st).ok().map(|(p, _)| p);
    let draft = plan.as_ref().filter(|_| is_pre(&st)).and_then(|p| {
        let (errors, open, _) = triage(ctx, &st, p);
        errors.is_empty().then_some((p.tasks.len(), open.len()))
    });
    let routing = plan.and_then(|p| p.routing());
    // `returns` is what the ledger counts over the whole feature, as in the sign-off brief and
    // the final report.
    let led = ctx.ledger_of(&st.slug);
    let mut tasks = json!(st.tasks);
    for id in st.tasks.keys() {
        let total = returns_total(&led, id);
        if total > 0 {
            tasks[id]["returns"] = json!(total);
        }
    }
    let mut message = status_message(
        &st,
        done,
        tampered.as_deref(),
        draft,
        baseline_accepted(ctx, &st),
    );
    if let Some(w) = crate::worktree::split(&st).filter(|_| st.phase != "done") {
        message += &format!(
            " It is built in the git worktree {} (branch {}).",
            w.path, w.branch
        );
    }
    if let Some(routing) = &routing {
        message += &format!("\n{routing}");
    }
    let mut v = json!({"ok": true, "active": st.phase != "done", "message": message, "routing": routing,
              "slug": st.slug, "title": st.title, "phase": st.phase,
              "tasks": tasks, "done": done, "total": st.tasks.len(), "signoffs": st.signoffs,
              "planned_tasks": draft.map(|d| d.0), "open_questions": draft.map(|d| d.1),
              "tampered": tampered, "actionable": actionable(ctx, &st)});
    if let Some(w) = crate::worktree::summary(ctx, &st, &led) {
        v["worktree"] = w;
    }
    crate::signals::status(ctx, usize::from(st.pending.is_some()), &mut v);
    Ok(v)
}

/// The status in words, for the human: what is active, how far it is, and what happens next.
/// `draft` is the plan before approval: its task count and its open questions.
fn status_message(
    st: &State,
    done: usize,
    tampered: Option<&str>,
    draft: Option<(usize, usize)>,
    baseline: Option<String>,
) -> String {
    let mut s = format!("{} ({}): ", st.title, st.slug);
    if st.phase == "done" {
        s += if st.abandoned { "abandoned." } else { "done." };
    } else {
        s += &format!("phase {}.", st.phase.replace('_', " "));
    }
    if is_pre(st) {
        s += &match draft {
            Some((tasks, 0)) => format!(" The plan has {}.", n(tasks, "task")),
            Some((tasks, open)) => format!(
                " The plan has {} and {} waiting for your answer.",
                n(tasks, "task"),
                n(open, "open question")
            ),
            None => " The planner has not finished the plan.".to_string(),
        };
    }
    if !st.tasks.is_empty() {
        s += &format!(" {done} of {} passed", n(st.tasks.len(), "task"));
        let other: Vec<String> = st
            .tasks
            .iter()
            .filter(|(_, t)| t.status != "passed" && t.status != "pending")
            .map(|(id, t)| format!("{id} {}", t.status.replace('_', " ")))
            .collect();
        if !other.is_empty() {
            s += &format!(" ({})", other.join(", "));
        }
        s.push('.');
    }
    if let Some(b) = baseline {
        s += &format!(" {b}");
    }
    if st.phase == "done" {
        return s;
    }
    if let Some(why) = tampered {
        s += &format!(" Stopped: {why}.");
    } else if st.pending.is_some() {
        s += " Waiting for your answer to a question.";
    } else if st.held {
        s += " Paused for you.";
    }
    s + if is_pre(st) {
        " Continue with /lmc-sdlc:plan."
    } else {
        " Continue with /lmc-sdlc:run, or say what to change in the plan."
    }
}

fn write_manifest(ctx: &Ctx, st: &State, plan: &Plan) -> Res<()> {
    // CHECKPOINT §7.1 job manifest. JSON scalars are valid YAML 1.2.
    let q = |v: &dyn erased::Ser| v.json();
    let mut l = vec![
        format!("name: {}", q(&st.slug)),
        "kind: feature".into(),
        format!("tier: {}", plan.tier()),
        format!(
            "model: {}",
            q(&plan
                .model
                .clone()
                .unwrap_or_else(|| plan::DEFAULT_MODEL.into()))
        ),
        format!(
            "effort: {}",
            q(&plan
                .effort
                .clone()
                .unwrap_or_else(|| plan::DEFAULT_EFFORT.into()))
        ),
        "steps:".into(),
    ];
    for t in &plan.tasks {
        l.push(format!("  - id: {}", q(&t.id)));
        l.push(format!("    title: {}", q(&t.title)));
        l.push(format!("    req: {}", q(&t.req)));
        l.push(format!("    depends_on: {}", q(&t.depends_on)));
        l.push(format!("    files: {}", q(&t.files)));
        l.push(format!("    check: {}", q(&t.check)));
        if t.by_human() {
            l.push("    by: \"human\"".into());
        }
    }
    if !plan.irreversible.is_empty() {
        l.push("irreversible:".into());
        for a in &plan.irreversible {
            l.push(format!("  - action: {}", q(&a.action)));
            l.push(format!("    rule: {}", q(&a.rule_text())));
            l.push(format!("    task: {}", q(&a.task_id())));
        }
    }
    l.push("checks:".into());
    l.extend(plan.checks.iter().map(|c| format!("  - {}", q(c))));
    l.push("exceptions: flag".into());
    let path = ctx
        .root
        .join(".claude")
        .join("jobs")
        .join(format!("{}.yaml", st.slug));
    io(
        "create .claude/jobs",
        fs::create_dir_all(path.parent().unwrap()),
    )?;
    io("write manifest", fs::write(path, l.join("\n") + "\n"))
}

mod erased {
    pub trait Ser {
        fn json(&self) -> String;
    }
    impl<T: serde::Serialize> Ser for T {
        fn json(&self) -> String {
            serde_json::to_string(self).unwrap_or_default()
        }
    }
}
