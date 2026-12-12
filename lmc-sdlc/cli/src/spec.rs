//! Spec sessions (`lmc spec`): an idea becomes a specification the plan stage takes as settled.
//!
//! A griller maps the idea's design tree in `lmc/specs/<slug>/tree.json`: the facts it read from
//! the code, the project's terms, and every decision with what each option does to the code. lmc
//! asks the human the frontier (the decisions whose prerequisites are answered), records each
//! answer from the PostToolUse hook, and sends the griller back to reshape the tree. When no
//! decision is open and the human confirms, lmc writes the specification from its own record.

use crate::ctx::{fail, fail_with, io, slugify, Ctx, Res};
use crate::decide::{answers_of, tagged, TAG};
use crate::flow::{n, ASK_MAX};
use crate::plan::{HEADER_MAX, LABEL_MAX};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path};

/// Where the sessions' files are, relative to the project. A griller writes nowhere else.
pub const DIR: &str = "lmc/specs";
/// The sessions, in `.checkpoint/`: what was asked, and what the human answered.
pub const STATE: &str = "specs.json";
/// How often in a row the griller goes back to a tree.
const SENDS: u32 = 3;
const RECOMMENDED: &str = " (Recommended)";
/// The longest label of an option: the first one is shown with `RECOMMENDED` after it.
const LABEL: usize = LABEL_MAX - RECOMMENDED.len();
/// The answers that end a session: the first also starts the plan.
const WRITE: [&str; 2] = ["Write spec, then plan", "Write spec only"];
/// What the planner is told about a spec a session wrote.
pub const PLANNER: &str = "\nA create-spec session wrote this spec: each decision in it is the human's answer, and each \
    fact was read from the code. Raise no question that a decision or a requirement answers. Where the spec is \
    silent, decide, and list the choice in `assumptions`. A question is for a contradiction in the spec, or for \
    what only the human can supply.\n";
