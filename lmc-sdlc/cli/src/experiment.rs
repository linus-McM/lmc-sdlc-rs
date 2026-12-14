//! Experiments (spec 04 §11). The variants of one spec are built side by side, each in a git
//! worktree of its own, and a funnel of stages cuts them down to one winner or none. Code reads,
//! ranks and cuts; no agent judges a variant.

use crate::ctx::{epoch, fail, io, read_number, run_shell, tail, Ctx, Res, State, Worktree};
use crate::decide;
use crate::flow::{n, next_cmd, CLI};
use crate::plan::{self, Choice, Criterion, Plan, Question, Stage, Variant};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// The winner's spec, for the human to plan as a feature (EX-14). Only lmc writes it.
pub const WINNER: &str = "winner-spec.md";
/// The option lmc adds to a testable plan question at rung 100 (EX-15).
pub const COMPARE: &str = "Build each and compare";
/// What the planner of an experiment is told, after the rules every plan follows.
pub const PLANNER: &str = "\nKind: experiment. Set \"kind\": \"experiment\". `variants` lists 2 or more \
    `{id, hypothesis}`, the hypothesis one sentence. Every task names its `variant` and depends only on tasks \
    of that variant; every variant has a task for each requirement that is not `global`. `funnel` is an ordered \
    list of stages `{stage, due, advance, users, rank_by, criteria}`: `due` dates increase, `advance` never \
    grows and is at most 1 in the last stage, and a stage that can leave more variants than `advance` names a \
    number criterion in `rank_by`. A criterion is `{id, text, type, threshold, read}`: type `pass` (the human \
    answers) or `number` (a `threshold` such as \">= 0.30\", and optionally a `read` command that prints one \
    number; `{variant}` in it is the variant id). A stage with `users: true` needs the `exposure` block. No \
    `keep`, no `irreversible`, tier 0 or 1.\n";
/// What the planner of a feature is told at rung 100.
pub const TESTABLE: &str =
    "\nA question of at most 3 options may carry \"testable\": true when each option is \
    behaviour the plan could build and a criterion could tell apart.\n";

static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9]+$").unwrap());

/// Where an experiment stands. The funnel itself is in the approved plan.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Exp {
    /// Each variant's worktree, by variant id.
    pub trees: BTreeMap<String, Tree>,
    /// The funnel stage being decided.
    pub stage: usize,
    /// The stage's readings by variant/criterion: a number, 1 or 0 for Pass or Fail, or none.
    pub readings: BTreeMap<String, Option<f64>>,
    /// The variants the human picked out of a tie.
    pub picks: Vec<String>,
    /// The variant, criterion and stage the open question asks about.
    pub asking: Option<(String, String, String)>,
    /// The cut variants whose one line of why is still to be asked (EX-12).
    pub why: Vec<String>,
    /// The sign-off before the first stage that users see is given (EX-9).
    pub signed: bool,
    /// The human asked for the stage's decision before its date.
    pub early: bool,
    pub winner: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Tree {
    pub worktree: Worktree,
    /// The commit the variant started from.
    pub head: Option<String>,
}

fn exp(st: &mut State) -> &mut Exp {
    st.exp.get_or_insert_with(Exp::default)
}

