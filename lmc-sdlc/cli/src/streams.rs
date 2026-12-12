//! Features in parallel: what each one waits on, the claims on files, and the test against the
//! base branch (spec 04, section 9).

use crate::ctx::{epoch, secs, Ctx, Res, State};
use crate::signals::span;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;

pub struct Wait {
    pub what: String,
    /// The human owes it, not an agent or the session.
    human: bool,
    /// It is a decision lmc asked.
    decision: bool,
    since: i64,
}

/// What the feature waits on, who owes it, and since when (PS-8).
pub fn wait(ctx: &Ctx, st: &State, led: &[Value]) -> Wait {
    let rows = || led.iter().rev().filter(|r| r["job"] == st.slug.as_str());
    let at = |r: Option<&Value>| {
        r.and_then(|r| r["ts"].as_str())
            .and_then(secs)
            .unwrap_or_else(epoch)
    };
    if let Some(p) = st.pending.as_ref().filter(|_| !st.held) {
        let asked = rows().find(|r| r["gate"] == "asked" && r["decision"] == p.id.as_str());
        return Wait {
            what: format!("the decision [lmc {}]", p.id),
            human: true,
            decision: true,
            since: at(asked),
        };
    }
    // A watched feature waits for its decide-by date, then for the human (KL-9).
    if let Some(w) = st.watch.as_ref().filter(|_| st.phase == "done") {
        let due = crate::keep::due(w);
        return Wait {
            what: if due {
                format!("the keep decision, due {}", w.decide_by)
            } else {
                format!("its decide-by date {}", w.decide_by)
            },
            human: due,
            decision: due,
            since: at(rows().find(|r| r["gate"] == "watch")),
        };
    }
    let agents = crate::flow::in_flight(ctx, st);
    let steps: Vec<&str> = st
        .tasks
        .iter()
        .filter(|(id, t)| t.status == "in_progress" && !agents.contains(id))
        .map(|(id, _)| id.as_str())
        .collect();
    // The planner has been sent, and its plan is not judged yet.
    let planning = st.phase == "planning" && st.planner_rounds > 0;
    let (what, human) = if st.held || st.paused {
        ("the human: it is paused".into(), true)
    } else if st.handoff {
        ("the human: /lmc-sdlc:run builds it".into(), true)
    } else if !steps.is_empty() {
        (format!("the human's step {}", steps.join(", ")), true)
    } else if !agents.is_empty() || !st.awaiting.is_empty() || planning {
        ("an agent at work".into(), false)
    } else {
        let command = ["/lmc-sdlc:run", "/lmc-sdlc:plan"][crate::flow::is_pre(st) as usize];
        (format!("its session ({command})"), false)
    };
    Wait {
        what,
        human,
        decision: false,
        since: at(rows().next()),
    }
}

/// Every active feature, every watched one, and the desk when it asks, with what it waits on: the decisions the
/// human owes first, then their other steps, the oldest first.
fn waits(ctx: &Ctx) -> Vec<(String, Wait)> {
    let led = ctx.ledger();
    let (desk, asked) = ctx.desk();
    let mut all: Vec<(String, Wait)> = ctx
        .active()
        .iter()
        .chain(&ctx.watching())
        .chain(asked.pending.is_some().then_some(&(desk, asked)))
        .map(|(c, st)| (st.slug.clone(), wait(c, st, &led)))
        .collect();
    all.sort_by_key(|(_, w)| (!w.decision, !w.human, w.since));
    all
}

pub fn cmd_waiting(ctx: &Ctx, _args: &[String]) -> Res<Value> {
    let now = epoch();
    let all = waits(ctx);
    let owner = |w: &Wait| if w.human { "human" } else { "lmc" };
    let mut lines: Vec<String> = all
        .iter()
        .map(|(slug, w)| {
            format!(
                "{slug}: {}, for {} ({})",
                w.what,
                span(now - w.since),
                owner(w)
            )
        })
        .collect();
    if lines.is_empty() {
        lines.push("Nothing waits: no feature is active.".into());
    }
    let rows: Vec<Value> = all
        .iter()
        .map(|(slug, w)| json!({"feature": slug, "waits_on": w.what, "owner": owner(w), "since_s": now - w.since}))
        .collect();
    Ok(json!({"ok": true, "waiting": rows, "message": lines.join("\n")}))
}

/// One line for the start of a session when the human owes a decision (PS-9).
pub fn owed(ctx: &Ctx) -> Option<String> {
    let now = epoch();
    let ages: Vec<i64> = waits(ctx)
        .iter()
        .filter(|(_, w)| w.decision)
        .map(|(_, w)| now - w.since)
        .collect();
    let oldest = ages.iter().max()?;
    Some(format!(
        "lmc: {} for you, the oldest for {}. `lmc waiting` lists them.",
        match ages.len() {
            1 => "1 decision waits".to_string(),
            n => format!("{n} decisions wait"),
        },
        span(*oldest)
    ))
}

