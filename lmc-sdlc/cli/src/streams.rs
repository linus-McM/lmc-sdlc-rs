//! Features in parallel: what each one waits on, the claims on files, and the test against the
//! base branch (spec 04, section 9).

use crate::ctx::{epoch, fail, secs, Ctx, Res, State};
use crate::flow::Planner;
use crate::signals::span;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

pub struct Wait {
    pub what: String,
    /// The human owes it, not an agent or the session.
    human: bool,
    /// It is a decision lmc asked.
    decision: bool,
    pub since: i64,
}

impl Wait {
    pub fn owner(&self) -> &'static str {
        if self.human {
            "human"
        } else {
            "lmc"
        }
    }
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
    let own: Vec<Value> = rows().rev().cloned().collect();
    let planner = crate::flow::planner(st, &own);
    let awaited = st.awaiting.iter().any(|id| id != crate::flow::PLAN);
    let building = !agents.is_empty() || awaited || !st.review_sent.is_empty();
    let (what, human) = if st.held || st.paused {
        ("the human: it is paused".into(), true)
    } else if st.handoff {
        ("the human: /lmc-sdlc:run builds it".into(), true)
    } else if !steps.is_empty() {
        (format!("the human's step {}", steps.join(", ")), true)
    } else if (building || planner == Planner::AtWork) && st.unsure {
        (
            format!(
                "its session: Claude Code has started again since its agents did, so they may be gone, and \
                 {} goes on",
                crate::flow::command(st)
            ),
            false,
        )
    } else if building || planner == Planner::AtWork {
        ("an agent at work".into(), false)
    } else if planner == Planner::Gone {
        (
            "its session: the planner was cut off, and /lmc-sdlc:plan starts it again".into(),
            false,
        )
    } else {
        (format!("its session ({})", crate::flow::command(st)), false)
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
    let mut lines: Vec<String> = all
        .iter()
        .map(|(slug, w)| {
            format!(
                "{slug}: {}, for {} ({})",
                w.what,
                span(now - w.since),
                w.owner()
            )
        })
        .collect();
    if lines.is_empty() {
        lines.push("Nothing waits: no feature is active.".into());
    }
    let shelved: Vec<String> = ctx.shelved().into_iter().map(|(_, st)| st.slug).collect();
    let aside = |slug: &String| format!("{slug}: set aside; `lmc unshelve {slug}` goes on with it");
    lines.extend(shelved.iter().map(aside));
    let rows: Vec<Value> = all
        .iter()
        .map(|(slug, w)| json!({"feature": slug, "waits_on": w.what, "owner": w.owner(), "since_s": now - w.since}))
        .collect();
    Ok(json!({"ok": true, "waiting": rows, "shelved": shelved, "message": lines.join("\n")}))
}

/// Why no other feature can start now: as many are active as may be. `None` while there is room.
pub fn full(ctx: &Ctx) -> Option<String> {
    let active = ctx.active();
    let room = crate::ladder::standing(ctx).streams();
    let titles: Vec<&str> = active.iter().map(|(_, st)| st.title.as_str()).collect();
    (active.len() >= room).then(|| {
        format!(
            "{} {} active, and only {} can be active at a time",
            crate::flow::all_ids(&titles),
            if titles.len() == 1 { "is" } else { "are" },
            crate::flow::n(room, "feature")
        )
    })
}

/// `lmc shelve`: asks the human whether to set the feature aside, so that another one can start. No
/// gate guards it then, so only their answer does it (`set_aside`).
pub fn cmd_shelve(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let st = ctx.state()?;
    if st.phase == "done" {
        return fail(format!(
            "{} is finished: there is nothing to set aside",
            st.title
        ));
    }
    let mut agents = crate::flow::in_flight(ctx, &st);
    agents.extend(
        st.review_sent
            .keys()
            .map(|id| format!("the review of {id}")),
    );
    if crate::flow::planner(&st, &ctx.ledger_of(&st.slug)) == Planner::AtWork {
        agents.push("the plan".into());
    }
    if !agents.is_empty() && !args.iter().any(|a| a == "--stopped") {
        return fail(format!(
            "an agent may still be at work on {}. When every agent has ended, or the human stopped it, run this again \
             with `--stopped`",
            agents.join(", ")
        ));
    }
    if let Some(why) = unready(ctx, &st) {
        return fail(why);
    }
    crate::flow::confirm_cmd(ctx, "shelve", &[])
}

