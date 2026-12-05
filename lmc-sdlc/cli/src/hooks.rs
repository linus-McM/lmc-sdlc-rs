//! Claude Code hooks: the L3 gates. Each reads the event JSON on stdin and prints a decision.

use crate::ctx::*;
use crate::flow::{
    actionable, load_plan, next_cmd, PLANNER_REPLY_MAX, PRE_APPROVAL, WORKER_REPLY_MAX,
};
use regex::Regex;
use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;

/// Shell calls that could forge a hook event (and so a human answer) or touch the tamper seals.
static FORGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\blmc(-bin)?["']?\s+hook\b|\.lmc/seals"#).unwrap());
/// A shell segment that touches `.checkpoint` is allowed only as a bare `lmc` call or a plain read.
static LMC_CALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\./)?\.checkpoint/lmc(\s|$)").unwrap());
static READ_ONLY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(cat|head|tail|grep|rg|jq|ls|wc|less|stat|file)\b").unwrap());
static SEGMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"&&|\|\||[;&|\n]").unwrap());
/// A file-descriptor duplication such as `2>&1`: it writes no file, and its `&` ends no command.
/// `>&` followed by anything but a descriptor number is a redirect into a file and is not matched.
static FD_DUP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d*>&\d+(\s|$|[;|&)])").unwrap());

fn emit(v: Value) -> i32 {
    println!("{v}");
    0
}

fn deny(reason: &str) -> i32 {
    emit(
        json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny",
                "permissionDecisionReason": format!("lmc-sdlc: {reason}")}}),
    )
}

fn block(reason: &str) -> i32 {
    emit(json!({"decision": "block", "reason": format!("lmc-sdlc: {reason}")}))
}

fn rel(ctx: &Ctx, p: &str) -> Option<String> {
    let path = Path::new(p);
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        ctx.root.join(path)
    };
    let abs = abs.canonicalize().unwrap_or_else(|_| {
        // A file that does not exist yet: canonicalise its parent.
        abs.parent()
            .and_then(|d| d.canonicalize().ok())
            .map(|d| d.join(abs.file_name().unwrap_or_default()))
            .unwrap_or(abs.clone())
    });
    abs.strip_prefix(&ctx.root)
        .ok()
        .map(|r| r.to_string_lossy().replace('\\', "/"))
}

/// Why a Bash command may not run, if it may not.
pub fn bash_refusal(cmd: &str, root: &str) -> Option<String> {
    if FORGE.is_match(cmd) {
        return Some(format!(
            "only Claude Code runs lmc hooks, and only lmc touches its seals; refused while a feature is active in {root}. \
             Use `.checkpoint/lmc <command>`."
        ));
    }
    if cmd.contains(GATE) {
        let plain = FD_DUP.replace_all(cmd, " $1");
        for seg in SEGMENT.split(&plain) {
            let seg = seg.trim();
            if !seg.contains(GATE) {
                continue;
            }
            let ok = (LMC_CALL.is_match(seg) || READ_ONLY.is_match(seg)) && !seg.contains('>');
            if !ok {
                // The whole command as it was sent, so the refusal names what the caller ran.
                let sent: String = cmd.chars().take(300).collect();
                return Some(format!(
                    "{GATE}/ is gate-owned; only bare `.checkpoint/lmc ...` calls and plain reads may touch it (CHECKPOINT D-3). \
                     Refused: `{sent}`. Run the lmc command on its own: no redirect into a file, no `cd`, no wrapper. \
                     `2>&1` and a pipe into a reader such as `tail` are allowed."
                ));
            }
        }
    }
    None
}

fn pre_tool(ctx: &Ctx, ev: &Value) -> Res<i32> {
    let st = ctx.state()?;
    let tool = ev["tool_name"].as_str().unwrap_or("");
    let ti = &ev["tool_input"];
    if tool == "AskUserQuestion" {
        if crate::decide::prefilled(&st, ev) {
            return Ok(deny(
                "a question goes to the human unanswered; call AskUserQuestion without `answers`",
            ));
        }
        if let Some(id) = crate::decide::stale(&st, ev) {
            return Ok(deny(&format!(
                "the question [lmc {id}] is stale: lmc is not waiting on it, so its answer could not be recorded. \
                 Do not ask it. Run `{}` and ask exactly what it returns.",
                next_cmd(&st)
            )));
        }
        return Ok(0);
    }
    if tool == "Bash" {
        let cmd = ti["command"].as_str().unwrap_or("");
        return Ok(match bash_refusal(cmd, &ctx.root.display().to_string()) {
            Some(r) => deny(&r),
            None => 0,
        });
    }
    let Some(path) = ti["file_path"].as_str().or(ti["notebook_path"].as_str()) else {
        return Ok(0);
    };
    let Some(r) = rel(ctx, path) else {
        return Ok(0);
    };
    if r == GATE || r.starts_with(&format!("{GATE}/")) {
        return Ok(deny(".checkpoint/ is gate-owned; only lmc writes there"));
    }
    let work = format!("{WORK}/{}/", st.slug);
    if PRE_APPROVAL.contains(&st.phase.as_str()) && !r.starts_with(&format!("{WORK}/")) {
        return Ok(deny(&format!(
            "no code edits before the plan is approved (phase {}); write only under {work}",
            st.phase
        )));
    }
    if !PRE_APPROVAL.contains(&st.phase.as_str())
        && st.phase != "done"
        && (r == format!("{work}plan.json") || r == format!("{work}spec.md"))
    {
        return Ok(deny(
            "the plan is approved and pinned; ask the human to replan (`.checkpoint/lmc replan`)",
        ));
    }
    Ok(0)
}

