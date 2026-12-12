//! The stretch brief (spec 04 §15.1): advice from a roadmap or a backlog, before a spec exists.
//! No gate reads it, nothing is built from it, and no feature's state changes.

use crate::batch::{self, QUADRANTS};
use crate::ctx::{fail, fail_with, io, now, slugify, Ctx, Res};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;

/// Where the briefs are, relative to the project. A stretcher writes nowhere else (ST-2).
pub const DIR: &str = "lmc/stretch";
/// The briefs lmc checks, in `.checkpoint/`: the items of each one's input, and how often it was
/// sent back.
pub const STATE: &str = "stretch.json";
const SECTIONS: [&str; 7] = [
    "Rewritten roadmap",
    "What would have to be true",
    "Test instead of debate",
    "Checks to build",
    "Stop doing",
    "The new team",
    "Grid",
];
/// How often a failing brief goes back to the stretcher (ST-4).
const SENDS: u32 = 3;
const FORMAT: &str = "The brief has these `## ` sections, in this order, none empty:\n\
    - Rewritten roadmap: the roadmap if building cost a tenth. Review capacity, user attention and the decision \
    process are unchanged.\n\
    - What would have to be true: per item, the obstacles to a much earlier date, each one real (only a human can \
    do it), inherited (a process step no user observes) or verification (a check is missing).\n\
    - Test instead of debate: one top-level list item per open decision, with the sub-items `Test:` (its cheapest \
    test), `Criterion:` (what counts as success) and `By:` (the decide-by date, YYYY-MM-DD).\n\
    - Checks to build: what is missing to ship safely at that pace.\n\
    - Stop doing\n\
    - The new team: where a two-person team would start against this product, what it would not build, what users \
    put up with today, and what of that could be built in two weeks.\n\
    - Grid: the `### ` headings batch (low risk, easy to verify), ship-small (low risk, hard to verify), \
    review-evidence (high risk, easy to verify) and human-time (high risk, hard to verify). Every top-level list \
    item of the input is a list item under exactly one of them, word for word.\n\
    Give no estimate of time or effort, and do not shrink an answer to fit the present pace.\n\
    Your final message is the brief's path and nothing else.";

#[derive(Serialize, Deserialize)]
struct Brief {
    items: Vec<String>,
    sent: u32,
}

type Briefs = BTreeMap<String, Brief>;

