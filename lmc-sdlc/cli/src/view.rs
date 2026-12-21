//! `lmc view`: what the live page shows, and the server that shows it (the crate `view/`). It reads
//! the state of every worktree and changes none of it. The hooks keep a record of each agent here, so
//! that the page can say when one was last heard of.

use crate::ctx::{
    clip_words, epoch, fail, io, last, modified, own_home, run_shell, secs, sha_str, tail, Ctx,
    Res, State,
};
use crate::signals::span;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Under `.checkpoint/`: one file for each agent. The seal does not cover them.
const AGENTS: &str = "agents";
/// Under $HOME: where the server of each repository answers.
const SERVERS: &str = ".lmc/view";
/// The first build fetches and compiles the web framework. Claude Code ends a command after 600.
const BUILD_SECS: u64 = 580;
/// An agent that a hook sent back writes on in its transcript. One that ended does not, after this.
const LAST_WORDS: i64 = 5;
const DAY: i64 = 86_400;

pub fn cmd_view(ctx: &Ctx, args: &[String]) -> Res<Value> {
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => open(ctx),
        ["--json"] => Ok(snapshot(ctx)),
        ["serve"] => serve(ctx),
        _ => fail("usage: lmc view [serve | --json]"),
    }
}

// ------------------------------------------------------------------ the server

/// The project's folder in the main checkout, which is there as long as the repository is. A project
/// that only another worktree has is in the first one that has it.
fn home(ctx: &Ctx) -> PathBuf {
    crate::worktree::checkouts(ctx, &ctx.root)
        .into_iter()
        .map(|(dir, _)| dir)
        .find(|dir| dir.is_dir())
        .unwrap_or_else(|| ctx.root.clone())
}

/// Where the server of the project at `home` writes its address: one server shows every worktree.
fn record(home: &Path) -> PathBuf {
    own_home(SERVERS).join(format!("{}.json", id(home)))
}

/// A short name for a folder, for an address or a file name.
fn id(dir: &Path) -> String {
    sha_str(&dir.display().to_string())[..16].to_string()
}

/// The address in `record`, when a server of this version answers there. The address holds a secret,
/// so no other program that took over the port answers it with 200.
fn running(record: &Path) -> Option<String> {
    let v: Value = serde_json::from_str(&fs::read_to_string(record).ok()?).ok()?;
    let url = v["url"]
        .as_str()
        .filter(|_| v["version"] == crate::VERSION)?;
    let (host, path) = url.strip_prefix("http://")?.split_once('/')?;
    let wait = Duration::from_secs(2);
    let mut stream = TcpStream::connect_timeout(&host.parse().ok()?, wait).ok()?;
    stream.set_read_timeout(Some(wait)).ok()?;
    let ask = format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(ask.as_bytes()).ok()?;
    let mut status = [0; 12];
    stream.read_exact(&mut status).ok()?;
    (&status == b"HTTP/1.1 200").then(|| url.to_string())
}

/// The program of the server, built when it is missing or older than its sources. `LMC_VIEW` names
/// another one.
fn viewer() -> Res<PathBuf> {
    if let Some(bin) = std::env::var_os("LMC_VIEW") {
        return Ok(bin.into());
    }
    let exe = io("locate lmc", std::env::current_exe())?;
    let Some(plugin) = exe
        .ancestors()
        .nth(2)
        .filter(|p| p.join("view/Cargo.toml").exists())
    else {
        return fail("the live view is built from the plugin's folder, and this lmc is not in one");
    };
    let build = "cargo build --release --locked --quiet -p lmc-view";
    match run_shell(plugin, build, BUILD_SECS) {
        (0, _) => Ok(plugin.join("target/release/lmc-view")),
        (code, out) => fail(format!(
            "the live view did not build (`{build}`, exit {code}):\n{}",
            tail(&out, 12)
        )),
    }
}

/// Opens the page when its server runs. Otherwise builds the server, for `lmc view serve`.
fn open(ctx: &Ctx) -> Res<Value> {
    let Some(mut url) = running(&record(&home(ctx))) else {
        viewer()?;
        return Ok(json!({"ok": true, "running": false}));
    };
    if crate::worktree::linked(ctx) {
        url += &format!("?at={}", id(&ctx.root));
    }
    Ok(
        json!({"ok": true, "running": true, "open": format!("open '{url}'"),
              "message": format!("The live view: {url}")}),
    )
}

/// Runs the server in place of this process, so that whoever stops the command stops the server.
fn serve(ctx: &Ctx) -> Res<Value> {
    let root = home(ctx);
    let record = record(&root);
    if let Some(url) = running(&record) {
        return Ok(json!({"ok": true, "message": format!("The live view runs already: {url}")}));
    }
    io("create ~/.lmc/view", fs::create_dir_all(own_home(SERVERS)))?;
    let mut server = Command::new(viewer()?);
    server
        .arg(io("locate lmc", std::env::current_exe())?)
        .arg(&root)
        .arg(&record)
        .current_dir(&root);
    #[cfg(unix)]
    let ended = Err::<(), _>(std::os::unix::process::CommandExt::exec(&mut server));
    #[cfg(not(unix))]
    let ended = server.status().map(|_| ());
    io("start the live view", ended)?;
    Ok(json!({"ok": true, "message": "The live view has stopped."}))
}