/// What is wrong with an experiment plan (EX-2..4, EX-7, EX-9).
pub fn errors(plan: &Plan, max: usize) -> Vec<String> {
    let mut e = vec![];
    let ids: BTreeSet<&str> = plan.variants.iter().map(|v| v.id.as_str()).collect();
    let count = plan.variants.len();
    if !(2..=max).contains(&count) {
        e.push(format!(
            "an experiment has 2 to {max} variants (`variants.max`); this plan has {count}"
        ));
    }
    if ids.len() != count {
        e.push("variant ids must differ".into());
    }
    for v in &plan.variants {
        if !ID.is_match(&v.id) {
            e.push(format!("variant id {:?} must be letters and digits", v.id));
        }
        let h = v.hypothesis.trim();
        if h.is_empty() || h.contains('\n') {
            e.push(format!(
                "variant {} needs a `hypothesis` of one sentence",
                v.id
            ));
        }
    }
    for t in &plan.tasks {
        if !t.variant.as_deref().is_some_and(|v| ids.contains(v)) {
            e.push(format!("task {} must name its `variant`", t.id));
        }
        for d in &t.depends_on {
            if plan.task(d).is_some_and(|o| o.variant != t.variant) {
                e.push(format!(
                    "task {} depends on {d}, a task of another variant",
                    t.id
                ));
            }
        }
    }
    for r in plan.requirements.iter().filter(|r| !r.global) {
        for v in &plan.variants {
            if !tasks_of(plan, &v.id).any(|t| t.req.contains(&r.id)) {
                e.push(format!(
                    "variant {} has no task for requirement {}",
                    v.id, r.id
                ));
            }
        }
    }
    if !plan.irreversible.is_empty() {
        e.push("an experiment has no `irreversible` entry".into());
    }
    if plan.keep.is_some() {
        e.push("an experiment has no `keep` block: its funnel decides".into());
    }
    if plan.funnel.is_empty() {
        e.push("an experiment needs a `funnel` of at least one stage".into());
    }
    let mut seen = BTreeSet::new();
    let (mut left, mut before, mut allowed) = (count, None::<i64>, usize::MAX);
    for (i, s) in plan.funnel.iter().enumerate() {
        let name = format!("funnel stage {}", i + 1);
        if s.stage.trim().is_empty() {
            e.push(format!("{name} needs a name (`stage`)"));
        }
        match plan::day(&s.due) {
            None => e.push(format!("{name}: `due` must be a date, YYYY-MM-DD")),
            Some(d) => {
                if before.is_some_and(|b| d <= b) {
                    e.push(format!(
                        "{name}: `due` must be later than the stage before it"
                    ));
                }
                before = Some(d);
            }
        }
        if s.advance == 0 || s.advance > allowed {
            e.push(format!(
                "{name}: `advance` is at least 1 and never grows from one stage to the next"
            ));
        }
        if s.criteria.is_empty() {
            e.push(format!("{name} needs at least one criterion"));
        }
        for c in &s.criteria {
            if c.id.trim().is_empty() || !seen.insert(c.id.as_str()) {
                e.push(format!(
                    "{name}: criterion id {:?} must be set and used once",
                    c.id
                ));
            }
            let threshold = c.threshold.as_deref().and_then(|t| plan::meets(t, 0.0));
            match c.kind.as_str() {
                "pass" => {}
                "number" if threshold.is_some() => {}
                "number" => e.push(format!(
                    "{name}: number criterion {} needs a `threshold` such as \">= 0.30\"",
                    c.id
                )),
                other => e.push(format!(
                    "{name}: criterion {} has type {other:?}; use pass or number",
                    c.id
                )),
            }
        }
        let ranked = s
            .rank_by
            .as_ref()
            .map(|r| s.criteria.iter().any(|c| c.id == *r && c.kind == "number"));
        if ranked == Some(false) {
            e.push(format!(
                "{name}: `rank_by` must name a number criterion of the stage"
            ));
        }
        if left > s.advance && ranked != Some(true) {
            e.push(format!(
                "{name} can leave {left} variants and lets {} go on: it needs a `rank_by` number criterion",
                s.advance
            ));
        }
        if s.users && plan.exposure.is_none() {
            e.push(format!(
                "{name} has `users: true`: the plan needs an `exposure` block"
            ));
        }
        left = left.min(s.advance);
        allowed = s.advance;
    }
    if plan.funnel.last().is_some_and(|s| s.advance > 1) {
        e.push("the last funnel stage lets at most 1 variant go on (`advance`)".into());
    }
    e
}

/// What the planner is told about experiments: the rules of one, or that a question may be testable.
pub fn planner(ctx: &Ctx, st: &State) -> &'static str {
    match st.kind.as_deref() {
        Some("experiment") => PLANNER,
        None if convertible(ctx, st) => TESTABLE,
        _ => "",
    }
}

/// A feature can become an experiment at rung 100, where its variants can have worktrees (EX-15).
fn convertible(ctx: &Ctx, st: &State) -> bool {
    st.kind.is_none() && st.worktree.is_some() && crate::ladder::standing(ctx).rung >= 100
}

