//! Human-only decisions, asked in Claude Code with AskUserQuestion.
//!
//! `lmc next` returns an `ask` action whose question ends with a tag `[lmc <id>]`. The human
//! answers in Claude Code. The PostToolUse hook copies that answer into the ledger as a `human`
//! row, and `lmc next` acts on it. Claude never writes the answer: the PreToolUse hook refuses an
//! AskUserQuestion call that arrives with answers already filled in, and refuses any shell call
//! to `lmc hook`.
//!
//! The plan's open questions carry no tag. The same hook records their answers, matched by the
//! exact question text (`flow::on_answer`); there is no command that records one.

use crate::ctx::*;
use regex::Regex;
use serde_json::{json, Value};
use std::sync::LazyLock;

pub static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[lmc ([a-z]+-\d+)\]").unwrap());

/// Set the pending decision and return the `ask` action for it. The human may also type their own
/// answer ("Other"); each decision says what free text means.
///
/// A decision of the same kind that is still open keeps its id: asking again before the human
/// answers re-issues the same question, it does not start a new one.
pub fn ask(
    ctx: &Ctx,
    st: &mut State,
    kind: &str,
    header: &str,
    intro: String,
    prompt: &str,
    options: &[(&str, &str)],
) -> Value {
    let id = match st.reask.take().or(st.pending.take()) {
        Some(open) if open.kind == kind => open.id,
        _ => {
            // The number is the next one of the repository, taken under the lock of the row: two
            // features that ask at the same time never share an id. The decision's clock starts
            // at this row. Asking it again writes none.
            let (job, mut id) = (st.slug.clone(), String::new());
            ctx.record_with(&job, "asked", "pass", header, |led| {
                let last = led
                    .iter()
                    .filter(|r| r["gate"] == "asked")
                    .filter_map(|r| r["decision"].as_str()?.rsplit('-').next()?.parse().ok())
                    .max()
                    .unwrap_or(0);
                st.decision_seq = st.decision_seq.max(last) + 1;
                id = format!("{kind}-{}", st.decision_seq);
                json!({"decision": id, "kind": kind})
            });
            id
        }
    };
    let question = tagged(prompt, &id);
    st.pending = Some(Pending {
        id,
        kind: kind.into(),
        question: question.clone(),
    });
    st.held = false;
    st.hold_reason = None;
    let options: Vec<Value> = options
        .iter()
        .map(|(l, d)| json!({"label": l, "description": d}))
        .collect();
    json!({"kind": "ask", "intro": intro, "decision": true,
           "questions": [{"header": header, "question": question, "multiSelect": false, "options": options}]})
}

/// `prompt` with the tag of the decision `id` at its end. The tag is the one place lmc reads the
/// answer from. Text in the question that imitates a tag (an assumption, a change) is defused, so
/// it can never pair with an answer.
pub fn tagged(prompt: &str, id: &str) -> String {
    format!("{} [lmc {id}]", prompt.replace("[lmc ", "[lmc: "))
}

/// The human's answer to the pending decision, once the hook has recorded it. Clears it.
pub fn take(ctx: &Ctx, st: &mut State) -> Option<(String, String)> {
    let p = st.pending.clone()?;
    let led = ctx.ledger_of(&st.slug);
    let row = led
        .iter()
        .rev()
        .find(|r| r["gate"] == "human" && r["decision"] == p.id.as_str())?;
    st.pending = None;
    Some((
        p.kind,
        row["detail"].as_str().unwrap_or("").trim().to_string(),
    ))
}

/// PostToolUse on AskUserQuestion: record the answer to the pending decision.
///
/// Claude Code has delivered the answers in more than one place, so all are read, in order:
/// `tool_response.answers`, `tool_input.answers` (filled in by the permission component once the
/// human answers), then the text of `tool_response` (`"<question>"="<answer>"` pairs). The
/// PreToolUse hook has already refused a call whose input carried answers before the human saw it.
/// An event that names the pending decision but carries no answer is recorded as a failed
/// `human-unread` row, so the ledger shows why `lmc next` is still waiting.
///
/// An answer to a tagged question that is not the pending decision is never a decision: it is
/// recorded as a failed `human-stale` row, and the returned text tells Claude it was not used.
pub fn record_answer(ctx: &Ctx, st: &State, ev: &Value) -> Option<String> {
    let pending = st.pending.as_ref();
    let mut found = false;
    let mut stale = None;
    for (q, text) in answers_of(ev) {
        let Some(id) = TAG.captures(&q).map(|m| m[1].to_string()) else {
            continue;
        };
        if let Some(p) = pending.filter(|p| p.id == id) {
            found = true;
            // A pause is not an approval: its row must not read as one.
            let result = if text == "Not yet" { "hold" } else { "pass" };
            ctx.record(
                &st.slug,
                "human",
                result,
                &text,
                json!({"decision": p.id, "kind": p.kind}),
            );
        } else {
            let waiting = pending.map_or("no question".to_string(), |p| format!("[lmc {}]", p.id));
            ctx.record(
                &st.slug,
                "human-stale",
                "fail",
                &text,
                json!({"decision": id, "waiting": pending.map(|p| &p.id)}),
            );
            stale = Some(format!(
                "the human answered [lmc {id}], but lmc is waiting on {waiting}, so that answer was not used and \
                 nothing changed (ledger row `human-stale`). Tell the human so, then run `{}` and do its actions.",
                crate::flow::next_cmd(st)
            ));
        }
    }
    if let Some(p) = pending {
        if !found && ev.to_string().contains(&format!("[lmc {}]", p.id)) {
            ctx.record(
                &st.slug,
                "human-unread",
                "fail",
                "the AskUserQuestion event named the decision but lmc found no answer in it",
                json!({"decision": p.id, "kind": p.kind,
                       "keys": {"tool_input": keys(&ev["tool_input"]), "tool_response": keys(&ev["tool_response"])}}),
            );
        }
    }
    stale
}

