//! The steps the plan gives to the human. `your-steps.md` holds each in full with a checkbox; the
//! question lists titles. On an answer lmc checks only the steps the human says are done. No worker
//! is sent for one, unless the human hands it to an agent.

use crate::ctx::{last, Ctx, State, SKIPPED};
use crate::decide::{listed, Ask};
use crate::flow::{plain, why_text, QUESTION_MAX, TAG_ROOM};
use crate::plan::{Plan, Rule, Task};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::sync::LazyLock;

/// The steps in full, for the human. Only lmc and the human write it.
pub const FILE: &str = "your-steps.md";
pub const LEAVE_OPEN: &str = "Leave them open";
pub const HAND_OVER: &str = "Hand this to an agent";
pub const SKIP: &str = "Skip this step";
pub const CHECK_AGAIN: &str = "Check again";
/// The kind of the question about one step whose check failed twice with nothing changed.
pub const STILL: &str = "still";

/// A step in `your-steps.md`, with its tick.
static STEP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^- \[([ xX])\] \*\*(T\d+)\*\*").unwrap());
static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bT\d+\b").unwrap());
/// What may stand beside the ids in an answer that only says which steps are done.
const DONE_WORDS: [&str; 9] = [
    "done", "and", "i", "did", "is", "are", "finished", "step", "steps",
];

/// The ids the human ticked in `your-steps.md`.
pub fn ticked(ctx: &Ctx, st: &State) -> BTreeSet<String> {
    let text = fs::read_to_string(ctx.work(st).join(FILE)).unwrap_or_default();
    text.lines()
        .filter_map(|l| STEP.captures(l))
        .filter(|c| &c[1] != " ")
        .map(|c| c[2].to_string())
        .collect()
}

/// lmc takes the ticks of `ids`: it checks those steps now, and a step that comes back is open.
pub fn untick(ctx: &Ctx, st: &State, ids: &[String]) {
    let path = ctx.work(st).join(FILE);
    let Ok(text) = fs::read_to_string(&path) else {
        return;
    };
    let lines = text.lines().map(|l| match STEP.captures(l) {
        Some(c) if ids.iter().any(|id| *id == c[2]) => format!("- [ ]{}", &l["- [ ]".len()..]),
        _ => l.to_string(),
    });
    let _ = fs::write(&path, lines.collect::<Vec<_>>().join("\n") + "\n");
}

/// The steps of `asked` that `text` names.
pub fn mentioned(text: &str, asked: &[String]) -> Vec<String> {
    let ids: BTreeSet<String> = ID
        .find_iter(text)
        .map(|m| m.as_str().to_uppercase())
        .collect();
    asked.iter().filter(|a| ids.contains(*a)).cloned().collect()
}

/// The steps a typed answer says are done: it holds ids of `asked` and no other word that says
/// something. Empty for any other text, which lmc does not guess at.
pub fn named_done(text: &str, asked: &[String]) -> Vec<String> {
    let only_ids = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .all(|w| {
            DONE_WORDS.contains(&w.to_lowercase().as_str()) || asked.contains(&w.to_uppercase())
        });
    if only_ids {
        mentioned(text, asked)
    } else {
        vec![]
    }
}

/// True when the last two checks of `id` failed and nothing changed between them: its files are
/// the same, or, for a step with no file, its check printed the same.
pub fn unmoved(led: &[Value], t: &Task) -> bool {
    let rows: Vec<&Value> = led
        .iter()
        .rev()
        .take_while(|r| r["gate"] != "approve")
        .filter(|r| r["gate"] == "task-check" && r["task"] == t.id.as_str())
        .take(2)
        .collect();
    let [now, before] = rows.as_slice() else {
        return false;
    };
    now["result"] == "fail"
        && before["result"] == "fail"
        && now["files_sha"] == before["files_sha"]
        && (!t.files.is_empty() || now["detail"] == before["detail"])
}

/// Why a step is the human's again, if it is: its check failed after they did it, or a review
/// returned it.
fn again(led: &[Value], id: &str) -> Option<String> {
    let row = led.iter().rev().find(|r| {
        r["task"] == id
            && ["task-check", "task-done", "task-start", "task-reset"]
                .iter()
                .any(|g| r["gate"] == *g)
    })?;
    let detail = row["detail"].as_str().unwrap_or("");
    match (row["gate"].as_str()?, row["result"].as_str()?) {
        ("task-check", "fail") => {
            let line = detail.lines().rev().find(|l| !l.trim().is_empty());
            Some(match line {
                Some(l) => format!("Last time its check failed: {}", plain(l, 160)),
                None => "Last time its check failed".to_string(),
            })
        }
        ("task-done", "fail") => Some(format!("A review returned it: {}", why_text(detail))),
        _ => None,
    }
}