/// A testable question has 2 or 3 options, and at rung 100 one more: `Build each and compare`.
pub fn testable(
    ctx: &Ctx,
    st: &State,
    plan: &Plan,
    errors: &mut Vec<String>,
    open: &mut [Question],
) {
    let marked: Vec<_> = plan.questions.iter().filter(|q| q.testable).collect();
    if marked.is_empty() {
        return;
    }
    let offer = convertible(ctx, st);
    for q in marked {
        if !(2..=3).contains(&q.options.len()) {
            errors.push(format!(
                "question {} is testable: it needs 2 or 3 options",
                q.id
            ));
        } else if let Some(o) = open.iter_mut().find(|o| o.id == q.id).filter(|_| offer) {
            o.options.push(Choice {
                label: COMPARE.into(),
                description: "Turn the plan into an experiment with one variant per option".into(),
                answer: COMPARE.into(),
            });
        }
    }
}

/// The change request `Build each and compare` stands for, when `q` offered it.
pub fn compare(q: &Question, answer: &str) -> Option<String> {
    let offered = answer == COMPARE && q.options.iter().any(|o| o.answer == COMPARE);
    let options: Vec<&str> = q
        .options
        .iter()
        .filter(|o| o.answer != COMPARE)
        .map(|o| o.answer.as_str())
        .collect();
    offered.then(|| {
        format!(
            "Build each option of {} and compare: make the plan an experiment with one variant per option ({}), and add the funnel.",
            q.id,
            options.join("; ")
        )
    })
}

/// The experiment's part of plan.md.
pub fn md(plan: &Plan) -> Vec<String> {
    if !plan.is_experiment() {
        return vec![];
    }
    let mut l = vec!["## Variants".to_string(), String::new()];
    l.extend(
        plan.variants
            .iter()
            .map(|v| format!("- **{}** {}", v.id, v.hypothesis)),
    );
    l.extend([String::new(), "## Funnel".into(), String::new()]);
    for (i, s) in plan.funnel.iter().enumerate() {
        let rank = s
            .rank_by
            .as_ref()
            .map_or(String::new(), |r| format!(", ranked by {r}"));
        let users = if s.users { ", users see it" } else { "" };
        l.push(format!(
            "{}. **{}**: due {}, {} on{rank}{users}",
            i + 1,
            s.stage,
            s.due,
            n(s.advance, "variant")
        ));
        for c in &s.criteria {
            let rule = match (&c.threshold, &c.read) {
                (Some(t), Some(r)) => format!("number {t}, read by `{r}`"),
                (Some(t), None) => format!("number {t}"),
                _ => c.kind.clone(),
            };
            l.push(format!("   - {} ({rule}): {}", c.id, c.text));
        }
    }
    l.push(String::new());
    l
}

/// The variants still in: those with a task in the state. A cut takes a variant's tasks out.
pub fn alive<'a>(st: &State, plan: &'a Plan) -> Vec<&'a Variant> {
    plan.variants
        .iter()
        .filter(|v| tasks_of(plan, &v.id).any(|t| st.tasks.contains_key(&t.id)))
        .collect()
}

fn tasks_of<'a>(plan: &'a Plan, variant: &'a str) -> impl Iterator<Item = &'a plan::Task> {
    plan.tasks
        .iter()
        .filter(move |t| t.variant.as_deref() == Some(variant))
}

/// Approval starts the experiment over; the worktrees that are there stay.
pub fn begin(st: &mut State) {
    let trees = st.exp.take().map(|e| e.trees).unwrap_or_default();
    st.exp = Some(Exp {
        trees,
        ..Exp::default()
    });
}

/// Each variant still in gets its worktree on branch `exp/<slug>-<variant>` (EX-5).
pub fn trees(ctx: &Ctx, st: &mut State, plan: &Plan) -> Res<()> {
    let Some(base) = st.worktree.as_ref().map(|w| w.base.clone()) else {
        return Ok(());
    };
    for v in alive(st, plan) {
        if exp(st).trees.contains_key(&v.id) {
            continue;
        }
        let worktree = crate::worktree::extra(ctx, &format!("exp/{}-{}", st.slug, v.id), &base)?;
        let head = ctx
            .git_in(Path::new(&worktree.dir), &["rev-parse", "HEAD"])
            .map(|h| h.trim().to_string());
        exp(st).trees.insert(v.id.clone(), Tree { worktree, head });
    }
    Ok(())
}

fn tree_of<'a>(st: &'a State, plan: &Plan, task: &str) -> Option<&'a Tree> {
    let t = plan.task(task)?;
    match (&t.variant, &t.repo) {
        (Some(variant), _) => st.exp.as_ref()?.trees.get(variant),
        (None, Some(repo)) => st.repos.get(repo),
        _ => None,
    }
}