// ------------------------------------------------------------------ what the page shows

fn ts(row: &Value) -> Option<i64> {
    row["ts"].as_str().and_then(secs)
}

/// Every worktree of the repository with its agents, and every feature, the newest first.
fn snapshot(ctx: &Ctx) -> Value {
    let mut places = crate::worktree::checkouts(ctx, &ctx.root);
    if places.is_empty() {
        places.push((ctx.root.clone(), None));
    }
    let name = places[0].0.file_name().map(|n| n.to_string_lossy());
    let all: Vec<(Ctx, &Option<String>)> = places
        .iter()
        .filter(|(dir, _)| dir.is_dir())
        .map(|(dir, branch)| (Ctx::at(dir.clone()), branch))
        .collect();
    let agents: Vec<Agent> = all.iter().flat_map(|(c, _)| agents(c)).collect();
    let worktrees: Vec<Value> = all
        .iter()
        .map(|(c, branch)| {
            let here = agents.iter().filter(|a| a.tree == c.root);
            json!({"id": id(&c.root), "path": c.root, "branch": branch,
                   "agents": here.map(Agent::shown).collect::<Vec<_>>()})
        })
        .collect();
    let mut features: Vec<Value> = all.iter().flat_map(|(c, _)| features_of(c)).collect();
    features.sort_by_key(|f| Reverse(f["started"].as_i64()));
    json!({"ok": true, "repo": name, "worktrees": worktrees, "features": features})
}

/// The features whose state is in the checkout `c`, and those its ledger says ended before.
fn features_of(c: &Ctx) -> Vec<Value> {
    let led = c.ledger();
    let mut past = crate::signals::features(&led);
    let mut all = vec![];
    let here = c.features().into_iter().map(|f| (f, false));
    for ((fc, st), shelved) in here.chain(c.shelved().into_iter().map(|f| (f, true))) {
        if let Some(i) = past.iter().rposition(|f| f.job == st.slug) {
            past.remove(i);
        }
        all.push(feature(&fc, &st, &led, shelved));
    }
    for f in past {
        let Some(ended) = f.ended else {
            continue;
        };
        let st = State {
            slug: f.job.clone(),
            ..State::default()
        };
        let title = crate::flow::load_plan(c, &st).map_or(String::new(), |p| p.title);
        all.push(json!({
            "slug": f.job, "title": if title.is_empty() { &f.job } else { &title },
            "state": if f.abandoned { "abandoned" } else { "finished" }, "over": true,
            "at": [id(&c.root)], "started": ts(&led[f.first]), "ended": ended,
        }));
    }
    all
}

fn feature(c: &Ctx, st: &State, led: &[Value], shelved: bool) -> Value {
    let own = crate::ctx::rows_of(led, &st.slug);
    let over = st.phase == "done";
    let state = match st.phase.as_str() {
        _ if shelved => "set aside".into(),
        "done" if st.abandoned => "abandoned".into(),
        "done" => "finished".into(),
        phase => phase.replace('_', " "),
    };
    let waits = (!shelved && (!over || st.lingers())).then(|| {
        let w = crate::streams::wait(c, st, led);
        json!({"on": w.what, "owner": w.owner(), "since": w.since})
    });
    let at: Vec<String> = [c.root.as_path(), c.tree.as_path()]
        .into_iter()
        .chain(crate::experiment::dirs(st).map(Path::new))
        .map(id)
        .collect();
    let plan = crate::flow::load_plan(c, st).unwrap_or_default();
    let end = own
        .iter()
        .rev()
        .find(|r| r["gate"] == "done" || r["gate"] == "abandon");
    json!({
        "slug": st.slug, "title": st.title, "state": state, "over": over, "at": at,
        "tree": c.tree, "started": own.first().and_then(ts), "ended": end.filter(|_| over).and_then(ts),
        "waits": waits, "tasks": plan.tasks.iter().map(|t| task(st, &own, t)).collect::<Vec<_>>(),
        "requirements": plan.requirements.iter().map(|r| json!({"id": r.id, "text": r.text})).collect::<Vec<_>>(),
        "checks": plan.checks,
        "pulls": st.delivery.iter().flat_map(|d| &d.pulls).filter_map(|p| p.url.as_ref()).collect::<Vec<_>>(),
    })
}

