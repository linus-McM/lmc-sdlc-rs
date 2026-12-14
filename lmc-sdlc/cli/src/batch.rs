//! A batch (spec 04, section 10): the routine part of a backlog in one plan. One item is one
//! requirement and one task. An item that reaches the return cap is parked, and the human ships
//! without it, retries it or replans.

use crate::ctx::{fail, io, last, Ctx, Res, State};
use crate::decide;
use crate::flow::n;
use crate::plan::{Out, Plan, Task};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::process::Command;
use std::sync::LazyLock;

pub const RELEASE: &str = "release.md";
pub const EJECTED: &str = "ejected.md";
const REASONS: [&str; 6] = [
    "hard-to-verify",
    "high-risk",
    "irreversible",
    "vague",
    "conflict",
    "collision",
];
pub(crate) const QUADRANTS: [&str; 4] = ["batch", "ship-small", "review-evidence", "human-time"];
/// What the planner is told about the plan of a batch.
pub const PLANNER: &str = "\nKind: batch. Set `\"kind\": \"batch\"`. Each top-level list item of spec.md is built or left \
    out, once. A built item is one requirement (`verify`: `check`) and one task that cites it alone, with `item` \
    (the item's line) and a check no other task has. An item left out is an entry of `triage.out` with `item`, \
    `reason` (hard-to-verify, high-risk, irreversible, vague, conflict or collision) and `quadrant` (batch, \
    ship-small, review-evidence or human-time): ask no question about it. No step for the human, no \
    `irreversible` entry, tier 0 or 1.\n";
static MARKER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[-*+]|\d+[.)])\s+").unwrap());

/// An item as the plan and the spec name it: the line without its list marker.
pub(crate) fn bare(line: &str) -> &str {
    MARKER.find(line).map_or(line, |m| &line[m.end()..]).trim()
}

/// The item a line lists, when the line is a top-level list item.
pub(crate) fn listed(line: &str) -> Option<&str> {
    MARKER.is_match(line).then(|| bare(line))
}

/// The items of a batch spec: its top-level list items, outside code fences (BT-2).
pub fn items(spec: &str) -> Vec<String> {
    let mut fenced = false;
    spec.lines()
        .filter_map(|l| {
            fenced ^= l.starts_with("```");
            listed(l).filter(|_| !fenced).map(String::from)
        })
        .collect()
}

fn out(plan: &Plan) -> &[Out] {
    plan.triage.as_ref().map_or(&[], |t| &t.out)
}

fn parked<'a>(st: &State, plan: &'a Plan) -> Vec<&'a Task> {
    let is = |t: &&Task| st.tasks.get(&t.id).is_some_and(|s| s.status == "parked");
    plan.tasks.iter().filter(is).collect()
}

fn item(t: &Task) -> &str {
    t.item.as_deref().map_or(&t.id, bare)
}