/// The files of `files` that the approved plan of another active feature claims, and that
/// feature (PS-4). A claim ends with its approval: at done, abandon or replan (PS-5).
pub fn shared_claim(ctx: &Ctx, st: &State, files: &[String]) -> Option<(String, Vec<String>)> {
    let mut others = ctx.active();
    others.retain(|(_, o)| o.slug != st.slug && o.approved.is_some());
    if others.is_empty() {
        return None;
    }
    let led = ctx.ledger();
    others.into_iter().find_map(|(_, o)| {
        let claim = led.iter().rev().find(|r| {
            r["job"] == o.slug.as_str() && r["gate"] == "claim" && r["result"] == "pass"
        })?;
        let theirs: BTreeSet<&str> = claim["files"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let shared: Vec<String> = files
            .iter()
            .filter(|f| theirs.contains(f.as_str()))
            .cloned()
            .collect();
        (!shared.is_empty()).then_some((o.title, shared))
    })
}

/// Test the feature's changed files against the tip of its base branch (PS-7). The merge is made
/// in files of lmc's own: no commit, and no ref moves. An `integration` row is written when the
/// answer is not the one of the row before.
pub fn integrate(ctx: &Ctx, st: &State) {
    let Some(base) = st
        .worktree
        .as_ref()
        .map(|w| &w.base)
        .filter(|b| !b.is_empty())
    else {
        return;
    };
    let git = |args: &[&str]| ctx.git_in(&ctx.tree, args);
    let names = |out: String| -> BTreeSet<String> { out.lines().map(String::from).collect() };
    let Some(fork) = git(&["merge-base", "HEAD", base]).map(|s| s.trim().to_string()) else {
        return;
    };
    let (Some(theirs), Some(ours)) = (
        git(&["diff", "--name-only", "--relative", &fork, base]).map(names),
        git(&["diff", "--name-only", "--relative", &fork]).map(names),
    ) else {
        return;
    };
    let tmp = std::env::temp_dir().join(format!("lmc-merge-{}", std::process::id()));
    let _ = fs::create_dir_all(&tmp);
    let (old_file, their_file) = (tmp.join("fork"), tmp.join("base"));
    let conflicts: Vec<&String> = theirs
        .iter()
        .filter(|f| {
            let at = |rev: &str| git(&["show", &format!("{rev}:./{f}")]);
            let mine = ctx.tree.join(f);
            if !ours.contains(*f) {
                // A file this feature did not change conflicts only when both sides added it.
                return fs::read_to_string(&mine).is_ok_and(|mine| {
                    at(&fork).is_none() && at(base).is_some_and(|new| new != mine)
                });
            }
            match (at(&fork), at(base), fs::read_to_string(&mine).ok()) {
                // Both sides changed it: git merges the three versions.
                (Some(old), Some(new), Some(_)) => {
                    let written = fs::write(&old_file, old).and(fs::write(&their_file, new));
                    let (mine, old, new) = (
                        mine.to_string_lossy(),
                        old_file.to_string_lossy(),
                        their_file.to_string_lossy(),
                    );
                    written.is_err() || git(&["merge-file", "-p", &mine, &old, &new]).is_none()
                }
                // Both sides added it.
                (None, Some(new), Some(mine)) => new != mine,
                // One side deleted what the other changed.
                (Some(_), None, Some(_)) | (Some(_), Some(_), None) => true,
                _ => false,
            }
        })
        .collect();
    let _ = fs::remove_dir_all(&tmp);
    let last = ctx
        .ledger_of(&st.slug)
        .into_iter()
        .rev()
        .find(|r| r["gate"] == "integration");
    let failed = last.as_ref().filter(|r| r["result"] == "fail");
    if conflicts.is_empty() {
        if failed.is_some() {
            let detail = format!("no conflict with the tip of {base} any more");
            ctx.record(&st.slug, "integration", "pass", &detail, json!({}));
        }
    } else if failed.map_or(true, |r| r["files"] != json!(conflicts)) {
        let named: Vec<&str> = conflicts.iter().map(|f| f.as_str()).collect();
        ctx.record(
            &st.slug,
            "integration",
            "fail",
            &format!("conflicts with the tip of {base}: {}", named.join(", ")),
            json!({"files": conflicts, "base": base, "tip": git(&["rev-parse", base]).map(|s| s.trim().to_string())}),
        );
    }
}

/// The conflict the build is stopped at: the `integration` row and its files, until the human
/// answers `Continue` to it.
pub fn conflict(ctx: &Ctx, st: &State) -> Option<(u64, Vec<String>)> {
    conflict_now(ctx, st).filter(|(seq, _)| Some(*seq) > st.integrated)
}

/// The conflict with the tip of the base branch that the last test found, answered or not.
pub fn conflict_now(ctx: &Ctx, st: &State) -> Option<(u64, Vec<String>)> {
    st.worktree.as_ref()?;
    let led = ctx.ledger_of(&st.slug);
    let row = led.iter().rev().find(|r| r["gate"] == "integration")?;
    let seq = row["seq"].as_u64()?;
    let files = row["files"].as_array()?;
    (row["result"] == "fail").then(|| {
        let files = files.iter().filter_map(Value::as_str).map(String::from);
        (seq, files.collect())
    })
}
