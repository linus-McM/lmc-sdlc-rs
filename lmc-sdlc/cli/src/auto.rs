//! What lmc decides by itself, so that a build asks the human once: they read the plan and its
//! diagram, approve, and the next thing they see is the pull request.
//!
//! A decision made here is an `auto` row in the ledger, and the pull request lists every one. The
//! human is still asked for what only they can give: the approval, a sign-in, a step no agent can
//! do that other work waits for, and a failure no agent could repair.
//! `LMC_GATES=strict` asks every question instead, sign-offs included.

use crate::ctx::{last, Answer, Ctx, State};
use crate::flow;
use crate::plan::{Plan, Question};
use regex::Regex;
use serde_json::{json, Value};
use std::sync::LazyLock;

/// How often a failing verification goes back to the tasks by itself before the human is asked.
const VERIFY_TRIES: usize = 2;
/// A blocked worker waits for something no second worker can give: a sign-in, or a denied action.
static ONLY_HUMAN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^sign[ -]?in\b|a human must do this step").unwrap());

pub fn on() -> bool {
    std::env::var("LMC_GATES").map_or(true, |v| v != "strict")
}

/// What the planner is told: nobody answers questions after the approval.
pub const PLANNER: &str = "\nThe human reads this plan and its diagram once and approves it. The build then runs to a pull request \
    without them. Decide everything you can: take the sensible reading and state it in `assumptions`, which they see \
    before they approve. Add a question only when a wrong choice is costly to undo and neither the spec nor the code \
    settles it. Write an `ask` rule for an irreversible action whose rule nobody stated. Ask no stretch question, \
    and keep every process step the spec requires: list no `inherited` entry.\n\
    Assume that every tool of this session works, except one that the access list names as missing or declined: its \
    MCP servers, `gh` and the other command-line tools. A worker that meets a sign-in starts it then, so a step such a \
    tool can do is a worker's task and never the human's.\n";

pub fn record(ctx: &Ctx, st: &State, kind: &str, what: &str, task: Option<&str>) {
    ctx.record(
        &st.slug,
        "auto",
        "pass",
        what,
        json!({"kind": kind, "task": task}),
    );
}

/// The rows of this approval: a new plan starts the counts again.
fn since_approval(led: &[Value]) -> &[Value] {
    let from = led
        .iter()
        .rposition(|r| r["gate"] == "approve")
        .unwrap_or(0);
    &led[from..]
}

fn made<'a>(led: &'a [Value], kind: &'a str) -> impl Iterator<Item = &'a Value> {
    since_approval(led)
        .iter()
        .filter(move |r| r["gate"] == "auto" && r["kind"] == kind)
}

/// Every decision made without the human, oldest first, for the pull request.
pub fn decisions(led: &[Value]) -> Vec<&str> {
    led.iter()
        .filter(|r| r["gate"] == "auto")
        .filter_map(|r| r["detail"].as_str())
        .collect()
}

/// The answer lmc gives to an open point of the plan, when it has one: the safe default of a point
/// lmc found itself, and "leave it as the spec says" for the two the planner must ask.
fn default_of(q: &Question) -> Option<&str> {
    let first = q.options.first()?.answer.as_str();
    match q.kind.as_str() {
        "rule" => Some("Ask"),
        "placeholder" => Some("Planner proposes text"),
        "check" => Some(first),
        _ if first == "As specified" || first == "Keep" => Some(first),
        _ => None,
    }
}

/// Answer the open points lmc has a default for. True when it answered one.
pub fn answer_points(ctx: &Ctx, st: &mut State, open: &[Question]) -> bool {
    let mut any = false;
    for q in open {
        let Some(text) = default_of(q) else { continue };
        let what = format!("{} {text}.", q.text.trim());
        let seq = ctx.record(
            &st.slug,
            "auto",
            "pass",
            &what,
            json!({"kind": "point", "question": q.id}),
        );
        st.answers.insert(
            q.id.clone(),
            Answer {
                text: text.to_string(),
                question: q.text.clone(),
                seq,
                tasks: None,
            },
        );
        any = true;
    }
    any
}

/// A task that is blocked or at its return cap gets one more worker before the human is asked.
pub fn retry_stuck(ctx: &Ctx, st: &mut State, plan: &Plan) {
    let led = ctx.ledger_of(&st.slug);
    let stuck: Vec<(String, bool)> = st
        .tasks
        .iter()
        .filter(|(_, s)| s.status == "blocked" || (s.status == "escalated" && !plan.is_batch()))
        .map(|(id, s)| (id.clone(), s.status == "blocked"))
        .collect();
    for (id, blocked) in stuck {
        let again = made(&led, "stuck").any(|r| r["task"] == id.as_str());
        let why = last(&led, "task-blocked", &id, None).and_then(|r| r["detail"].as_str());
        let why = why.filter(|_| blocked).unwrap_or_default();
        if again || plan.is_experiment() || ONLY_HUMAN.is_match(why) {
            continue;
        }
        let (what, decision) = if blocked {
            (
                format!("{id} stopped for a decision ({}); lmc told the next worker to take the most sensible reading.", flow::plain(why, 200)),
                format!(
                    "Nobody answers during the build. You asked: {why} Take the most sensible reading that fits the spec \
                     and the plan, finish the task, and say in your report what you assumed."
                ),
            )
        } else {
            (
                format!("{id} was returned until its cap; lmc started it once more."),
                "Earlier attempts each fixed one finding and met the next. Read every finding first, find the one \
                 cause behind them, and change the approach when it is the approach that fails."
                    .to_string(),
            )
        };
        record(ctx, st, "stuck", &what, Some(&id));
        flow::retry_task(ctx, st, &id, Some(&decision), "lmc");
    }
}

/// A final check fails while every task check passes: the tasks whose files its output names take
/// it. False when the output names none, or after `VERIFY_TRIES`: the human decides then.
pub fn send_back(ctx: &Ctx, st: &mut State, plan: &Plan) -> bool {
    let led = ctx.ledger_of(&st.slug);
    if plan.is_experiment() || made(&led, "verify").count() >= VERIFY_TRIES {
        return false;
    }
    let failed = flow::last_verify_failures(&led);
    let said: Vec<String> = failed
        .iter()
        .map(|r| {
            let text = |k: &str| r[k].as_str().unwrap_or("").to_string();
            format!(
                "Final check {} `{}` fails:\n{}",
                text("id"),
                text("check"),
                text("detail")
            )
        })
        .collect();
    let said = said.join("\n\n");
    let owners: Vec<String> = crate::faults::named(plan, &said)
        .into_iter()
        .filter(|t| !t.by_human())
        .map(|t| t.id.clone())
        .collect();
    if owners.is_empty() {
        return false;
    }
    let what = format!(
        "The verification failed; lmc sent it back to {}.",
        owners.join(", ")
    );
    record(ctx, st, "verify", &what, None);
    for id in &owners {
        flow::bounce(ctx, st, id, &said);
    }
    st.verify_escalated = false;
    st.phase = "building".into();
    true
}

/// The tasks to reopen when a failed final review names none: the ones whose files its findings name.
pub fn reopened(ctx: &Ctx, st: &State, plan: &Plan, review: &Value) -> Vec<String> {
    let paths: Vec<&str> = review["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["severity"] != "nit")
        .filter_map(|f| f["path"].as_str())
        .collect();
    plan.tasks
        .iter()
        .filter(|t| !t.by_human() && paths.iter().any(|p| crate::repos::owns(ctx, st, t, p)))
        .map(|t| t.id.clone())
        .collect()
}