/// The context of `task`: its variant's worktree, its second repository's, or the feature's own.
pub fn at(ctx: &Ctx, st: &State, plan: &Plan, task: &str) -> Ctx {
    let dir = tree_of(st, plan, task).map(|t| PathBuf::from(&t.worktree.dir));
    ctx.with_tree(dir.unwrap_or_else(|| ctx.tree.clone()))
}

/// The state as `task` sees it: the worktree and the starting commit are its variant's, or its
/// second repository's. Never saved.
pub fn view<'a>(st: &'a State, plan: &Plan, task: &str) -> Cow<'a, State> {
    let Some(t) = tree_of(st, plan, task) else {
        return Cow::Borrowed(st);
    };
    let mut seen = st.clone();
    seen.worktree = Some(t.worktree.clone());
    if let Some(a) = seen.approved.as_mut() {
        a.head = t.head.clone();
    }
    seen.first_head = t.head.clone();
    seen.gaps.clear();
    Cow::Owned(seen)
}

/// Both, for a caller that works on one task.
pub fn seat<'a>(ctx: &Ctx, st: &'a State, plan: &Plan, task: &str) -> (Ctx, Cow<'a, State>) {
    (at(ctx, st, plan, task), view(st, plan, task))
}

fn variant_dirs(st: &State) -> impl Iterator<Item = &str> {
    let trees = st.exp.iter().flat_map(|e| e.trees.values());
    trees.map(|t| t.worktree.dir.as_str())
}

/// The worktrees of the feature besides its own: its variants', and its second repositories'.
pub fn dirs(st: &State) -> impl Iterator<Item = &str> {
    variant_dirs(st).chain(st.repos.values().map(|t| t.worktree.dir.as_str()))
}

/// True when `abs` is in a variant's or a second repository's worktree of this feature.
pub fn houses(st: &State, abs: &Path) -> bool {
    dirs(st).any(|d| abs.starts_with(d))
}

/// A tool call that names a variant's or a second repository's worktree is judged there.
pub fn rebind(ctx: Ctx, ev: &Value) -> Ctx {
    if !ev["tool_input"].is_object() {
        return ctx;
    }
    let Ok(st) = ctx.state() else {
        return ctx;
    };
    let named: Vec<&str> = ["file_path", "notebook_path", "command"]
        .iter()
        .filter_map(|k| ev["tool_input"][k].as_str())
        .chain(ev["cwd"].as_str())
        .collect();
    let dir = dirs(&st)
        .filter(|d| named.iter().any(|text| text.contains(d)))
        .max_by_key(|d| d.len())
        .map(PathBuf::from);
    match dir {
        Some(d) => ctx.with_tree(d),
        None => ctx,
    }
}

/// While the variants are built, code is edited in a variant's worktree, never in the feature's.
pub fn misplaced(ctx: &Ctx, st: &State, rel: &str) -> Option<String> {
    let dirs: Vec<&str> = variant_dirs(st).collect();
    let here = ctx.tree.to_string_lossy();
    let wrong = st.phase == "building"
        && !dirs.is_empty()
        && !dirs.contains(&here.as_ref())
        && !crate::flow::own_path(rel);
    wrong.then(|| {
        format!(
            "each variant of this experiment is built in its own git worktree: edit {rel} in one of {}",
            dirs.join(", ")
        )
    })
}

fn criterion<'a>(plan: &'a Plan, id: &str) -> Option<&'a Criterion> {
    plan.funnel
        .iter()
        .flat_map(|s| &s.criteria)
        .find(|c| c.id == id)
}

fn shown(c: &Criterion, value: Option<f64>) -> String {
    match (c.kind.as_str(), value) {
        (_, None) => "no reading".into(),
        ("pass", Some(v)) => if v > 0.0 { "pass" } else { "fail" }.into(),
        (_, Some(v)) => v.to_string(),
    }
}

fn met(c: &Criterion, value: Option<f64>) -> bool {
    match (c.kind.as_str(), value, c.threshold.as_deref()) {
        ("pass", Some(v), _) => v > 0.0,
        (_, Some(v), Some(t)) => plan::meets(t, v) == Some(true),
        _ => false,
    }
}

