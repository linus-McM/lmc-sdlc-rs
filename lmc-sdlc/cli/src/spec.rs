//! Spec sessions (`lmc spec`): an idea becomes a specification the plan stage takes as settled.
//!
//! A griller maps the idea's design tree in `lmc/specs/<slug>/tree.json`: the facts it read from
//! the code, the project's terms, and every decision with what each option does to the code. lmc
//! asks the human the frontier (the decisions whose prerequisites are answered), records each
//! answer from the PostToolUse hook, and sends the griller back to reshape the tree. When no
//! decision is open and the human confirms, lmc writes the specification from its own record.

use crate::ctx::{fail, fail_with, io, sha_str, slugify, Ctx, Res};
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
/// The most lines of an option's sketch.
const SKETCH: usize = 12;
const RECOMMENDED: &str = " (Recommended)";
/// The longest label of an option: the recommended one is shown with `RECOMMENDED` after it.
const LABEL: usize = LABEL_MAX - RECOMMENDED.len();
/// The answers that end a session: the first also starts the plan.
const WRITE: [&str; 2] = ["Write spec, then plan", "Write spec only"];
/// What the planner is told about a spec a session wrote.
pub const PLANNER: &str = "\nA create-spec session wrote this spec: each decision in it is the human's answer, and each \
    fact was read from the code. Raise no question that a decision or a requirement answers. Where the spec is \
    silent, decide, and list the choice in `assumptions`. A question is for a contradiction in the spec, or for \
    what only the human can supply.\n";