/// Why the feature cannot be set aside yet.
pub fn unready(ctx: &Ctx, st: &State) -> Option<String> {
    // Its pass would count for the code that is there when it ends.
    ctx.verify_running()
        .map(|_| {
            format!(
                "the verification of {} still runs in the background: wait until it ends",
                st.title
            )
        })
        .or_else(|| uncommitted(ctx, st))
}

/// Work that is not committed yet: in the session's own checkout the next feature would build
/// on top of work that is not committed.
fn uncommitted(ctx: &Ctx, st: &State) -> Option<String> {
    let led = ctx.ledger_of(&st.slug);
    let begun = led.iter().any(|r| r["gate"] == "task-start");
    if !begun || crate::worktree::split(st).is_some() {
        return None;
    }
    // The files of every plan that was approved: a replan may have dropped a task that wrote one.
    let mut files: BTreeSet<String> = led
        .iter()
        .filter(|r| r["gate"] == "claim")
        .filter_map(|r| serde_json::from_value::<Vec<String>>(r["files"].clone()).ok())
        .flatten()
        .collect();
    files.extend(crate::flow::load_plan(ctx, st).map_or(vec![], |p| p.files()));
    // A file that no plan lists is its work too, unless it was there before.
    let spec = ctx.rel(Path::new(&st.spec));
    let stray = |f: &String| {
        *f != spec
            && !st.earlier.contains(f)
            && !crate::flow::own_path(f)
            && !crate::hooks::byproduct(f)
            && !ctx.tree.join(f).is_dir()
    };
    let mut left = ctx.dirty();
    left.retain(|f| files.contains(f) || stray(f));
    (!left.is_empty()).then(|| {
        format!(
            "{} is built in this checkout, and {} not committed: {}. Commit first, so that the next feature does not \
             mix with it. lmc still counts that work as this feature's",
            st.title,
            if left.len() == 1 { "a file is" } else { "files are" },
            left.join(", ")
        )
    })
}

/// The human set the feature aside: its answers, its approval and its passed tasks stay. Returns what
/// they read.
pub fn set_aside(ctx: &Ctx, mut st: State) -> Res<String> {
    crate::flow::release_rules(ctx, &mut st);
    crate::worktree::release(ctx, &mut st);
    ctx.record(
        &st.slug,
        "shelve",
        "pass",
        "the human set the feature aside",
        json!({"phase": st.phase}),
    );
    st.head_seen = ctx.head();
    st.branch = ctx.branch();
    ctx.shelf(&st.slug).save(&st)?;
    ctx.drop_state();
    Ok(format!(
        "{} is set aside, with its answers, its approval and its passed tasks. Another feature can start. \
         `/lmc-sdlc:run unshelve {}` goes on with it.",
        st.title, st.slug
    ))
}

/// The features that are set aside and whose commits a pull request from this code into `base` carries:
/// they were made in the session's checkout, not in a worktree of their own.
pub fn carried(ctx: &Ctx, base: &str) -> Vec<State> {
    let all = ctx.shelved().into_iter().map(|(_, st)| st);
    all.filter(|st| crate::worktree::split(st).is_none())
        .filter(|st| {
            crate::flow::last_commit(st)
                .is_some_and(|c| ctx.within(c, "HEAD") && !ctx.within(c, base))
        })
        .collect()
}

/// Why no feature can start in this checkout: it is on the branch of a feature that is set aside, and the
/// next pull request would carry that one's commits. On a trunk, or on a branch the human made from that
/// one, the pull request names what it carries instead (`deliver::body`).
pub fn taken(ctx: &Ctx) -> Option<String> {
    let here = ctx.with_tree(ctx.root.clone());
    let now = here.branch()?;
    let theirs = |st: &State| st.branch.as_ref() == Some(&now);
    // The base may need a fetch.
    if !ctx.shelved().iter().any(|(_, st)| theirs(st)) {
        return None;
    }
    let base = crate::worktree::base_of(ctx);
    let target = crate::deliver::target(&base);
    if crate::deliver::is_trunk(&now, target) {
        return None;
    }
    let st = carried(&here, &base).into_iter().find(theirs)?;
    Some(format!(
        "this checkout is on `{now}`, the branch of {}, which is set aside: the pull request of the next feature \
         would carry its commits. Switch to another branch first, such as `{target}`",
        st.title
    ))
}