/// One task of the plan: where it stands, and since when. `own` holds the rows of the feature.
fn task(st: &State, own: &[Value], t: &crate::plan::Task) -> Value {
    let now = st.tasks.get(&t.id);
    let status = match now {
        None => "planned",
        Some(s) if s.status == "in_progress" && st.review_sent.contains_key(&t.id) => "in_review",
        Some(s) => &s.status,
    };
    let started = now
        .and_then(|s| s.start)
        .and_then(|seq| own.iter().find(|r| r["seq"] == seq))
        .and_then(ts);
    let since = match status {
        "passed" => last(own, "task-done", &t.id, None).and_then(ts),
        "in_progress" => started,
        _ => own
            .iter()
            .rev()
            .find(|r| r["task"] == t.id.as_str())
            .and_then(ts),
    };
    let took = started.zip(since).filter(|_| status == "passed");
    json!({
        "id": t.id, "title": t.title, "status": status, "human": t.by_human(), "since": since,
        "took": took.map(|(a, b)| span(b - a)), "returns": now.map_or(0, |s| s.returns),
        "depends_on": t.depends_on, "req": t.req, "files": t.files, "check": clip_words(&t.check, 400),
    })
}

// ------------------------------------------------------------------ the agents

/// An agent of a Claude Code session, as its hook events tell it.
#[derive(Serialize, Deserialize)]
struct Agent {
    kind: String,
    session: String,
    /// Where the code of its feature is: the session may be in another checkout.
    tree: PathBuf,
    /// It grows while the agent works.
    transcript: PathBuf,
    started: i64,
    ended: Option<i64>,
}

impl Agent {
    /// When the agent was last heard of.
    fn seen(&self) -> i64 {
        modified(&self.transcript)
            .or_else(|| modified(&self.in_workflow()?))
            .map_or(self.started, |at| at.max(self.started))
    }

    /// The transcript of an agent that a workflow started: in the workflow's own folder.
    fn in_workflow(&self) -> Option<PathBuf> {
        let flows = self.transcript.parent()?.join("workflows");
        let name = self.transcript.file_name()?;
        let mut all = fs::read_dir(flows).ok()?.flatten();
        all.find_map(|e| Some(e.path().join(name)).filter(|p| p.exists()))
    }

    /// What the page shows. The minute it was last heard of is enough, because the page changes only when
    /// the snapshot does. It is rounded up: no agent is quiet before it is.
    fn shown(&self) -> Value {
        json!({"kind": self.kind, "started": self.started, "seen": (self.seen() + 59) / 60 * 60})
    }

    /// It ended, and wrote no more: a hook can send an agent back to work when it stops.
    fn over(&self) -> bool {
        self.ended.is_some_and(|at| self.seen() <= at + LAST_WORDS)
    }
}

fn read_agent(file: &Path) -> Option<Agent> {
    serde_json::from_str(&fs::read_to_string(file).ok()?).ok()
}

/// By rename, so that a reader finds a whole record.
fn write_agent(file: &Path, agent: &Agent) {
    let tmp = file.with_extension("tmp");
    let _ = fs::write(&tmp, json!(agent).to_string()).and_then(|()| fs::rename(&tmp, file));
}

fn agent_file(ctx: &Ctx, ev: &Value) -> Option<PathBuf> {
    let id = crate::hooks::agent_id(ev)?;
    Some(ctx.gate.join(AGENTS).join(format!("{id}.json")))
}

/// The agents of the sessions in this checkout that have not ended, the oldest first.
fn agents(ctx: &Ctx) -> Vec<Agent> {
    let mut all: Vec<Agent> = ctx
        .states_in(AGENTS)
        .into_iter()
        .filter_map(|f| read_agent(&f))
        .filter(|a| !a.over())
        .collect();
    all.sort_by_key(|a| a.started);
    all
}

/// SubagentStart. `ctx` is bound to the feature the session works on.
pub fn agent_began(ctx: &Ctx, ev: &Value) {
    let (Some(file), Some(transcript)) = (agent_file(ctx, ev), crate::hooks::agent_transcript(ev))
    else {
        return;
    };
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let building = ctx.state().is_ok_and(|st| st.phase != "done");
    let tree = if building { &ctx.tree } else { &ctx.root };
    let _ = fs::create_dir_all(ctx.gate.join(AGENTS));
    write_agent(
        &file,
        &Agent {
            kind: text(&ev["agent_type"]),
            session: text(&ev["session_id"]),
            tree: tree.canonicalize().unwrap_or_else(|_| ctx.root.clone()),
            transcript,
            started: epoch(),
            ended: None,
        },
    );
}

/// SubagentStop.
pub fn agent_ended(ctx: &Ctx, ev: &Value) {
    let Some(file) = agent_file(ctx, ev) else {
        return;
    };
    if let Some(mut agent) = read_agent(&file) {
        agent.ended = Some(epoch());
        write_agent(&file, &agent);
    }
}

/// SessionStart of a new process: the agents the session had are gone with the process before. Those
/// of another session may be at work, unless nothing was heard of them for a day.
pub fn session_began(ctx: &Ctx, ev: &Value) {
    for file in ctx.states_in(AGENTS) {
        let keep = read_agent(&file).is_some_and(|a| {
            !a.over() && a.session != ev["session_id"] && epoch() - a.seen() < DAY
        });
        if !keep {
            let _ = fs::remove_file(file);
        }
    }
}