const FORMAT: &str = "\ntree.json is one JSON object:\n\
    {\"turn\", \"title\", \"goal\", \"impact_by\": \"gortex\" | \"search\", \"facts\": [{\"fact\", \"source\": \"<path>:<line>\"}], \
    \"terms\": [{\"term\", \"definition\", \"avoid\": []}], \"decisions\": [{\"id\": \"D1\", \"header\", \"question\", \
    \"after\": [], \"adr\": false, \"options\": [{\"label\", \"recommended\": true, \"effect\", \"changes\": [], \"risk\", \
    \"sketch\"}]}], \"requirements\": [{\"id\": \"R1\", \"text\", \"from\": [\"D1\"]}]}\n\
    - A fact is what the code, the docs or the project's glossary (GLOSSARY.md) already answer: look it up and \
    cite it; never leave one to the human. A decision is what only the human can choose. Where the idea, or an \
    answer the human gave in their own words, contradicts the code, the contradiction is a fact and the way out \
    is a decision.\n\
    - Map the whole tree: every decision, and in `after` the decisions it hangs off. lmc asks the human only the \
    decisions whose `after` are all answered. Try each decision against a concrete case at its edge: a case the \
    tree does not settle is a decision.\n\
    - Before you write an option, read its impact with the `gortex-impact` skill on each symbol it would change: \
    callers, dependents, contracts, tests. When no Gortex graph covers the repository, read it by search and set \
    `impact_by` to `search`. What the impact shows and the human must choose how to handle (a caller that breaks, \
    a contract that changes, a dependent no test covers) is a decision of its own.\n\
    - An option says what its choice does to this code. `effect`: what the product then does, in the code's own \
    names. `changes`: each file by its path from the project's root, with its symbols (`src/a.rs: parse, \
    Config`); a file the option adds is marked (`src/b.rs (new)`). `risk`: what can break, and which tests cover \
    it. `sketch`: optional code, where code says it best.\n\
    - At least one option of a decision names a file: a choice that changes no code is a fact or a requirement. \
    A choice between terms changes the glossary.\n\
    - `terms` are the project's own terms the idea uses, each defined in one or two sentences as the glossary or \
    the code uses it: what the term is, with no implementation detail, and the words to `avoid`. A term the idea \
    uses against them, or one word for two things, is a decision.\n\
    - `adr` is true only for a decision that is hard to reverse, surprising without its context, and a real \
    trade-off.\n\
    - Keep the id and the question of every decision the human answered. A new decision takes a new id.\n\
    - `requirements` stay empty while a decision is open. Then write them: each testable, in the terms above, \
    with the decisions it comes `from`.\n";

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Choice {
    label: String,
    recommended: bool,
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

#[derive(Deserialize, Default)]
#[serde(default)]
struct Requirement {
    id: String,
    text: String,
    from: Vec<String>,
}

/// The griller's file. lmc reads the answers from its own record, never from here.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Tree {
    /// The griller turn this tree answers: lmc reads no tree of an earlier turn.
    turn: u32,
    title: String,
    goal: String,
    impact_by: String,
    facts: Vec<Fact>,
    terms: Vec<Term>,
    decisions: Vec<Decision>,
    requirements: Vec<Requirement>,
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
    by_graph: bool,
    /// A griller turn is owed: the griller has not seen the latest answers.
    news: bool,
    /// The griller turns asked for so far.
    turn: u32,
    /// What the human said is still open, in their words.
    open: Option<String>,
    sent: u32,
    /// The tag number of the closing question, while it is open, and then its answer.
    confirm: Option<u32>,
    verdict: Option<String>,
    /// The sha of the spec lmc wrote.
    done: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Book {
    seq: u32,
    sessions: BTreeMap<String, Session>,
}

/// The sessions. A file lmc cannot read is an error: saving over it would drop every answer.
fn load(ctx: &Ctx) -> Res<Book> {
    match fs::read_to_string(ctx.gate.join(STATE)) {
        Ok(text) => serde_json::from_str(&text).or_else(|e| {
            fail(format!(
                ".checkpoint/{STATE} is not what lmc wrote ({e}): repair it, or delete it to drop every spec session"
            ))
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Book::default()),
        Err(e) => io("read the spec sessions", Err(e)),
    }
}

fn save(ctx: &Ctx, book: &Book) -> Res<()> {
    let body = serde_json::to_string_pretty(book).expect("sessions serialise") + "\n";
    ctx.write_own(&ctx.gate.join(STATE), &body)
}

/// True when `text` is a spec a session wrote, unchanged since.
pub fn settled(ctx: &Ctx, text: &str) -> bool {
    let sha = sha_str(text);
    load(ctx).is_ok_and(|book| {
        book.sessions
            .values()
            .any(|s| s.done.as_deref() == Some(sha.as_str()))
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
    // A session's slug is its own slug, so the slug continues the session.
    let title = idea.lines().next().unwrap_or_default();
    let slug = slugify(title.trim_start_matches('#'), 40);
    let mut book = load(ctx)?;
    if !book.sessions.contains_key(&slug) {
        io(
            "create the session's folder",
            fs::create_dir_all(ctx.root.join(DIR).join(&slug)),
        )?;
    }
    let Book { seq, sessions } = &mut book;
    let session = sessions.entry(slug.clone()).or_insert_with(|| Session {
        idea: idea.into(),
        news: true,
        ..Session::default()
    });
    let v = step(ctx, seq, &slug, session);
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
        "{lead}\nTree: {DIR}/{slug}/tree.json. Write it with `turn` set to {}, also when nothing else changes.\n\n\
         Idea:\n{}\n",
        s.turn, s.idea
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
        "- 2 to 4 options with different labels, exactly one `recommended`. A label has at most {LABEL} characters, a \
         header at most {HEADER_MAX}, a sketch at most {SKETCH} lines.\nYour final message is the tree's path and \
         nothing else."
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
    if s.sent == SENDS {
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
    let spec = format!("{DIR}/{slug}/{slug}.md");
    let plans = format!("`/lmc-sdlc:plan {spec}` plans it.");
    if s.done.is_some() {
        if ctx.root.join(&spec).is_file() {
            return Ok(
                json!({"ok": true, "spec": spec, "message": format!("Spec: {spec}. {plans}")}),
            );
        }
        // The spec is gone: the answers stand, and the griller maps the tree for them again.
        s.done = None;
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
        return Ok(turn(slug, ask(s)));
    }
    if s.verdict.as_deref().is_some_and(|v| !WRITE.contains(&v)) {
        s.open = s.verdict.take();
        s.news = true;
    }
    if s.news {
        s.news = false;
        s.turn += 1;
        s.sent = 0;
        return Ok(turn(slug, griller(slug, s, lead(s))));
    }

    let file = format!("{DIR}/{slug}/tree.json");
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
    s.by_graph = tree.impact_by == "gortex";

    let frontier = frontier(&tree, s);
    if !frontier.is_empty() {
        s.round = frontier;
        s.rounds += 1;
        s.verdict = None;
        s.confirm = None;
        return step(ctx, seq, slug, s);
    }
    if let Some(v) = s.verdict.take() {
        let text = render(&tree, s);
        io("write the spec", fs::write(ctx.root.join(&spec), &text))?;
        s.done = Some(sha_str(&text));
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
    let requires: String = tree
        .requirements
        .iter()
        .map(|r| format!("\n- {}: {}", r.id, r.text.trim()))
        .collect();
    let question = format!(
        "Every decision of `{}` is answered. Write the spec?",
        tree.title.trim()
    );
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

/// The questions the human has before them: the recommended option first, and each option with
/// what it does to the code.
fn ask(s: &Session) -> Value {
    let mut intro = format!(
        "Round {} of the spec session: the decisions whose prerequisites are answered. {}",
        s.rounds,
        if s.by_graph {
            "Each option's impact was read from the Gortex code graph."
        } else {
            "No Gortex graph covers this repository, so each option's impact was read by search."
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
        let mut options: Vec<&Choice> = d.options.iter().collect();
        options.sort_by_key(|o| !o.recommended);
        let mut shown = Vec::new();
        for o in options {
            let label = o.label.trim();
            if !o.sketch.trim().is_empty() {
                intro += &format!(
                    "\n\n{} · {label}:\n```\n{}\n```",
                    d.header.trim(),
                    o.sketch.trim()
                );
            }
            let changes = if o.changes.is_empty() {
                "Changes no code.".to_string()
            } else {
                format!("Changes: {}.", o.changes.join("; "))
            };
            let mark = if o.recommended { RECOMMENDED } else { "" };
            shown.push(json!({"label": format!("{label}{mark}"),
                "description": format!("{} {changes} Risk: {}", sentence(&o.effect), sentence(&o.risk))}));
        }
        questions.push(json!({"header": d.header.trim(), "question": tagged(d.question.trim(), &format!("spec-{tag}")),
            "multiSelect": false, "options": shown}));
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

/// `D12`, `R3`.
fn numbered(id: &str, letter: char) -> bool {
    id.strip_prefix(letter)
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// What is wrong with a tree.
fn judge(ctx: &Ctx, tree: &Tree, s: &Session) -> Vec<String> {
    let mut e: Vec<String> = Vec::new();
    let blank = |t: &str| t.trim().is_empty();
    // A path from the project's root that stays inside it, and such a path of a file that is there.
    let inside = |p: &str| {
        !blank(p)
            && Path::new(p)
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
    };
    let file = |p: &str| inside(p) && ctx.root.join(p).is_file();
    for (name, text) in [("title", &tree.title), ("goal", &tree.goal)] {
        if blank(text) {
            e.push(format!("`{name}` is empty"));
        }
    }
    if !["gortex", "search"].contains(&tree.impact_by.as_str()) {
        e.push("`impact_by` is `gortex` or `search`: how each option's impact was read".into());
    }
    for f in &tree.facts {
        let cited = f
            .source
            .trim()
            .rsplit_once(':')
            .is_some_and(|(path, line)| {
                file(path) && !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit())
            });
        if blank(&f.fact) || !cited {
            e.push(format!(
                "fact `{}`: `source` is `<path>:<line>` in a file of the project, and `{}` is not",
                f.fact, f.source
            ));
        }
    }
    for t in &tree.terms {
        if blank(&t.term) || blank(&t.definition) {
            e.push(format!("term `{}` needs a `definition`", t.term));
        }
    }

    let answered: BTreeMap<&str, &str> = s
        .settled
        .iter()
        .map(|a| (a.decision.id.as_str(), a.decision.question.as_str()))
        .collect();
    let known: BTreeSet<&str> = tree.decisions.iter().map(|d| d.id.as_str()).collect();
    let mut ids = BTreeSet::new();
    let mut questions: BTreeSet<&str> = answered.values().map(|q| q.trim()).collect();
    let mut open = Vec::new();
    for d in &tree.decisions {
        let id = d.id.as_str();
        if !numbered(id, 'D') || !ids.insert(id) {
            e.push(format!(
                "decision id `{id}` is not `D<n>`, or two decisions have it"
            ));
        }
        if let Some(q) = answered.get(id) {
            if *q != d.question {
                e.push(format!(
                    "{id} is answered: keep its question, and give a new decision a new id"
                ));
            }
            continue;
        }
        open.push(id);
        if blank(&d.header) || d.header.trim().chars().count() > HEADER_MAX {
            e.push(format!("{id}: `header` has 1 to {HEADER_MAX} characters"));
        }
        if blank(&d.question) || !questions.insert(d.question.trim()) {
            e.push(format!(
                "{id}: `question` is empty, or another decision asks the same"
            ));
        }
        for a in &d.after {
            let other =
                a != id && (known.contains(a.as_str()) || answered.contains_key(a.as_str()));
            if !other {
                e.push(format!(
                    "{id}: `after` names `{a}`, which is no other decision"
                ));
            }
        }
        if !(2..=4).contains(&d.options.len()) {
            e.push(format!(
                "{id} has {}: a decision has 2 to 4",
                n(d.options.len(), "option")
            ));
        }
        if d.options.iter().filter(|o| o.recommended).count() != 1 {
            e.push(format!("{id}: exactly one option is `recommended`"));
        }
        let mut labels = BTreeSet::new();
        for o in &d.options {
            let label = o.label.trim();
            if label.is_empty() || label.chars().count() > LABEL || !labels.insert(label) {
                e.push(format!(
                    "{id} `{label}`: a label has 1 to {LABEL} characters, and no two options of a decision share one"
                ));
            }
            if blank(&o.effect) || blank(&o.risk) {
                e.push(format!(
                    "{id} `{label}` needs `effect` (what the product then does) and `risk` (what can break)"
                ));
            }
            if o.sketch.trim().lines().count() > SKETCH {
                e.push(format!(
                    "{id} `{label}`: `sketch` has at most {SKETCH} lines"
                ));
            }
            for c in &o.changes {
                let path = c.split_once(": ").map_or(c.as_str(), |p| p.0).trim();
                let added = path.strip_suffix(" (new)");
                if added.is_some_and(file) {
                    e.push(format!(
                        "{id} `{label}`: `{c}` names a file the project has: only a file the option adds is marked ` (new)`"
                    ));
                } else if !added.map_or(file(path), inside) {
                    e.push(format!(
                        "{id} `{label}`: `{c}` names no file of the project: write its path from the project's root, \
                         and mark a file the option adds ` (new)`"
                    ));
                }
            }
        }
        if d.options.iter().all(|o| o.changes.is_empty()) {
            e.push(format!(
                "{id}: no option names a file it changes; a choice that changes no code is a fact or a requirement, \
                 not a decision"
            ));
        }
    }
    for id in answered.keys().filter(|id| !known.contains(*id)) {
        e.push(format!(
            "{id} is answered and the tree dropped it: keep its id and its question"
        ));
    }
    if !open.is_empty() {
        if e.is_empty() && frontier(tree, s).is_empty() {
            e.push(format!(
                "no open decision has every decision of its `after` answered: {} wait on each other",
                open.join(", ")
            ));
        }
        return e;
    }

    if tree.requirements.is_empty() {
        e.push("no decision is open and `requirements` is empty: write them".into());
    }
    let mut ids = BTreeSet::new();
    for r in &tree.requirements {
        let id = r.id.as_str();
        if !numbered(id, 'R') || !ids.insert(id) {
            e.push(format!(
                "requirement id `{id}` is not `R<n>`, or two requirements have it"
            ));
        }
        if blank(&r.text) {
            e.push(format!("{id}: `text` is empty"));
        }
        for f in r.from.iter().filter(|f| !answered.contains_key(f.as_str())) {
            e.push(format!(
                "{id}: `from` names `{f}`, which the human did not answer"
            ));
        }
    }
    e
}

/// The specification: the tree's requirements, facts and terms, and the decisions as the human
/// answered them. lmc writes nothing outside `lmc/`, so the glossary and the decision records are
/// requirements of the build.
fn render(tree: &Tree, s: &Session) -> String {
    let mut t = format!(
        "# {}\n\n{}\n\n## Requirements\n\n",
        tree.title.trim(),
        tree.goal.trim()
    );
    let mut last = 0;
    for r in &tree.requirements {
        last = last.max(r.id[1..].parse().unwrap_or(0));
        let from = if r.from.is_empty() {
            String::new()
        } else {
            format!(" ({})", r.from.join(", "))
        };
        t += &format!("- {}: {}{from}\n", r.id, r.text.trim());
    }
    let terms: Vec<&str> = tree.terms.iter().map(|x| x.term.trim()).collect();
    if !terms.is_empty() {
        last += 1;
        t += &format!(
            "- R{last}: The project's glossary (`GLOSSARY.md` unless the project keeps it elsewhere) defines each of \
             these terms as the Glossary below does: {}.\n",
            terms.join(", ")
        );
    }
    let records: Vec<&str> = s
        .settled
        .iter()
        .filter(|a| a.decision.adr)
        .map(|a| a.decision.id.as_str())
        .collect();
    if !records.is_empty() {
        t += &format!(
            "- R{}: The project's decision records (`docs/adr/` unless the project keeps them elsewhere) have one \
             record, with the next free number, for each of these decisions, with its context and the options not \
             chosen: {}.\n",
            last + 1,
            records.join(", ")
        );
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
                .map(|o| format!("{} ({})", o.label.trim(), o.effect.trim()))
                .collect::<Vec<_>>()
                .join("; ")
        };
        match d.options.iter().find(|o| o.label.trim() == a.answer) {
            Some(o) => {
                t += &format!("- Answer: {}\n- Effect: {}\n", a.answer, o.effect.trim());
                if !o.changes.is_empty() {
                    t += &format!("- Changes: {}\n", o.changes.join("; "));
                }
                t += &format!(
                    "- Risk: {}\n- Not chosen: {}\n",
                    o.risk.trim(),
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
    if !tree.terms.is_empty() {
        t += "\n## Glossary\n\n";
        for x in &tree.terms {
            t += &format!("- **{}**: {}", x.term.trim(), x.definition.trim());
            if !x.avoid.is_empty() {
                t += &format!(" _Avoid_: {}", x.avoid.join(", "));
            }
            t += "\n";
        }
    }
    t
}