/// True when a rule of the approved plan denies the action of `id` to every agent.
pub fn denied(st: &State, id: &str) -> bool {
    st.rules
        .iter()
        .filter(|a| a.task.as_deref() == Some(id))
        .any(|a| Rule::parse(&a.rule).is_ok_and(|r| r.mode == "deny"))
}

/// True when no other task of the plan builds on `id`: the build can finish without it.
pub fn leaf(plan: &Plan, id: &str) -> bool {
    !plan
        .tasks
        .iter()
        .any(|t| t.depends_on.iter().any(|d| d == id))
}

/// Write `your-steps.md`: each step in full. A tick the human set stays.
fn write(ctx: &Ctx, st: &State, plan: &Plan, led: &[Value], ids: &[String]) {
    let done = ticked(ctx, st);
    let mut l = vec![
        format!("# Your steps: {}", st.title),
        String::new(),
        "Do a step, tick it, then pick Done in Claude Code: lmc checks the ticked steps only. With no tick, Done \
         means every step."
            .into(),
    ];
    for t in ids.iter().filter_map(|id| plan.task(id)) {
        let tick = if done.contains(&t.id) { "x" } else { " " };
        l.extend([
            String::new(),
            format!("- [{tick}] **{}** {}", t.id, t.title),
        ]);
        let mut item = |text: String| l.extend([String::new(), format!("  {text}")]);
        if !t.why_human().is_empty() {
            item(format!("Why you: {}.", t.why_human()));
        }
        for a in st.rules.iter().filter(|a| a.task.as_deref() == Some(&t.id)) {
            item(format!(
                "This cannot be undone: {} (rule `{}`).",
                a.action, a.rule
            ));
        }
        if let Some(repo) = &t.repo {
            item(format!("Repository: `{repo}`."));
        }
        if !t.files.is_empty() {
            item(format!("Files: `{}`.", t.files.join("`, `")));
        }
        if let Some(notes) = t.notes.as_deref().filter(|n| !n.trim().is_empty()) {
            item(format!(
                "What to do: {}",
                notes.trim().replace('\n', "\n  ")
            ));
        }
        item("Expected: this check exits 0.".into());
        let check = crate::plan::fenced(t.check.trim()).join("\n");
        item(check.trim_end().replace('\n', "\n  "));
        if let Some(why) = again(led, &t.id) {
            item(why);
        }
    }
    let _ = fs::write(ctx.work(st).join(FILE), l.join("\n") + "\n");
}

/// The questions about the human's steps `ids`, one `Ask` each once borrowed (`Text::ask`).
pub struct Text {
    kind: String,
    about: Option<String>,
    header: String,
    prompt: String,
    options: Vec<(&'static str, &'static str)>,
}

impl Text {
    pub fn ask(&self) -> Ask<'_> {
        Ask {
            kind: &self.kind,
            about: self.about.as_deref(),
            header: &self.header,
            prompt: &self.prompt,
            options: &self.options,
        }
    }
}

/// What to ask about the steps `ids`, at most `room` questions: one for every step that can be
/// done now, and one for each step whose check failed again with nothing changed. `kind` is
/// `lead` for the steps asked while workers run, and `manual` for the others.
pub fn questions(
    ctx: &Ctx,
    st: &State,
    plan: &Plan,
    led: &[Value],
    ids: &[String],
    kind: &str,
    room: usize,
) -> Vec<Text> {
    write(ctx, st, plan, led, ids);
    let file = ctx.rel(&ctx.work(st).join(FILE));
    let steps: Vec<&Task> = ids.iter().filter_map(|id| plan.task(id)).collect();
    let (stuck, open): (Vec<&Task>, Vec<&Task>) = steps.iter().partition(|t| unmoved(led, t));
    let line = |t: &Task, with_failure: bool| {
        let why = match t.why_human() {
            "" => String::new(),
            why => format!(" ({why})"),
        };
        let again = again(led, &t.id)
            .filter(|_| with_failure)
            .map_or(String::new(), |w| format!(". {w}"));
        format!("- {} {}{why}{again}", t.id, plain(&t.title, 120))
    };
    let mut out = vec![];
    if !open.is_empty() {
        let (lead, close) = if open.len() == 1 {
            (
                "This step is yours to do. The plan gives it to no agent:",
                "Do it now, then pick Done: lmc runs its check.",
            )
        } else {
            (
                "These steps are yours to do. The plan gives them to no agent:",
                "Pick Done when you did them all. If you did some, tick those in the file and pick Done, or type \
                 their ids: lmc checks only those.",
            )
        };
        let mut options = vec![
            (
                "Done",
                "I did what I ticked, or all of it; lmc runs the checks now",
            ),
            ("Not yet", "Pause; do the step later, then say continue"),
            ("Replan", "Withdraw approval and change the plan"),
        ];
        // Nothing but these steps is left to build.
        let last = st
            .tasks
            .iter()
            .all(|(id, s)| s.settled() || ids.contains(id));
        if last && open.iter().all(|t| leaf(plan, &t.id)) {
            options.insert(
                1,
                (
                    LEAVE_OPEN,
                    "Finish the build without them; the final report lists them",
                ),
            );
        }
        // A pop-up cuts a long question: the failures are then in the file only, and then fewer
        // steps are listed.
        let list = |with_failure: bool| -> Vec<String> {
            open.iter().map(|t| line(t, with_failure)).collect()
        };
        let tail = format!("The full steps, with each command and check: {file}. {close}");
        let max = QUESTION_MAX - TAG_ROOM;
        let mut prompt = listed(lead, &list(true), &tail, usize::MAX);
        if prompt.chars().count() > max {
            prompt = listed(lead, &list(false), &tail, max);
        }
        out.push(Text {
            kind: kind.into(),
            about: None,
            header: "Your step".into(),
            prompt,
            options,
        });
    }
    for t in stuck.iter().take(room.saturating_sub(out.len())) {
        let mut options = vec![(CHECK_AGAIN, "I have done it since: lmc runs the check now")];
        if !denied(st, &t.id) {
            options.push((
                HAND_OVER,
                "A worker does it; an `ask` rule still asks you before each call",
            ));
        }
        if leaf(plan, &t.id) {
            options.push((
                SKIP,
                "The build goes on without it, and the final report lists it",
            ));
        }
        options.push(("Pause", "Do it later, then say continue"));
        out.push(Text {
            kind: STILL.into(),
            about: Some(t.id.clone()),
            header: format!("Step {}", t.id),
            prompt: format!(
                "Nothing has changed since the last check, and it failed again:\n{}\nThe full step: {file}. What \
                 should lmc do with it?",
                line(t, true)
            ),
            options,
        });
    }
    out
}

