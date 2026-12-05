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
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

pub const PRE_APPROVAL: [&str; 3] = ["planning", "questions", "ready"];
const CLI: &str = ".checkpoint/lmc";
const SLUG_MAX: usize = 24;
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
const ASK_MAX: usize = 4;
/// The longest final message of a planner or a worker, in characters. The coordinator keeps every
/// reply in its context, and the ledger already holds the result.
pub const PLANNER_REPLY_MAX: usize = 300;
pub const WORKER_REPLY_MAX: usize = 600;
/// A reviewer's reply names what passed by id and spells out only what failed and what it found.
pub const REVIEWER_REPLY_MAX: usize = 2000;
/// A task check this short is shown whole in the approval question; a longer one is in plan.md.
const BRIEF_CHECK_MAX: usize = 60;

fn is_pre(st: &State) -> bool {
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

pub fn load_plan(ctx: &Ctx, st: &State) -> Res<Plan> {
    read_plan(ctx, st)
        .map(|(p, _)| p)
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
    (!bad.is_empty()).then(|| format!("approved {} changed after approval", bad.join(" and ")))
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

fn agent(agent: &str, description: &str, prompt: String) -> Value {
    json!({"kind": "agent", "agent": format!("lmc-sdlc:{agent}"), "description": description, "prompt": prompt})
}

fn run(command: String, timeout_ms: u64) -> Value {
    json!({"kind": "run", "command": command, "timeout_ms": timeout_ms})
}

fn wait_human(message: String, commands: Vec<String>) -> Value {
    json!({"kind": "wait_human", "message": message, "commands": commands})
}

/// The plan stage is over: the plan is approved, and /lmc-sdlc:run builds it.
fn handoff(st: &State) -> Value {
    let started = st.phase != "building" || st.tasks.values().any(|t| t.status != "pending");
    let what = if started {
        "continue the build where it stopped"
    } else {
        "build it until done"
    };
    json!({"kind": "handoff", "command": "/lmc-sdlc:run",
           "message": format!("The plan for {} is approved (phase {}). Run /lmc-sdlc:run to {what}.", st.slug, st.phase)})
}

/// `1 task`, `2 tasks`.
fn n(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// The `lmc next` call the coordinator makes after the actions, in the stage it is driving.
pub fn next_cmd(st: &State) -> String {
    match &st.stage {
        Some(s) => format!("{CLI} next --stage {s}"),
        None => format!("{CLI} next"),
    }
}

fn verdict(st: &State, actions: Vec<Value>) -> Value {
    let terminal = actions
        .iter()
        .any(|a| a["kind"] == "wait_human" || a["kind"] == "done" || a["kind"] == "handoff");
    let mut v = json!({"ok": true, "phase": st.phase, "actions": actions});
    if !terminal {
        v["after"] = json!(format!("run `{}`", next_cmd(st)));
    }
    v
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
            "fix" => "plan.json fails validation. Fix every error below and change nothing else.",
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
    p += &answers_block(st, mode == "write");
    p += "\nYour final message is one line, `<n> tasks, <m> open points`, and nothing else.";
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
        json!({"kind": "skill", "skill": "drawio", "args": args, "fallback": format!("{CLI} diagram")}),
        run(format!("{CLI} diagram --check"), 60_000),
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
    let qs: Vec<Value> = open
        .iter()
        .take(ASK_MAX)
        .map(|q| {
            let options: Vec<Value> = q
                .options
                .iter()
                .map(|o| json!({"label": o.label, "description": o.description}))
                .collect();
            json!({"header": q.header, "question": q.text, "multiSelect": false, "options": options})
        })
        .collect();
    // The count runs within the current round: a change the human asked for starts a new one, so
    // the questions it raises are "1 to 4 of 4", not "8 to 11 of 11".
    let answered = answered_questions(st).saturating_sub(st.round_base);
    let (first, last, total) = (answered + 1, answered + qs.len(), answered + open.len());
    let mut range = if first == last {
        format!("Question {first} of {total}")
    } else {
        format!("Questions {first} to {last} of {total}")
    };
    if !changes(st).is_empty() {
        range += " after your change";
    }
    json!({
        "kind": "ask",
        "intro": format!("{range}: open points of the plan that need your answer before it can be approved."),
        "remaining": open.len(),
        "questions": qs,
    })
}

/// How many plan questions the human has answered. Changes they asked for (`C<n>`) are answers
/// too, but not answers to a question.
fn answered_questions(st: &State) -> usize {
    st.answers.keys().filter(|k| !k.starts_with('C')).count()
}

/// The changes the human asked for before approval, oldest first: (`C<n>`, their words).
fn changes(st: &State) -> Vec<(&str, &str)> {
    let mut out: Vec<(usize, &str, &str)> = st
        .answers
        .iter()
        .filter_map(|(k, a)| {
            let n = k.strip_prefix('C')?.parse().ok()?;
            Some((n, k.as_str(), a.text.as_str()))
        })
        .collect();
    out.sort();
    out.into_iter().map(|(_, k, t)| (k, t)).collect()
}

// ------------------------------------------------------------------ init / settings

pub fn cmd_init(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let Some(spec_arg) = args.first().filter(|a| !a.starts_with("--")) else {
        return fail("usage: lmc init <spec-path> [--slug <slug>]");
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
    if ctx.has_state() {
        let st = ctx.state()?;
        if st.phase != "done" {
            return fail(format!(
                "feature {} is active in phase {}; finish it, or the human runs `lmc abandon`",
                st.slug, st.phase
            ));
        }
    }
    let title = text
        .lines()
        .find_map(|l| l.strip_prefix("# ").map(|t| t.trim().to_string()))
        .unwrap_or_else(|| {
            spec.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    // A short, readable slug: the spec's file name, or its heading when the file name says nothing.
    let stem = slugify(
        &spec
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        SLUG_MAX,
    );
    let slug = args
        .iter()
        .position(|a| a == "--slug")
        .and_then(|i| args.get(i + 1))
        .map(|s| slugify(s, 48))
        .unwrap_or_else(|| {
            if GENERIC_STEMS.contains(&stem.as_str()) {
                slugify(&title, SLUG_MAX)
            } else {
                stem
            }
        });
    let work = ctx.root.join(WORK).join(&slug);
    io("create work dir", fs::create_dir_all(&work))?;
    io("copy spec", fs::write(work.join("spec.md"), &text))?;
    let st = State {
        version: 2,
        slug: slug.clone(),
        title: title.clone(),
        phase: "planning".into(),
        spec: spec.display().to_string(),
        ..State::default()
    };
    ctx.save(&st)?;
    let exe = io("locate lmc", std::env::current_exe())?;
    // Point the shim at the launcher next to the binary, so it rebuilds after a source change.
    let launcher = exe.with_file_name("lmc");
    let exe = if exe.file_name().is_some_and(|n| n == "lmc-bin") && launcher.exists() {
        launcher
    } else {
        exe
    };
    let shim = ctx.gate.join("lmc");
    io(
        "write shim",
        fs::write(
            &shim,
            format!(
                "#!/bin/sh\nexec '{}' \"$@\"\n",
                exe.display().to_string().replace('\'', "'\\''")
            ),
        ),
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        io(
            "chmod shim",
            fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)),
        )?;
    }
    let had_settings = ctx.root.join(".claude").join("settings.json").exists();
    let settings = crate::settings::protect(&ctx.root)?;
    let excluded = exclude_own_paths(ctx, !had_settings);
    ctx.record(
        &slug,
        "init",
        "pass",
        &format!("spec {}", spec.display()),
        json!({"hash": sha_file(&work.join("spec.md"))}),
    );
    Ok(
        json!({"ok": true, "slug": slug, "title": title, "spec": format!("{WORK}/{slug}/spec.md"),
              "cli": CLI, "settings": settings, "git_excluded": excluded,
              "after": format!("run `{CLI} next --stage plan`")}),
    )
}

/// lmc's working files are not project files. List them in the clone's `.git/info/exclude`, so
/// `git status`, and any check built on it, does not count them. Nothing is committed and no
/// tracked file changes. `.claude/settings.json` is listed only when lmc created it.
fn exclude_own_paths(ctx: &Ctx, own_settings: bool) -> Vec<String> {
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
        let body = sha_file(&ctx.root.join(f)).unwrap_or_else(|| "absent".into());
        all += &format!("{f}\0{body}\0");
    }
    sha_str(&all)[..12].to_string()
}

// ------------------------------------------------------------------ next: the state machine

pub fn cmd_next(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let mut st = ctx.state()?;
    let stored = st.stage.clone();
    match args {
        [] => {}
        [flag, stage] if flag == "--stage" && (stage == "plan" || stage == "build") => {
            st.stage = Some(stage.clone());
        }
        _ => return fail("usage: lmc next [--stage plan|build]"),
    }
    let answered = match decide::take(ctx, &mut st) {
        Some((kind, answer)) => {
            apply(ctx, &mut st, &kind, &answer)?;
            true
        }
        None => false,
    };
    if let Some(why) = ctx.broken_seal() {
        let a = decide::ask(
                &mut st,
                "seal",
                "Tampering",
                format!("{why}. Look at .checkpoint/state.json and .checkpoint/log.jsonl before you answer."),
                ".checkpoint/ was changed outside lmc. Accept it as it is now?",
                &[
                    ("Accept it", "Treat the current state and ledger as genuine and continue"),
                    ("Abandon", "End the feature"),
                ],
            );
        let v = verdict(&st, vec![a]);
        ctx.save(&st)?;
        return Ok(v);
    }
    match st.stage.as_deref() {
        Some("plan") if !is_pre(&st) => {
            st.handoff = st.phase != "done";
            ctx.save(&st)?;
            return Ok(verdict(&st, vec![handoff(&st)]));
        }
        Some("build") if is_pre(&st) => {
            // A refusal changes nothing: the stage, an open question and the pause flag stay as
            // they were. Only an answer the human already gave is kept.
            if answered {
                st.stage = stored;
                ctx.save(&st)?;
            }
            return fail(format!(
                "the plan for {} is not approved yet (phase {}); finish it with /lmc-sdlc:plan, then run /lmc-sdlc:run",
                st.slug, st.phase
            ));
        }
        Some("build") => st.handoff = false,
        _ => {}
    }
    // An open question the human has not answered yet is neither cancelled nor a pause (only
    // "Not yet" pauses). The state machine runs again; when it reaches the same kind of question
    // it keeps the id, so a repeated `lmc next` returns the same ask.
    st.reask = st.pending.take();
    if let Some(kind) = st
        .reask
        .as_ref()
        .map(|p| p.kind.clone())
        .filter(|k| CONFIRM.iter().any(|c| c.0 == k))
    {
        let a = confirm_ask(&mut st, &kind);
        ctx.save(&st)?;
        return Ok(verdict(&st, vec![a]));
    }
    if st.held && st.phase != "done" {
        let commands = if is_pre(&st) {
            vec![format!("{CLI} change '<what>'"), format!("{CLI} resume")]
        } else {
            vec![
                format!("{CLI} resume"),
                format!("{CLI} replan"),
                format!("{CLI} abandon"),
            ]
        };
        let plan_md = ctx.work(&st).join("plan.md");
        let message = match (is_pre(&st), plan_md.exists()) {
            (true, true) => format!(
                "Paused. The plan is in {}. Say what to change, or say continue.",
                ctx.rel(&plan_md)
            ),
            (true, false) => "Paused. Say what to change, or say continue.".to_string(),
            (false, _) => "Paused. Say continue, replan or abandon.".to_string(),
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
    let (plan, text) = match read_plan(ctx, st) {
        Ok(x) => x,
        Err(errs) => {
            let missing = !plan_path(ctx, st).exists();
            return planner_round(
                ctx,
                st,
                if missing { "write" } else { "fix" },
                &if missing { vec![] } else { errs },
                &[],
            );
        }
    };
    let (errors, open, pending) = plan::triage(&plan, &st.answers);
    if !errors.is_empty() {
        st.phase = "planning".into();
        record_check(ctx, st, &text, &errors, 0, 0);
        return planner_round(ctx, st, "fix", &errors, &[]);
    }
    if st.revise {
        st.revise = false;
        return planner_round(ctx, st, "revise", &[], &pending);
    }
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
    let approve = if st.stage.as_deref() == Some("plan") {
        "Approve the plan; you then run /lmc-sdlc:run to build it"
    } else {
        "Approve the plan; workers then implement its tasks"
    };
    let question = format!(
        "{} Approve this plan, or type what to change?",
        brief(ctx, st, &plan)
    );
    actions.push(decide::ask(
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

fn planner_round(
    ctx: &Ctx,
    st: &mut State,
    mode: &str,
    errors: &[String],
    pending: &[Question],
) -> Res<Value> {
    if st.planner_rounds >= PLANNER_CAP {
        let detail: Vec<String> = errors
            .iter()
            .cloned()
            .chain(pending.iter().map(|q| format!("{} unresolved", q.id)))
            .collect();
        return Ok(verdict(
            st,
            vec![wait_human(
                format!("The planner failed {PLANNER_CAP} rounds in a row:\n- {}\nEdit the spec or answer differently, then run `{}`.", detail.join("\n- "), next_cmd(st)),
                vec![],
            )],
        ));
    }
    st.planner_rounds += 1;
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

fn ready_batch(plan: &Plan, st: &State) -> Vec<String> {
    let mut busy: BTreeSet<&str> = st
        .tasks
        .iter()
        .filter(|(_, s)| s.status == "in_progress")
        .filter_map(|(id, _)| plan.task(id))
        .flat_map(|t| t.files.iter().map(String::as_str))
        .collect();
    let mut batch = vec![];
    for t in &plan.tasks {
        let Some(s) = st.tasks.get(&t.id) else {
            continue;
        };
        if s.status != "pending"
            || t.depends_on
                .iter()
                .any(|d| st.tasks.get(d).map_or(true, |x| x.status != "passed"))
        {
            continue;
        }
        if t.files.iter().any(|f| busy.contains(f.as_str())) {
            continue;
        }
        busy.extend(t.files.iter().map(String::as_str));
        batch.push(t.id.clone());
    }
    batch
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
    if st.held || st.handoff || st.pending.is_some() || tampered(ctx, st).is_some() {
        return false;
    }
    match st.phase.as_str() {
        "building" => {
            let Ok(plan) = load_plan(ctx, st) else {
                return false;
            };
            !count(st, "in_progress").is_empty()
                || !ready_batch(&plan, st).is_empty()
                || st.tasks.values().all(|s| s.status == "passed")
        }
        "verifying" => !st.verify_escalated,
        "final_review" => true,
        _ => false,
    }
}

fn task_json(ctx: &Ctx, st: &State, plan: &Plan, id: &str) -> Value {
    let t = plan.task(id).cloned().unwrap_or_default();
    let reqs: Vec<&plan::Req> = plan
        .requirements
        .iter()
        .filter(|r| t.req.contains(&r.id))
        .collect();
    let led = ctx.ledger();
    let failure = led
        .iter()
        .rev()
        .find(|r| r["gate"] == "task-done" && r["task"] == id && r["result"] == "fail")
        .map(|r| r["detail"].clone());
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
    json!({"task": t, "status": st.tasks.get(id), "requirements": reqs, "constraints": constraints,
           "answers": st.answers, "check": check, "report": worker_report(&led, id, start),
           "depends_on_reports": depends_on, "last_failure": failure,
           "spec": format!("{WORK}/{}/spec.md", st.slug), "cli": CLI})
}

/// The final message of the worker that finished `task`, as the SubagentStop hook recorded it.
fn worker_report(led: &[Value], task: &str, after: Option<u64>) -> Option<String> {
    last(led, "task-report", task, after)
        .and_then(|r| r["detail"].as_str())
        .filter(|d| !d.is_empty())
        .map(String::from)
}

/// Every file git reports as changed or new, by name, without lmc's own paths and the spec the
/// human gave. A collapsed `dir/` entry is not a file, so untracked files are listed one by one.
fn changed_files(ctx: &Ctx, st: &State) -> Vec<String> {
    let spec = ctx.rel(std::path::Path::new(&st.spec));
    ctx.dirty()
        .into_iter()
        .filter(|f| f != &spec && !own_path(f) && !ctx.root.join(f).is_dir())
        .collect()
}

/// True for a path lmc or Claude Code owns, not the project: `.checkpoint/`, `lmc/`, `.claude/`.
pub fn own_path(f: &str) -> bool {
    [GATE, WORK, ".claude"]
        .iter()
        .any(|d| f == *d || f.starts_with(&format!("{d}/")))
}

/// A ledger row for a reviewer: what ran, when, on which code, and the end of its output.
fn row_brief(r: &Value) -> Value {
    json!({"seq": r["seq"], "ts": r["ts"], "gate": r["gate"], "result": r["result"], "exit": r["exit"],
           "head": r["head"], "files_sha": r["files_sha"], "tail": tail(r["detail"].as_str().unwrap_or(""), 5)})
}

/// What a FINAL reviewer reads in place of plan.md and the ledger: every requirement, every task
/// with its state, the changed files, and the latest verify row.
fn final_json(ctx: &Ctx, st: &State, plan: &Plan, files: &[String]) -> Value {
    let led = ctx.ledger();
    let tasks: Vec<Value> = plan
        .tasks
        .iter()
        .map(|t| {
            json!({"id": t.id, "title": t.title, "req": t.req, "files": t.files, "check": t.check,
                   "status": st.tasks.get(&t.id), "report": worker_report(&led, &t.id, None)})
        })
        .collect();
    let verify = st
        .verify_seq
        .and_then(|seq| led.iter().find(|r| r["seq"].as_u64() == Some(seq)))
        .map(row_brief);
    json!({"task": "FINAL", "title": st.title, "tier": plan.tier(), "requirements": plan.requirements,
           "tasks": tasks, "checks": plan.checks, "files": files, "verify": verify, "answers": st.answers,
           "spec": format!("{WORK}/{}/spec.md", st.slug)})
}

/// The prompt points at the task instead of carrying it: the coordinator reads this prompt and
/// types it again for the Agent call, so every byte here costs its context twice.
fn worker_action(st: &State, plan: &Plan, id: &str, note: Option<&str>) -> Value {
    let t = plan.task(id).map(|t| t.title.clone()).unwrap_or_default();
    let mut p = format!(
        "Task {id} of feature `{}`: {t}.\nFirst run `{CLI} task show {id}`: it prints the task as JSON (requirements, files, \
         check, the human's answers, and `last_failure` on a retry).\nDo exactly this task. Run `{CLI} task check {id}` until \
         it passes. Your final message is at most three sentences, then the line `TASK: {id}`, or `BLOCKED: {id} <reason>` \
         if you need a human decision. A hook refuses more than {WORKER_REPLY_MAX} characters.",
        st.slug
    );
    if let Some(n) = note {
        p += &format!("\n\nThis is a retry: {n}");
    }
    agent(
        "worker",
        &format!("{id} {}", t.chars().take(40).collect::<String>()),
        p,
    )
}

/// The diff a read-only reviewer reads: tracked files against the approved head. A file git does
/// not track yet is named, not copied: the reviewer reads the file itself, once, with line numbers.
fn write_patch(ctx: &Ctx, st: &State, name: &str, files: &[String]) -> Res<String> {
    let base = st.approved.as_ref().and_then(|a| a.head.clone());
    let mut out = String::new();
    for f in files {
        let tracked = ctx.git(&["ls-files", "--error-unmatch", f]).is_some();
        match (&base, tracked) {
            (Some(b), true) => {
                out += &ctx.git(&["diff", b.as_str(), "--", f]).unwrap_or_default();
            }
            _ => match fs::read_to_string(ctx.root.join(f)) {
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
    let dir = ctx.work(st).join("review");
    io("create review dir", fs::create_dir_all(&dir))?;
    let path = dir.join(format!("{name}.patch"));
    io("write patch", fs::write(&path, out))?;
    Ok(ctx.rel(&path))
}

fn reviewer_action(ctx: &Ctx, st: &State, plan: &Plan, id: &str) -> Res<Value> {
    let dir = ctx.work(st).join("review");
    io("create review dir", fs::create_dir_all(&dir))?;
    // What the reviewer must know goes in one file, not in the prompt (the reviewer has no shell
    // to ask lmc for it) and not in plan.md or the ledger, which grow with every task.
    let path = dir.join(format!("{id}.json"));
    let (files, scope, body) = if id == "FINAL" {
        let mut files: BTreeSet<String> = plan
            .tasks
            .iter()
            .flat_map(|t| t.files.iter().cloned())
            .collect();
        // Every untracked file by name: a collapsed `dir/` entry is not a file the reviewer can read.
        files.extend(changed_files(ctx, st));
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
        (
            t.files.clone(),
            format!("task {id}"),
            task_json(ctx, st, plan, id),
        )
    };
    io(
        "write task file",
        fs::write(
            &path,
            serde_json::to_string_pretty(&body).unwrap_or_default() + "\n",
        ),
    )?;
    let patch = write_patch(ctx, st, id, &files)?;
    let p = format!(
        "Review {scope} of feature `{slug}`.\nTask: {task}\nChanges: {patch}\nSpec: {WORK}/{slug}/spec.md\n\
         Reply with exactly one JSON object whose \"task\" is \"{id}\", and nothing else: `passed` ids, failed \
         `criteria`, `findings`. A hook refuses more than {REVIEWER_REPLY_MAX} characters.",
        slug = st.slug,
        task = ctx.rel(&path)
    );
    Ok(agent("reviewer", &format!("review {id}"), p))
}

fn next_build(ctx: &Ctx, st: &mut State) -> Res<Value> {
    if let Some(r) = tampered(ctx, st) {
        return Ok(stop_ask(st, &format!("{r}. Restore it, or replan.")));
    }
    let plan = load_plan(ctx, st)?;
    match st.phase.as_str() {
        "building" => next_building(ctx, st, &plan),
        "verifying" if st.verify_escalated => Ok(stop_ask(
            st,
            "A final check fails while every task check passes. Fix the plan's final checks (replan) or the environment.",
        )),
        "verifying" => Ok(verdict(st, vec![run(format!("{CLI} verify"), 600_000)])),
        "final_review" => next_final(ctx, st, &plan),
        "signoff" => {
            let tier = st.approved.as_ref().map_or(0, |a| a.tier);
            let need = (tier - st.signoffs.len() as i64).max(0) as usize;
            let mut intro = format!(
                "The work passed review. Tier {tier} needs {}",
                n(need, if st.signoffs.is_empty() { "sign-off" } else { "more sign-off" })
            );
            intro += &match (tier > 1, st.signoffs.is_empty()) {
                (false, _) => ".".to_string(),
                (true, true) => " from different people.".to_string(),
                (true, false) => format!(", from someone other than {}.", st.signoffs.join(", ")),
            };
            // The question carries what is signed, as the approval question carries the plan.
            let question = format!(
                "{} To sign off, type your name. Otherwise pick an option.",
                signoff_brief(ctx, st)
            );
            let a = decide::ask(
                st,
                "signoff",
                "Sign off",
                intro,
                &question,
                &[("Not yet", "Pause the sign-off"), ("Replan", "Withdraw approval and change the plan")],
            );
            Ok(verdict(st, vec![a]))
        }
        _ => Ok(verdict(st, vec![json!({"kind": "done", "report": report(ctx, st)})])),
    }
}

fn next_building(ctx: &Ctx, st: &mut State, plan: &Plan) -> Res<Value> {
    let led = ctx.ledger();
    let mut actions = vec![];
    for id in count(st, "in_progress") {
        let s = st.tasks[&id].clone();
        let chk = last(&led, "task-check", &id, s.start).filter(|r| r["result"] == "pass");
        if let Some(chk) = chk {
            match last(&led, "review", &id, chk["seq"].as_u64()) {
                Some(rev) if rev["result"] == "pass" => {
                    st.tasks.get_mut(&id).unwrap().status = "passed".into();
                    ctx.record(&st.slug, "task-done", "pass", "", json!({"task": id}));
                }
                Some(rev) => {
                    let detail = rev["detail"].as_str().unwrap_or("").to_string();
                    bounce(ctx, st, &id, &detail);
                }
                None => actions.push(reviewer_action(ctx, st, plan, &id)?),
            }
        } else if s.dispatched {
            bounce(ctx, st, &id, "the worker ended without a passing check");
        } else {
            st.tasks.get_mut(&id).unwrap().dispatched = true;
            actions.push(worker_action(st, plan, &id, None));
        }
    }
    for id in ready_batch(plan, st) {
        let retry = st.tasks[&id].returns > 0;
        let seq = ctx.record(&st.slug, "task-start", "pass", "", json!({"task": id}));
        let s = st.tasks.get_mut(&id).unwrap();
        s.status = "in_progress".into();
        s.start = Some(seq);
        s.dispatched = true;
        let note = retry.then(|| {
            "the previous attempt failed; `last_failure` in the task JSON says why".to_string()
        });
        actions.push(worker_action(st, plan, &id, note.as_deref()));
    }
    write_diagram_quiet(ctx, st, plan);
    if !actions.is_empty() {
        return Ok(verdict(st, actions));
    }
    if st.tasks.values().all(|s| s.status == "passed") {
        return Ok(verdict(st, vec![run(format!("{CLI} verify"), 600_000)]));
    }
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
                .unwrap_or("")
                .to_string();
            format!("- {id} {} after {} return(s): {why}", s.status, s.returns)
        })
        .collect();
    let a = decide::ask(
        st,
        "stuck",
        "Stuck tasks",
        format!("These tasks need a human decision:\n{}", stuck.join("\n")),
        "How should the build continue?",
        &[
            ("Retry", "Reset the stuck tasks' returns and try again"),
            ("Replan", "Withdraw approval and change the plan"),
            ("Abandon", "End the feature"),
            ("Not yet", "Pause"),
        ],
    );
    Ok(verdict(st, vec![a]))
}

/// A failed review or a worker that stopped without a pass: return the task, escalate at the cap.
fn bounce(ctx: &Ctx, st: &mut State, id: &str, detail: &str) {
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
    let led = ctx.ledger();
    let Some(rev) = last(&led, "review", "FINAL", st.verify_seq) else {
        return Ok(verdict(st, vec![reviewer_action(ctx, st, plan, "FINAL")?]));
    };
    if rev["result"] == "pass" {
        let tier = st.approved.as_ref().map_or(0, |a| a.tier);
        st.phase = if tier == 0 { "done" } else { "signoff" }.into();
        ctx.record(
            &st.slug,
            "final",
            "pass",
            &format!("tier {tier}"),
            json!({}),
        );
        write_diagram_quiet(ctx, st, plan);
        return next_build(ctx, st);
    }
    let detail = rev["detail"].as_str().unwrap_or("").to_string();
    let reopen: Vec<String> = rev["reopen"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .filter(|t| st.tasks.contains_key(t))
                .collect()
        })
        .unwrap_or_default();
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
            st,
            &format!("The final review failed without naming a task to reopen:\n{detail}"),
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
fn open_findings(led: &[Value], st: &State) -> Vec<Value> {
    let mut out = vec![];
    for r in latest_reviews(led, st) {
        for f in r["findings"].as_array().into_iter().flatten() {
            out.push(
                json!({"task": r["task"], "severity": f["severity"], "problem": f["problem"],
                            "path": f["path"], "line": f["line"]}),
            );
        }
    }
    out
}

/// What the human signs, on one line: tasks, verify, review verdicts and open findings.
fn signoff_brief(ctx: &Ctx, st: &State) -> String {
    const SHOWN: usize = 6;
    let led = ctx.ledger();
    let mut s = format!(
        "{}: {} of {} passed",
        st.title,
        count(st, "passed").len(),
        n(st.tasks.len(), "task")
    );
    let returned: Vec<String> = st
        .tasks
        .iter()
        .filter(|(_, t)| t.returns > 0)
        .map(|(id, t)| format!("{id} returned {}", n(t.returns as usize, "time")))
        .collect();
    if !returned.is_empty() {
        s += &format!(" ({})", returned.join(", "));
    }
    s.push('.');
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
    let findings = open_findings(&led, st);
    if findings.is_empty() {
        s += " No open findings.";
    } else {
        s += &format!(" {} not fixed:", n(findings.len(), "review finding"));
        for f in findings.iter().take(SHOWN) {
            let at = match (f["path"].as_str(), f["line"].as_u64()) {
                (Some(p), Some(l)) => format!(" {p}:{l}"),
                (Some(p), None) => format!(" {p}"),
                _ => String::new(),
            };
            // The finding as the hook stored it, in full: the human reads it before signing.
            s += &format!(
                " [{} {}{at}] {}",
                f["task"].as_str().unwrap_or("?"),
                f["severity"].as_str().unwrap_or("finding"),
                f["problem"].as_str().unwrap_or("").trim()
            );
            if !s.ends_with(['.', '…', '!', '?']) {
                s.push('.');
            }
        }
        if findings.len() > SHOWN {
            s += &format!(" And {} more.", findings.len() - SHOWN);
        }
    }
    s + &format!(" Ledger: {}.", ctx.rel(&ctx.ledger_path()))
}

fn report(ctx: &Ctx, st: &State) -> Value {
    let led = ctx.ledger();
    let reviews: Vec<Value> = led
        .iter()
        .filter(|r| r["gate"] == "review")
        .map(|r| json!({"task": r["task"], "result": r["result"]}))
        .collect();
    // lmc commits nothing: the report names what is left in the working tree for the human.
    let files = changed_files(ctx, st);
    let commit = if ctx.git(&["rev-parse", "--git-dir"]).is_none() {
        "This folder is not a git repository; nothing was committed.".to_string()
    } else if files.is_empty() {
        "The working tree has no uncommitted change.".to_string()
    } else {
        format!(
            "Nothing is committed: lmc never commits. {} changed or new; review and commit them yourself.",
            if files.len() == 1 { "1 file is".to_string() } else { format!("{} files are", files.len()) }
        )
    };
    json!({
        "title": st.title, "abandoned": st.abandoned,
        "tasks": st.tasks.iter().map(|(k, s)| json!({"id": k, "status": s.status, "returns": s.returns})).collect::<Vec<_>>(),
        "reviews": reviews, "findings": open_findings(&led, st), "signoffs": st.signoffs,
        "files": files, "commit": commit,
        "ledger": ctx.rel(&ctx.ledger_path()),
        "diagram": ctx.rel(&ctx.work(st).join("plan.drawio")),
    })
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
    let (errors, open, _) = plan::triage(&plan, &st.answers);
    if !errors.is_empty() || open.is_empty() {
        return (false, None);
    }
    let (mut changed, mut unread) = (false, vec![]);
    for q in &open {
        let given = decide::answer_to(ev, &q.text)
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty());
        let Some(given) = given else {
            if decide::asks(ev, &q.text) {
                unread.push(q.id.clone());
            }
            continue;
        };
        let text = q
            .options
            .iter()
            .find(|o| o.label == given)
            .map_or(given, |o| o.answer.clone());
        st.answers.insert(
            q.id.clone(),
            Answer {
                text: text.clone(),
                question: q.text.clone(),
            },
        );
        ctx.record(
            &st.slug,
            "human",
            "pass",
            &text,
            json!({"question": q.id, "kind": "answer"}),
        );
        changed = true;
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
    st.pending = None;
    let id = add_change(ctx, &mut st, &text);
    ctx.save(&st)?;
    Ok(json!({"ok": true, "id": id, "after": format!("run `{}`", next_cmd(&st))}))
}

/// Record a change the human asked for before approval; the planner revises next.
fn add_change(ctx: &Ctx, st: &mut State, text: &str) -> String {
    let id = format!(
        "C{}",
        st.answers.keys().filter(|k| k.starts_with('C')).count() + 1
    );
    st.answers.insert(
        id.clone(),
        Answer {
            text: text.to_string(),
            question: "Change the human asked for before approval".into(),
        },
    );
    st.revise = true;
    st.held = false;
    st.phase = "planning".into();
    // The questions this change raises are counted from 1.
    st.round_base = answered_questions(st);
    ctx.record(&st.slug, "change", "pass", text, json!({"question": id}));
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
            "Irreversible: {} → {}",
            a.action,
            a.rule.as_deref().unwrap_or("UNDECIDED")
        ));
    }
    l.push(format!(
        "Plan: {}  Diagram: {}",
        ctx.rel(&ctx.work(st).join("plan.md")),
        ctx.rel(&ctx.work(st).join("plan.drawio"))
    ));
    Ok(l.join("\n"))
}

/// The key lines of the plan on one line. The approval question carries them, so the human sees
/// what they approve in the question itself, whatever Claude printed before asking.
fn brief(ctx: &Ctx, st: &State, plan: &Plan) -> String {
    const TASKS: usize = 6;
    const FILES: usize = 4;
    // One name throughout: the spec's heading, as in the status, the sign-off and the report.
    let mut s = format!(
        "{} (tier {}, {}, {}).",
        st.title,
        plan.tier(),
        n(plan.requirements.len(), "requirement"),
        n(plan.tasks.len(), "task")
    );
    // After a change request the question says where the change went, so the human can check it
    // was applied without opening plan.md.
    for (id, text) in changes(st) {
        let word = Regex::new(&format!(r"\b{id}\b")).expect("an id is a valid pattern");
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
        // No double quote in the question: the text form of an answer event pairs on them.
        let text = clip_words(text, 120).replace('"', "'");
        s += &if cited.is_empty() {
            format!(" Your change {id} ('{text}'): no requirement cites it; check plan.md before you approve.")
        } else {
            format!(
                " Your change {id} ('{text}') is in {}{}.",
                id_list(&cited),
                if tasks.is_empty() {
                    String::new()
                } else {
                    format!(", built by {}", id_list(&tasks))
                }
            )
        };
    }
    for t in plan.tasks.iter().take(TASKS) {
        let mut files = t
            .files
            .iter()
            .take(FILES)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if t.files.len() > FILES {
            files += &format!(" +{} more", t.files.len() - FILES);
        }
        // A short check is shown whole. A long one is not clipped to a prefix that says nothing
        // (five checks of one plan began `python3 -m unittest -v tests.test_… && python3 -c "…`):
        // it is in plan.md, in full.
        s += &format!(" {} {}: {files}", t.id, t.title);
        if t.check.chars().count() <= BRIEF_CHECK_MAX && !t.check.contains('\n') {
            s += &format!("; check `{}`", t.check);
        }
        s.push('.');
    }
    if plan.tasks.len() > TASKS {
        s += &format!(" And {} more.", n(plan.tasks.len() - TASKS, "task"));
    }
    for a in &plan.irreversible {
        s += &format!(
            " Irreversible: {} → {}.",
            a.action,
            a.rule.as_deref().unwrap_or("UNDECIDED")
        );
    }
    s + &format!(
        " Full plan, with every check: {}.",
        ctx.rel(&ctx.work(st).join("plan.md"))
    )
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
    let (errors, open, pending) = plan::triage(&plan, &st.answers);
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
fn stop_ask(st: &mut State, why: &str) -> Value {
    let a = decide::ask(
        st,
        "stop",
        "Blocked",
        why.to_string(),
        "The build cannot continue as approved. What now?",
        &[
            ("Replan", "Withdraw approval and change the plan"),
            ("Abandon", "End the feature"),
            ("Not yet", "Pause; fix it outside, then say continue"),
        ],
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
    if let Some((kind, answer)) = decide::take(ctx, &mut st) {
        apply(ctx, &mut st, &kind, &answer)?;
        ctx.save(&st)?;
    }
    Ok(note)
}

/// Act on the human's answer to a decision.
fn apply(ctx: &Ctx, st: &mut State, kind: &str, answer: &str) -> Res<()> {
    match (kind, answer) {
        (_, "Not yet") => st.held = true,
        ("approve", "Approve") => approve_plan(ctx, st)?,
        ("approve", text) => {
            add_change(ctx, st, text);
        }
        ("seal", "Accept it") => {
            ctx.reseal();
            ctx.record(
                &st.slug,
                "reseal",
                "pass",
                "the human accepted .checkpoint/ as it is",
                json!({}),
            );
        }
        ("seal", "Abandon") => {
            ctx.reseal();
            abandon(ctx, st);
        }
        (_, "Replan") if !is_pre(st) => {
            st.phase = "planning".into();
            st.approved = None;
            st.revise = true;
            st.held = true;
            st.diagram = DiagramState::default();
            st.round_base = answered_questions(st);
            ctx.record(&st.slug, "replan", "pass", "approval withdrawn", json!({}));
        }
        (_, "Abandon") => abandon(ctx, st),
        ("stuck", "Retry") => {
            for (id, t) in st.tasks.iter_mut() {
                if t.status == "escalated" || t.status == "blocked" {
                    *t = TaskState {
                        status: "pending".into(),
                        ..Default::default()
                    };
                    ctx.record(
                        &st.slug,
                        "task-reset",
                        "pass",
                        "human retry",
                        json!({"task": id}),
                    );
                }
            }
        }
        ("signoff", name) if st.phase == "signoff" && !name.is_empty() => {
            if st.signoffs.iter().any(|s| s == name) {
                ctx.record(
                    &st.slug,
                    "signoff",
                    "fail",
                    &format!("{name} already signed off"),
                    json!({}),
                );
            } else {
                st.signoffs.push(name.to_string());
                ctx.record(&st.slug, "signoff", "pass", name, json!({}));
                if st.signoffs.len() as i64 >= st.approved.as_ref().map_or(0, |a| a.tier) {
                    st.phase = "done".into();
                }
            }
        }
        ("resume", _) => {}
        _ => st.held = true, // an answer lmc cannot act on: wait for the human
    }
    Ok(())
}

fn abandon(ctx: &Ctx, st: &mut State) {
    st.phase = "done".into();
    st.abandoned = true;
    ctx.record(&st.slug, "abandon", "pass", "", json!({}));
}

fn approve_plan(ctx: &Ctx, st: &mut State) -> Res<()> {
    if !is_pre(st) {
        return fail(format!("nothing to approve in phase {}", st.phase));
    }
    let plan = load_plan(ctx, st)?;
    let (errors, open, pending) = plan::triage(&plan, &st.answers);
    if !errors.is_empty() || !open.is_empty() || !pending.is_empty() || st.revise {
        return fail("the plan changed before approval landed; `lmc next` will ask again");
    }
    let w = ctx.work(st);
    st.approved = Some(Approved {
        plan: sha_file(&w.join("plan.json")).unwrap_or_default(),
        spec: sha_file(&w.join("spec.md")).unwrap_or_default(),
        tier: plan.tier(),
        head: ctx.head(),
    });
    st.tasks = plan
        .tasks
        .iter()
        .map(|t| {
            (
                t.id.clone(),
                TaskState {
                    status: "pending".into(),
                    ..Default::default()
                },
            )
        })
        .collect();
    st.phase = "building".into();
    st.verify_seq = None;
    st.verify_escalated = false;
    write_manifest(ctx, st, &plan)?;
    ctx.record(
        &st.slug,
        "approve",
        "pass",
        &format!("tier {}", plan.tier()),
        json!({"hash": st.approved.as_ref().map(|a| &a.plan)}),
    );
    Ok(())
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
    st.held = false;
    st.pending = None;
    ctx.save(&st)?;
    cmd_next(ctx, &[])
}

/// The confirmations `lmc replan` and `lmc abandon` ask: kind, question, the yes option, what it does.
const CONFIRM: [(&str, &str, &str, &str); 2] = [
    (
        "replan",
        "Withdraw the approval and change the plan?",
        "Replan",
        "Withdraw approval",
    ),
    (
        "abandon",
        "Abandon this feature?",
        "Abandon",
        "End the feature now",
    ),
];

fn confirm_ask(st: &mut State, kind: &str) -> Value {
    let (_, prompt, yes, does) = CONFIRM
        .iter()
        .find(|c| c.0 == kind)
        .copied()
        .unwrap_or(CONFIRM[1]);
    decide::ask(
        st,
        kind,
        "Confirm",
        String::new(),
        prompt,
        &[(yes, does), ("Keep going", "Change nothing")],
    )
}

/// The human asks to replan or abandon; lmc confirms with them through AskUserQuestion.
fn confirm_cmd(ctx: &Ctx, kind: &str) -> Res<Value> {
    let mut st = ctx.state()?;
    if st.phase == "done" {
        return fail("the feature is done");
    }
    if kind == "replan" && is_pre(&st) {
        return fail("the plan is not approved yet; tell Claude the change (`lmc change`)");
    }
    let a = confirm_ask(&mut st, kind);
    ctx.save(&st)?;
    Ok(verdict(&st, vec![a]))
}

pub fn cmd_replan(ctx: &Ctx, _args: &[String]) -> Res<Value> {
    confirm_cmd(ctx, "replan")
}

pub fn cmd_abandon(ctx: &Ctx, _args: &[String]) -> Res<Value> {
    confirm_cmd(ctx, "abandon")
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
            let (code, out) = run_shell(&ctx.root, &t.check, t.timeout.unwrap_or(600));
            let result = if code == 0 { "pass" } else { "fail" };
            ctx.record(
                &st.slug,
                "task-check",
                result,
                &tail(&out, 20),
                json!({"task": id, "exit": code, "head": ctx.head(), "files_sha": files_hash(ctx, &t.files)}),
            );
            let mut v = json!({"ok": code == 0, "task": id, "exit": code, "tail": tail(&out, 40)});
            if code != 0 {
                v["reason"] = json!(format!(
                    "{id} check failed (exit {code}); fix the code, never the check, and rerun"
                ));
            }
            Ok(v)
        }
        other => fail(format!("unknown task action {other}")),
    }
}

pub fn cmd_verify(ctx: &Ctx, _args: &[String]) -> Res<Value> {
    let mut st = ctx.state()?;
    guard_tamper(ctx, &st)?;
    let plan = load_plan(ctx, &st)?;
    if st.phase != "building" && st.phase != "verifying" {
        return fail(format!(
            "verify runs after the build, not in phase {}",
            st.phase
        ));
    }
    if st.tasks.values().any(|s| s.status != "passed") {
        return fail("every task must pass first: `lmc next`");
    }
    st.phase = "verifying".into();
    let mut results = vec![];
    let mut reopened = vec![];
    for t in &plan.tasks {
        let (code, out) = run_shell(&ctx.root, &t.check, t.timeout.unwrap_or(600));
        results.push(json!({"check": t.id, "exit": code}));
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
    // A final check is named by its number (`F1`, as in plan.md). Its command is printed only
    // when it fails: a passing check's command is text nobody in the session needs again.
    let mut final_fail = vec![];
    for (i, c) in plan.checks.iter().enumerate() {
        let fid = format!("F{}", i + 1);
        let (code, out) = run_shell(&ctx.root, c, 1800);
        results.push(json!({"check": fid, "exit": code}));
        if code != 0 {
            final_fail.push(json!({"check": fid, "command": c, "tail": tail(&out, 40)}));
            ctx.record(
                &st.slug,
                "verify",
                "fail",
                &tail(&out, 20),
                json!({"check": c, "id": fid}),
            );
        }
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
    let all_files: Vec<String> = plan
        .tasks
        .iter()
        .flat_map(|t| t.files.iter().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let passed = format!(
        "{} and {}",
        n(plan.tasks.len(), "task check"),
        n(plan.checks.len(), "final check")
    );
    st.verify_seq = Some(ctx.record(
        &st.slug,
        "verify",
        "pass",
        &passed,
        json!({"head": ctx.head(), "files_sha": files_hash(ctx, &all_files)}),
    ));
    ctx.save(&st)?;
    Ok(
        json!({"ok": true, "passed": passed, "phase": "final_review", "after": format!("run `{}`", next_cmd(&st))}),
    )
}

pub fn cmd_status(ctx: &Ctx, _args: &[String]) -> Res<Value> {
    if !ctx.has_state() {
        return Ok(json!({"ok": true, "active": false,
            "message": "No feature is active. Plan one with /lmc-sdlc:plan <spec-path>."}));
    }
    let st = ctx.state()?;
    let done = st.tasks.values().filter(|s| s.status == "passed").count();
    let tampered = tampered(ctx, &st);
    // Before approval the tasks are in the plan, not in the state: count them and the open
    // questions there. `None` when there is no plan yet, or it does not validate.
    let draft = read_plan(ctx, &st)
        .ok()
        .filter(|_| is_pre(&st))
        .and_then(|(p, _)| {
            let (errors, open, _) = plan::triage(&p, &st.answers);
            errors.is_empty().then_some((p.tasks.len(), open.len()))
        });
    Ok(
        json!({"ok": true, "active": st.phase != "done", "message": status_message(&st, done, tampered.as_deref(), draft),
              "slug": st.slug, "title": st.title, "phase": st.phase,
              "tasks": st.tasks, "done": done, "total": st.tasks.len(), "signoffs": st.signoffs,
              "planned_tasks": draft.map(|d| d.0), "open_questions": draft.map(|d| d.1),
              "tampered": tampered, "actionable": actionable(ctx, &st)}),
    )
}

/// The status in words, for the human: what is active, how far it is, and what happens next.
/// `draft` is the plan before approval: its task count and its open questions.
fn status_message(
    st: &State,
    done: usize,
    tampered: Option<&str>,
    draft: Option<(usize, usize)>,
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
        " Continue with /lmc-sdlc:run."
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
                .unwrap_or_else(|| "claude-opus-5-5".into()))
        ),
        format!(
            "effort: {}",
            q(&plan.effort.clone().unwrap_or_else(|| "medium".into()))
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