fn post_edit(ctx: &Ctx, ev: &Value) -> Res<i32> {
    let st = ctx.state()?;
    if st.phase != "building" {
        return Ok(0);
    }
    let ti = &ev["tool_input"];
    let Some(path) = ti["file_path"].as_str().or(ti["notebook_path"].as_str()) else {
        return Ok(0);
    };
    let Some(r) = rel(ctx, path) else {
        return Ok(0);
    };
    if r.starts_with(&format!("{WORK}/")) {
        return Ok(0);
    }
    let plan = load_plan(ctx, &st)?;
    if !plan.tasks.iter().any(|t| t.files.contains(&r)) {
        ctx.record(&st.slug, "plan-sync", "fail", &r, json!({}));
        return Ok(block(&format!(
            "{r} is not in any task's files. Revert it, or end with `BLOCKED: <id> needs {r}` so the human can replan."
        )));
    }
    Ok(0)
}

/// Every top-level JSON object in `text` that decodes, in order.
fn json_objects(text: &str) -> Vec<Value> {
    let mut out = vec![];
    for (i, _) in text.match_indices('{') {
        let mut de = serde_json::Deserializer::from_str(&text[i..]).into_iter::<Value>();
        if let Some(Ok(v @ Value::Object(_))) = de.next() {
            out.push(v);
        }
    }
    out
}

static TASK_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^TASK:\s*(T\d+)\b").unwrap());
static BLOCKED_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^BLOCKED:\s*(T\d+)\s*[:-]?\s*(.*)$").unwrap());