/// The human did the steps `ids`: each is started now, and `lmc next` runs its check. `said` is
/// what they typed about them, for the reviewer.
pub fn start(ctx: &Ctx, st: &mut State, ids: &[String], said: Option<&str>) {
    for id in ids {
        let seq = ctx.record(
            &st.slug,
            "task-start",
            "pass",
            "the human did the step; lmc runs its check",
            json!({"task": id, "by": "human"}),
        );
        if let Some(s) = st.tasks.get_mut(id) {
            s.status = "in_progress".into();
            s.start = Some(seq);
            s.dispatched = true;
            s.decision = said.map(String::from).or(s.decision.take());
        }
    }
    untick(ctx, st, ids);
}

/// The human leaves the steps `ids` open: the build goes on, and the report lists them.
pub fn skip(ctx: &Ctx, st: &mut State, ids: &[String]) {
    for id in ids {
        if let Some(s) = st.tasks.get_mut(id) {
            s.status = SKIPPED.into();
            ctx.record(
                &st.slug,
                "step-open",
                "pass",
                "the human left the step open",
                json!({"task": id}),
            );
        }
    }
}

/// The human hands the step `id` to an agent: a worker does it from now on.
pub fn hand_over(ctx: &Ctx, st: &mut State, id: &str) {
    st.handed.insert(id.to_string());
    ctx.record(
        &st.slug,
        "step-handed",
        "pass",
        "the human handed the step to an agent",
        json!({"task": id}),
    );
}

/// The steps the human left open, for the sign-off and the final report.
pub fn left_open(st: &State, plan: &Plan) -> Vec<Value> {
    st.tasks
        .iter()
        .filter(|(_, s)| s.status == SKIPPED)
        .filter_map(|(id, _)| plan.task(id))
        .map(|t| json!({"id": t.id, "title": t.title, "why": t.why_human(), "check": t.check}))
        .collect()
}

/// The row of the human's word that a step is done: "Done", or the ids they typed.
pub fn confirmed<'a>(led: &'a [Value], id: &str) -> Option<&'a Value> {
    let start = last(led, "task-start", id, None)?["seq"].as_u64()?;
    led.iter().rev().find(|r| {
        r["gate"] == "human"
            && ["manual", "lead", STILL, "typed"]
                .iter()
                .any(|k| r["kind"] == *k)
            && r["seq"].as_u64().is_some_and(|s| s < start)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_answer_names_the_done_steps_only_when_it_says_nothing_else() {
        let asked: Vec<String> = ["T4", "T9", "T16"].map(String::from).to_vec();
        assert_eq!(named_done("T4, t9", &asked), ["T4", "T9"]);
        assert_eq!(named_done("I did T4 and T16.", &asked), ["T4", "T16"]);
        assert!(named_done("T4 is not done", &asked).is_empty());
        assert!(named_done("T5", &asked).is_empty());
        assert!(named_done("done", &asked).is_empty());
        assert_eq!(mentioned("T9 is in docs/x.md, T99 is not", &asked), ["T9"]);
    }
}