/// One line of learning.md (EX-12): the variant, its hypothesis, what happened and the readings.
fn learn(ctx: &Ctx, st: &State, plan: &Plan, variant: &str, what: &str) -> Res<()> {
    let hypothesis = plan
        .variants
        .iter()
        .find(|v| v.id == variant)
        .map_or("", |v| v.hypothesis.as_str());
    let readings: Vec<String> = st
        .exp
        .iter()
        .flat_map(|e| &e.readings)
        .filter_map(|(k, v)| {
            let (who, c) = k.split_once('/')?;
            let c = criterion(plan, c).filter(|_| who == variant)?;
            Some(format!("{} {}", c.id, shown(c, *v)))
        })
        .collect();
    let readings = if readings.is_empty() {
        String::new()
    } else {
        format!(" Readings: {}.", readings.join(", "))
    };
    crate::keep::log(
        ctx,
        st,
        &format!("{variant} ({hypothesis}) {what}.{readings}"),
    )
}

/// A variant leaves the experiment (EX-6, EX-11): a `cut` row, a line of learning.md, and its
/// tasks leave the state. No question is asked; the human may add one line of why later.
pub fn cut(
    ctx: &Ctx,
    st: &mut State,
    plan: &Plan,
    variant: &str,
    stage: &str,
    reason: &str,
    extra: Value,
) -> Res<()> {
    let mut row = json!({"variant": variant, "stage": stage});
    if let (Some(r), Value::Object(x)) = (row.as_object_mut(), extra) {
        r.extend(x);
    }
    let detail = format!("{variant} is cut at {stage}: {reason}");
    ctx.record(&st.slug, "cut", "pass", &detail, row);
    learn(ctx, st, plan, variant, &format!("cut at {stage}: {reason}"))?;
    for t in tasks_of(plan, variant) {
        if st.tasks.remove(&t.id).is_some() {
            st.ejected.push(t.id.clone());
        }
        st.awaiting.remove(&t.id);
        st.review_sent.remove(&t.id);
        st.review_mark.remove(&t.id);
    }
    exp(st).why.push(variant.into());
    Ok(())
}

/// A variant with a task at the return cap is cut, and the task goes on the impossible list.
/// True when a variant was cut: the plan the caller holds still has its tasks.
pub fn cut_stuck(ctx: &Ctx, st: &mut State, plan: &Plan) -> Res<bool> {
    let stuck: Vec<(String, String)> = plan
        .tasks
        .iter()
        .filter(|t| st.tasks.get(&t.id).is_some_and(|s| s.status == "escalated"))
        .filter_map(|t| Some((t.variant.clone()?, t.id.clone())))
        .collect();
    if stuck.is_empty() || !plan.is_experiment() {
        return Ok(false);
    }
    crate::impossible::keep(ctx, st, crate::impossible::stuck(ctx, st, plan));
    let mut gone = BTreeSet::new();
    for (variant, id) in stuck {
        if gone.insert(variant.clone()) {
            let reason = format!("task {id} reached the return cap");
            cut(
                ctx,
                st,
                plan,
                &variant,
                "build",
                &reason,
                json!({"task": id}),
            )?;
        }
    }
    Ok(true)
}

/// `lmc verify` of an experiment: each variant's task checks and the plan's checks run in its
/// worktree. A variant with a failing check is cut (EX-6); the rest go to the funnel.
pub fn verify(ctx: &Ctx, plan: &Plan) -> Res<Value> {
    let st = ctx.state()?;
    let finals = crate::flow::finals(plan);
    let mut failed = vec![];
    for v in alive(&st, plan) {
        let Some(tree) = st.exp.as_ref().and_then(|e| e.trees.get(&v.id)) else {
            return fail(format!(
                "variant {} has no worktree yet: run `{}` first",
                v.id,
                next_cmd(&st)
            ));
        };
        let checks = tasks_of(plan, &v.id)
            .map(|t| (t.id.clone(), &t.check, t.timeout.unwrap_or(600)))
            .chain(finals.iter().map(|(id, c)| (id.clone(), *c, 1800)));
        for (id, command, secs) in checks {
            let (code, out) = run_shell(Path::new(&tree.worktree.dir), command, secs);
            if code != 0 {
                let reason = format!("check {id} failed (exit {code}): {}", tail(&out, 3));
                failed.push((v.id.clone(), id, reason));
                break;
            }
        }
    }
    let mut st = ctx.state()?;
    for (variant, id, reason) in &failed {
        cut(
            ctx,
            &mut st,
            plan,
            variant,
            "verify",
            reason,
            json!({"check": id}),
        )?;
    }
    let left: Vec<&str> = alive(&st, plan).iter().map(|v| v.id.as_str()).collect();
    let passed = format!(
        "{} verified, {} cut",
        n(left.len(), "variant"),
        failed.len()
    );
    let seq = ctx.record(
        &st.slug,
        "verify",
        "pass",
        &passed,
        json!({"variants": left}),
    );
    st.verify_seq = Some(seq);
    st.verify_escalated = false;
    st.phase = "funnel".into();
    ctx.save(&st)?;
    let cut: Vec<&String> = failed.iter().map(|f| &f.0).collect();
    Ok(
        json!({"ok": true, "passed": passed, "phase": "funnel", "cut": cut,
              "after": format!("run `{}`", next_cmd(&st))}),
    )
}