fn keys(v: &Value) -> Value {
    match v {
        Value::Object(m) => json!(m.keys().collect::<Vec<_>>()),
        Value::String(_) => json!("<string>"),
        other => json!(other.to_string()),
    }
}

fn answer_text(a: &Value) -> String {
    match a {
        Value::String(s) => s.clone(),
        Value::Array(xs) => xs
            .iter()
            .filter_map(|x| x.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        other => other.to_string(),
    }
}

/// A `"<question>"="<answer>"` pair in the text form of the tool result, for a tagged question.
/// It is read from the tag, which ends the question, so a double quote inside the question (an
/// assumption such as `author:"jane austen"`) cannot break it. The first group is the tag. `ask`
/// defuses a tag inside the question's own text, so plan text cannot imitate a pair.
static PAIR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(\[lmc [a-z]+-\d+\])"="([^"]*)""#).unwrap());

/// Every string inside `v`, one per line, such as the text blocks of a tool result.
fn strings(v: &Value, out: &mut String) {
    match v {
        Value::String(s) => {
            out.push_str(s);
            out.push('\n');
        }
        Value::Array(xs) => xs.iter().for_each(|x| strings(x, out)),
        Value::Object(m) => m.values().for_each(|x| strings(x, out)),
        _ => {}
    }
}

/// Every (question, answer) pair the PostToolUse event carries.
pub fn answers_of(ev: &Value) -> Vec<(String, String)> {
    for src in [
        &ev["tool_response"]["answers"],
        &ev["tool_input"]["answers"],
    ] {
        if let Some(m) = src.as_object().filter(|m| !m.is_empty()) {
            return m.iter().map(|(q, a)| (q.clone(), answer_text(a))).collect();
        }
    }
    let mut text = String::new();
    strings(&ev["tool_response"], &mut text);
    let pairs: Vec<(String, String)> = PAIR
        .captures_iter(&text)
        .map(|c| (c[1].to_string(), c[2].to_string()))
        .collect();
    // Two pairs for one tag that disagree are no answer: lmc cannot tell which the human gave.
    pairs
        .iter()
        .filter(|(q, a)| pairs.iter().all(|(q2, a2)| q != q2 || a == a2))
        .cloned()
        .collect()
}

/// The human's answer to the untagged question `question` (a plan question), if the event
/// carries one: from the `answers` objects, keyed by the full question text, or else from a
/// `"<question>"="<answer>"` pair in the text of the tool result.
pub fn answer_to(ev: &Value, question: &str) -> Option<String> {
    let question = question.trim();
    for src in [
        &ev["tool_response"]["answers"],
        &ev["tool_input"]["answers"],
    ] {
        if let Some(m) = src.as_object().filter(|m| !m.is_empty()) {
            return m
                .iter()
                .find(|(q, _)| q.trim() == question)
                .map(|(_, a)| answer_text(a));
        }
    }
    let mut text = String::new();
    strings(&ev["tool_response"], &mut text);
    let start = text.find(&format!("\"{question}\"=\""))? + question.len() + 4;
    let rest = &text[start..];
    // The answer ends at the quote that closes the pair, not at a quote inside the answer: where
    // the next pair starts, or else at the last quote that ends the sentence.
    let closes = |i: &usize| {
        let after = &rest[i + 1..];
        after.starts_with('.') || after.trim().is_empty()
    };
    let end = rest
        .find("\", \"")
        .or_else(|| rest.match_indices('"').map(|(i, _)| i).rev().find(closes))?;
    Some(rest[..end].to_string())
}

/// True when the AskUserQuestion call in the event asks `question`.
pub fn asks(ev: &Value, question: &str) -> bool {
    ev["tool_input"]["questions"].as_array().is_some_and(|qs| {
        qs.iter().any(|q| {
            q["question"]
                .as_str()
                .is_some_and(|t| t.trim() == question.trim())
        })
    })
}

/// PreToolUse on AskUserQuestion: the id of a tagged question that is not the pending decision.
/// Such a question is stale: its answer could not be recorded, so the human must not be asked it.
pub fn stale(st: &State, ev: &Value) -> Option<String> {
    let qs = ev["tool_input"]["questions"].as_array()?;
    qs.iter()
        .filter_map(|q| q["question"].as_str())
        .filter_map(|t| TAG.captures(t).map(|m| m[1].to_string()))
        .find(|id| st.pending.as_ref().map_or(true, |p| p.id != *id))
}

/// PreToolUse on AskUserQuestion: a question must reach the human unanswered. That holds for an
/// lmc decision in every phase, and for every question before approval, when the hook records the
/// answers to the plan's open questions too.
pub fn prefilled(st: &State, ev: &Value) -> bool {
    let ti = &ev["tool_input"];
    let ours = crate::flow::PRE_APPROVAL.contains(&st.phase.as_str())
        || ti["questions"].as_array().is_some_and(|qs| {
            qs.iter()
                .any(|q| q["question"].as_str().is_some_and(|t| TAG.is_match(t)))
        });
    ours && filled(ti)
}

/// True when the input of an AskUserQuestion call arrives with answers in it.
pub fn filled(ti: &Value) -> bool {
    match &ti["answers"] {
        Value::Object(m) => !m.is_empty(),
        Value::Null => false,
        _ => true,
    }
}