/// What a batch plan must hold beyond a feature's (BT-2 to BT-5).
pub fn errors(plan: &Plan, spec: &str, max: usize) -> Vec<String> {
    let items = items(spec);
    let mut e = vec![];
    if items.is_empty() {
        e.push("a batch spec lists its items: spec.md has no top-level list item".into());
    }
    if items.len() > max {
        e.push(format!(
            "a batch has at most {max} items (`batch.max`), and spec.md lists {}",
            items.len()
        ));
    }
    if !plan.irreversible.is_empty() {
        e.push(
            "a batch has no `irreversible` entry: triage that item out with the reason `irreversible`"
                .into(),
        );
    }
    for r in &plan.requirements {
        if r.hard() {
            e.push(format!(
                "{}: a check proves every requirement of a batch: triage the item out with the reason \
                 `hard-to-verify`",
                r.id
            ));
        }
    }
    for o in out(plan) {
        for (name, value, of) in [
            ("reason", &o.reason, &REASONS[..]),
            ("quadrant", &o.quadrant, &QUADRANTS[..]),
        ] {
            if !of.contains(&value.as_str()) {
                e.push(format!(
                    "triage.out {:?}: `{name}` is one of {}",
                    o.item,
                    of.join(", ")
                ));
            }
        }
    }
    let (mut reqs, mut checks): (HashMap<&[String], usize>, HashMap<&str, usize>) =
        Default::default();
    for t in &plan.tasks {
        *reqs.entry(&t.req).or_default() += 1;
        *checks.entry(&t.check).or_default() += 1;
    }
    for t in &plan.tasks {
        if t.by_human() {
            e.push(format!(
                "{}: a batch has no step for the human: triage the item out",
                t.id
            ));
        }
        if t.item.is_none() {
            e.push(format!(
                "{}: a batch task builds one item: `item` is its line of the spec",
                t.id
            ));
        }
        if t.req.len() != 1 || reqs[t.req.as_slice()] > 1 {
            e.push(format!(
                "{}: a batch task cites one requirement, and no other task cites it",
                t.id
            ));
        }
        if checks[t.check.as_str()] > 1 {
            e.push(format!(
                "{}: another task has the same check: each item has a check of its own",
                t.id
            ));
        }
    }
    let built = plan.tasks.iter().filter(|t| t.item.is_some());
    let named: Vec<(&str, &str)> = built
        .map(|t| (t.id.as_str(), item(t)))
        .chain(out(plan).iter().map(|o| ("triage.out", bare(&o.item))))
        .collect();
    let mut times: HashMap<&str, usize> = HashMap::new();
    for (who, name) in &named {
        *times.entry(name).or_default() += 1;
        if !items.iter().any(|i| i == name) {
            e.push(format!("{who}: {name:?} is not an item of spec.md's list"));
        }
    }
    for (k, name) in items.iter().enumerate() {
        match times.get(name.as_str()) {
            Some(1) => {}
            None => e.push(format!(
                "item {} is neither built nor triaged out: {name}",
                k + 1
            )),
            Some(c) => e.push(format!(
                "item {} appears {c} times in the plan: {name}",
                k + 1
            )),
        }
    }
    e
}

/// How many items the plan builds and how many it leaves out, by reason (BT-6).
pub fn counts(plan: &Plan) -> String {
    let mut by: BTreeMap<&str, usize> = BTreeMap::new();
    for o in out(plan) {
        *by.entry(&o.reason).or_default() += 1;
    }
    let reasons: Vec<String> = by.iter().map(|(r, c)| format!("{c} {r}")).collect();
    let left = match reasons.is_empty() {
        true => "none left out".to_string(),
        false => format!("{} left out ({})", out(plan).len(), reasons.join(", ")),
    };
    format!("{} built, {left}", n(plan.tasks.len(), "item"))
}

/// The counts and the ejected items, for the sign-off brief (BT-11).
pub fn signed(ctx: &Ctx, st: &State, plan: &Plan) -> String {
    let led = ctx.ledger_of(&st.slug);
    let gone: Vec<String> = st
        .ejected
        .iter()
        .filter_map(|id| last(&led, "item-eject", id, None))
        .filter_map(|r| r["item"].as_str().map(String::from))
        .collect();
    match gone.is_empty() {
        true => format!(" Batch: {}.", counts(plan)),
        false => format!(
            " Batch: {}, {} ejected ({}).",
            counts(plan),
            gone.len(),
            gone.join("; ")
        ),
    }
}

/// A batch does not stop for one bad item (BT-7): a task at the return cap is parked, and so is
/// every task that builds on a parked one. No question is asked.
pub fn park(ctx: &Ctx, st: &mut State, plan: &Plan) {
    if !plan.is_batch() {
        return;
    }
    loop {
        let next = plan.tasks.iter().find_map(|t| {
            let s = st.tasks.get(&t.id)?;
            let is_parked = |d: &&String| st.tasks.get(*d).is_some_and(|x| x.status == "parked");
            match (s.status.as_str(), t.depends_on.iter().find(is_parked)) {
                ("escalated", _) => {
                    Some((t, format!("returned {}", n(s.returns as usize, "time"))))
                }
                ("pending", Some(d)) => Some((t, format!("it builds on {d}, which is parked"))),
                _ => None,
            }
        });
        let Some((t, why)) = next else { break };
        st.tasks.get_mut(&t.id).unwrap().status = "parked".into();
        ctx.record(
            &st.slug,
            "item-park",
            "pass",
            &why,
            json!({"task": t.id, "item": item(t)}),
        );
    }
}

