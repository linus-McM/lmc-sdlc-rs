//! End-to-end tests: drive the real `lmc` binary in a throwaway git repo.
//! A human's AskUserQuestion answer arrives the way Claude Code delivers it: a PostToolUse event.

use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const LMC: &str = env!("CARGO_BIN_EXE_lmc");
const SLUG: &str = "add-greeting";

struct Repo {
    _tmp: TempDir,
    root: PathBuf,
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tempdir() -> TempDir {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let p = std::env::temp_dir().join(format!(
        "lmc-e2e-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    TempDir(p.canonicalize().unwrap())
}

fn last_json(out: &str) -> Value {
    for line in out.lines().rev() {
        if let Some(i) = line.find("{\"") {
            if let Ok(v) = serde_json::from_str(line[i..].trim()) {
                return v;
            }
        }
    }
    panic!("no JSON verdict in output:\n{out}");
}

impl Repo {
    fn new() -> Repo {
        let tmp = tempdir();
        let root = tmp.0.clone();
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(&root)
            .status()
            .unwrap();
        fs::write(root.join("spec.md"), "# Add greeting\n\nPrint hello.\n").unwrap();
        Repo { _tmp: tmp, root }
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(LMC);
        c.current_dir(&self.root)
            .env("LMC_ROOT", &self.root)
            .env("HOME", self.root.join(".home"))
            .env_remove("LMC_DIAGRAM")
            .env_remove("CLAUDE_PROJECT_DIR");
        c
    }

    fn lmc(&self, args: &[&str]) -> Value {
        let out = self.cmd().args(args).stdin(Stdio::null()).output().unwrap();
        last_json(&String::from_utf8_lossy(&out.stdout))
    }

    /// `lmc` with the drawio skill switched on (LMC_DIAGRAM=skill).
    fn lmc_skill(&self, args: &[&str]) -> Value {
        let out = self
            .cmd()
            .env("LMC_DIAGRAM", "skill")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        last_json(&String::from_utf8_lossy(&out.stdout))
    }

    /// The human answers the decision in `v` (an `ask` action) in AskUserQuestion.
    fn answer(&self, v: &Value, text: &str) -> Value {
        let q = action(v, "ask")["questions"][0]["question"]
            .as_str()
            .unwrap()
            .to_string();
        self.answer_q(&q, text)
    }

    fn answer_q(&self, q: &str, text: &str) -> Value {
        let mut answers = serde_json::Map::new();
        answers.insert(q.to_string(), json!(text));
        self.hook(
            "post-ask",
            json!({"tool_name": "AskUserQuestion", "tool_input": {"questions": [{"question": q}]},
                   "tool_response": {"questions": [{"question": q}], "answers": answers}}),
        )
    }

    fn hook(&self, event: &str, payload: Value) -> Value {
        let mut child = self
            .cmd()
            .args(["hook", event])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        let s = String::from_utf8_lossy(&out.stdout);
        if s.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(s.trim()).unwrap()
        }
    }

    fn plan(&self, over: Value) {
        let mut plan = json!({
            "title": "Add greeting", "tier": 0,
            "requirements": [{"id": "R1", "text": "greet prints hello"}, {"id": "R2", "text": "greet exits 0"}],
            "tasks": [
                {"id": "T1", "title": "write greet", "req": ["R1"], "files": ["greet.sh"], "check": "test -f greet.sh"},
                {"id": "T2", "title": "check output", "req": ["R2"], "files": ["greet.sh"], "depends_on": ["T1"],
                 "check": "sh greet.sh | grep -q hello"}
            ],
            "checks": ["sh greet.sh"], "questions": []
        });
        for (k, v) in over.as_object().unwrap() {
            plan[k] = v.clone();
        }
        fs::write(
            self.root.join("lmc").join(SLUG).join("plan.json"),
            plan.to_string(),
        )
        .unwrap();
    }

    fn path(&self, p: &str) -> String {
        self.root.join(p).display().to_string()
    }

    fn review(&self, task: &str, verdict: &str, reopen: &[&str]) -> Value {
        let msg = format!(
            "Done.\n{}",
            json!({"task": task, "verdict": verdict, "criteria": [], "reopen": reopen})
        );
        self.hook(
            "subagent-stop",
            json!({"agent_type": "lmc-sdlc:reviewer", "last_assistant_message": msg}),
        )
    }

    /// Drive `next` through the plan phase until it asks the human to approve (diagram by lmc).
    fn to_ready(&self) -> Value {
        for _ in 0..8 {
            let v = self.lmc(&["next"]);
            let kinds = kinds(&v);
            if kinds.contains(&"skill".to_string()) {
                self.lmc(&["diagram"]);
                continue;
            }
            if ["wait_human", "ask", "agent"]
                .iter()
                .any(|k| kinds.contains(&k.to_string()))
            {
                return v;
            }
        }
        panic!("plan phase did not settle");
    }

    fn approved(&self, over: Value) {
        self.lmc(&["init", "spec.md"]);
        self.plan(over);
        let v = self.to_ready();
        assert!(is_decision(&v), "{v}");
        self.answer(&v, "Approve");
        assert_eq!(self.lmc(&["status"])["phase"], "building");
    }

    fn write(&self, p: &str, body: &str) {
        fs::write(self.root.join(p), body).unwrap();
    }
}

fn kinds(v: &Value) -> Vec<String> {
    v["actions"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|x| x["kind"].as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn action<'a>(v: &'a Value, kind: &str) -> &'a Value {
    v["actions"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["kind"] == kind))
        .unwrap_or_else(|| panic!("no {kind} in {v}"))
}

fn is_decision(v: &Value) -> bool {
    v["actions"].as_array().is_some_and(|a| {
        a.iter()
            .any(|x| x["kind"] == "ask" && x["decision"] == true)
    })
}

/// The text of the decision question in `v`.
fn question(v: &Value) -> String {
    action(v, "ask")["questions"][0]["question"]
        .as_str()
        .unwrap()
        .to_string()
}

fn deny_of(v: &Value) -> &str {
    v["hookSpecificOutput"]["permissionDecision"]
        .as_str()
        .unwrap_or("")
}

// ---------------------------------------------------------------- plan phase

#[test]
fn init_copies_spec_writes_shim_and_protects_checkpoint() {
    let r = Repo::new();
    let v = r.lmc(&["init", "spec.md"]);
    assert_eq!(v["ok"], true, "{v}");
    assert!(r.root.join("lmc/add-greeting/spec.md").exists());
    assert!(r.root.join(".checkpoint/lmc").exists());
    let s: Value =
        serde_json::from_str(&fs::read_to_string(r.root.join(".claude/settings.json")).unwrap())
            .unwrap();
    assert!(s["permissions"]["deny"]
        .as_array()
        .unwrap()
        .contains(&json!("Edit(/.checkpoint/**)")));
    assert!(s["permissions"]["deny"]
        .as_array()
        .unwrap()
        .contains(&json!("Edit(~/.lmc/**)")));
    assert!(s.get("sandbox").is_none(), "no sandbox");
}

#[test]
fn init_merges_existing_settings_and_refuses_a_broken_file() {
    let r = Repo::new();
    fs::create_dir_all(r.root.join(".claude")).unwrap();
    r.write(
        ".claude/settings.json",
        r#"{"permissions": {"deny": ["Read(./.env)"]}, "model": "opus"}"#,
    );
    r.lmc(&["init", "spec.md"]);
    let s: Value =
        serde_json::from_str(&fs::read_to_string(r.root.join(".claude/settings.json")).unwrap())
            .unwrap();
    assert_eq!(s["model"], "opus");
    assert_eq!(
        s["permissions"]["deny"],
        json!(["Read(./.env)", "Edit(/.checkpoint/**)", "Edit(~/.lmc/**)"])
    );
    assert!(s.get("sandbox").is_none());

    let r2 = Repo::new();
    fs::create_dir_all(r2.root.join(".claude")).unwrap();
    r2.write(".claude/settings.json", "{not json");
    let v = r2.lmc(&["init", "spec.md"]);
    assert_eq!(v["ok"], false);
    assert_eq!(
        fs::read_to_string(r2.root.join(".claude/settings.json")).unwrap(),
        "{not json"
    );
}

#[test]
fn next_sends_the_planner_when_the_plan_is_missing_or_broken() {
    let r = Repo::new();
    r.lmc(&["init", "spec.md"]);
    let v = r.lmc(&["next"]);
    let a = action(&v, "agent");
    assert_eq!(a["agent"], "lmc-sdlc:planner");
    assert!(a["prompt"].as_str().unwrap().contains("Write plan.json"));
    r.plan(json!({"tasks": [{"id": "T1", "title": "x", "req": ["R9"], "files": ["a"], "check": "make", "depends_on": ["T1"]}]}));
    let v = r.lmc(&["next"]);
    let p = action(&v, "agent")["prompt"].as_str().unwrap().to_string();
    assert!(p.contains("T1: cites unknown requirement R9"), "{p}");
    assert!(p.contains("cycle"), "{p}");
    r.lmc(&["next"]);
    let v = r.lmc(&["next"]);
    assert!(
        kinds(&v).contains(&"wait_human".to_string()),
        "planner cap: {v}"
    );
}

#[test]
fn with_the_skill_switched_on_the_diagram_is_drawn_checked_and_falls_back_to_lmc() {
    let r = Repo::new();
    r.lmc(&["init", "spec.md"]);
    r.plan(json!({}));
    let v = r.lmc_skill(&["next"]);
    let skill = action(&v, "skill");
    assert_eq!(skill["skill"], "drawio");
    assert_eq!(
        action(&v, "run")["command"],
        ".checkpoint/lmc diagram --check"
    );
    r.write("lmc/add-greeting/plan.drawio", r#"<mxfile><diagram><mxGraphModel><root><mxCell id="a" value="T1 x" vertex="1"/></root></mxGraphModel></diagram></mxfile>"#);
    let c = r.lmc(&["diagram", "--check"]);
    assert_eq!(c["ok"], false);
    assert!(c["problems"]
        .as_array()
        .unwrap()
        .contains(&json!("task T2 has no node")));
    let v = r.lmc_skill(&["next"]);
    assert!(action(&v, "skill")["args"]
        .as_str()
        .unwrap()
        .contains("task T2 has no node"));
    let v = r.lmc_skill(&["next"]);
    assert!(
        !kinds(&v).contains(&"skill".to_string()),
        "lmc lays it out after two tries: {v}"
    );
    assert!(kinds(&v).contains(&"open".to_string()));
    let xml = fs::read_to_string(r.root.join("lmc/add-greeting/plan.drawio")).unwrap();
    assert_eq!(r.lmc(&["diagram", "--check"])["ok"], true, "{xml}");
}

#[test]
fn ambiguities_become_questions_with_options_and_the_exact_intro() {
    let r = Repo::new();
    r.lmc(&["init", "spec.md"]);
    r.plan(json!({
        "tasks": [{"id": "T1", "title": "write greet", "req": ["R1"], "files": ["greet.sh"], "check": "TODO"}],
        "irreversible": [{"action": "email the customer", "rule": null}],
        "assumptions": ["bash is available"],
        "questions": [{"id": "Q1", "text": "Which shell?", "options": ["sh", "bash"]}]
    }));
    let v = r.to_ready();
    let ask = action(&v, "ask");
    assert_eq!(ask["intro"], "These are all of the unanswered questions or ambiguous parts of the plan that need to be resolved before progressing.");
    assert_eq!(ask["remaining"], 5);
    let qs = ask["questions"].as_array().unwrap();
    assert_eq!(qs.len(), 4, "at most 4 per AskUserQuestion");
    assert!(qs
        .iter()
        .all(|q| q["options"].as_array().unwrap().len() >= 2));
}

#[test]
fn planner_questions_need_options() {
    let r = Repo::new();
    r.lmc(&["init", "spec.md"]);
    r.plan(json!({"questions": [{"id": "Q1", "text": "Which shell?"}]}));
    let v = r.lmc(&["next"]);
    assert!(action(&v, "agent")["prompt"]
        .as_str()
        .unwrap()
        .contains("give 2 to 4 options"));
}

#[test]
fn answers_resolve_questions_and_structure_needs_a_revision() {
    let r = Repo::new();
    r.lmc(&["init", "spec.md"]);
    let tasks = json!([{"id": "T1", "title": "write greet", "req": ["R1", "R2"], "files": ["greet.sh"], "check": "TBD"}]);
    r.plan(
        json!({"questions": [{"id": "Q1", "text": "Which shell?", "options": ["sh", "bash"]}],
                  "assumptions": ["sh exists"], "tasks": tasks}),
    );
    let v = r.to_ready();
    let ids: Vec<String> = action(&v, "ask")["questions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["header"].as_str().unwrap().to_string())
        .collect();
    for id in &ids {
        let ans = if id == "Q1" { "sh" } else { "confirm" };
        assert_eq!(r.lmc(&["answer", id, ans])["ok"], true);
    }
    let v = r.to_ready();
    let a = action(&v, "agent");
    assert!(
        a["prompt"].as_str().unwrap().contains("Revise plan.json"),
        "{v}"
    );
    assert!(!is_decision(&v));
    r.plan(json!({"questions": [{"id": "Q1", "text": "Which shell?", "options": ["sh", "bash"]}], "assumptions": ["sh exists"],
                  "tasks": [{"id": "T1", "title": "write greet", "req": ["R1", "R2"], "files": ["greet.sh"], "check": "sh greet.sh"}]}));
    let v = r.to_ready();
    assert!(is_decision(&v), "{v}");
}

#[test]
fn approve_is_human_only() {
    let r = Repo::new();
    r.lmc(&["init", "spec.md"]);
    r.plan(json!({}));
    let v = r.to_ready();
    assert!(is_decision(&v), "{v}");
    let q = action(&v, "ask")["questions"][0]["question"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(q.contains("[lmc approve-"), "{q}");

    // Claude cannot pre-fill the answer, or forge the hook event from the shell.
    let mut prefill = serde_json::Map::new();
    prefill.insert(q.clone(), json!("Approve"));
    let h = r.hook(
        "pre-tool",
        json!({"tool_name": "AskUserQuestion",
        "tool_input": {"questions": [{"question": q}], "answers": prefill}}),
    );
    assert_eq!(deny_of(&h), "deny");
    let h = r.hook(
        "pre-tool",
        json!({"tool_name": "AskUserQuestion", "tool_input": {"questions": [{"question": q}]}}),
    );
    assert_eq!(h, json!({}));
    for cmd in [
        "echo '{}' | .checkpoint/lmc hook post-ask",
        r#""/p/scripts/lmc" hook post-ask < x.json"#,
        "cat ~/.lmc/seals/abc",
    ] {
        let h = r.hook(
            "pre-tool",
            json!({"tool_name": "Bash", "tool_input": {"command": cmd}}),
        );
        assert_eq!(deny_of(&h), "deny", "{cmd}");
    }
    for cmd in [
        ".checkpoint/lmc change 'add a hook'",
        ".checkpoint/lmc replan",
        ".checkpoint/lmc resume",
    ] {
        let h = r.hook(
            "pre-tool",
            json!({"tool_name": "Bash", "tool_input": {"command": cmd}}),
        );
        assert_eq!(h, json!({}), "{cmd}");
    }

    // An answer to a question lmc did not ask changes nothing.
    r.answer_q("Approve the plan? [lmc approve-999]", "Approve");
    assert_eq!(r.lmc(&["status"])["phase"], "ready");

    // Dismissed: the same question is asked again. "Not yet" waits; typed text is a change.
    let v = r.lmc(&["next"]);
    assert!(is_decision(&v), "{v}");
    assert_eq!(question(&v), q);
    r.answer(&v, "Not yet");
    assert!(kinds(&r.lmc(&["next"])).contains(&"wait_human".to_string()));
    let v = r.lmc(&["resume"]);
    r.answer(&v, "greet in French too");
    let v = r.lmc(&["next"]);
    assert!(
        action(&v, "agent")["prompt"]
            .as_str()
            .unwrap()
            .contains("greet in French too"),
        "{v}"
    );
    let v = r.to_ready();
    r.answer(&v, "Approve");
    assert_eq!(r.lmc(&["status"])["phase"], "building");
}

#[test]
fn no_code_edits_before_approval() {
    let r = Repo::new();
    r.lmc(&["init", "spec.md"]);
    let h = r.hook(
        "pre-tool",
        json!({"tool_name": "Write", "tool_input": {"file_path": r.path("greet.sh")}}),
    );
    assert_eq!(deny_of(&h), "deny");
    let h = r.hook("pre-tool", json!({"tool_name": "Write", "tool_input": {"file_path": r.path("lmc/add-greeting/plan.json")}}));
    assert_eq!(h, json!({}));
}

#[test]
fn checkpoint_is_write_protected_against_shell_and_interpreters() {
    let r = Repo::new();
    r.approved(json!({}));
    for cmd in [
        "echo x >> .checkpoint/log.jsonl",
        "rm -f .checkpoint/state.json",
        "sed -i '' s/a/b/ .checkpoint/state.json",
        r#"python3 -c "open('.checkpoint/log.jsonl','a').write('x')""#,
        "cd .checkpoint && touch x",
        ".checkpoint/lmc next > .checkpoint/log.jsonl",
        "cp /tmp/x .checkpoint/lmc",
    ] {
        let h = r.hook(
            "pre-tool",
            json!({"tool_name": "Bash", "tool_input": {"command": cmd}}),
        );
        assert_eq!(deny_of(&h), "deny", "{cmd}");
    }
    for cmd in [
        ".checkpoint/lmc next",
        ".checkpoint/lmc task check T1",
        "cat .checkpoint/log.jsonl",
        "tail -5 .checkpoint/log.jsonl | jq .",
    ] {
        let h = r.hook(
            "pre-tool",
            json!({"tool_name": "Bash", "tool_input": {"command": cmd}}),
        );
        assert_eq!(h, json!({}), "{cmd}");
    }
    for tool in ["Edit", "Write"] {
        let h = r.hook("pre-tool", json!({"tool_name": tool, "tool_input": {"file_path": r.path(".checkpoint/state.json")}}));
        assert_eq!(deny_of(&h), "deny");
    }
    let h = r.hook("pre-tool", json!({"tool_name": "Edit", "tool_input": {"file_path": r.path("lmc/add-greeting/plan.json")}}));
    assert_eq!(deny_of(&h), "deny", "plan is pinned after approval");
}

// ---------------------------------------------------------------- build phase

#[test]
fn next_starts_ready_tasks_in_dependency_order_with_a_worker() {
    let r = Repo::new();
    r.approved(json!({}));
    assert!(r.root.join(".claude/jobs/add-greeting.yaml").exists());
    let v = r.lmc(&["next"]);
    let a = action(&v, "agent");
    assert_eq!(a["agent"], "lmc-sdlc:worker");
    assert!(a["prompt"]
        .as_str()
        .unwrap()
        .contains(".checkpoint/lmc task check T1"));
    assert_eq!(
        v["actions"].as_array().unwrap().len(),
        1,
        "T2 waits for T1 and shares its file"
    );
}

#[test]
fn stop_blocks_while_the_build_has_work() {
    let r = Repo::new();
    r.approved(json!({}));
    let h = r.hook("stop", json!({}));
    assert_eq!(h["decision"], "block");
    assert!(h["reason"].as_str().unwrap().contains("0/2"));
}

#[test]
fn worker_cannot_stop_without_a_passing_check() {
    let r = Repo::new();
    r.approved(json!({}));
    r.lmc(&["next"]);
    let w = |m: &str| {
        r.hook(
            "subagent-stop",
            json!({"agent_type": "lmc-sdlc:worker", "last_assistant_message": m}),
        )
    };
    assert_eq!(w("done")["decision"], "block");
    assert_eq!(w("done\nTASK: T1")["decision"], "block");
    assert_eq!(r.lmc(&["task", "check", "T1"])["ok"], false);
    r.write("greet.sh", "echo hello\n");
    assert_eq!(r.lmc(&["task", "check", "T1"])["ok"], true);
    assert_eq!(w("done\nTASK: T1"), json!({}));
}

#[test]
fn post_edit_flags_an_unplanned_file() {
    let r = Repo::new();
    r.approved(json!({}));
    let h = r.hook(
        "post-edit",
        json!({"tool_name": "Write", "tool_input": {"file_path": r.path("other.py")}}),
    );
    assert_eq!(h["decision"], "block");
}

#[test]
fn review_follows_a_passing_check_and_three_failures_escalate() {
    let r = Repo::new();
    r.approved(json!({}));
    r.write("greet.sh", "echo hello\n");
    r.lmc(&["next"]);
    for i in 0..3 {
        r.lmc(&["task", "check", "T1"]);
        let v = r.lmc(&["next"]);
        let a = action(&v, "agent");
        assert_eq!(a["agent"], "lmc-sdlc:reviewer", "round {i}: {v}");
        assert!(r.root.join("lmc/add-greeting/review/T1.patch").exists());
        r.review("T1", "FAIL", &[]);
        let v = r.lmc(&["next"]);
        if i < 2 {
            assert_eq!(
                action(&v, "agent")["agent"],
                "lmc-sdlc:worker",
                "retry: {v}"
            );
        } else {
            assert!(
                action(&v, "ask")["intro"]
                    .as_str()
                    .unwrap()
                    .contains("T1 escalated after 3"),
                "{v}"
            );
            assert_eq!(
                r.hook("stop", json!({})),
                json!({}),
                "waiting on the human releases Stop"
            );
            r.answer(&v, "Retry");
        }
    }
    assert_eq!(r.lmc(&["status"])["tasks"]["T1"]["status"], "pending");
    assert_eq!(
        action(&r.lmc(&["next"]), "agent")["agent"],
        "lmc-sdlc:worker"
    );
}

#[test]
fn full_loop_to_done() {
    let r = Repo::new();
    r.approved(json!({}));
    r.write("greet.sh", "echo hello\n");
    for t in ["T1", "T2"] {
        let v = r.lmc(&["next"]);
        assert_eq!(action(&v, "agent")["agent"], "lmc-sdlc:worker", "{v}");
        assert_eq!(r.lmc(&["task", "check", t])["ok"], true);
        assert_eq!(
            action(&r.lmc(&["next"]), "agent")["agent"],
            "lmc-sdlc:reviewer"
        );
        r.review(t, "PASS", &[]);
    }
    let v = r.lmc(&["next"]);
    assert_eq!(
        action(&v, "run")["command"],
        ".checkpoint/lmc verify",
        "{v}"
    );
    assert_eq!(r.lmc(&["verify"])["ok"], true);
    let v = r.lmc(&["next"]);
    assert!(action(&v, "agent")["prompt"]
        .as_str()
        .unwrap()
        .contains("\"FINAL\""));
    r.review("FINAL", "PASS", &[]);
    let v = r.lmc(&["next"]);
    assert_eq!(
        action(&v, "done")["report"]["tasks"]
            .as_array()
            .unwrap()
            .len(),
        2,
        "{v}"
    );
    assert_eq!(r.hook("stop", json!({})), json!({}));
    let led = fs::read_to_string(r.root.join(".checkpoint/log.jsonl")).unwrap();
    for gate in [
        "\"approve\"",
        "\"task-check\"",
        "\"review\"",
        "\"verify\"",
        "\"final\"",
    ] {
        assert!(led.contains(gate), "{gate}");
    }
}

#[test]
fn final_review_failure_reopens_named_tasks() {
    let r = Repo::new();
    r.approved(json!({"tasks": [{"id": "T1", "title": "write", "req": ["R1", "R2"], "files": ["greet.sh"], "check": "test -f greet.sh"}]}));
    r.write("greet.sh", "echo hello\n");
    r.lmc(&["next"]);
    r.lmc(&["task", "check", "T1"]);
    r.lmc(&["next"]);
    r.review("T1", "PASS", &[]);
    r.lmc(&["next"]);
    r.lmc(&["verify"]);
    r.lmc(&["next"]);
    r.review("FINAL", "FAIL", &["T1"]);
    let v = r.lmc(&["next"]);
    assert_eq!(action(&v, "agent")["agent"], "lmc-sdlc:worker", "{v}");
    assert_eq!(r.lmc(&["status"])["phase"], "building");
}

#[test]
fn tamper_after_approval_waits_on_the_human() {
    let r = Repo::new();
    r.approved(json!({}));
    let p = r.root.join("lmc/add-greeting/plan.json");
    fs::write(
        &p,
        fs::read_to_string(&p)
            .unwrap()
            .replace("write greet", "write greeting"),
    )
    .unwrap();
    let v = r.lmc(&["next"]);
    assert!(action(&v, "ask")["intro"]
        .as_str()
        .unwrap()
        .contains("changed after approval"));
    assert_eq!(r.hook("stop", json!({})), json!({}));
}

#[test]
fn tier_two_needs_two_distinct_signoffs() {
    let r = Repo::new();
    r.approved(json!({"tier": 2, "tasks": [{"id": "T1", "title": "write", "req": ["R1", "R2"], "files": ["greet.sh"], "check": "test -f greet.sh"}]}));
    r.write("greet.sh", "echo hello\n");
    r.lmc(&["next"]);
    r.lmc(&["task", "check", "T1"]);
    r.lmc(&["next"]);
    r.review("T1", "PASS", &[]);
    r.lmc(&["next"]);
    r.lmc(&["verify"]);
    r.lmc(&["next"]);
    r.review("FINAL", "PASS", &[]);
    let v = r.lmc(&["next"]);
    assert!(
        action(&v, "ask")["intro"]
            .as_str()
            .unwrap()
            .contains("2 more"),
        "{v}"
    );
    r.answer(&v, "alice");
    let v = r.lmc(&["next"]);
    assert!(
        action(&v, "ask")["intro"]
            .as_str()
            .unwrap()
            .contains("1 more"),
        "{v}"
    );
    r.answer(&v, "alice");
    let v = r.lmc(&["next"]);
    assert!(
        action(&v, "ask")["intro"]
            .as_str()
            .unwrap()
            .contains("1 more"),
        "distinct people: {v}"
    );
    r.answer(&v, "bob");
    assert_eq!(r.lmc(&["status"])["phase"], "done");
}

#[test]
fn a_ledger_edited_outside_lmc_stops_until_the_human_accepts_it() {
    let r = Repo::new();
    r.approved(json!({}));
    let log = r.root.join(".checkpoint/log.jsonl");
    let mut body = fs::read_to_string(&log).unwrap();
    body.push_str("{\"gate\":\"task-check\",\"task\":\"T1\",\"result\":\"pass\",\"seq\":99}\n");
    fs::write(&log, body).unwrap();
    assert_eq!(r.lmc(&["task", "check", "T1"])["ok"], false);
    let v = r.lmc(&["next"]);
    assert_eq!(
        action(&v, "ask")["questions"][0]["header"],
        "Tampering",
        "{v}"
    );
    r.answer(&v, "Accept it");
    assert_eq!(
        action(&r.lmc(&["next"]), "agent")["agent"],
        "lmc-sdlc:worker"
    );
}

#[test]
fn hooks_are_silent_without_a_feature() {
    let r = Repo::new();
    let h = r.hook(
        "pre-tool",
        json!({"tool_name": "Write", "tool_input": {"file_path": r.path("x")}}),
    );
    assert_eq!(h, json!({}));
    assert!(Path::new(LMC).exists());
}

// ------------------------------------------------- where Claude Code puts the human's answer

fn ledger(r: &Repo) -> Vec<Value> {
    fs::read_to_string(r.root.join(".checkpoint/log.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn ready_question(r: &Repo) -> String {
    r.lmc(&["init", "spec.md"]);
    r.plan(json!({}));
    let v = r.to_ready();
    assert!(is_decision(&v), "{v}");
    action(&v, "ask")["questions"][0]["question"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn approval_answered_in_tool_input_is_recorded() {
    let r = Repo::new();
    let q = ready_question(&r);
    let mut answers = serde_json::Map::new();
    answers.insert(q.clone(), json!("Approve"));
    r.hook(
        "post-ask",
        json!({"tool_name": "AskUserQuestion",
               "tool_input": {"questions": [{"question": q}], "answers": answers},
               "tool_response": {"questions": [{"question": q}]}}),
    );
    assert_eq!(r.lmc(&["status"])["phase"], "building");
    assert!(ledger(&r)
        .iter()
        .any(|l| l["gate"] == "human" && l["detail"] == "Approve"));
}

#[test]
fn approval_answered_in_the_tool_result_text_is_recorded() {
    let r = Repo::new();
    let q = ready_question(&r);
    let text = format!(
        "Your questions have been answered: \"{q}\"=\"Approve\". You can now continue with these answers in mind."
    );
    r.hook(
        "post-ask",
        json!({"tool_name": "AskUserQuestion",
               "tool_input": {"questions": [{"question": q}]},
               "tool_response": [{"type": "text", "text": text}]}),
    );
    assert_eq!(r.lmc(&["status"])["phase"], "building");
}

#[test]
fn an_event_without_the_answer_is_logged_and_still_waits() {
    let r = Repo::new();
    let q = ready_question(&r);
    r.hook(
        "post-ask",
        json!({"tool_name": "AskUserQuestion",
               "tool_input": {"questions": [{"question": q}]},
               "tool_response": {"questions": [{"question": q}]}}),
    );
    assert_eq!(r.lmc(&["status"])["phase"], "ready");
    let row = ledger(&r)
        .into_iter()
        .find(|l| l["gate"] == "human-unread")
        .expect("a human-unread row");
    assert_eq!(row["result"], "fail");
    assert_eq!(row["keys"]["tool_response"], json!(["questions"]));
}

// ------------------------------------------------- /lmc-sdlc:plan and /lmc-sdlc:run stages

#[test]
fn plan_stage_hands_off_at_approval_and_build_stage_resumes() {
    let r = Repo::new();
    r.lmc(&["init", "spec.md"]);
    r.plan(json!({}));

    // Before approval the build stage refuses and points to /lmc-sdlc:plan.
    let v = r.lmc(&["next", "--stage", "build"]);
    assert_eq!(v["ok"], false, "{v}");
    assert!(v["reason"].as_str().unwrap().contains("/lmc-sdlc:plan"));

    // The plan stage drives to the approval question; `after` keeps the stage.
    let mut v = json!({});
    for _ in 0..8 {
        v = r.lmc(&["next", "--stage", "plan"]);
        if kinds(&v).contains(&"skill".to_string()) {
            assert!(v["after"].as_str().unwrap().contains("--stage plan"), "{v}");
            r.lmc(&["diagram"]);
            continue;
        }
        if is_decision(&v) {
            break;
        }
    }
    assert!(is_decision(&v), "{v}");
    assert!(v["after"].as_str().unwrap().contains("--stage plan"), "{v}");
    r.answer(&v, "Approve");

    // After approval the plan stage hands off, builds nothing, and lets the session end.
    let v = r.lmc(&["next", "--stage", "plan"]);
    assert_eq!(kinds(&v), vec!["handoff"], "{v}");
    assert_eq!(action(&v, "handoff")["command"], "/lmc-sdlc:run");
    assert!(v.get("after").is_none());
    assert_eq!(r.hook("stop", json!({})), json!({}));

    // The build stage starts the first task; a bare `next` keeps the build stage.
    let v = r.lmc(&["next", "--stage", "build"]);
    assert_eq!(action(&v, "agent")["agent"], "lmc-sdlc:worker");
    assert!(
        v["after"].as_str().unwrap().contains("--stage build"),
        "{v}"
    );
    assert_eq!(r.hook("stop", json!({}))["decision"], "block");
}

#[test]
fn next_rejects_an_unknown_stage() {
    let r = Repo::new();
    r.lmc(&["init", "spec.md"]);
    let v = r.lmc(&["next", "--stage", "ship"]);
    assert_eq!(v["ok"], false);
}

// ------------------------------------------------- validation loop, iteration 1

/// I1-01: a question lmc is not waiting on never reaches the human, and an answer to one is
/// logged and reported, not dropped.
#[test]
fn a_stale_question_is_denied_and_a_stale_answer_is_logged() {
    let r = Repo::new();
    let old = ready_question(&r);
    let new = question(&r.lmc(&["resume"])); // the human said "continue": a new question
    assert_ne!(old, new);

    let ask = |q: &str| {
        r.hook(
            "pre-tool",
            json!({"tool_name": "AskUserQuestion", "tool_input": {"questions": [{"question": q}]}}),
        )
    };
    let h = ask(&old);
    assert_eq!(deny_of(&h), "deny", "{h}");
    let why = h["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap();
    assert!(
        why.contains("stale") && why.contains(".checkpoint/lmc next"),
        "{why}"
    );
    assert_eq!(ask(&new), json!({}), "the open question reaches the human");

    // The answer still arrives (the pop-up was already open): it is logged and Claude is told.
    let h = r.answer_q(&old, "Approve");
    assert_eq!(h["decision"], "block", "{h}");
    assert!(h["reason"].as_str().unwrap().contains("not used"), "{h}");
    assert_eq!(r.lmc(&["status"])["phase"], "ready");
    let led = ledger(&r);
    let row = led
        .iter()
        .find(|l| l["gate"] == "human-stale")
        .expect("a human-stale row");
    assert_eq!(row["result"], "fail");
    assert_eq!(row["detail"], "Approve");
    assert!(old.contains(&format!("[lmc {}]", row["decision"].as_str().unwrap())));
    assert!(
        !led.iter().any(|l| l["gate"] == "human"),
        "no decision recorded"
    );

    r.answer_q(&new, "Approve");
    assert_eq!(r.lmc(&["status"])["phase"], "building");
}

/// I1-02: `lmc next` while a decision is open returns the same question; only "Not yet" pauses.
#[test]
fn next_is_idempotent_while_a_decision_is_open() {
    let r = Repo::new();
    let q = ready_question(&r);
    for _ in 0..2 {
        let v = r.lmc(&["next"]);
        assert!(is_decision(&v), "{v}");
        assert_eq!(question(&v), q, "same question, same id");
    }
    assert_eq!(r.hook("stop", json!({})), json!({}), "waiting on the human");

    // `resume` and `next` in one message, as the coordinator sent them in the live run.
    r.answer_q(&q, "Not yet");
    assert!(kinds(&r.lmc(&["next"])).contains(&"wait_human".to_string()));
    let v = r.lmc(&["resume"]);
    assert!(is_decision(&v), "{v}");
    let again = r.lmc(&["next"]);
    assert_eq!(question(&again), question(&v), "{again}");
    r.answer(&again, "Approve");
    assert_eq!(r.lmc(&["status"])["phase"], "building");

    // A confirmation the human asked for survives `lmc next` too, and nothing is built meanwhile.
    let c = r.lmc(&["replan"]);
    let v = r.lmc(&["next"]);
    assert_eq!(kinds(&v), vec!["ask"], "{v}");
    assert_eq!(question(&v), question(&c));
    r.answer(&v, "Replan");
    assert_eq!(r.lmc(&["status"])["phase"], "planning");
    let asked = ledger(&r).iter().filter(|l| l["gate"] == "human").count();
    assert_eq!(asked, 3, "Not yet, Approve, Replan: one row per answer");
}

/// I1-03: /lmc-sdlc:run before approval refuses and leaves the state as it was.
#[test]
fn a_refused_build_stage_changes_nothing() {
    let r = Repo::new();
    r.lmc(&["init", "spec.md"]);
    r.plan(json!({}));
    let v = r.lmc(&["next", "--stage", "plan"]);
    assert!(is_decision(&v), "{v}");
    let state = r.root.join(".checkpoint/state.json");
    let before = fs::read_to_string(&state).unwrap();

    let refused = r.lmc(&["next", "--stage", "build"]);
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused["reason"]
        .as_str()
        .unwrap()
        .contains("/lmc-sdlc:plan"));
    assert_eq!(
        fs::read_to_string(&state).unwrap(),
        before,
        "state unchanged"
    );

    let again = r.lmc(&["next", "--stage", "plan"]);
    assert!(is_decision(&again), "the approval is asked again: {again}");
    assert_eq!(question(&again), question(&v));
    r.answer(&again, "Approve");
    assert_eq!(r.lmc(&["status"])["phase"], "building");
}

/// I1-04, I1-05: the question itself shows what is approved, and "Approve" says what follows.
#[test]
fn the_approval_question_carries_the_plan() {
    let r = Repo::new();
    r.lmc(&["init", "spec.md"]);
    r.plan(json!({"irreversible": [{"action": "email the customer", "rule": "ask"}]}));
    let v = r.lmc(&["next", "--stage", "plan"]);
    let q = question(&v);
    for part in [
        "Add greeting",
        "tier 0",
        "2 requirements, 2 tasks",
        "T1 write greet: greet.sh; check `test -f greet.sh`",
        "T2 check output",
        "Irreversible: email the customer → ask",
        "lmc/add-greeting/plan.md",
    ] {
        assert!(q.contains(part), "{part} missing in: {q}");
    }
    assert!(!q.contains('\n'), "one line: {q}");
    let approve = &action(&v, "ask")["questions"][0]["options"][0];
    assert_eq!(approve["label"], "Approve");
    let d = approve["description"].as_str().unwrap();
    assert!(d.contains("/lmc-sdlc:run"), "{d}");
    assert!(!d.contains("Start the build"), "{d}");
}

/// I1-06: the spec is part of every review, and a PASS that carries a real finding is a FAIL.
#[test]
fn a_pass_with_a_real_finding_is_recorded_as_a_fail() {
    let r = Repo::new();
    r.approved(json!({}));
    r.write("greet.sh", "echo hello\n");
    r.lmc(&["next"]);
    r.lmc(&["task", "check", "T1"]);
    let v = r.lmc(&["next"]);
    let p = action(&v, "agent")["prompt"].as_str().unwrap().to_string();
    assert!(p.contains("Spec: lmc/add-greeting/spec.md"), "{p}");

    let review = |findings: Value| {
        let msg = json!({"task": "T1", "verdict": "PASS",
            "criteria": [{"req": "R1", "result": "PASS", "evidence": "greet.sh:1"}],
            "findings": findings, "reopen": []});
        r.hook(
            "subagent-stop",
            json!({"agent_type": "lmc-sdlc:reviewer", "last_assistant_message": msg.to_string()}),
        )
    };
    review(
        json!([{"severity": "minor", "problem": "mktemp is not a POSIX tool; the spec allows only POSIX tools"}]),
    );
    let led = ledger(&r);
    let row = led.iter().rev().find(|l| l["gate"] == "review").unwrap();
    assert_eq!(row["result"], "fail", "{row}");
    assert!(row["detail"].as_str().unwrap().contains("recorded as FAIL"));
    let v = r.lmc(&["next"]);
    assert_eq!(
        action(&v, "agent")["agent"],
        "lmc-sdlc:worker",
        "returned: {v}"
    );
    assert_eq!(r.lmc(&["status"])["tasks"]["T1"]["returns"], 1);

    // A nit does not fail a review.
    r.lmc(&["task", "check", "T1"]);
    r.lmc(&["next"]);
    review(json!([{"severity": "nit", "problem": "a comment has a typo"}]));
    r.lmc(&["next"]);
    assert_eq!(r.lmc(&["status"])["tasks"]["T1"]["status"], "passed");
}

/// I1-09: the FINAL patch names files; a directory is never reported as absent.
#[test]
fn the_final_patch_lists_files_not_directories() {
    let r = Repo::new();
    r.approved(json!({"tasks": [{"id": "T1", "title": "write", "req": ["R1", "R2"], "files": ["greet.sh"], "check": "test -f greet.sh"}]}));
    r.write("greet.sh", "echo hello\n");
    fs::create_dir_all(r.root.join("extra")).unwrap();
    r.write("extra/notes.txt", "a note\n");
    r.lmc(&["next"]);
    r.lmc(&["task", "check", "T1"]);
    r.lmc(&["next"]);
    r.review("T1", "PASS", &[]);
    r.lmc(&["next"]);
    r.lmc(&["verify"]);
    r.lmc(&["next"]);
    let patch = fs::read_to_string(r.root.join("lmc/add-greeting/review/FINAL.patch")).unwrap();
    assert!(!patch.contains(": absent"), "{patch}");
    assert!(patch.contains("--- new file extra/notes.txt"), "{patch}");
    assert!(patch.contains("--- new file greet.sh"), "{patch}");
}

/// I1-10: lmc draws the diagram itself unless the human switches the drawio skill on.
#[test]
fn lmc_draws_the_diagram_by_default() {
    let r = Repo::new();
    r.lmc(&["init", "spec.md"]);
    r.plan(json!({}));
    let v = r.lmc(&["next"]);
    assert_eq!(kinds(&v), vec!["open", "ask"], "no skill, no check: {v}");
    let xml = fs::read_to_string(r.root.join("lmc/add-greeting/plan.drawio")).unwrap();
    assert!(xml.starts_with(r#"<mxfile host="lmc">"#), "{xml}");
    assert!(ledger(&r).iter().any(|l| l["gate"] == "diagram"));
}

/// I1-10: a drawing made by the skill is kept during the build; only its task nodes change colour.
#[test]
fn a_skill_drawing_is_recoloured_in_place() {
    let r = Repo::new();
    r.lmc(&["init", "spec.md"]);
    r.plan(json!({}));
    assert!(kinds(&r.lmc_skill(&["next"])).contains(&"skill".to_string()));
    r.write(
        "lmc/add-greeting/plan.drawio",
        concat!(
            r#"<mxfile host="app.diagrams.net"><diagram><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>"#,
            r#"<mxCell id="a" value="T1 write greet" style="rounded=1;fillColor=#ffffff;" vertex="1" parent="1"/>"#,
            r#"<mxCell id="b" value="T2 check output" vertex="1" parent="1"/>"#,
            r#"<mxCell id="n" value="a note drawn by hand" style="shape=note;fillColor=#fff2cc;" vertex="1" parent="1"/>"#,
            r#"<mxCell id="e" edge="1" source="a" target="b" parent="1"/>"#,
            r#"</root></mxGraphModel></diagram></mxfile>"#
        ),
    );
    assert_eq!(r.lmc(&["diagram", "--check"])["ok"], true);
    let v = r.lmc_skill(&["next"]);
    assert!(is_decision(&v), "{v}");
    r.answer(&v, "Approve");
    assert_eq!(
        action(&r.lmc(&["next"]), "agent")["agent"],
        "lmc-sdlc:worker"
    );

    let xml = fs::read_to_string(r.root.join("lmc/add-greeting/plan.drawio")).unwrap();
    assert!(
        xml.starts_with(r#"<mxfile host="app.diagrams.net">"#),
        "kept: {xml}"
    );
    assert!(
        xml.contains(r#"value="a note drawn by hand" style="shape=note;fillColor=#fff2cc;""#),
        "{xml}"
    );
    assert!(
        xml.contains(
            r##"value="T1 write greet" style="rounded=1;fillColor=#dae8fc;strokeColor=#6c8ebf;""##
        ),
        "T1 in progress: {xml}"
    );
    assert!(
        xml.contains(r##"<mxCell style="fillColor=#f5f5f5;strokeColor=#666666;" id="b""##),
        "T2 pending: {xml}"
    );
}

/// I1-11: agent prompts point at the task; they do not carry it through the coordinator.
#[test]
fn agent_prompts_point_at_the_task() {
    let r = Repo::new();
    r.approved(json!({}));
    let v = r.lmc(&["next"]);
    let p = action(&v, "agent")["prompt"].as_str().unwrap().to_string();
    assert!(p.contains(".checkpoint/lmc task show T1"), "{p}");
    assert!(
        !p.contains("greet prints hello"),
        "no requirement text: {p}"
    );
    assert!(p.len() < 700, "{} chars: {p}", p.len());
    let shown = r.lmc(&["task", "show", "T1"]);
    assert_eq!(shown["requirements"][0]["text"], "greet prints hello");
    assert_eq!(shown["task"]["check"], "test -f greet.sh");

    r.write("greet.sh", "echo hello\n");
    r.lmc(&["task", "check", "T1"]);
    let v = r.lmc(&["next"]);
    let a = action(&v, "agent");
    assert_eq!(a["agent"], "lmc-sdlc:reviewer");
    let p = a["prompt"].as_str().unwrap().to_string();
    assert!(p.contains("Task: lmc/add-greeting/review/T1.json"), "{p}");
    assert!(p.contains("and nothing else"), "{p}");
    assert!(
        !p.contains("greet prints hello"),
        "no requirement text: {p}"
    );
    assert!(p.len() < 500, "{} chars: {p}", p.len());
    let task = fs::read_to_string(r.root.join("lmc/add-greeting/review/T1.json")).unwrap();
    assert!(task.contains("greet prints hello"), "{task}");
}

/// I1-12: the slug is the spec's file name, or its heading cut at a word.
#[test]
fn the_slug_is_short_and_never_cut_mid_word() {
    let heading = "# Spec: `slugify.sh` — turn a page title into a wiki slug\n\nBody.\n";
    let r = Repo::new();
    fs::create_dir_all(r.root.join("docs")).unwrap();
    r.write("docs/slugify-spec.md", heading);
    assert_eq!(
        r.lmc(&["init", "docs/slugify-spec.md"])["slug"],
        "slugify-spec"
    );

    let r = Repo::new();
    r.write("spec.md", heading);
    let v = r.lmc(&["init", "spec.md"]);
    let slug = v["slug"].as_str().unwrap();
    assert!(slug.len() <= 24, "{slug}");
    let full = "spec-slugify-sh-turn-a-page-title-into-a-wiki-slug";
    assert!(
        full.strip_prefix(slug)
            .is_some_and(|rest| rest.starts_with('-')),
        "whole words only: {slug}"
    );
    assert!(r.root.join("lmc").join(slug).join("spec.md").exists());
}

/// I1-14: the status has a line a human can read.
#[test]
fn status_has_a_readable_message() {
    let r = Repo::new();
    let m = r.lmc(&["status"])["message"].as_str().unwrap().to_string();
    assert!(m.contains("No feature is active"), "{m}");
    r.approved(json!({}));
    r.lmc(&["next"]);
    let m = r.lmc(&["status"])["message"].as_str().unwrap().to_string();
    assert_eq!(
        m,
        "Add greeting (add-greeting): phase building. 0 of 2 tasks passed (T1 in progress). Continue with /lmc-sdlc:run."
    );
}

/// I1-15: plurals, counts that match, a handoff that fits, and the stage in every `after`.
#[test]
fn messages_use_plurals_matching_counts_and_the_stage() {
    let r = Repo::new();
    let v = r.lmc(&["init", "spec.md"]);
    assert!(
        v["after"].as_str().unwrap().contains("next --stage plan"),
        "{v}"
    );
    r.plan(json!({
        "requirements": [{"id": "R1", "text": "greet prints hello"}],
        "tasks": [{"id": "T1", "title": "write greet", "req": ["R1"], "files": ["greet.sh"], "check": "test -f greet.sh"}]
    }));
    let v = r.lmc(&["next", "--stage", "plan"]);
    let intro = action(&v, "ask")["intro"].as_str().unwrap().to_string();
    assert!(
        intro.contains("1 requirement, 1 task, 0 answered questions"),
        "{intro}"
    );
    r.answer(&v, "Approve");
    let v = r.lmc(&["next", "--stage", "plan"]);
    let m = action(&v, "handoff")["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        m.contains("build it until done") && !m.contains("resumes"),
        "{m}"
    );

    r.write("greet.sh", "echo hello\n");
    r.lmc(&["next", "--stage", "build"]);
    r.lmc(&["task", "check", "T1"]);
    r.lmc(&["next"]);
    r.review("T1", "PASS", &[]);
    r.lmc(&["next"]);
    let v = r.lmc(&["verify"]);
    assert!(
        v["after"].as_str().unwrap().contains("next --stage build"),
        "{v}"
    );
    let led = ledger(&r);
    let row = led.iter().find(|l| l["gate"] == "verify").unwrap();
    assert_eq!(row["detail"], "1 task check and 1 final check");
    let h = r.hook("stop", json!({}));
    assert!(
        h["reason"].as_str().unwrap().contains("next --stage build"),
        "{h}"
    );
}

/// I1-17: the plugin manifest and the CLI carry one version.
#[test]
fn plugin_and_cli_versions_match() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.claude-plugin/plugin.json");
    let v: Value = serde_json::from_str(&fs::read_to_string(manifest).unwrap()).unwrap();
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
}