/// One step of the funnel (EX-9..13). `None` means the phase moved on.
pub fn step(ctx: &Ctx, st: &mut State, plan: &Plan) -> Res<Option<Value>> {
    const LATER: (&str, &str) = ("Not yet", "Ask again when I say continue");
    loop {
        if let Some(v) = exp(st).why.first().cloned() {
            let title = st.title.clone();
            return Ok(Some(decide::ask(
                ctx,
                st,
                "cutwhy",
                "Why cut",
                String::new(),
                &format!("{title}: variant {v} is cut. Why, in one line? It goes in learning.md as typed."),
                &[("No line", "Add nothing about this cut"), LATER],
            )));
        }
        let alive = alive(st, plan);
        let at = exp(st).stage;
        let Some(stage) = plan.funnel.get(at).filter(|_| !alive.is_empty()) else {
            conclude(ctx, st, plan)?;
            return Ok(None);
        };
        if stage.users && !exp(st).signed {
            st.phase = "signoff".into();
            st.briefed = false;
            st.refused = None;
            st.judged.clear();
            st.signoffs.clear();
            return Ok(None);
        }
        if !exp(st).early && plan::day(&stage.due).is_some_and(|d| epoch() < d) {
            return Ok(Some(crate::flow::wait_human(
                format!(
                    "Stage {} of {} is due {}. `{CLI} decide {}` decides it now.",
                    stage.stage, st.title, stage.due, st.slug
                ),
                vec![next_cmd(st)],
            )));
        }
        for v in &alive {
            for c in &stage.criteria {
                if exp(st).readings.contains_key(&format!("{}/{}", v.id, c.id)) {
                    continue;
                }
                let mut intro = String::new();
                let tree = exp(st).trees.get(&v.id).map(|t| t.worktree.dir.clone());
                if let (Some(read), Some(dir)) =
                    (c.read.as_ref().filter(|_| c.kind == "number"), tree)
                {
                    let command = read.replace("{variant}", &v.id);
                    match read_number(Path::new(&dir), &command) {
                        Ok(value) => {
                            read_in(ctx, st, &stage.stage, &v.id, &c.id, Some(value));
                            continue;
                        }
                        Err(why) => intro = why,
                    }
                }
                exp(st).asking = Some((v.id.clone(), c.id.clone(), stage.stage.clone()));
                let about = format!(
                    "{}, stage {}, variant {} ({})",
                    st.title, stage.stage, v.id, v.hypothesis
                );
                return Ok(Some(if c.kind == "pass" {
                    decide::ask(
                        ctx,
                        st,
                        "verdict",
                        "Criterion",
                        intro,
                        &format!("{about}: does it meet {}? {}", c.id, c.text),
                        &[
                            ("Pass", "The variant meets the criterion"),
                            ("Fail", "It does not: the variant is cut"),
                            LATER,
                        ],
                    )
                } else {
                    decide::ask(
                        ctx,
                        st,
                        "measure",
                        "Reading",
                        intro,
                        &format!(
                            "{about}: {} is {}, and the threshold is {}. Type the reading as a number.",
                            c.id,
                            c.text,
                            c.threshold.as_deref().unwrap_or_default()
                        ),
                        &[("No reading", "None can be taken: the variant is cut"), LATER],
                    )
                }));
            }
        }
        if let Some(tie) = judge(ctx, st, plan, stage, alive)? {
            return Ok(Some(tie));
        }
    }
}