/// No task is left to run and at least one is parked: the one question of a batch (BT-8).
pub fn ask(ctx: &Ctx, st: &mut State, plan: &Plan, led: &[Value]) -> Option<Value> {
    let parked = parked(st, plan);
    if parked.is_empty() || st.tasks.values().any(|s| s.status == "blocked") {
        return None;
    }
    let lines: Vec<String> = parked
        .iter()
        .map(|t| {
            let why = last(led, "item-park", &t.id, None).and_then(|r| r["detail"].as_str());
            format!("- {} {}: {}", t.id, item(t), why.unwrap_or_default())
        })
        .collect();
    let question = format!(
        "{} parked:\n{}\nHow should the batch go on?",
        match parked.len() {
            1 => "1 item is".to_string(),
            c => format!("{c} items are"),
        },
        lines.join("\n")
    );
    Some(decide::ask(
        ctx,
        st,
        "parked",
        "Parked items",
        String::new(),
        &question,
        &[
            (
                "Ship without them",
                "Take them out: their files go back as they were, and verify runs on the rest",
            ),
            ("Retry them", "Start each parked item again"),
            ("Replan", "Withdraw approval and change the plan"),
        ],
    ))
}

/// The blob of each file at a passing check, written to git's object store with no commit and no
/// ref: what an ejected item's files go back to.
pub fn blobs(ctx: &Ctx, files: &[String]) -> Value {
    let blob = |f: &String| {
        ctx.git_in(&ctx.tree, &["hash-object", "-w", "--", f])
            .map(|s| s.trim().to_string())
    };
    Value::Object(files.iter().map(|f| (f.clone(), json!(blob(f)))).collect())
}

/// The blob of `file` at the commit `rev`: `Some(None)` when the commit does not have it, and `None` when
/// git cannot say. `file` is relative to the project's folder, which may sit below the top of the repository.
fn blob_at(ctx: &Ctx, rev: &str, file: &str) -> Option<Option<String>> {
    let listed = ctx.git_in(&ctx.tree, &["ls-tree", rev, "--", file])?;
    Some(listed.split_whitespace().nth(2).map(String::from))
}

/// What `file` goes back to: its blob at the latest passing check of an item that stays, or at the
/// approved commit, with what others committed in it since while the batch was set aside. `Some(None)` is
/// a file that only the ejected items created, and `None` one that stays as it is.
fn original(
    ctx: &Ctx,
    st: &State,
    led: &[Value],
    gone: &[&str],
    file: &str,
) -> Res<Option<Option<String>>> {
    let kept = led.iter().rev().find(|r| {
        r["gate"] == "task-check"
            && r["result"] == "pass"
            && !gone.contains(&r["task"].as_str().unwrap_or_default())
            && r["blobs"].get(file).is_some()
    });
    let mut object = match kept {
        Some(r) => r["blobs"][file].as_str().map(String::from),
        // Not committed when the feature began, or no commit to go back to: the human's own
        // work, which stays as it is.
        None if st.earlier.iter().any(|f| f == file) => return Ok(None),
        None => {
            let head = st.approved.as_ref().and_then(|a| a.head.as_ref());
            let Some(blob) = head.and_then(|head| blob_at(ctx, head, file)) else {
                return Ok(None);
            };
            blob
        }
    };
    let from = kept.or_else(|| led.iter().rev().find(|r| r["gate"] == "approve"));
    let since = from.and_then(|r| r["seq"].as_u64());
    for gap in led.iter().filter(|r| r["seq"].as_u64() > since) {
        let (Some(then), Some(now)) = (gap["gap"][0].as_str(), gap["gap"][1].as_str()) else {
            continue;
        };
        match (blob_at(ctx, then, file), blob_at(ctx, now, file)) {
            (Some(a), Some(b)) if a == b => {}
            (Some(a), Some(b)) if a == object => object = b,
            _ => {
                return fail(format!(
                    "{file} has work of a parked item and commits that others made while the batch was set aside, and \
                     lmc cannot take them apart"
                ))
            }
        }
    }
    Ok(Some(object))
}