/// The branch the feature was set aside on and the one its checkout is on now, when they differ. Only for
/// approved work in a checkout that it shares, and while that branch is there.
fn moved(ctx: &Ctx, st: &State) -> Option<(String, String)> {
    st.base()?;
    let then = st.branch.clone().filter(|b| b != "HEAD")?;
    let now = ctx.branch().filter(|now| *now != then)?;
    let name = format!("refs/heads/{then}");
    let there = ctx.git_in(&ctx.tree, &["rev-parse", "--verify", "--quiet", &name]);
    (crate::worktree::split(st).is_none() && there.is_some()).then_some((then, now))
}

/// `lmc unshelve`: a feature that was set aside is active again, where it stopped.
pub fn cmd_unshelve(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let mut shelved = ctx.shelved();
    let Some(i) = args
        .first()
        .and_then(|slug| shelved.iter().position(|(_, st)| st.slug == *slug))
    else {
        let slugs: Vec<String> = shelved.into_iter().map(|(_, st)| st.slug).collect();
        return fail(match slugs.is_empty() {
            true => "no feature is set aside".to_string(),
            false => format!(
                "usage: lmc unshelve <slug>; set aside: {}",
                slugs.join(", ")
            ),
        });
    };
    let (shelf, mut st) = shelved.swap_remove(i);
    if let Some(why) = full(ctx) {
        return fail(format!(
            "{why}: finish it, set it aside or abandon it first"
        ));
    }
    if !ctx.active().is_empty() && crate::worktree::split(&st).is_none() {
        return fail(format!(
            "{} is built in this checkout, where another feature is active",
            st.title
        ));
    }
    if let Some((then, now)) = moved(&shelf, &st) {
        return fail(format!(
            "{} was set aside on the branch `{then}`, and this checkout is on `{now}`: switch to `{then}` first, so that \
             its work does not land on the other branch",
            st.title
        ));
    }
    let plan = (!crate::flow::is_pre(&st))
        .then(|| crate::flow::load_plan(&shelf, &st))
        .transpose()?;
    let shared = plan
        .as_ref()
        .and_then(|p| shared_claim(ctx, &st, &p.files()));
    if let Some((other, files)) = shared {
        return fail(format!(
            "the approved plan of {other} changes {} too: finish that feature first",
            files.join(", ")
        ));
    }
    st.branch = None;
    let (mut again, mut gap) = ("", None);
    if let (Some(then), Some(now)) = (st.head_seen.take(), shelf.head()) {
        // What is committed in a worktree of its own is its work, whenever that was.
        let shared = crate::worktree::split(&st).is_none();
        // What passed was the code of then.
        if (then != now || uncommitted(&shelf, &st).is_some())
            && ["final_review", "signoff", crate::deliver::PHASE].contains(&st.phase.as_str())
        {
            st.phase = "verifying".into();
            st.verify_seq = None;
            st.signoffs.clear();
            again = " Its checks run again, because the code has changed since.";
        }
        if shared && st.base().is_some() && then != now {
            gap = Some((then, now.clone()));
            st.gaps.extend(gap.clone());
        }
        st.head_seen = Some(now);
    }
    // The session and the agents of before are gone (`flow::cut_off`).
    st.session = None;
    st.paused = false;
    // The human runs its command when they want it to go on: until then the turn may end.
    st.handoff = !crate::flow::is_pre(&st);
    st.ended = false;
    ctx.record(
        &st.slug,
        "interrupt",
        "pass",
        "the feature was set aside and goes on now: no agent of before is at work",
        json!({"why": "shelve", "gap": gap}),
    );
    crate::worktree::relist(ctx, &mut st)?;
    if let Some(plan) = &plan {
        crate::flow::install_rules(&shelf, &mut st, plan);
    }
    // A finished feature that lmc still asks about keeps its state.
    ctx.park()?;
    ctx.slot(&st.slug).save(&st)?;
    shelf.drop_state();
    Ok(
        json!({"ok": true, "message": format!("{} is active again: `{}` goes on with it.{again}", st.title, crate::flow::command(&st))}),
    )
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
    let Some(fork) = git(&["merge-base", "HEAD", base]).map(|s| s.trim().to_string()) else {
        return;
    };
    let (Some(theirs), Some(ours)) = (
        ctx.names(&["diff", "--name-only", "--relative", &fork, base]),
        ctx.names(&["diff", "--name-only", "--relative", &fork]),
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
    } else if failed.is_none_or(|r| r["files"] != json!(conflicts)) {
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