const FORMAT: &str = "\ntree.json is one JSON object:\n\
    {\"turn\", \"title\", \"goal\", \"facts\": [{\"fact\", \"source\": \"<path>:<line>\"}], \
    \"terms\": [{\"term\", \"definition\", \"avoid\": []}], \"decisions\": [{\"id\", \"header\", \"question\", \
    \"after\": [], \"adr\": false, \"options\": [{\"label\", \"effect\", \"changes\": [], \"risk\", \"sketch\"}]}], \
    \"requirements\": []}\n\
    - A fact is what the code, the docs or the glossary (GLOSSARY.md) already answer: look it up and cite it. A \
    decision is what only the human can choose. Where the idea or an answer contradicts the code, the \
    contradiction is a fact and the way out is a decision.\n\
    - Map the whole tree: every decision, and in `after` the ids of the decisions it hangs off. lmc asks only the \
    decisions whose `after` are all answered. Try each decision against a concrete case at its edge: a case the \
    tree does not settle is a decision. Keep every decision the human answered, under its id.\n\
    - Before you write an option, read its impact with the `gortex-impact` skill on each symbol it would change: \
    callers, dependents, contracts, tests. Without a Gortex graph of the repository, read it by search. What the \
    impact shows and the human must choose how to handle is a decision of its own.\n\
    - An option says what its choice does to this code. `effect`: what the product then does, in the code's own \
    names. `changes`: each file by its path from the project's root, with its symbols (`src/a.rs: parse, \
    Config`). `risk`: what can break, and which tests cover it. `sketch`: optional, a few lines of code where \
    code says it best. The first option is the one you recommend. At least one option names a file: a choice \
    that changes no code is a fact or a requirement.\n\
    - `terms`: the project's own terms the idea uses, each defined in one or two sentences, with the words to \
    `avoid`. One word for two things is a decision.\n\
    - `adr` is true only for a decision that is hard to reverse, surprising without its context, and a real \
    trade-off.\n\
    - `requirements` stay empty while a decision is open. Then write them: each one testable sentence, \
    without a number.\n";

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Choice {
    label: String,
    effect: String,
    changes: Vec<String>,
    risk: String,
    sketch: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Decision {
    id: String,
    header: String,
    question: String,
    after: Vec<String>,
    adr: bool,
    options: Vec<Choice>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Fact {
    fact: String,
    source: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Term {
    term: String,
    definition: String,
    avoid: Vec<String>,
}

/// The griller's file. lmc reads the answers from its own record, never from here.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Tree {
    /// The griller turn this tree answers: lmc reads no tree of an earlier turn.
    turn: u32,
    title: String,
    goal: String,
    facts: Vec<Fact>,
    terms: Vec<Term>,
    decisions: Vec<Decision>,
    requirements: Vec<String>,
}

/// A decision as the human saw it, and what they answered.
#[derive(Serialize, Deserialize)]
struct Settled {
    decision: Decision,
    answer: String,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Session {
    idea: String,
    settled: Vec<Settled>,
    /// The questions the human has before them, by the number of their tag `[lmc spec-<n>]`.
    asked: BTreeMap<u32, Decision>,
    /// The decisions of this round that are not asked yet.
    round: Vec<Decision>,
    rounds: u32,
    /// Gortex answered a griller that then wrote this turn's tree: the PostToolUse hook saw both.
    by_graph: bool,
    /// A griller turn is owed: the griller has not seen the latest answers.
    news: bool,
    /// The griller turns asked for so far.
    turn: u32,
    /// What the human said is still open, in their words.
    open: Option<String>,
    /// How often the griller was sent in this turn; 0 once lmc has its tree.
    sent: u32,
    /// The tag number of the closing question, while it is open, and then its answer.
    confirm: Option<u32>,
    verdict: Option<String>,
    /// lmc wrote the spec.
    done: bool,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Book {
    seq: u32,
    /// The grillers Gortex answered while a griller turn was out, by their agent id.
    graphed: BTreeSet<String>,
    sessions: BTreeMap<String, Session>,
}

fn load(ctx: &Ctx) -> Res<Book> {
    ctx.load_own(STATE)
}

fn save(ctx: &Ctx, book: &Book) -> Res<()> {
    ctx.save_own(STATE, book)
}

/// The specification of a session, relative to the project.
fn spec_of(slug: &str) -> String {
    format!("{DIR}/{slug}/{slug}.md")
}

/// The design tree of a session, relative to the project.
fn tree_of(slug: &str) -> String {
    format!("{DIR}/{slug}/tree.json")
}

/// True when `spec` is the specification a session wrote: what the human edited in it since stands.
pub fn settled(ctx: &Ctx, spec: &Path) -> bool {
    let Ok(spec) = spec.canonicalize() else {
        return false;
    };
    load(ctx).is_ok_and(|book| {
        book.sessions.iter().any(|(slug, s)| {
            s.done
                && ctx
                    .root
                    .join(spec_of(slug))
                    .canonicalize()
                    .is_ok_and(|p| p == spec)
        })
    })
}

/// The number in the tag of a spec question, `spec-<n>`.
fn number(id: &str) -> Option<u32> {
    id.strip_prefix("spec-")?.parse().ok()
}

/// PreToolUse on AskUserQuestion: `None` when the call asks no spec question, and else whether a
/// session waits on every question in it.
pub fn asking(ctx: &Ctx, ev: &Value) -> Option<bool> {
    let tags: Vec<Option<u32>> = ev["tool_input"]["questions"]
        .as_array()?
        .iter()
        .map(|q| number(&TAG.captures(q["question"].as_str()?)?[1]))
        .collect();
    if tags.iter().all(Option::is_none) {
        return None;
    }
    let Ok(book) = load(ctx) else {
        return Some(false);
    };
    let open = |n: u32| {
        book.sessions
            .values()
            .any(|s| s.asked.contains_key(&n) || s.confirm == Some(n))
    };
    Some(tags.iter().all(|t| t.is_some_and(open)))
}

/// PostToolUse of a griller: Gortex answered a call of it, or it wrote a file. The tree a griller
/// writes after Gortex answered it is the tree whose impact was read from the code graph.
pub fn graphed(ctx: &Ctx, ev: &Value) {
    let Some(agent) = ev["agent_id"].as_str() else {
        return;
    };
    let Ok(mut book) = load(ctx) else {
        return;
    };
    let Book {
        graphed, sessions, ..
    } = &mut book;
    let mut out = sessions.iter_mut().filter(|(_, s)| s.sent > 0).peekable();
    let gortex = |t: &str| t.starts_with("mcp__gortex__");
    let seen = if ev["tool_name"].as_str().is_some_and(gortex) {
        out.peek().is_some() && graphed.insert(agent.to_string())
    } else {
        let file = Path::new(ev["tool_input"]["file_path"].as_str().unwrap_or_default());
        graphed.contains(agent)
            && out
                .find(|(slug, s)| !s.by_graph && file.ends_with(tree_of(slug)))
                .map(|(_, s)| s.by_graph = true)
                .is_some()
    };
    if seen {
        // A record that is not written leaves the round saying the impact was read by search.
        let _ = save(ctx, &book);
    }
}

/// PostToolUse on AskUserQuestion: record the human's answers to spec questions. True when the
/// event carried one.
pub fn record(ctx: &Ctx, ev: &Value) -> Res<bool> {
    let got: Vec<(u32, String)> = answers_of(ev)
        .into_iter()
        .filter_map(|(q, a)| Some((number(&TAG.captures(&q)?[1])?, a)))
        .collect();
    if got.is_empty() {
        return Ok(false);
    }
    let mut book = load(ctx)?;
    for (n, text) in got {
        let text = text.trim();
        let answer = text.strip_suffix(RECOMMENDED).unwrap_or(text).to_string();
        if answer.is_empty() {
            continue;
        }
        for s in book.sessions.values_mut() {
            if let Some(decision) = s.asked.remove(&n) {
                s.settled.push(Settled {
                    decision,
                    answer: answer.clone(),
                });
                s.news = true;
            } else if s.confirm == Some(n) {
                s.confirm = None;
                s.verdict = Some(answer.clone());
            }
        }
    }
    save(ctx, &book)?;
    Ok(true)
}

pub fn cmd_spec(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let input = args.join(" ");
    let path = std::env::current_dir().unwrap_or_default().join(&input);
    let idea = fs::read_to_string(path).unwrap_or(input);
    let idea = idea.trim();
    if idea.is_empty() {
        return fail("usage: lmc spec <idea | idea-file | slug of a session>");
    }
    let title = idea.lines().next().unwrap_or_default();
    let base = slugify(title.trim_start_matches('#'), 40);
    let mut book = load(ctx)?;
    // A session's slug continues it, and so does its idea. Another idea with the same first line
    // begins a session of its own.
    let slug = if book.sessions.contains_key(idea) {
        idea.to_string()
    } else {
        let free = |slug: &String| book.sessions.get(slug).map_or(true, |s| s.idea == idea);
        std::iter::once(base.clone())
            .chain((2..).map(|i| format!("{base}-{i}")))
            .find(free)
            .expect("a slug no other idea has")
    };
    if !book.sessions.contains_key(&slug) {
        io(
            "create the session's folder",
            fs::create_dir_all(ctx.root.join(DIR).join(&slug)),
        )?;
    }
    let Book { seq, sessions, .. } = &mut book;
    let session = sessions.entry(slug.clone()).or_insert_with(|| Session {
        idea: idea.into(),
        news: true,
        ..Session::default()
    });
    let v = step(ctx, seq, &slug, session);
    if book.sessions.values().all(|s| s.sent == 0) {
        book.graphed.clear();
    }
    save(ctx, &book)?;
    v
}

/// A verdict with one action, and the command that follows it.
fn turn(slug: &str, action: Value) -> Value {
    json!({"ok": true, "session": slug, "actions": [action],
           "after": format!("run `lmc spec {slug}` with the same lmc")})
}

fn griller(slug: &str, s: &Session, lead: &str) -> Value {
    let mut p = format!(
        "{lead}\nTree: {}. Write it with `turn` set to {}, also when nothing else changes.\n\n\
         Idea:\n{}\n",
        tree_of(slug),
        s.turn,
        s.idea
    );
    if !s.settled.is_empty() {
        p += "\nThe human's answers:\n";
        for a in &s.settled {
            p += &format!(
                "- {} {} → {}\n",
                a.decision.id, a.decision.question, a.answer
            );
        }
    }
    if let Some(open) = &s.open {
        p += &format!("\nThe human says this is still open:\n{open}\n");
    }
    p += FORMAT;
    p += &format!(
        "- A decision has 2 to 4 options with different labels of at most {LABEL} characters, and a header of at \
         most {HEADER_MAX}.\nYour final message is the tree's path and nothing else."
    );
    crate::flow::agent("griller", &format!("design tree of {slug}"), p)
}

fn lead(s: &Session) -> &'static str {
    if s.settled.is_empty() && s.open.is_none() {
        "Map the design tree of the idea below."
    } else {
        "Reshape the design tree for what the human said below: drop what an answer rules out, add the \
         decisions it raises, and read the impact again where it changed."
    }
}

/// The griller goes back, `SENDS` times in a row at most: with the errors to a tree that fails its
/// check, and with the turn's own prompt to a tree it has not written.
fn back(slug: &str, s: &mut Session, file: &str, errors: Vec<String>) -> Res<Value> {
    let list = errors.join("\n- ");
    let (lead, reason) = if errors.is_empty() {
        (
            lead(s).to_string(),
            format!(
                "{file} is not the tree of turn {}: the griller did not write it",
                s.turn
            ),
        )
    } else {
        (
            format!("The tree fails its check. Fix every error below and change nothing else.\n\nErrors:\n- {list}\n"),
            format!("{file} fails its check:\n- {list}"),
        )
    };
    if s.sent > SENDS {
        // The human starts the session again to send the griller three more times.
        s.sent = 0;
        return fail_with(reason, json!({"errors": errors}));
    }
    s.sent += 1;
    let mut v = turn(slug, griller(slug, s, &lead));
    if !errors.is_empty() {
        v["errors"] = json!(errors);
    }
    Ok(v)
}

fn step(ctx: &Ctx, seq: &mut u32, slug: &str, s: &mut Session) -> Res<Value> {
    let spec = spec_of(slug);
    let plans = format!("`/lmc-sdlc:plan {spec}` plans it.");
    if s.done {
        if ctx.root.join(&spec).is_file() {
            return Ok(
                json!({"ok": true, "spec": spec, "message": format!("Spec: {spec}. {plans}")}),
            );
        }
        // The spec is gone: the answers stand, and the griller maps the tree for them again.
        s.done = false;
        s.news = true;
    }
    if s.asked.is_empty() {
        let next = s.round.len().min(ASK_MAX);
        for d in s.round.drain(..next) {
            *seq += 1;
            s.asked.insert(*seq, d);
        }
    }
    if !s.asked.is_empty() {
        return Ok(turn(slug, ask(ctx, s)));
    }
    if s.verdict.as_deref().is_some_and(|v| !WRITE.contains(&v)) {
        s.open = s.verdict.take();
        s.news = true;
    }
    if s.news {
        s.news = false;
        s.turn += 1;
        s.sent = 1;
        s.by_graph = false;
        return Ok(turn(slug, griller(slug, s, lead(s))));
    }

    let file = tree_of(slug);
    let text = fs::read_to_string(ctx.root.join(&file)).ok();
    let tree = match text.as_deref().map(serde_json::from_str::<Tree>) {
        Some(Ok(tree)) if tree.turn == s.turn => Ok(tree),
        Some(Err(e)) => Err(vec![format!("it is not the JSON object lmc reads: {e}")]),
        // No tree, or the tree of an earlier turn: the griller has not written this one.
        _ => Err(Vec::new()),
    }
    .and_then(|tree| {
        let errors = judge(ctx, &tree, s);
        if errors.is_empty() {
            Ok(tree)
        } else {
            Err(errors)
        }
    });
    let tree = match tree {
        Ok(tree) => tree,
        Err(errors) => return back(slug, s, &file, errors),
    };
    s.sent = 0;
    s.open = None;

    let frontier = frontier(&tree, s);
    if !frontier.is_empty() {
        s.round = frontier;
        s.rounds += 1;
        s.verdict = None;
        s.confirm = None;
        return step(ctx, seq, slug, s);
    }
    let title = Some(tree.title.trim())
        .filter(|t| !t.is_empty())
        .unwrap_or(slug);
    if let Some(v) = s.verdict.take() {
        let text = render(ctx, title, &tree, s);
        io("write the spec", fs::write(ctx.root.join(&spec), text))?;
        s.done = true;
        return Ok(if v == WRITE[0] {
            json!({"ok": true, "spec": spec, "message": format!("Spec: {spec}."),
                   "actions": [{"kind": "skill", "skill": "lmc-sdlc:plan", "args": spec}]})
        } else {
            json!({"ok": true, "spec": spec, "message": format!("Spec: {spec}. {plans}")})
        });
    }
    let tag = *s.confirm.get_or_insert_with(|| {
        *seq += 1;
        *seq
    });
    let requires: String = requirements(&tree, s)
        .iter()
        .map(|r| format!("\n- {r}"))
        .collect();
    let question = format!("Every decision of `{title}` is answered. Write the spec?");
    Ok(turn(
        slug,
        json!({"kind": "ask",
               "intro": format!("{} answered, none open. The spec requires:{requires}\nAnswer in your own words to say \
                                 what is still open.", n(s.settled.len(), "decision")),
               "questions": [{"header": "Spec", "question": tagged(&question, &format!("spec-{tag}")), "multiSelect": false,
                   "options": [
                       {"label": format!("{}{RECOMMENDED}", WRITE[0]),
                        "description": format!("Writes {spec} and starts /lmc-sdlc:plan on it.")},
                       {"label": WRITE[1], "description": format!("Writes {spec}. You start the plan.")}]}]}),
    ))
}

/// A file an option changes, and the symbols in it: `src/a.rs: parse, Config`.
fn parts(change: &str) -> (&str, &str) {
    let (path, symbols) = change.split_once(':').unwrap_or((change, ""));
    (path.trim(), symbols.trim())
}

/// What a choice does to the code, on one line each: the product, the files, the risk. A file the
/// project does not have is marked as new.
fn impact(ctx: &Ctx, o: &Choice) -> [String; 3] {
    let files: Vec<String> = o
        .changes
        .iter()
        .map(|c| {
            let (path, symbols) = parts(c);
            let new = if ctx.root.join(path).exists() {
                ""
            } else {
                " (new)"
            };
            if symbols.is_empty() {
                format!("{path}{new}")
            } else {
                format!("{path}{new}: {symbols}")
            }
        })
        .collect();
    let changes = if files.is_empty() {
        "Changes no code.".to_string()
    } else {
        format!("Changes: {}.", files.join("; "))
    };
    [
        sentence(&o.effect),
        changes,
        format!("Risk: {}", sentence(&o.risk)),
    ]
}

/// The questions the human has before them: each option with what it does to the code, the
/// griller's recommendation first.
fn ask(ctx: &Ctx, s: &Session) -> Value {
    let mut intro = format!(
        "Round {} of the spec session: the decisions whose prerequisites are answered. {}",
        s.rounds,
        if s.by_graph {
            "The Gortex code graph answered the griller that wrote this tree."
        } else {
            "The Gortex code graph did not answer the griller: each option's impact was read by search."
        }
    );
    if !s.round.is_empty() {
        intro += &format!(
            " The next pop-up asks {} more of this round.",
            s.round.len()
        );
    }
    let mut questions = Vec::new();
    for (tag, d) in &s.asked {
        let header = Some(d.header.trim())
            .filter(|h| !h.is_empty())
            .unwrap_or(d.id.trim());
        let header: String = header.chars().take(HEADER_MAX).collect();
        let header = header.trim_end();
        let mut shown = Vec::new();
        for (i, o) in d.options.iter().enumerate() {
            let label = o.label.trim();
            if !o.sketch.trim().is_empty() {
                intro += &format!("\n\n{header} · {label}:\n```\n{}\n```", o.sketch.trim());
            }
            let mark = if i == 0 { RECOMMENDED } else { "" };
            shown.push(
                json!({"label": format!("{label}{mark}"), "description": impact(ctx, o).join(" ")}),
            );
        }
        questions.push(
            json!({"header": header, "question": tagged(d.question.trim(), &format!("spec-{tag}")),
            "multiSelect": false, "options": shown}),
        );
    }
    json!({"kind": "ask", "intro": intro, "questions": questions})
}

/// A part of an option's description: on one line, and closed.
fn sentence(text: &str) -> String {
    let mut t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !t.ends_with(['.', '!', '?']) {
        t.push('.');
    }
    t
}

/// The open decisions whose prerequisites the human has all answered.
fn frontier(tree: &Tree, s: &Session) -> Vec<Decision> {
    let answered: BTreeSet<&str> = s.settled.iter().map(|a| a.decision.id.as_str()).collect();
    tree.decisions
        .iter()
        .filter(|d| !answered.contains(d.id.as_str()))
        .filter(|d| d.after.iter().all(|a| answered.contains(a.as_str())))
        .cloned()
        .collect()
}

/// What is wrong with a tree.
fn judge(ctx: &Ctx, tree: &Tree, s: &Session) -> Vec<String> {
    let mut e: Vec<String> = Vec::new();
    let blank = |t: &str| t.trim().is_empty();
    // A path from the project's root that stays inside it.
    let inside = |p: &str| {
        !blank(p)
            && Path::new(p)
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
    };
    for f in &tree.facts {
        let cited = f
            .source
            .trim()
            .rsplit_once(':')
            .is_some_and(|(path, line)| {
                inside(path)
                    && ctx.root.join(path).is_file()
                    && !line.is_empty()
                    && line.bytes().all(|b| b.is_ascii_digit())
            });
        if blank(&f.fact) || !cited {
            e.push(format!(
                "fact `{}`: `source` is `<path>:<line>` in a file of the project, and `{}` is not",
                f.fact, f.source
            ));
        }
    }

    let answered: BTreeSet<&str> = s.settled.iter().map(|a| a.decision.id.as_str()).collect();
    let mut ids = BTreeSet::new();
    let mut open = Vec::new();
    for d in &tree.decisions {
        let id = d.id.as_str();
        if blank(id) || !ids.insert(id) {
            e.push(format!(
                "decision id `{id}` is empty, or two decisions have it"
            ));
            continue;
        }
        if answered.contains(id) {
            continue;
        }
        open.push(id);
        if blank(&d.question) {
            e.push(format!("{id}: `question` is empty"));
        }
        let mut labels = BTreeSet::new();
        let label = |o: &Choice| (1..=LABEL).contains(&o.label.trim().chars().count());
        if !(2..=4).contains(&d.options.len())
            || !d
                .options
                .iter()
                .all(|o| label(o) && labels.insert(o.label.trim()))
        {
            e.push(format!(
                "{id}: a decision has 2 to 4 options, each with a `label` of 1 to {LABEL} characters that no \
                 other option of it has"
            ));
        }
        for o in &d.options {
            let label = o.label.trim();
            if blank(&o.effect) || blank(&o.risk) {
                e.push(format!(
                    "{id} `{label}` needs `effect` (what the product then does) and `risk` (what can break)"
                ));
            }
            for c in o.changes.iter().filter(|c| !inside(parts(c).0)) {
                e.push(format!(
                    "{id} `{label}`: `{c}` does not begin with a path from the project's root"
                ));
            }
        }
        if d.options.iter().all(|o| o.changes.is_empty()) {
            e.push(format!(
                "{id}: no option names a file it changes; a choice that changes no code is a fact or a requirement, \
                 not a decision"
            ));
        }
    }
    for id in answered.iter().filter(|id| !ids.contains(*id)) {
        e.push(format!("{id} is answered and the tree dropped it: keep it"));
    }
    if open.is_empty() {
        if tree.requirements.iter().all(|r| blank(r)) {
            e.push("no decision is open and `requirements` is empty: write them".into());
        }
    } else if !tree.requirements.is_empty() {
        e.push(format!(
            "`requirements` stay empty while a decision is open: {}",
            open.join(", ")
        ));
    } else if e.is_empty() && frontier(tree, s).is_empty() {
        e.push(format!(
            "no open decision can be asked: {} wait on each other, or on a decision the tree does not have",
            open.join(", ")
        ));
    }
    e
}

/// What the spec requires, numbered: the griller's requirements, then the glossary and the
/// decision records. Those two are the build's to write: its checkout may be a worktree that this
/// session does not have.
fn requirements(tree: &Tree, s: &Session) -> Vec<String> {
    let mut all: Vec<String> = tree
        .requirements
        .iter()
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .collect();
    let terms: Vec<&str> = terms(tree).map(|x| x.term.trim()).collect();
    if !terms.is_empty() {
        all.push(format!(
            "The project's glossary (`GLOSSARY.md` unless the project keeps it elsewhere) defines each of these \
             terms as the Glossary below does: {}.",
            terms.join(", ")
        ));
    }
    let records: Vec<&str> = s
        .settled
        .iter()
        .filter(|a| a.decision.adr)
        .map(|a| a.decision.id.as_str())
        .collect();
    if !records.is_empty() {
        all.push(format!(
            "The project's decision records (`docs/adr/` unless the project keeps them elsewhere) have one record, \
             with the next free number, for each of these decisions, with its context and the options not chosen: {}.",
            records.join(", ")
        ));
    }
    all.iter()
        .enumerate()
        .map(|(i, r)| format!("R{}: {r}", i + 1))
        .collect()
}

/// The terms that have a definition.
fn terms(tree: &Tree) -> impl Iterator<Item = &Term> {
    tree.terms
        .iter()
        .filter(|x| !x.term.trim().is_empty() && !x.definition.trim().is_empty())
}

/// The specification: the tree's requirements, facts and terms, and the decisions as the human
/// answered them.
fn render(ctx: &Ctx, title: &str, tree: &Tree, s: &Session) -> String {
    let mut t = format!("# {title}\n\n");
    if !tree.goal.trim().is_empty() {
        t += &format!("{}\n\n", tree.goal.trim());
    }
    t += "## Requirements\n\n";
    for r in requirements(tree, s) {
        t += &format!("- {r}\n");
    }
    if !s.settled.is_empty() {
        t += "\n## Decisions\n";
    }
    for a in &s.settled {
        let d = &a.decision;
        t += &format!("\n### {}: {}\n\n", d.id, d.question.trim());
        let rest = |skip: &str| {
            d.options
                .iter()
                .filter(|o| o.label.trim() != skip)
                .map(|o| format!("{} ({})", o.label.trim(), sentence(&o.effect)))
                .collect::<Vec<_>>()
                .join("; ")
        };
        match d.options.iter().find(|o| o.label.trim() == a.answer) {
            Some(o) => {
                let [effect, changes, risk] = impact(ctx, o);
                t += &format!(
                    "- Answer: {}\n- Effect: {effect}\n- {changes}\n- {risk}\n- Not chosen: {}\n",
                    a.answer,
                    rest(&a.answer)
                );
            }
            None => {
                t += &format!(
                    "- Answer, in the human's words: {}\n- Offered: {}\n",
                    a.answer,
                    rest("")
                );
            }
        }
    }
    if !tree.facts.is_empty() {
        t += "\n## Facts\n\n";
        for f in &tree.facts {
            t += &format!("- {} (`{}`)\n", f.fact.trim(), f.source.trim());
        }
    }
    let mut terms = terms(tree).peekable();
    if terms.peek().is_some() {
        t += "\n## Glossary\n\n";
    }
    for x in terms {
        t += &format!("- **{}**: {}", x.term.trim(), x.definition.trim());
        if !x.avoid.is_empty() {
            t += &format!(" _Avoid_: {}", x.avoid.join(", "));
        }
        t += "\n";
    }
    t
}