/// Puts `file` back to the blob `object`, or deletes it.
fn restore(ctx: &Ctx, file: &str, object: Option<String>) -> Res<()> {
    let path = ctx.tree.join(file);
    let Some(object) = object else {
        let _ = fs::remove_file(path);
        return Ok(());
    };
    let got = io(
        "run git",
        Command::new("git")
            .args(["cat-file", "blob", &object])
            .current_dir(&ctx.tree)
            .output(),
    )?;
    if !got.status.success() {
        return fail(format!("git has no {object}: {file} is not restored"));
    }
    io(&format!("restore {file}"), fs::write(path, got.stdout))
}

/// `Ship without them` (BT-9): each parked item leaves the batch and goes on the impossible list
/// when it reached the return cap; its files go back, and `ejected.md` lists it.
pub fn eject(ctx: &Ctx, st: &mut State, plan: &Plan) -> Res<()> {
    let gone = parked(st, plan);
    let led = ctx.ledger_of(&st.slug);
    let ids: Vec<&str> = gone.iter().map(|t| t.id.as_str()).collect();
    // An item that never started changed no file.
    let started = |t: &&&Task| last(&led, "task-start", &t.id, None).is_some();
    let files: BTreeSet<&String> = gone.iter().filter(started).flat_map(|t| &t.files).collect();
    // A refusal comes before the first file is written.
    let mut back = vec![];
    for f in files {
        if let Some(object) = original(ctx, st, &led, &ids, f)? {
            back.push((f, object));
        }
    }
    crate::impossible::keep(ctx, st, crate::impossible::stuck(ctx, st, plan));
    for (f, object) in back {
        restore(ctx, f, object)?;
    }
    let path = ctx.work(st).join(EJECTED);
    let mut list =
        fs::read_to_string(&path).unwrap_or_else(|_| format!("# Ejected from {}\n\n", st.title));
    for t in gone {
        let why = last(&led, "item-park", &t.id, None)
            .and_then(|r| r["detail"].as_str())
            .unwrap_or_default();
        ctx.record(
            &st.slug,
            "item-eject",
            "pass",
            why,
            json!({"task": t.id, "item": item(t)}),
        );
        list += &format!("- {}: {why}\n", item(t));
        st.tasks.remove(&t.id);
        st.ejected.push(t.id.clone());
    }
    io("write ejected.md", fs::write(path, list))
}

/// `release.md` (BT-10): one line per shipped item, the text of its requirement, in spec order.
pub fn release(ctx: &Ctx, st: &State, plan: &Plan) {
    let spec = fs::read_to_string(ctx.work(st).join("spec.md")).unwrap_or_default();
    let order = items(&spec);
    let at: HashMap<&str, usize> = order
        .iter()
        .enumerate()
        .map(|(k, i)| (i.as_str(), k))
        .collect();
    let mut shipped: Vec<(usize, &str)> = plan
        .tasks
        .iter()
        .filter_map(|t| {
            let req = plan.requirements.iter().find(|r| t.req.contains(&r.id))?;
            Some((*at.get(item(t))?, req.text.as_str()))
        })
        .collect();
    shipped.sort();
    let lines: String = shipped.iter().map(|(_, t)| format!("- {t}\n")).collect();
    let _ = fs::write(
        ctx.work(st).join(RELEASE),
        format!("# {}\n\n{lines}", st.title),
    );
}

/// The batch's own files that exist, for the report: `release` and `ejected`.
pub fn report(ctx: &Ctx, st: &State, report: &mut Value) {
    for (key, name) in [("release", RELEASE), ("ejected", EJECTED)] {
        let path = ctx.work(st).join(name);
        if path.is_file() {
            report[key] = json!(ctx.rel(&path));
        }
    }
}
