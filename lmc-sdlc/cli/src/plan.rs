//! plan.json: the model, structural validation, and the deterministic ambiguity finder.

use crate::ctx::{sha_str, Answer, GATE};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path};
use std::sync::LazyLock;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Req {
    pub id: String,
    #[serde(default)]
    pub text: String,
    /// Where the spec states it: a section name or line numbers of `spec.md`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub spec: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Task {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub req: Vec<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub check: String,
    #[serde(default)]
    pub timeout: Option<u64>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Irreversible {
    pub action: String,
    #[serde(default)]
    pub rule: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct PlanQuestion {
    pub id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub options: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Plan {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub tier: Option<i64>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub requirements: Vec<Req>,
    #[serde(default)]
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub checks: Vec<String>,
    #[serde(default)]
    pub irreversible: Vec<Irreversible>,
    #[serde(default)]
    pub questions: Vec<PlanQuestion>,
    #[serde(default)]
    pub assumptions: Vec<String>,
}

impl Plan {
    pub fn task(&self, id: &str) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }

    pub fn tier(&self) -> i64 {
        self.tier.unwrap_or(1)
    }
}

/// A question for the human: from the planner, or derived from the plan's structure.
#[derive(Serialize, Clone, Debug)]
pub struct Question {
    pub id: String,
    pub kind: String,
    pub text: String,
    pub options: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

static PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(TBD|TODO|FIXME)\b|\?\?\?").unwrap());
static NULL_CHECK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(true|:|exit 0|echo\b.*)\s*$").unwrap());
static RID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^R\d+$").unwrap());
static TID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^T\d+$").unwrap());
static QID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^Q\d+$").unwrap());

/// Parse plan.json text. A parse failure is a planner error, not a refusal.
pub fn parse(text: &str) -> Result<Plan, String> {
    serde_json::from_str(text).map_err(|e| format!("plan.json does not parse: {e}"))
}

fn cycle(tasks: &[Task]) -> Option<String> {
    let deps: HashMap<&str, Vec<&str>> = tasks
        .iter()
        .map(|t| {
            (
                t.id.as_str(),
                t.depends_on.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    fn visit<'a>(
        n: &'a str,
        deps: &HashMap<&'a str, Vec<&'a str>>,
        stack: &mut HashSet<&'a str>,
        seen: &mut HashSet<&'a str>,
    ) -> Option<String> {
        if stack.contains(n) {
            return Some(n.to_string());
        }
        if !seen.insert(n) {
            return None;
        }
        stack.insert(n);
        for d in deps.get(n).into_iter().flatten() {
            if deps.contains_key(d) {
                if let Some(hit) = visit(d, deps, stack, seen) {
                    return Some(hit);
                }
            }
        }
        stack.remove(n);
        None
    }
    let (mut stack, mut seen) = (HashSet::new(), HashSet::new());
    let mut ids: Vec<&str> = deps.keys().copied().collect();
    ids.sort();
    ids.into_iter()
        .find_map(|n| visit(n, &deps, &mut stack, &mut seen))
}

fn derived_id(kind: &str, key: &str) -> String {
    format!("A-{}", &sha_str(&format!("{kind}:{key}"))[..6])
}

fn derived(kind: &str, key: &str, text: String, options: &[&str]) -> Question {
    Question {
        id: derived_id(kind, key),
        kind: kind.into(),
        text,
        options: options.iter().map(|s| s.to_string()).collect(),
        answer: None,
    }
}

/// Structural errors (the planner must fix them) and derived ambiguities (the human decides; never guessed, J-4).
pub fn validate(p: &Plan) -> (Vec<String>, Vec<Question>) {
    let mut e = Vec::new();
    if p.title.trim().is_empty() {
        e.push("title is missing".into());
    }
    if !matches!(p.tier, Some(0..=2)) {
        e.push("tier must be 0, 1 or 2 (CHECKPOINT §10)".into());
    }
    if p.requirements.is_empty() {
        e.push("requirements is empty".into());
    }
    if p.tasks.is_empty() {
        e.push("tasks is empty".into());
    }
    let mut rids = HashSet::new();
    for r in &p.requirements {
        if !RID.is_match(&r.id) {
            e.push(format!("requirement id {:?} must look like R1", r.id));
        } else if !rids.insert(r.id.as_str()) {
            e.push(format!("duplicate requirement {}", r.id));
        }
        if r.text.trim().is_empty() {
            e.push(format!("{}: text is empty", r.id));
        }
    }
    let mut tids = HashSet::new();
    for t in &p.tasks {
        if !TID.is_match(&t.id) {
            e.push(format!("task id {:?} must look like T1", t.id));
        } else if !tids.insert(t.id.as_str()) {
            e.push(format!("duplicate task {}", t.id));
        }
        if t.title.trim().is_empty() {
            e.push(format!("{}: title is empty", t.id));
        }
        if t.check.trim().is_empty() {
            e.push(format!("{}: check is empty", t.id));
        }
        if t.req.is_empty() {
            e.push(format!("{}: req is empty (cite at least one R<n>)", t.id));
        }
        for r in &t.req {
            if !rids.contains(r.as_str()) {
                e.push(format!("{}: cites unknown requirement {r}", t.id));
            }
        }
        if t.files.is_empty() {
            e.push(format!("{}: files is empty", t.id));
        }
        for f in &t.files {
            let path = Path::new(f);
            if path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
                e.push(format!("{}: file {f:?} must be repo-relative", t.id));
            }
            if f.starts_with(GATE) {
                e.push(format!("{}: file {f:?} is gate-owned", t.id));
            }
        }
    }
    for t in &p.tasks {
        for d in &t.depends_on {
            if !tids.contains(d.as_str()) {
                e.push(format!("{}: depends on unknown task {d}", t.id));
            }
        }
    }
    if let Some(hit) = cycle(&p.tasks) {
        e.push(format!("dependency cycle through {hit}"));
    }
    if p.checks.is_empty() {
        e.push("checks is empty: list the full-suite commands the final verify runs".into());
    }
    let mut qids = HashSet::new();
    for q in &p.questions {
        if !QID.is_match(&q.id) {
            e.push(format!("question id {:?} must look like Q1", q.id));
        } else if !qids.insert(q.id.as_str()) {
            e.push(format!("duplicate question {}", q.id));
        }
        if q.options.len() < 2 || q.options.len() > 4 {
            e.push(format!(
                "{}: give 2 to 4 options (the human can still answer in their own words)",
                q.id
            ));
        }
    }
    if !e.is_empty() {
        return (e, vec![]);
    }

    let mut d = Vec::new();
    let covered: HashSet<&str> = p
        .tasks
        .iter()
        .flat_map(|t| t.req.iter().map(String::as_str))
        .collect();
    for r in &p.requirements {
        if !covered.contains(r.id.as_str()) {
            d.push(derived(
                "coverage",
                &r.id,
                format!(
                    "{} ({}) has no task. Drop it, or add a task for it?",
                    r.id, r.text
                ),
                &["Drop the requirement", "Add a task that delivers it"],
            ));
        }
    }
    for t in &p.tasks {
        if PLACEHOLDER.is_match(&t.check) || NULL_CHECK.is_match(&t.check) {
            d.push(derived(
                "check",
                &t.id,
                format!(
                    "{} ({}) has no real pass/fail check (`{}`). What proves it is done?",
                    t.id, t.title, t.check
                ),
                &[
                    "A dedicated test for this task",
                    "The existing test suite for its files",
                ],
            ));
        }
    }
    for a in &p.irreversible {
        if a.rule.as_deref().map_or(true, |r| r.trim().is_empty()) {
            d.push(derived(
                "rule",
                &a.action,
                format!(
                    "`{}` cannot be undone. Deny it outright, or ask a human each time?",
                    a.action
                ),
                &["deny", "ask"],
            ));
        }
    }
    let mut texts = vec![("title".to_string(), p.title.clone())];
    for r in &p.requirements {
        texts.push((r.id.clone(), r.text.clone()));
    }
    for t in &p.tasks {
        texts.push((format!("{} title", t.id), t.title.clone()));
        if let Some(n) = &t.notes {
            texts.push((format!("{} notes", t.id), n.clone()));
        }
    }
    for (where_, text) in texts {
        if PLACEHOLDER.is_match(&text) {
            let short: String = text.chars().take(120).collect();
            d.push(derived(
                "placeholder",
                &where_,
                format!("{where_} is unresolved: \"{short}\". What should it say?"),
                &["Remove it", "Let the planner propose text for my review"],
            ));
        }
    }
    for a in &p.assumptions {
        d.push(derived(
            "assumption",
            a,
            format!("The planner assumed: {a}. Is that right?"),
            &["confirm", "reject"],
        ));
    }
    (vec![], d)
}

/// Split questions into open (ask the human) and pending (answered, the plan still shows the issue).
pub fn triage(
    p: &Plan,
    answers: &BTreeMap<String, Answer>,
) -> (Vec<String>, Vec<Question>, Vec<Question>) {
    let (errors, derived) = validate(p);
    let (mut open, mut pending) = (Vec::new(), Vec::new());
    for q in &p.questions {
        if !answers.contains_key(&q.id) {
            open.push(Question {
                id: q.id.clone(),
                kind: "planner".into(),
                text: q.text.clone(),
                options: q.options.clone(),
                answer: None,
            });
        }
    }
    for mut q in derived {
        match answers.get(&q.id) {
            None => open.push(q),
            Some(a) if q.kind == "assumption" && a.text.to_lowercase().starts_with("confirm") => {}
            Some(a) => {
                q.answer = Some(a.text.clone());
                pending.push(q);
            }
        }
    }
    (errors, open, pending)
}

/// Dependency depth of each task (0 = no dependencies).
pub fn levels(tasks: &[Task]) -> BTreeMap<String, usize> {
    let by: HashMap<&str, &Task> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();
    fn lv<'a>(
        id: &'a str,
        by: &HashMap<&'a str, &'a Task>,
        memo: &mut HashMap<&'a str, usize>,
        depth: usize,
    ) -> usize {
        if let Some(v) = memo.get(id) {
            return *v;
        }
        if depth > by.len() {
            return 0; // cycle guard; validate() reports cycles
        }
        let v = by[id]
            .depends_on
            .iter()
            .filter(|d| by.contains_key(d.as_str()))
            .map(|d| lv(d.as_str(), by, memo, depth + 1) + 1)
            .max()
            .unwrap_or(0);
        memo.insert(id, v);
        v
    }
    let mut memo = HashMap::new();
    tasks
        .iter()
        .map(|t| (t.id.clone(), lv(&t.id, &by, &mut memo, 0)))
        .collect()
}

pub fn render_md(p: &Plan, answers: &BTreeMap<String, Answer>) -> String {
    let mut l = vec![
        format!("# Plan: {}", p.title),
        String::new(),
        format!(
            "Tier {} · generated by lmc from plan.json — do not edit",
            p.tier()
        ),
        String::new(),
        "## Requirements".into(),
    ];
    l.extend(p.requirements.iter().map(|r| {
        if r.spec.is_empty() {
            format!("- **{}** {}", r.id, r.text)
        } else {
            format!("- **{}** {} (spec: {})", r.id, r.text, r.spec)
        }
    }));
    l.extend(["".into(), "## Tasks".into(), "".into()]);
    l.push("| ID | Task | Req | After | Files | Check |".into());
    l.push("|---|---|---|---|---|---|".into());
    for t in &p.tasks {
        let after = if t.depends_on.is_empty() {
            "—".to_string()
        } else {
            t.depends_on.join(", ")
        };
        l.push(format!(
            "| {} | {} | {} | {} | {} | `{}` |",
            t.id,
            t.title,
            t.req.join(", "),
            after,
            t.files.join("<br>"),
            t.check
        ));
    }
    l.extend(["".into(), "## Final checks".into()]);
    l.extend(p.checks.iter().map(|c| format!("- `{c}`")));
    if !p.irreversible.is_empty() {
        l.extend(["".into(), "## Irreversible actions".into()]);
        l.extend(p.irreversible.iter().map(|a| {
            format!(
                "- {} → {}",
                a.action,
                a.rule.as_deref().unwrap_or("UNDECIDED")
            )
        }));
    }
    if !p.assumptions.is_empty() {
        l.extend(["".into(), "## Assumptions".into()]);
        l.extend(p.assumptions.iter().map(|a| format!("- {a}")));
    }
    if !answers.is_empty() {
        l.extend(["".into(), "## Answers".into()]);
        l.extend(
            answers
                .iter()
                .map(|(k, a)| format!("- **{k}** {} → {}", a.question, a.text)),
        );
    }
    l.join("\n") + "\n"
}