fn load(ctx: &Ctx) -> Briefs {
    fs::read_to_string(ctx.gate.join(STATE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(ctx: &Ctx, all: &Briefs) -> Res<()> {
    let body = serde_json::to_string_pretty(all).expect("briefs serialise") + "\n";
    ctx.write_own(&ctx.gate.join(STATE), &body)
}

fn stretcher(brief: &str, prompt: String) -> Value {
    json!({"actions": [crate::flow::agent("stretcher", "stretch brief", prompt)],
           "after": format!("run `lmc stretch check {brief}` with the same lmc")})
}

pub fn cmd_stretch(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["check", brief] => check(ctx, brief),
        [input] => begin(ctx, input),
        _ => fail("usage: lmc stretch <roadmap-or-backlog.md> | lmc stretch check <brief>"),
    }
}

fn begin(ctx: &Ctx, input: &str) -> Res<Value> {
    let path = std::env::current_dir().unwrap_or_default().join(input);
    let Ok(text) = fs::read_to_string(&path) else {
        return fail(format!("file not found: {}", path.display()));
    };
    let items = batch::items(&text);
    if items.is_empty() {
        return fail("a roadmap or a backlog is a Markdown file whose top-level list items are the items; this file has none");
    }
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let brief = format!("{DIR}/{}-{}.md", &now()[..10], slugify(&name, 40));
    io("create lmc/stretch", fs::create_dir_all(ctx.root.join(DIR)))?;
    let mut all = load(ctx);
    all.insert(brief.clone(), Brief { items, sent: 0 });
    save(ctx, &all)?;
    let prompt = format!(
        "Input: {}. Write the stretch brief {brief}.\n{FORMAT}",
        path.display()
    );
    let mut v = stretcher(&brief, prompt);
    v["ok"] = json!(true);
    v["brief"] = json!(brief);
    Ok(v)
}

/// The brief's `## ` sections in the order written, without what a code fence holds.
fn sections(text: &str) -> Vec<(&str, Vec<&str>)> {
    let mut fenced = false;
    let mut all: Vec<(&str, Vec<&str>)> = Vec::new();
    for l in text.lines() {
        fenced ^= l.starts_with("```");
        if fenced {
            continue;
        }
        if let Some(h) = l.strip_prefix("## ") {
            all.push((h.trim(), Vec::new()));
        } else if let Some(s) = all.last_mut() {
            s.1.push(l);
        }
    }
    all
}

/// What is wrong with a brief for the input `items` (ST-4), and the items its Grid puts in the
/// batch quadrant.
fn judge(text: &str, items: &[String]) -> (Vec<String>, Vec<String>) {
    let found = sections(text);
    let at = |name: &str| found.iter().position(|s| s.0.eq_ignore_ascii_case(name));
    let body = |name: &str| at(name).map_or(&[][..], |i| &found[i].1[..]);
    let mut errors = Vec::new();
    let mut last = 0;
    for name in SECTIONS {
        let Some(i) = at(name) else {
            errors.push(format!("section `## {name}` is missing"));
            continue;
        };
        if i < last {
            errors.push(format!(
                "section `## {name}` is out of order: the order is {}",
                SECTIONS.join(", ")
            ));
        }
        last = i;
        let blank = |l: &&str| l.trim().is_empty() || l.starts_with('#');
        if found[i].1.iter().all(blank) {
            errors.push(format!("section `## {name}` is empty"));
        }
    }

    let mut entries: Vec<(&str, Vec<&str>)> = Vec::new();
    for l in body("Test instead of debate") {
        if let Some(title) = batch::listed(l) {
            entries.push((title, Vec::new()));
        } else if let Some(e) = entries.last_mut() {
            e.1.push(l);
        }
    }
    for (n, (title, lines)) in entries.iter().enumerate() {
        let field = |key: &str| {
            lines
                .iter()
                .find_map(|l| batch::bare(l.trim()).strip_prefix(key))
                .map(str::trim)
                .filter(|v| !v.is_empty())
        };
        let lacks: Vec<&str> = [
            ("a test (`Test:`)", field("Test:").is_some()),
            ("a criterion (`Criterion:`)", field("Criterion:").is_some()),
            (
                "a decide-by date (`By: YYYY-MM-DD`)",
                field("By:").and_then(crate::plan::day).is_some(),
            ),
        ]
        .iter()
        .filter(|f| !f.1)
        .map(|f| f.0)
        .collect();
        if !lacks.is_empty() {
            errors.push(format!(
                "Test instead of debate, entry {} ({title}) lacks {}",
                n + 1,
                lacks.join(", ")
            ));
        }
    }

    let mut placed: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut quadrant = "";
    for l in body("Grid") {
        if let Some(h) = l.strip_prefix("### ") {
            quadrant = h.trim();
            if !QUADRANTS.contains(&quadrant) {
                errors.push(format!(
                    "Grid heading `### {quadrant}` is no quadrant: use {}",
                    QUADRANTS.join(", ")
                ));
            }
        } else if let Some(item) = batch::listed(l).filter(|_| QUADRANTS.contains(&quadrant)) {
            placed.entry(item).or_default().push(quadrant);
        }
    }
    let mut easy = Vec::new();
    for item in items {
        match placed.get(item.as_str()).map_or(&[][..], Vec::as_slice) {
            [] => errors.push(format!("item `{item}` is in no quadrant of the Grid")),
            [q] => {
                if *q == QUADRANTS[0] {
                    easy.push(item.clone());
                }
            }
            many => errors.push(format!(
                "item `{item}` is in {} quadrants of the Grid: {}",
                many.len(),
                many.join(", ")
            )),
        }
    }
    (errors, easy)
}

fn check(ctx: &Ctx, brief: &str) -> Res<Value> {
    let mut all = load(ctx);
    let Some(b) = all.get_mut(brief) else {
        return fail(format!(
            "lmc knows no stretch brief `{brief}`: `lmc stretch <file>` begins one"
        ));
    };
    let text = fs::read_to_string(ctx.root.join(brief)).unwrap_or_default();
    let (errors, easy) = judge(&text, &b.items);
    if !errors.is_empty() {
        let list = errors.join("\n- ");
        let mut extra = json!({"errors": errors});
        if b.sent < SENDS {
            b.sent += 1;
            let again = stretcher(
                brief,
                format!(
                    "The stretch brief {brief} fails its check. Fix every error below and change nothing \
                     else.\n\nErrors:\n- {list}\n\n{FORMAT}"
                ),
            );
            extra
                .as_object_mut()
                .unwrap()
                .extend(again.as_object().unwrap().clone());
            save(ctx, &all)?;
        }
        return fail_with(format!("{brief} fails its check:\n- {list}"), extra);
    }
    // ST-5: the low-risk, easy-to-verify items as a batch spec.
    let mut message = format!("Stretch brief: {brief}.");
    let mut spec = None;
    if easy.is_empty() {
        message += " No item is in the batch quadrant, so there is no batch spec.";
    } else {
        let path = format!("{}-batch.md", brief.trim_end_matches(".md"));
        let lines: String = easy.iter().map(|i| format!("- {i}\n")).collect();
        io(
            "write the batch spec",
            fs::write(
                ctx.root.join(&path),
                format!("# Batch from {brief}\n\n{lines}"),
            ),
        )?;
        message += &format!(
            " Batch spec: {path}. `/lmc-sdlc:plan {path}` plans the batch; lmc starts no plan."
        );
        spec = Some(path);
    }
    Ok(json!({"ok": true, "message": message, "brief": brief, "batch": spec}))
}