/// A reading is in: a `reading` row, and the stage's table.
fn read_in(
    ctx: &Ctx,
    st: &mut State,
    stage: &str,
    variant: &str,
    criterion: &str,
    value: Option<f64>,
) {
    let e = exp(st);
    e.readings.insert(format!("{variant}/{criterion}"), value);
    e.asking = None;
    let detail = value.map_or(format!("{variant} {criterion}: no reading"), |v| {
        format!("{variant} {criterion}: {v}")
    });
    ctx.record(
        &st.slug,
        "reading",
        "pass",
        &detail,
        json!({"variant": variant, "stage": stage, "criterion": criterion, "value": value}),
    );
}

/// Code decides the stage (EX-11): a variant that fails a criterion is cut, and when more remain
/// than `advance` the best by `rank_by` go on. A tie at the boundary is the human's to break.
fn judge(
    ctx: &Ctx,
    st: &mut State,
    plan: &Plan,
    stage: &Stage,
    alive: Vec<&Variant>,
) -> Res<Option<Value>> {
    let readings = exp(st).readings.clone();
    let value = |v: &Variant, c: &Criterion| {
        readings
            .get(&format!("{}/{}", v.id, c.id))
            .copied()
            .flatten()
    };
    let (mut on, mut out) = (vec![], vec![]);
    for v in alive {
        match stage.criteria.iter().find(|c| !met(c, value(v, c))) {
            Some(c) => out.push((v, format!("{} is {}", c.id, shown(c, value(v, c))), &c.id)),
            None => on.push(v),
        }
    }
    let rank = stage
        .rank_by
        .as_ref()
        .and_then(|r| stage.criteria.iter().find(|c| c.id == *r));
    let mut decided = None;
    if let Some(rank) = rank.filter(|_| on.len() > stage.advance && stage.advance > 0) {
        decided = Some(&rank.id);
        let lower = rank
            .threshold
            .as_deref()
            .is_some_and(|t| t.starts_with('<'));
        let score = |v: &Variant| {
            let x = value(v, rank).unwrap_or_default();
            if lower {
                -x
            } else {
                x
            }
        };
        on.sort_by(|a, b| score(b).total_cmp(&score(a)));
        let edge = score(on[stage.advance - 1]);
        let (sure, rest): (Vec<&Variant>, Vec<&Variant>) = on.iter().partition(|v| score(v) > edge);
        let (tied, below): (Vec<&Variant>, Vec<&Variant>) =
            rest.into_iter().partition(|v| score(v) == edge);
        let need = stage.advance - sure.len();
        let picked: Vec<&Variant> = if tied.len() == need {
            tied.clone()
        } else {
            let picks = &exp(st).picks;
            tied.iter()
                .filter(|v| picks.contains(&v.id))
                .take(need)
                .copied()
                .collect()
        };
        let lost = |v: &&&Variant| !picked.iter().any(|p| p.id == v.id);
        if picked.len() < need {
            let open: Vec<(&str, &str)> = tied
                .iter()
                .filter(lost)
                .take(4)
                .map(|v| (v.id.as_str(), v.hypothesis.as_str()))
                .collect();
            let ids: Vec<&str> = tied.iter().map(|v| v.id.as_str()).collect();
            let title = st.title.clone();
            return Ok(Some(decide::ask(
                ctx,
                st,
                "tie",
                "Tie",
                String::new(),
                &format!(
                    "{title}, stage {}: {} tie on {} at {} for {}. Which one goes on?",
                    stage.stage,
                    ids.join(" and "),
                    rank.id,
                    shown(rank, value(tied[0], rank)),
                    n(need - picked.len(), "place")
                ),
                &open,
            )));
        }
        for v in tied.iter().filter(lost) {
            out.push((v, format!("lost the tie on {}", rank.id), &rank.id));
        }
        for v in below {
            let why = format!(
                "ranked below by {}: {}",
                rank.id,
                shown(rank, value(v, rank))
            );
            out.push((v, why, &rank.id));
        }
        on = sure.into_iter().chain(picked).collect();
    }
    for (v, why, c) in out {
        cut(
            ctx,
            st,
            plan,
            &v.id,
            &stage.stage,
            &why,
            json!({"criterion": c}),
        )?;
    }
    for v in on {
        let detail = format!("{} goes on from {}", v.id, stage.stage);
        ctx.record(
            &st.slug,
            "advance",
            "pass",
            &detail,
            json!({"variant": v.id, "stage": stage.stage, "criterion": decided}),
        );
        let by = decided.map_or(String::new(), |c| format!(" by {c}"));
        learn(
            ctx,
            st,
            plan,
            &v.id,
            &format!("goes on from {}{by}", stage.stage),
        )?;
    }
    let e = exp(st);
    e.stage += 1;
    e.readings.clear();
    e.picks.clear();
    e.early = false;
    Ok(None)
}

