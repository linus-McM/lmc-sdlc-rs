//! A fault in a finished task goes back to that task, and not to the human: a blocked worker names
//! the file another task owns, or the project's baseline fails after a batch of tasks.

use crate::ctx::{last, run_shell, tail, Ctx, State, TaskState};
use crate::flow::{bounce, BASELINE_MAX_SECS};
use crate::plan::{Plan, Task};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

/// What a worker says after `BLOCKED: <id>` when the fault is in a file it may not edit:
/// `needs <file>: <reason>`.
static NEEDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^needs\s+`?([^\s`:]+)`?(?:\s*:|\s*$)").unwrap());

/// The file a blocked worker needs changed, when its reason names one.
pub fn needs(reason: &str) -> Option<String> {
    let file = NEEDS.captures(reason.trim())?[1].to_string();
    Some(file.strip_prefix("./").map_or(file.clone(), String::from))
}

/// True when `task` cannot start before `on` has passed, directly or through other tasks.
fn waits_for(plan: &Plan, st: &State, task: &str, on: &str) -> bool {
    let mut seen = BTreeSet::new();
    let mut todo = vec![task.to_string()];
    while let Some(id) = todo.pop() {
        if id == on {
            return true;
        }
        if !seen.insert(id.clone()) {
            continue;
        }
        todo.extend(
            plan.task(&id)
                .into_iter()
                .flat_map(|t| t.depends_on.clone()),
        );
        todo.extend(st.tasks.get(&id).and_then(|s| s.waits.clone()));
    }
    false
}

/// The finished task to send a fault in `file` back to: a worker's task that passed and lists the
/// file, the one that passed last when several do. `None` when `blocked` lists it itself.
fn owner<'a>(
    ctx: &Ctx,
    st: &State,
    plan: &'a Plan,
    led: &[Value],
    blocked: &Task,
    file: &str,
) -> Option<&'a Task> {
    let at = crate::experiment::at(ctx, st, plan, &blocked.id);
    let lists = |t: &Task| crate::repos::owns(&at, st, t, file);
    if lists(blocked) {
        return None;
    }
    plan.tasks
        .iter()
        .filter(|t| t.variant == blocked.variant && !t.by_human() && lists(t))
        .filter(|t| st.tasks.get(&t.id).is_some_and(|s| s.status == "passed"))
        .max_by_key(|t| last(led, "task-done", &t.id, None).and_then(|r| r["seq"].as_u64()))
}

/// Every blocked task whose worker named a file of a finished task: that task is reopened with the
/// reason, and the blocked one starts again once it has passed. The human is asked only when no
/// finished task owns the file, or when the same two tasks meet a second time.
pub fn reopen_owners(ctx: &Ctx, st: &mut State, plan: &Plan) {
    let led = ctx.ledger_of(&st.slug);
    let approved = led
        .iter()
        .rposition(|r| r["gate"] == "approve")
        .unwrap_or(0);
    let mut faults: BTreeMap<String, Vec<(String, String, String)>> = BTreeMap::new();
    for t in &plan.tasks {
        if st.tasks.get(&t.id).map_or(true, |s| s.status != "blocked") {
            continue;
        }
        let Some(row) = last(&led, "task-blocked", &t.id, None) else {
            continue;
        };
        let Some(file) = row["needs"].as_str() else {
            continue;
        };
        let Some(o) = owner(ctx, st, plan, &led, t, file) else {
            continue;
        };
        let met = led[approved..].iter().any(|r| {
            r["gate"] == "task-reopen" && r["task"] == o.id.as_str() && r["from"] == t.id.as_str()
        });
        if met || waits_for(plan, st, &o.id, &t.id) {
            continue;
        }
        let reason = row["detail"].as_str().unwrap_or("").to_string();
        let fault = (t.id.clone(), file.to_string(), reason);
        faults.entry(o.id.clone()).or_default().push(fault);
    }
    for (owner, from) in faults {
        let mut said = vec![];
        for (id, file, reason) in from {
            ctx.record(
                &st.slug,
                "task-reopen",
                "pass",
                &reason,
                json!({"task": owner, "from": id, "file": file}),
            );
            said.push(format!(
                "{id} is blocked by a fault in {file}, a file of this task: it {reason}"
            ));
            if let Some(s) = st.tasks.get_mut(&id) {
                s.status = "pending".into();
                s.start = None;
                s.dispatched = false;
                s.waits = Some(owner.clone());
            }
        }
        // The task had passed: its return cap starts again.
        if let Some(s) = st.tasks.get_mut(&owner) {
            *s = TaskState {
                decision: s.decision.take(),
                ..TaskState::default()
            };
        }
        bounce(ctx, st, &owner, &said.join("\n"));
    }
}

/// A test runner names a file that passed, too: such a line blames nobody.
fn says_pass(line: &str) -> bool {
    let l = line.trim();
    ["PASS", "ok ", "✓", "✔", "√"]
        .iter()
        .any(|p| l.starts_with(p))
        || ["ok", "PASSED", "passed"].iter().any(|p| l.ends_with(p))
}

/// The tasks of this repository whose files `out` names, leaving out the lines about what passed.
pub fn named<'a>(plan: &'a Plan, out: &str) -> Vec<&'a Task> {
    let lines: Vec<&str> = out.lines().filter(|l| !says_pass(l)).collect();
    let names = |t: &Task| {
        t.files
            .iter()
            .any(|f| lines.iter().any(|l| l.contains(f.as_str())))
    };
    plan.tasks
        .iter()
        .filter(|t| t.repo.is_none() && names(t))
        .collect()
}

/// After each batch of tasks and before its reviews, run the plan's baseline once. It passed before
/// the build, so a failure is the batch's: it goes back to the tasks whose files the output names,
/// or to every task of the batch when it names none of the plan's files.
pub fn batch_baseline(ctx: &Ctx, st: &mut State, plan: &Plan) {
    let Some(base) = plan.baseline.as_ref().filter(|_| !plan.is_experiment()) else {
        return;
    };
    let led = ctx.ledger_of(&st.slug);
    let passed_before = led.iter().any(|r| {
        r["gate"] == "baseline" && r["result"] == "pass" && r["command"] == base.check.as_str()
    });
    if !passed_before {
        return;
    }
    let (mut batch, mut busy) = (vec![], false);
    for (id, s) in st.tasks.iter().filter(|(_, s)| s.status == "in_progress") {
        let Some(t) = plan.task(id).filter(|t| !t.by_human()) else {
            continue;
        };
        let check = last(&led, "task-check", id, s.start).filter(|r| r["result"] == "pass");
        let Some(check) = check.and_then(|r| r["seq"].as_u64()) else {
            busy = true;
            continue;
        };
        let reported = last(&led, "task-report", id, s.start).is_some();
        let reviewed = last(&led, "review", id, Some(check)).is_some();
        let ran = led.iter().any(|r| {
            r["gate"] == "batch-baseline"
                && r["seq"].as_u64() > Some(check)
                && r["tasks"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|x| x == id))
        });
        if !reported {
            busy = true;
        } else if !reviewed && !ran && t.repo.is_none() && !t.files.is_empty() {
            batch.push(id.clone());
        }
    }
    if batch.is_empty() {
        return;
    }
    let secs = base.timeout.unwrap_or(600).min(BASELINE_MAX_SECS);
    let (code, out) = run_shell(&ctx.tree, &base.check, secs);
    let named: BTreeSet<&str> = named(plan, &out).iter().map(|t| t.id.as_str()).collect();
    let mut blamed: Vec<String> = batch
        .iter()
        .filter(|id| named.contains(id.as_str()))
        .cloned()
        .collect();
    // A worker that is not done may have left the project half changed: then nobody is blamed
    // without a file that says so.
    if blamed.is_empty() && !busy {
        blamed = batch.clone();
    }
    // A command that ran out of time proves nothing about the batch.
    if code == 0 || code == 124 {
        blamed.clear();
    }
    ctx.record(
        &st.slug,
        "batch-baseline",
        if code == 0 { "pass" } else { "fail" },
        &if code == 0 {
            String::new()
        } else {
            tail(&out, 20)
        },
        json!({"command": base.check, "exit": code, "tasks": batch, "returned": blamed}),
    );
    let detail = format!(
        "the project's baseline `{}` passed before this task and fails after it (exit {code}). Make it pass again; \
         if the fault is in a file of another task, end with `BLOCKED: <id> needs <file>: <reason>`. It \
         printed:\n{}",
        base.check,
        tail(&out, 20)
    );
    for id in &blamed {
        bounce(ctx, st, id, &detail);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocked_reason_names_the_file_it_needs() {
        for (reason, file) in [
            (
                "needs src/a.ts: the comment names a function",
                Some("src/a.ts"),
            ),
            ("needs `src/a.ts`: x", Some("src/a.ts")),
            ("needs ./src/a.ts", Some("src/a.ts")),
            ("needs a human decision", None),
            ("the key is needed: ask", None),
        ] {
            assert_eq!(needs(reason).as_deref(), file, "{reason}");
        }
    }
}