fn subagent_stop(ctx: &Ctx, ev: &Value) -> Res<i32> {
    let mut st = ctx.state()?;
    let agent = ev["agent_type"].as_str().unwrap_or("");
    let role = agent.rsplit(':').next().unwrap_or("");
    let msg = ev["last_assistant_message"].as_str().unwrap_or("");
    if role == "reviewer" {
        let Some(v) = json_objects(msg)
            .into_iter()
            .rev()
            .find(|o| o.get("verdict").is_some() && o.get("task").is_some())
        else {
            return Ok(block(
                r#"end with one JSON object {"task": "<T id or FINAL>", "verdict": "PASS"|"FAIL", "criteria": [...], "reopen": [...]}"#,
            ));
        };
        let is = |x: &Value, want: &str| x.as_str().is_some_and(|s| s.eq_ignore_ascii_case(want));
        let all = |list: &Value, key: &str, want: &str| {
            list.as_array()
                .map_or(true, |a| a.iter().all(|x| is(&x[key], want)))
        };
        // The verdict is not taken on trust: a PASS stands only when every criterion passed and
        // every finding is a nit. Anything else is recorded as a failed review.
        let clean = all(&v["criteria"], "result", "PASS") && all(&v["findings"], "severity", "nit");
        let pass = is(&v["verdict"], "PASS") && clean;
        let mut body = json!({"criteria": v["criteria"], "findings": v["findings"]});
        if is(&v["verdict"], "PASS") && !clean {
            body = json!({"gate": "the reviewer said PASS with a failed criterion or a finding that is not a nit; recorded as FAIL",
                          "criteria": v["criteria"], "findings": v["findings"]});
        }
        let task = v["task"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| v["task"].to_string());
        let detail: String = serde_json::to_string(&body)
            .unwrap_or_default()
            .chars()
            .take(4000)
            .collect();
        // The findings as a field of their own: `detail` is cut at 4000 characters, and the
        // sign-off question and the final report list what a passing review left open.
        let findings: Vec<Value> = v["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .take(20)
            .map(|f| {
                let problem: String = f["problem"].as_str().unwrap_or("").chars().take(300).collect();
                json!({"severity": f["severity"], "problem": problem, "path": f["path"], "line": f["line"]})
            })
            .collect();
        ctx.record(
            &st.slug,
            "review",
            if pass { "pass" } else { "fail" },
            &detail,
            json!({"task": task, "reopen": v["reopen"], "agent_id": ev["agent_id"],
                   "findings": if findings.is_empty() { Value::Null } else { json!(findings) }}),
        );
        return Ok(0);
    }
    if role == "planner" {
        return Ok(oversize(
            ctx,
            &st,
            ev,
            PLANNER_REPLY_MAX,
            "one line, `<n> tasks, <m> open points`. What the human must know goes in the plan's `questions` or `assumptions`",
        )
        .unwrap_or(0));
    }
    if role != "worker" || st.phase != "building" {
        return Ok(0);
    }
    let long = |ctx: &Ctx, st: &State| {
        oversize(
            ctx,
            st,
            ev,
            WORKER_REPLY_MAX,
            "at most three sentences (what changed, and anything you assumed or could not reach), then the `TASK:` or `BLOCKED:` line. \
             The ledger already holds the check result",
        )
    };
    if let Some(m) = BLOCKED_LINE.captures(msg) {
        if let Some(b) = long(ctx, &st) {
            return Ok(b);
        }
        let id = m[1].to_string();
        if let Some(s) = st.tasks.get_mut(&id) {
            s.status = "blocked".into();
            ctx.save(&st)?;
            ctx.record(
                &st.slug,
                "task-blocked",
                "fail",
                m[2].trim(),
                json!({"task": id}),
            );
            return Ok(0);
        }
    }
    let Some(id) = TASK_LINE
        .captures(msg)
        .map(|m| m[1].to_string())
        .filter(|id| st.tasks.contains_key(id))
    else {
        return Ok(block("end your final message with `TASK: <id>` (or `BLOCKED: <id> <reason>` if you cannot finish)"));
    };
    let start = st.tasks[&id].start;
    let led = ctx.ledger();
    let passing = last(&led, "task-check", &id, start).is_some_and(|r| r["result"] == "pass");
    if !passing {
        return Ok(block(&format!(
            "{id} has no passing check. Run `.checkpoint/lmc task check {id}`, fix the code until it passes, then finish."
        )));
    }
    Ok(long(ctx, &st).unwrap_or(0))
}

/// How often one agent is sent back for an over-long reply before the hook lets it through.
const REPLY_TRIES: usize = 2;

/// Block a final message longer than `max` characters: the coordinator keeps every agent reply in
/// its context for the rest of the session. Each block is a `reply-size` ledger row; after
/// `REPLY_TRIES` of them for one agent the reply passes, so an agent can never loop here.
fn oversize(ctx: &Ctx, st: &State, ev: &Value, max: usize, want: &str) -> Option<i32> {
    let len = ev["last_assistant_message"]
        .as_str()
        .unwrap_or("")
        .chars()
        .count();
    if len <= max {
        return None;
    }
    let tries = ctx
        .ledger()
        .iter()
        .filter(|r| r["gate"] == "reply-size" && r["agent_id"] == ev["agent_id"])
        .count();
    if tries >= REPLY_TRIES {
        return None;
    }
    ctx.record(
        &st.slug,
        "reply-size",
        "fail",
        &format!("{len} characters, limit {max}"),
        json!({"agent": ev["agent_type"], "agent_id": ev["agent_id"]}),
    );
    Some(block(&format!(
        "your final message is {len} characters and the limit is {max}. Send it again as {want}."
    )))
}

fn stop(ctx: &Ctx, _ev: &Value) -> Res<i32> {
    let st = ctx.state()?;
    if !actionable(ctx, &st) {
        return Ok(0);
    }
    let done = st.tasks.values().filter(|s| s.status == "passed").count();
    Ok(block(&format!(
        "the build loop is not complete ({done}/{} tasks, phase {}). Run `{}` and do its actions.",
        st.tasks.len(),
        st.phase,
        next_cmd(&st)
    )))
}

pub fn run(name: &str) -> i32 {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let ev: Value = serde_json::from_str(&input).unwrap_or(json!({}));
    if std::env::var("CLAUDE_PROJECT_DIR").map_or(true, |v| v.is_empty()) {
        if let Some(cwd) = ev["cwd"].as_str() {
            let _ = std::env::set_current_dir(cwd);
        }
    }
    let ctx = Ctx::discover();
    if !ctx.has_state() {
        return 0;
    }
    if !["pre-tool", "post-ask"].contains(&name) && ctx.broken_seal().is_some() {
        return 0; // `lmc next` reports the broken seal to the human; gates record nothing on top of it
    }
    let r = match name {
        "pre-tool" => pre_tool(&ctx, &ev),
        "post-edit" => post_edit(&ctx, &ev),
        "post-ask" => crate::flow::on_answer(&ctx, &ev).map(|m| m.map_or(0, |m| block(&m))),
        "subagent-stop" => subagent_stop(&ctx, &ev),
        "stop" => stop(&ctx, &ev),
        other => {
            eprintln!("lmc: unknown hook {other}");
            return 2;
        }
    };
    match r {
        Ok(code) => code,
        Err(b) => {
            // Fail closed: a gate that cannot read its state blocks (exit 2 feeds stderr back).
            eprintln!("lmc-sdlc gate error: {}", b.reason);
            2
        }
    }
}