/// The experiment ends with one winner or none (EX-13, EX-14); both close the feature.
fn conclude(ctx: &Ctx, st: &mut State, plan: &Plan) -> Res<()> {
    let winner = alive(st, plan).first().map(|v| (*v).clone());
    let work = ctx.work(st);
    if let Some(w) = &winner {
        let read = |name: &str| fs::read_to_string(work.join(name)).unwrap_or_default();
        let learning: Vec<String> = read(crate::keep::LEARNING)
            .lines()
            .skip(1)
            .map(String::from)
            .collect();
        let text = format!(
            "{}\n\n## Winner\n\n**{}** {}\n\n## Learning log\n{}\n",
            read("spec.md").trim_end(),
            w.id,
            w.hypothesis,
            learning.join("\n")
        );
        io("write winner-spec.md", fs::write(work.join(WINNER), text))?;
    }
    exp(st).winner = winner.map(|w| w.id);
    crate::flow::finish(ctx, st);
    Ok(())
}

/// The human's answer to a funnel question. `Some` is a note for the coordinator: the answer was
/// not used, and the question comes again.
pub fn answer(ctx: &Ctx, st: &mut State, kind: &str, text: &str) -> Res<Option<String>> {
    let unused = |what: &str| {
        Ok(Some(format!(
            "lmc did not use the human's answer {text:?}: {what}. Tell the human so; the question comes again."
        )))
    };
    match kind {
        "cutwhy" => {
            let e = exp(st);
            if e.why.is_empty() {
                return Ok(None);
            }
            let variant = e.why.remove(0);
            if text != "No line" {
                crate::keep::log(ctx, st, &format!("{variant} cut, why: {text}"))?;
            }
        }
        "tie" => {
            let pick = text.trim().to_string();
            let e = exp(st);
            if !e.picks.contains(&pick) {
                e.picks.push(pick);
            }
        }
        _ => {
            let Some((variant, criterion, stage)) = exp(st).asking.clone() else {
                return Ok(None);
            };
            let value = match (kind, text.trim()) {
                ("verdict", "Pass") => Some(1.0),
                ("verdict", "Fail") => Some(0.0),
                ("verdict", _) => return unused("the answer is Pass or Fail"),
                (_, "No reading") => None,
                (_, typed) => match typed.parse::<f64>() {
                    Ok(v) => Some(v),
                    Err(_) => return unused("a reading is one number"),
                },
            };
            read_in(ctx, st, &stage, &variant, &criterion, value);
        }
    }
    Ok(None)
}

/// What the sign-off before a stage that users see covers (EX-9).
pub fn signed(st: &State, plan: &Plan) -> String {
    let ids: Vec<&str> = alive(st, plan).iter().map(|v| v.id.as_str()).collect();
    let stage = st
        .exp
        .as_ref()
        .and_then(|e| plan.funnel.get(e.stage))
        .map_or("", |s| s.stage.as_str());
    format!(
        " Experiment: {} ({}) go to stage {stage}, where people outside the team see them.",
        n(ids.len(), "variant"),
        ids.join(", ")
    )
}

/// The experiment's part of the done report (EX-13, EX-14).
pub fn report(ctx: &Ctx, st: &State, report: &mut Value) {
    let Some(e) = st.exp.as_ref() else {
        return;
    };
    let work = ctx.work(st);
    let message = match &e.winner {
        Some(w) => format!(
            "{w} won. Plan it as a feature with `/lmc-sdlc:plan {}`; lmc starts no plan.",
            ctx.rel(&work.join(WINNER))
        ),
        None => "No winner: every variant was cut.".into(),
    };
    let worktrees: Vec<&String> = e.trees.values().map(|t| &t.worktree.path).collect();
    report["experiment"] = json!({"winner": e.winner, "message": message,
        "worktrees": worktrees, "worktrees_note": "These stay on disk; the human removes them.",
        "learning": ctx.rel(&work.join(crate::keep::LEARNING))});
}
