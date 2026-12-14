//! Project root, the gate-owned state file, the append-only ledger, and small shared helpers.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub const GATE: &str = ".checkpoint";
pub const WORK: &str = "lmc";
pub const RETURNS_CAP: u32 = 3; // CHECKPOINT §11.3
pub const PLANNER_CAP: u32 = 3;
pub const DIAGRAM_TRIES: u32 = 2;
/// Under $HOME: the tamper seals, one per project.
pub const SEAL_DIR: &str = ".lmc/seals";
/// The seal line that keeps why a broken seal broke.
const BROKEN: &str = "broken\t";

/// A folder of lmc's own under $HOME, outside every project.
pub fn own_home(sub: &str) -> PathBuf {
    let home = std::env::var("HOME").map_or_else(|_| PathBuf::from("/tmp"), PathBuf::from);
    home.join(sub)
}

/// An expected refusal. `main` turns it into `{"ok": false, "reason": ..., ...extra}`.
#[derive(Debug)]
pub struct Blocked {
    pub reason: String,
    pub extra: Map<String, Value>,
}

pub type Res<T> = Result<T, Blocked>;

pub fn fail<T>(reason: impl Into<String>) -> Res<T> {
    Err(Blocked {
        reason: reason.into(),
        extra: Map::new(),
    })
}

pub fn fail_with<T>(reason: impl Into<String>, extra: Value) -> Res<T> {
    let extra = match extra {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    Err(Blocked {
        reason: reason.into(),
        extra,
    })
}

pub fn io<T, E: std::fmt::Display>(what: &str, r: Result<T, E>) -> Res<T> {
    r.map_err(|e| Blocked {
        reason: format!("{what}: {e}"),
        extra: Map::new(),
    })
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct TaskState {
    pub status: String,
    #[serde(default)]
    pub returns: u32,
    #[serde(default)]
    pub start: Option<u64>,
    #[serde(default)]
    pub dispatched: bool,
    /// What the human decided when the task was stuck, in their words. The next worker and its
    /// reviewer get it with the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    /// The finished task that was reopened for a fault this task reported in one of its files: this
    /// task starts again once that one has passed (`faults::reopen_owners`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits: Option<String>,
}

impl TaskState {
    /// Nothing is left to do: the task passed, or the human left their step open.
    pub fn settled(&self) -> bool {
        self.status == "passed" || self.status == SKIPPED
    }
}

/// The status of a step the human left open: the build goes on, and the report lists it.
pub const SKIPPED: &str = "skipped";

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Answer {
    pub text: String,
    #[serde(default)]
    pub question: String,
    /// The ledger row that recorded it. Answers are read oldest first: where two disagree, the
    /// later one (a change the human asked for, above all) is the decision in force.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub seq: u64,
    /// For a change before approval: task id → `flow::task_print` of the plan it changed, so the
    /// approval question can show a change that moved tasks and cites no requirement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tasks: Option<BTreeMap<String, String>>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The plan as the human last approved it, kept through a replan: the next approval question says
/// what changed against it, and a passed task the new plan leaves as it was stays passed.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Baseline {
    /// Requirement id → its text.
    pub reqs: BTreeMap<String, String>,
    /// Task id → a hash of what the task asks for (see `flow::task_print`).
    pub tasks: BTreeMap<String, String>,
}

/// The baseline step of a feature: `result` is `running` (saved before it runs; found by a later
/// call, the step was stopped midway), `pass`, `fail` (the human decides) or `accepted` (the
/// human chose Build anyway). Its ledger rows have a `seq` of `since` or more.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct BaselineRun {
    pub result: String,
    pub since: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Approved {
    pub plan: String,
    pub spec: String,
    pub tier: i64,
    #[serde(default)]
    pub head: Option<String>,
    /// The approved plan.json and spec.md themselves, so the human can restore them after a
    /// change and the question can say what changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_text: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct DiagramState {
    pub key: String,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub opened: bool,
    #[serde(default)]
    pub problems: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct State {
    pub version: u32,
    /// The version of lmc that wrote this state. Each write puts its own here (`Ctx::newer`).
    #[serde(default, serialize_with = "own_version")]
    pub lmc: String,
    pub slug: String,
    pub title: String,
    pub phase: String,
    pub spec: String,
    #[serde(default)]
    pub tasks: BTreeMap<String, TaskState>,
    #[serde(default)]
    pub answers: BTreeMap<String, Answer>,
    #[serde(default)]
    pub signoffs: Vec<String>,
    #[serde(default)]
    pub approved: Option<Approved>,
    #[serde(default)]
    pub planner_rounds: u32,
    /// The last ledger row when `lmc next` last sent the planner, until it ends: a restart of
    /// Claude Code after that row cut the planner off (`flow::planner`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planner_at: Option<u64>,
    #[serde(default)]
    pub checked: Option<String>,
    #[serde(default)]
    pub diagram: DiagramState,
    #[serde(default)]
    pub verify_seq: Option<u64>,
    #[serde(default)]
    pub verify_escalated: bool,
    #[serde(default)]
    pub abandoned: bool,
    /// The human asked for a change before approval; the next `lmc next` sends the planner back.
    #[serde(default)]
    pub revise: bool,
    /// HEAD at the first approval: the whole change is what came after it. A later approval has a
    /// head of its own (`Approved::head`), and work that was committed in between is before that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_head: Option<String>,
    /// Claude Code has started since the last `lmc next`. An agent sent before may have died with the
    /// process of then, or still be at work in another session: no hook can tell.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsure: bool,
    /// Each time the feature was set aside, after its approval: HEAD then, and HEAD when it went on.
    /// What was committed between the two is not its work.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<(String, String)>,
    /// HEAD as lmc last saw it: when it moved, someone committed outside lmc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_seen: Option<String>,
    /// The branch its code was on when the feature was set aside, while it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The human confirmed `lmc shelve`: the next `lmc next` sets the feature aside.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub aside: bool,
    /// What the human typed last: `lmc replan` takes words without a question only from here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    /// The hash of plan.json when the planner was sent for `revise`: while the plan is still that,
    /// the change is not in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revise_from: Option<String>,
    /// The human decision lmc is waiting on (asked with AskUserQuestion).
    #[serde(default)]
    pub pending: Option<Pending>,
    /// The other questions of the same pop-up, when it asks several. Empty without `pending`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub beside: Vec<Pending>,
    /// The human said "not now": wait for them instead of asking again.
    #[serde(default)]
    pub held: bool,
    #[serde(default)]
    pub decision_seq: u64,
    /// The command driving `lmc next`: "plan" (/lmc-sdlc:plan) or "build" (/lmc-sdlc:run).
    /// None runs both stages in one loop.
    #[serde(default)]
    pub stage: Option<String>,
    /// The plan stage ended at approval and handed over to /lmc-sdlc:run; until a build-stage
    /// `lmc next`, the Stop hook lets the session end.
    #[serde(default)]
    pub handoff: bool,
    /// Ids of the answers the plan already reflects. A planner prompt carries only the others.
    #[serde(default)]
    pub applied: BTreeSet<String>,
    /// How many plan questions were answered before the current round of questions began (a round
    /// starts at init and at every change the human asks for). The pop-up count starts after it.
    #[serde(default)]
    pub round_base: usize,
    /// What started the current round of questions: `change` (the human asked for one) or
    /// `answers` (the planner revised the plan for the answers and raised new points).
    #[serde(default)]
    pub round_after: Option<String>,
    /// The deny and ask rules of the approved plan's irreversible actions. The PreToolUse hook
    /// enforces them from approval until the feature ends.
    #[serde(default)]
    pub rules: Vec<ActiveRule>,
    /// The human has answered a sign-off question of this review, so they have seen the full
    /// brief: a later sign-off question points at it instead of carrying it again.
    #[serde(default)]
    pub briefed: bool,
    /// The `human` requirements the human passed at this sign-off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub judged: Vec<String>,
    /// The name of a signer lmc refused because that person had signed already. The next sign-off
    /// question says so.
    #[serde(default)]
    pub refused: Option<String>,
    /// The plan at the last approval. `None` until the first approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<Baseline>,
    /// The human withdrew the approval during the build: the next build-stage `lmc next` goes to
    /// the plan stage instead of refusing, so their own decision does not end in an error.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replanned: bool,
    /// What the human typed in place of an option during the build, until they say how lmc uses it:
    /// as their decision for a retry, as a change to the plan, or as a note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed: Option<String>,
    /// The kinds of the questions `typed` answers: what "Retry with it" tries again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub typed_on: Vec<String>,
    /// The steps of the human that they handed to an agent during the build.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub handed: BTreeSet<String>,
    /// The worktree of each second repository a task names (`Task::repo`), by that name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub repos: BTreeMap<String, crate::experiment::Tree>,
    /// The tools the spec may need and their state, as the coordinator listed them before
    /// planning. `None` until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<Vec<crate::access::Tool>>,
    /// When Floorplan was sent to draw what the build changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_at: Option<i64>,
    /// What `lmc deliver` committed, pushed and opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<crate::deliver::Delivery>,
    /// `lmc next` has asked the coordinator for that list.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub access_asked: bool,
    /// Why lmc paused the build by itself, such as a review that left no verdict. Every pause
    /// message says it until the pause ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_reason: Option<String>,
    /// The change the human said with their request to replan (`lmc replan <words>`). Once they
    /// confirm, it is recorded as their change and the planner revises at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replan_with: Option<String>,
    /// The Claude Code session that last ran `lmc`, as its hook events name it. When another
    /// session runs `lmc`, the ledger gets a `session` row: what ran in the session before is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The change outside lmc the ledger last recorded (a broken seal or a changed approved
    /// plan): one row when it is found, one when it is resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alarm: Option<String>,
    /// The files that were changed or new, and not committed, when the feature began.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<String>,
    /// The git worktree the feature is built in, when Worktrunk (`wt`) made or found one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<Worktree>,
    /// How often `lmc next` has sent the reviewer of a task (or of FINAL) with no verdict recorded
    /// since. A reviewer that runs in the background, or ends without its JSON object, leaves none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub review_sent: BTreeMap<String, u32>,
    /// How many rows the ledger held when the Stop hook last blocked the end of a turn. When the
    /// turn tries to end again and the ledger has no row more, nothing was built in between.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_seq: Option<u64>,
    /// An agent's result was recorded (a worker's report, a reviewer's verdict, the planner's
    /// end) and `lmc next` has not run since. An agent in the background ends with a hand-back,
    /// and its notification may wake no turn: the Stop hook sends the coordinator on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
    /// How many agents have ended that way since the last `lmc next`. The Stop hook compares it
    /// with the agents the coordinator started since then: while fewer have ended, the others are
    /// still at work, and `lmc next` now would start them a second time.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ended_n: u64,
    /// The plan's `baseline` step after approval, before the first task: what came of it, and
    /// from which ledger row its rows count. `None` until it runs, and again after a Retry or a
    /// replan before any task started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_run: Option<BaselineRun>,
    /// The human typed a message (the UserPromptSubmit hook saw it) since the last `lmc next`.
    /// Only then may `lmc pause` pause, and only then does `lmc next` end a pause.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prompted: bool,
    /// The human asked to stop and `lmc pause` recorded it. The Stop hook lets every turn end,
    /// and `lmc next` starts nothing until the human writes again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    /// The Stop hook let the last turn end, and no prompt has started a turn since: the session
    /// sits idle, such as while it waits on agents in the background. A message from the human
    /// then cuts nothing off. SessionStart clears it when Claude Code starts or resumes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub idle: bool,
    /// Claude Code started or resumed (SessionStart) and the human has not written since. The
    /// agents of the process before are gone, so the `interrupt` row of their next message says
    /// `why: restart`, and a task in progress starts again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restarted: bool,
    /// The turn that runs now began with a message from the human, not with an agent's
    /// hand-back or notification. A `lmc next` in such a turn does not prove that a worker ended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub human_turn: bool,
    /// Tasks in progress (and `FINAL`) whose agent `lmc next` left at work: it did not start the
    /// worker or send the reviewer again when the human wrote, because that agent may still be at
    /// work in the background (Esc and a message end no agent there). An agent sent while another
    /// task waits that way is here too: a hand-back that wakes the coordinator is then no proof
    /// that every agent ended. The agent's hand-back goes on with the task; the human's next
    /// `/lmc-sdlc:run` starts it again.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub awaiting: BTreeSet<String>,
    /// The last ledger row when `lmc next` last sent the reviewer of a task (or of FINAL): a
    /// restart of Claude Code after that row cut the reviewer off.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub review_mark: BTreeMap<String, u64>,
    /// A revert the human reported with `lmc revert`, until its `revert` row is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revert: Option<Reverting>,
    /// Entries for the impossible list, taken when the human withdrew the approval with tasks at
    /// the return cap: each is kept when the new plan drops or changes its task.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capped: Vec<crate::impossible::Entry>,
    /// What the human chose with `lmc init --kind`, when it is not a plain feature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// What a question of the desk is about: the spec of an `lmc init`, or a change of the ladder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
    /// The desk's: the answers to the questions `lmc init` asks in a repository without a commit and
    /// about a spec of another computer, by their kind, until the next try to begin a feature.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub setup: BTreeMap<String, String>,
    /// The other repositories the human let Claude write in during this feature.
    #[serde(default, skip_serializing_if = "crate::elsewhere::Permits::is_empty")]
    pub elsewhere: crate::elsewhere::Permits,
    /// The `integration` row the human answered `Continue` to: the build goes on past it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrated: Option<u64>,
    /// The tasks a batch ejected, or of the variants an experiment cut: the plan goes on without
    /// them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ejected: Vec<String>,
    /// An experiment: its variants' worktrees, and where the funnel stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exp: Option<crate::experiment::Exp>,
    /// The feature is finished and its keep rule is not decided yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<Watch>,
    /// The feature was killed, and the human has not said yet what it taught.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub learn: bool,
    /// `lmc next` without a name finds another feature: the commands lmc names carry
    /// `--feature <slug>`.
    #[serde(skip)]
    pub named: bool,
    /// A create-spec session wrote the spec, and it is as written: its decisions are answered.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub grilled: bool,
    /// This `lmc next` is the first since the human wrote, in the turn their message began.
    #[serde(skip)]
    pub human_now: bool,
    /// The open, unanswered decisions while `lmc next` runs: if the state machine asks the same
    /// thing again, it keeps this id, so a repeated `lmc next` re-issues the same question.
    #[serde(skip)]
    pub reask: Vec<Pending>,
}

impl State {
    /// The commit the whole change is counted from: HEAD at the first approval. The state of an lmc
    /// that did not keep it has the head of the last one.
    pub fn base(&self) -> Option<&String> {
        let last = || self.approved.as_ref()?.head.as_ref();
        self.first_head.as_ref().or_else(last)
    }

    /// True when the session `sid` drives the feature, or none does yet.
    pub fn driven_by(&self, sid: &str) -> bool {
        self.session.as_deref().is_none_or(|s| s == sid)
    }

    /// The plan has to change: the next `lmc next` sends the planner.
    pub fn revise_again(&mut self) {
        self.revise = true;
        self.revise_from = None;
    }

    /// Every decision lmc waits on: one pop-up can ask several.
    pub fn open(&self) -> impl Iterator<Item = &Pending> {
        self.pending.iter().chain(&self.beside)
    }

    /// Take every open decision out: none is waited on any more.
    pub fn close(&mut self) -> Vec<Pending> {
        let mut all: Vec<Pending> = self.pending.take().into_iter().collect();
        all.append(&mut self.beside);
        all
    }

    /// Finished, and lmc still asks about it: the keep rule is open, or the lesson of the kill is.
    pub fn lingers(&self) -> bool {
        self.phase == "done" && (self.watch.is_some() || self.learn)
    }
}

/// A finished feature under its keep rule (spec 04, section 12).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Watch {
    pub decide_by: String,
    /// The human asked for the decision before `decide_by` (`lmc decide`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub early: bool,
    /// The kill verdict: the reading that missed the threshold, or that there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    /// The removal tasks are being built.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removing: bool,
    /// The human chose the removal by `decide_by` plus the grace days.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_time: bool,
}

/// One irreversible action of the approved plan and the rule the human or the spec set for it.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct ActiveRule {
    /// `deny <Tool(specifier)>` or `ask <Tool(specifier)>`, as plan.json holds it.
    pub rule: String,
    pub action: String,
    /// The task that performs the action, when the plan has one.
    #[serde(default)]
    pub task: Option<String>,
    /// lmc added the rule to `.claude/settings.json` and removes it when the feature ends.
    #[serde(default)]
    pub installed: bool,
}

/// A finished feature the human says was reverted. `confirmed` once they answered the question
/// that asks whether to record it.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Reverting {
    pub slug: String,
    #[serde(default)]
    pub confirmed: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Pending {
    pub id: String,
    pub kind: String,
    pub question: String,
    /// The task the question is about, when several of one kind can be open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// The labels the human can pick: any other answer is their own words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

/// The git worktree of a feature (Worktrunk, `wt`).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Worktree {
    /// The worktree's top folder.
    pub path: String,
    /// The project in it: `path`, and under it the project's folder inside the repository when
    /// the project is not the repository's top.
    pub dir: String,
    pub branch: String,
    /// The branch it started from and is compared with.
    #[serde(default)]
    pub base: String,
    /// The session's checkout is this worktree: lmc made none, and nothing is split.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub here: bool,
    /// lmc listed `path` in `permissions.additionalDirectories` and takes it out again when the
    /// feature ends.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub listed: bool,
}

pub struct Ctx {
    /// The session's checkout. lmc's own files (`.checkpoint/`, `lmc/`) are here.
    pub root: PathBuf,
    pub gate: PathBuf,
    /// Where the feature's code is: the worktree of the feature in the state, or `root`.
    pub tree: PathBuf,
    /// The state of the feature this call is about: `state.json`, or the file of a stream.
    file: PathBuf,
}

/// The state file of the first active feature. A feature that begins while it is active is a
/// stream, with its state in `streams/<slug>.json`.
const MAIN: &str = "state.json";
const STREAMS: &str = "streams";
/// The features the human set aside (`lmc shelve`): none is active, and each keeps its state.
const SHELF: &str = "shelved";
/// The state of the questions that are about the repository, not about one feature.
const DESK: &str = "desk.json";
pub const LADDER: &str = "ladder.json";
/// The job of the desk's ledger rows. No feature has this slug.
pub const DESK_JOB: &str = "desk";

fn own_version<S: serde::Serializer>(_: &str, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(crate::VERSION)
}

/// The numbers of a version, to compare two.
pub fn version_parts(v: &str) -> Vec<u32> {
    v.split('.').map(|n| n.parse().unwrap_or(0)).collect()
}

fn load(file: &Path) -> Option<State> {
    serde_json::from_str(&fs::read_to_string(file).ok()?).ok()
}

/// Where the code of a feature is: its worktree, or `root`.
fn tree_of(st: Option<&State>, root: &Path) -> PathBuf {
    st.and_then(|st| st.worktree.as_ref())
        .map(|w| PathBuf::from(&w.dir))
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| root.to_path_buf())
}

impl Ctx {
    pub fn discover() -> Ctx {
        for key in ["LMC_ROOT", "CLAUDE_PROJECT_DIR"] {
            if let Ok(v) = std::env::var(key) {
                if !v.is_empty() {
                    return Ctx::at(PathBuf::from(v));
                }
            }
        }
        Ctx::from(&std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }

    /// The project a command that runs in the folder `here` is about, with nothing in the
    /// environment that names one.
    pub fn from(here: &Path) -> Ctx {
        for d in here.ancestors() {
            let at = || Ctx::at(d.to_path_buf());
            // A project whose features are all set aside has no `state.json`.
            if d.join(GATE).is_dir() && (at().has_state() || !at().states_in(SHELF).is_empty()) {
                return at();
            }
        }
        for d in here.ancestors() {
            if d.join(".git").exists() {
                return Ctx::at(d.to_path_buf());
            }
        }
        Ctx::at(here.to_path_buf())
    }

    pub fn at(root: PathBuf) -> Ctx {
        let root = root.canonicalize().unwrap_or(root);
        let gate = root.join(GATE);
        let file = gate.join(MAIN);
        // A feature that is built in a worktree: its code is there, lmc's own files stay here.
        Ctx {
            tree: tree_of(load(&file).as_ref(), &root),
            root,
            gate,
            file,
        }
    }

    /// The same project, for the feature whose state is in `file`.
    fn bound(&self, file: PathBuf) -> Ctx {
        let st = load(&file);
        self.bound_to(file, st.as_ref())
    }

    /// `bound`, with the state of `file` already read.
    fn bound_to(&self, file: PathBuf, st: Option<&State>) -> Ctx {
        Ctx {
            root: self.root.clone(),
            gate: self.gate.clone(),
            tree: tree_of(st, &self.root),
            file,
        }
    }

    fn main_path(&self) -> PathBuf {
        self.gate.join(MAIN)
    }

    /// Where a feature that begins now keeps its state: `state.json` when no feature is active
    /// there, else a file of its own.
    pub fn slot(&self, slug: &str) -> Ctx {
        let free = load(&self.main_path()).is_none_or(|st| st.phase == "done");
        self.bound(if free {
            self.main_path()
        } else {
            self.gate.join(STREAMS).join(format!("{slug}.json"))
        })
    }

    /// The desk and its state: the questions about the repository, not about one feature.
    pub fn desk(&self) -> (Ctx, State) {
        let desk = self.bound(self.gate.join(DESK));
        let st = load(&desk.file).unwrap_or_else(|| State {
            slug: DESK_JOB.into(),
            ..State::default()
        });
        (desk, st)
    }

    fn streams(&self) -> Vec<PathBuf> {
        self.states_in(STREAMS)
    }

    pub fn states_in(&self, dir: &str) -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = fs::read_dir(self.gate.join(dir))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        all.sort();
        all
    }

    /// lmc keeps something here: a feature, the desk's question, the ladder, a stretch brief, or
    /// a spec session.
    pub fn in_use(&self) -> bool {
        [
            MAIN,
            DESK,
            LADDER,
            crate::stretch::STATE,
            crate::spec::STATE,
        ]
        .iter()
        .any(|f| self.gate.join(f).exists())
            || !self.states_in(SHELF).is_empty()
    }

    /// One feature at most, and no question of the desk: every hook event is about `state.json`.
    pub fn single(&self) -> bool {
        self.streams().is_empty() && !self.gate.join(DESK).exists()
    }

    /// Every feature with a state here: the one in `state.json` first, then the streams by slug.
    pub fn features(&self) -> Vec<(Ctx, State)> {
        let mut files = vec![self.main_path()];
        files.extend(self.streams());
        self.loaded(files)
    }

    /// The features the human set aside, by slug.
    pub fn shelved(&self) -> Vec<(Ctx, State)> {
        self.loaded(self.states_in(SHELF))
    }

    /// Where `slug` keeps its state while it is set aside.
    pub fn shelf(&self, slug: &str) -> Ctx {
        self.bound(self.gate.join(SHELF).join(format!("{slug}.json")))
    }

    fn loaded(&self, files: Vec<PathBuf>) -> Vec<(Ctx, State)> {
        files
            .into_iter()
            .filter_map(|f| load(&f).map(|st| (self.bound_to(f, Some(&st)), st)))
            .collect()
    }

    pub fn active(&self) -> Vec<(Ctx, State)> {
        let mut all = self.features();
        all.retain(|(_, st)| st.phase != "done");
        all
    }

    /// Why this lmc leaves the project alone: a newer lmc wrote the state of a feature that is active
    /// or set aside. This one would drop the fields it does not know.
    pub fn newer(&self) -> Option<String> {
        let own = crate::VERSION;
        let (_, st) = self
            .active()
            .into_iter()
            .chain(self.shelved())
            .find(|(_, st)| version_parts(&st.lmc) > version_parts(own))?;
        Some(format!(
            "lmc {} wrote the state of {}, and this is lmc {own}, which must not change it. The human runs \
             `/reload-plugins` or starts a new Claude Code session, so that the newer plugin runs",
            st.lmc, st.title
        ))
    }

    /// The finished features lmc still asks about: the keep rule is open, or the kill's lesson
    /// is. They hold no stream slot and no claim.
    pub fn watching(&self) -> Vec<(Ctx, State)> {
        let mut all = self.features();
        all.retain(|(_, st)| st.lingers());
        all
    }

    /// A finished feature that lmc still asks about leaves `state.json` to the next feature and
    /// keeps a state file of its own.
    pub fn park(&self) -> Res<()> {
        match load(&self.main_path()) {
            Some(st) if st.lingers() => self
                .bound_to(
                    self.gate.join(STREAMS).join(format!("{}.json", st.slug)),
                    Some(&st),
                )
                .save(&st),
            _ => Ok(()),
        }
    }

    /// The feature a command is about: the one `slug` names, or the only active one. Several
    /// active features and no name is a refusal that lists them.
    pub fn resolve(&self, slug: Option<&str>) -> Res<Ctx> {
        let mut active = self.active();
        let slugs: Vec<String> = active.iter().map(|(_, st)| st.slug.clone()).collect();
        match slug {
            // An active feature first: a finished one may have had the same slug.
            Some(s) => match active
                .into_iter()
                .chain(self.features())
                .find(|(_, st)| st.slug == s)
            {
                Some((c, _)) => Ok(c),
                None => fail_with(
                    format!("no feature `{s}` here; active: {}", slugs.join(", ")),
                    json!({"features": slugs}),
                ),
            },
            None if active.len() > 1 => fail_with(
                format!(
                    "{} features are active: {}. Name one at the end of the command: `--feature <slug>`",
                    active.len(),
                    slugs.join(", ")
                ),
                json!({"features": slugs}),
            ),
            None => Ok(active
                .pop()
                .map_or_else(|| self.bound(self.main_path()), |f| f.0)),
        }
    }

    /// Remove the state file of a stream, as lmc's own write. The feature in `state.json` keeps
    /// its file: the next one takes it over.
    pub fn forget(&self) {
        if self.file != self.main_path() {
            self.drop_state();
        }
    }

    /// Remove the state file, as lmc's own write.
    pub fn drop_state(&self) {
        let _lock = self.lock();
        let intact = self.hold_seal();
        let _ = fs::remove_file(&self.file);
        if intact {
            self.reseal();
        }
    }

    /// The same project with its code in `tree`: `lmc init` begins a feature whose worktree
    /// is not in the state yet.
    pub fn with_tree(&self, tree: PathBuf) -> Ctx {
        Ctx {
            root: self.root.clone(),
            gate: self.gate.clone(),
            tree,
            file: self.file.clone(),
        }
    }

    fn state_path(&self) -> PathBuf {
        self.file.clone()
    }

    pub fn ledger_path(&self) -> PathBuf {
        self.gate.join("log.jsonl")
    }

    pub fn has_state(&self) -> bool {
        self.state_path().exists()
    }

    pub fn state(&self) -> Res<State> {
        if !self.has_state() {
            return fail("no active feature: run `lmc init <spec>` first");
        }
        let text = io(
            "read .checkpoint/state.json",
            fs::read_to_string(self.state_path()),
        )?;
        let mut st: State = io(
            ".checkpoint/state.json is not valid",
            serde_json::from_str(&text),
        )?;
        // One feature at most is the one in `state.json`: no command needs its name.
        st.named = !self.single() && self.resolve(None).map_or(true, |c| c.file != self.file);
        Ok(st)
    }

    pub fn save(&self, st: &State) -> Res<()> {
        self.write_own(&self.file, &own_text(st))
    }

    /// Change the state of the feature under one lock from read to write, as `update_own` does. `f`
    /// says whether it changed it.
    pub fn update(&self, f: impl FnOnce(&mut State) -> bool) -> Res<()> {
        let _lock = self.lock();
        let mut st = self.state()?;
        if f(&mut st) {
            self.replace_own(&self.file, &own_text(&st))?;
        }
        Ok(())
    }

    /// Write the gate-owned `file` as lmc's own write: under the lock, with the seal kept.
    pub fn write_own(&self, file: &Path, body: &str) -> Res<()> {
        io(
            "create .checkpoint",
            fs::create_dir_all(file.parent().unwrap_or(&self.gate)),
        )?;
        let _lock = self.lock();
        self.replace_own(file, body)
    }

    /// The write of `write_own`, for a caller that holds the lock.
    fn replace_own(&self, file: &Path, body: &str) -> Res<()> {
        let intact = self.hold_seal();
        let copied = *file == self.gate.join(crate::spec::STATE);
        if copied {
            // Before the state: when this fails nothing has changed, and when lmc is stopped after
            // it, `forged` knows the old text and the new one.
            let next = self.next_copy_path();
            let dir = next.parent().unwrap_or(&self.gate);
            io("create the folder of the seals", fs::create_dir_all(dir))?;
            io("keep a copy of the state", fs::write(&next, body))?;
        }
        let tmp = PathBuf::from(format!("{}.tmp", file.display()));
        io("write state", fs::write(&tmp, body))?;
        io("replace state", fs::rename(&tmp, file))?;
        if copied {
            io(
                "replace the copy of the state",
                fs::rename(self.next_copy_path(), self.copy_path()),
            )?;
        }
        if intact {
            self.reseal();
        }
        Ok(())
    }

    /// A state file of lmc's own in `.checkpoint/`, and its default when it is not there yet. A
    /// file lmc cannot read is an error: saving over it would drop what it holds.
    pub fn load_own<T: DeserializeOwned + Default>(&self, name: &str) -> Res<T> {
        match fs::read_to_string(self.gate.join(name)) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(_) if self.forged(name, &text).is_some() => fail(format!(
                    ".checkpoint/{name} changed outside lmc: the next `lmc spec` puts lmc's copy back"
                )),
                Ok(value) => Ok(value),
                Err(e) => fail(format!(
                    ".checkpoint/{name} is not what lmc wrote ({e}): repair it, or delete it to drop what it holds"
                )),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
            Err(e) => io(&format!("read .checkpoint/{name}"), Err(e)),
        }
    }

    /// Where lmc keeps its copy of `specs.json`, beside the seal. The seal itself does not cover
    /// that file: where lmc 0.8.0 wrote both, it would read as broken.
    fn copy_path(&self) -> PathBuf {
        self.seal_path().with_extension(crate::spec::STATE)
    }

    /// The copy of the text that lmc is about to write in `specs.json`. It becomes the copy once the
    /// file has that text.
    fn next_copy_path(&self) -> PathBuf {
        self.copy_path().with_extension("next")
    }

    /// lmc's copy of the state file `name`, when `text` is not what lmc wrote there. `None` also for
    /// a file without a copy, as lmc 0.8.0 left it.
    fn forged(&self, name: &str, text: &str) -> Option<String> {
        let copy = || fs::read_to_string(self.copy_path()).ok();
        let next = || fs::read_to_string(self.next_copy_path()).is_ok_and(|next| next == text);
        (name == crate::spec::STATE)
            .then(copy)?
            .filter(|copy| copy != text && !next())
    }

    /// Puts lmc's copy of `name` back when something else changed the file, and refuses once to say
    /// so: no answer of the human is taken from the changed file, which is kept beside it. A file that
    /// is no JSON is left for the human.
    pub fn restore_own(&self, name: &str) -> Res<()> {
        let file = self.gate.join(name);
        let _lock = file.exists().then(|| self.lock());
        let text = fs::read_to_string(&file).unwrap_or_default();
        let Some(copy) = self
            .forged(name, &text)
            .filter(|_| serde_json::from_str::<Value>(&text).is_ok())
        else {
            return Ok(());
        };
        let changed = format!("{name}.changed");
        io(
            "keep the changed file",
            fs::rename(&file, self.gate.join(&changed)),
        )?;
        io("put lmc's copy back", fs::write(&file, copy))?;
        fail(format!(
            ".checkpoint/{name} changed outside lmc, and no answer in that file counts. lmc put its own copy back and \
             kept the changed file as .checkpoint/{changed}. Run the same command again: lmc asks what its copy has no \
             answer to."
        ))
    }

    pub fn save_own<T: Serialize>(&self, name: &str, value: &T) -> Res<()> {
        self.write_own(&self.gate.join(name), &own_text(value))
    }

    /// Change a state file of lmc's own under one lock from read to write: two hooks at once both
    /// keep what they record. `f` runs under that lock, so it may write no state itself.
    pub fn update_own<T: Serialize + DeserializeOwned + Default, R>(
        &self,
        name: &str,
        f: impl FnOnce(&mut T) -> R,
    ) -> Res<R> {
        io("create .checkpoint", fs::create_dir_all(&self.gate))?;
        let _lock = self.lock();
        let mut value: T = self.load_own(name)?;
        let before = own_text(&value);
        let out = f(&mut value);
        let after = own_text(&value);
        if after != before {
            self.replace_own(&self.gate.join(name), &after)?;
        }
        Ok(out)
    }

    /// Where a running `lmc verify` says that it runs: `{pid, started, done, total}`.
    fn verify_path(&self) -> PathBuf {
        if self.file == self.main_path() {
            self.gate.join("verify.run")
        } else {
            self.file.with_extension("run")
        }
    }

    /// The `lmc verify` that runs now, if one does. Claude Code moves a command that outlives its
    /// time limit to the background, where it goes on: a second verify would run every check
    /// twice at once. A mark whose process is gone counts for nothing.
    pub fn verify_running(&self) -> Option<Value> {
        let text = fs::read_to_string(self.verify_path()).ok()?;
        let v: Value = serde_json::from_str(&text).ok()?;
        let pid = v["pid"].as_u64()?;
        // The process must be an lmc: another program may have the number of one that died.
        let out = Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "comm="])
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout)
            .contains("lmc")
            .then_some(v)
    }

    /// This process runs verify, and `done` of its `total` checks have ended.
    pub fn verify_mark(&self, started: &str, done: usize, total: usize) {
        let _ = fs::create_dir_all(&self.gate);
        let body =
            json!({"pid": std::process::id(), "started": started, "done": done, "total": total});
        let _ = fs::write(self.verify_path(), body.to_string() + "\n");
    }

    pub fn verify_clear(&self) {
        let _ = fs::remove_file(self.verify_path());
    }

    pub fn work(&self, st: &State) -> PathBuf {
        self.root.join(WORK).join(&st.slug)
    }

    pub fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.root)
            .unwrap_or(p)
            .to_string_lossy()
            .into_owned()
    }

    /// Every ledger row, oldest first (CHECKPOINT V-7).
    pub fn ledger(&self) -> Vec<Value> {
        let Ok(text) = fs::read_to_string(self.ledger_path()) else {
            return vec![];
        };
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    /// The rows of the feature `slug`, oldest first: its own rows from its latest `init` on. Task
    /// ids, FINAL and decision ids repeat in every feature of a repository, and a spec can be
    /// planned twice, so nothing that decides or reports for one feature reads the whole ledger.
    pub fn ledger_of(&self, slug: &str) -> Vec<Value> {
        rows_of(&self.ledger(), slug)
    }

    /// Append one row `{ts, job, gate, result, detail, seq, ...extra}` and return its seq.
    pub fn record(&self, job: &str, gate: &str, result: &str, detail: &str, extra: Value) -> u64 {
        self.record_with(job, gate, result, detail, |_| extra)
    }

    /// `record`, with the extra keys made from the rows that are there. The rows are read under
    /// the lock of the append, so no other row comes between.
    pub fn record_with(
        &self,
        job: &str,
        gate: &str,
        result: &str,
        detail: &str,
        extra: impl FnOnce(&[Value]) -> Value,
    ) -> u64 {
        let _ = fs::create_dir_all(&self.gate);
        let _lock = self.lock();
        let intact = self.hold_seal();
        let led = self.ledger();
        let seq = led.len() as u64;
        let mut row = json!({"ts": now(), "job": job, "gate": gate, "result": result, "detail": detail, "seq": seq});
        if let (Value::Object(r), Value::Object(e)) = (&mut row, extra(&led)) {
            for (k, v) in e {
                if !v.is_null() {
                    r.insert(k, v);
                }
            }
        }
        let _ = fs::create_dir_all(&self.gate);
        if let Ok(mut f) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.ledger_path())
        {
            let _ = writeln!(f, "{}", row);
        }
        if intact {
            self.reseal();
        }
        seq
    }

    /// Where the tamper seal lives: outside the project, so a write that slips past the
    /// permission deny and the hook into `.checkpoint/` still breaks the seal.
    pub fn seal_path(&self) -> PathBuf {
        let key = sha_str(&self.root.display().to_string());
        own_home(SEAL_DIR).join(&key[..16])
    }

    fn digest(&self) -> String {
        let mut h = Sha256::new();
        h.update(fs::read(self.main_path()).unwrap_or_default());
        h.update([0u8]);
        h.update(fs::read(self.ledger_path()).unwrap_or_default());
        for p in self.sealed() {
            h.update([0u8]);
            h.update(self.rel(&p).as_bytes());
            h.update([0u8]);
            h.update(fs::read(&p).unwrap_or_default());
        }
        hex(&h.finalize())
    }

    /// The files the seal covers besides `state.json` and the ledger, where they exist: the
    /// streams, the features set aside, the desk and the ladder.
    fn sealed(&self) -> Vec<PathBuf> {
        let mut all = self.streams();
        all.extend(self.states_in(SHELF));
        all.extend([DESK, LADDER].map(|f| self.gate.join(f)));
        all.retain(|p| p.exists());
        all
    }

    /// Record the current state and ledger as lmc's own writes. The seal holds the digest of
    /// both, then the hash of the state and of each ledger row, so a broken seal can name what
    /// changed.
    pub fn reseal(&self) {
        let p = self.seal_path();
        if let Some(d) = p.parent() {
            let _ = fs::create_dir_all(d);
        }
        let mut seal = vec![
            self.digest(),
            sha_file(&self.main_path()).unwrap_or_default(),
        ];
        let ledger = fs::read_to_string(self.ledger_path()).unwrap_or_default();
        seal.extend(ledger.lines().map(sha_str));
        let _ = fs::write(p, seal.join("\n") + "\n");
    }

    /// `Some(reason)` when state or ledger changed outside lmc. A broken seal stays broken (lmc's
    /// own writes do not heal it) until the human accepts the current state.
    pub fn broken_seal(&self) -> Option<String> {
        // No other call writes where lmc has never run, and a lock has no folder there.
        let _lock = self.gate.is_dir().then(|| self.lock());
        self.seal_problem()
    }

    /// `true` when the seal is intact. A broken seal keeps the reason it was found with: lmc's
    /// own writes after it must not show up as changes outside lmc.
    fn hold_seal(&self) -> bool {
        let Some(why) = self.seal_problem() else {
            return true;
        };
        let p = self.seal_path();
        let seal = fs::read_to_string(&p).unwrap_or_default();
        if !seal.lines().any(|l| l.starts_with(BROKEN)) {
            let first = seal.lines().next().unwrap_or_default();
            if let Some(d) = p.parent() {
                let _ = fs::create_dir_all(d);
            }
            let _ = fs::write(&p, format!("{first}\n{BROKEN}{why}\n"));
        }
        false
    }

    fn seal_problem(&self) -> Option<String> {
        if !self.main_path().exists() && self.sealed().is_empty() {
            return None;
        }
        let seal = match fs::read_to_string(self.seal_path()) {
            Ok(s) => s,
            Err(_) => {
                return Some(
                    ".checkpoint/ has no seal: it was created or restored outside lmc".into(),
                )
            }
        };
        let mut lines = seal.lines();
        if lines.next().map(str::trim) == Some(self.digest().as_str()) {
            return None;
        }
        if let Some(why) = seal.lines().find_map(|l| l.strip_prefix(BROKEN)) {
            return Some(why.to_string());
        }
        let what = match lines.next() {
            Some(state) => self.seal_diff(state, lines.collect()),
            None => "state or ledger edited by hand or by a tool".into(),
        };
        Some(format!(".checkpoint/ changed outside lmc: {what}"))
    }

    /// What differs from the sealed state and ledger: the state, the first edited ledger row,
    /// rows added at the end or rows removed.
    fn seal_diff(&self, state: &str, rows: Vec<&str>) -> String {
        let mut what = vec![];
        if sha_file(&self.main_path()).as_deref() != Some(state) {
            what.push("state.json was edited".to_string());
        }
        let ledger = fs::read_to_string(self.ledger_path()).unwrap_or_default();
        let now: Vec<&str> = ledger.lines().collect();
        let name = |i: usize| {
            let r: Value = serde_json::from_str(now[i]).unwrap_or(Value::Null);
            let seq = r["seq"]
                .as_u64()
                .map_or(format!("{}", i + 1), |s| s.to_string());
            match r["gate"].as_str() {
                Some(g) => format!("seq {seq} ({g})"),
                None => format!("line {}", i + 1),
            }
        };
        if let Some(i) = (0..now.len().min(rows.len())).find(|&i| sha_str(now[i]) != rows[i]) {
            what.push(format!("ledger row {} was edited", name(i)));
        } else if now.len() > rows.len() {
            let added = now.len() - rows.len();
            what.push(format!(
                "{added} ledger {} added, from {}",
                if added == 1 { "row was" } else { "rows were" },
                name(rows.len())
            ));
        } else if now.len() < rows.len() {
            let gone = rows.len() - now.len();
            what.push(format!(
                "{gone} ledger {} removed from the end",
                if gone == 1 { "row was" } else { "rows were" }
            ));
        }
        if what.is_empty() {
            "state or ledger edited by hand or by a tool".into()
        } else {
            what.join("; ")
        }
    }
    /// `git` in the session's checkout.
    pub fn git(&self, args: &[&str]) -> Option<String> {
        self.git_in(&self.root, args)
    }

    /// `git` in `dir`: the session's checkout, or the feature's worktree.
    pub fn git_in(&self, dir: &Path, args: &[&str]) -> Option<String> {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// The file names a git command prints, as they are on disk.
    pub fn names(&self, args: &[&str]) -> Option<BTreeSet<String>> {
        let all = [&["-c", "core.quotepath=false"], args].concat();
        let out = self.git_in(&self.tree, &all)?;
        let names = out.lines().filter(|l| !l.is_empty());
        Some(names.map(String::from).collect())
    }

    /// Every path git reports as changed, deleted or new where the feature's code is, relative
    /// to the project root, with untracked files listed one by one. Empty when the project is
    /// not a git repository.
    pub fn dirty(&self) -> Vec<String> {
        self.dirty_in(&self.tree)
    }

    /// The same for `dir`: the session's checkout, or the feature's worktree.
    pub fn dirty_in(&self, dir: &Path) -> Vec<String> {
        let (Some(status), Some(prefix)) = (
            self.git_in(
                dir,
                &[
                    "-c",
                    "core.quotepath=false",
                    "status",
                    "--porcelain",
                    "--untracked-files=all",
                ],
            ),
            self.git_in(dir, &["rev-parse", "--show-prefix"]),
        ) else {
            return vec![];
        };
        // Porcelain paths are relative to the repository root, which can lie above the project.
        let prefix = prefix.trim();
        status
            .lines()
            .filter_map(|l| l.get(3..))
            .map(|p| {
                p.rsplit(" -> ")
                    .next()
                    .unwrap_or(p)
                    .trim()
                    .trim_matches('"')
            })
            .filter_map(|p| p.strip_prefix(prefix))
            .filter(|p| !p.is_empty())
            .map(String::from)
            .collect()
    }

    /// The branch the feature's code is on: `HEAD` when it is on none.
    pub fn branch(&self) -> Option<String> {
        self.git_in(&self.tree, &["rev-parse", "--abbrev-ref", "HEAD"])
            .map(|b| b.trim().to_string())
    }

    /// True when `tip` holds the commit `commit`.
    pub fn within(&self, commit: &str, tip: &str) -> bool {
        self.git_in(&self.tree, &["merge-base", "--is-ancestor", commit, tip])
            .is_some()
    }

    /// The commit the feature's code is at.
    pub fn head(&self) -> Option<String> {
        self.git_in(&self.tree, &["rev-parse", "--short", "HEAD"])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

/// The text of a state file of lmc's own.
fn own_text<T: Serialize>(value: &T) -> String {
    serde_json::to_string_pretty(value).expect("lmc's own state serialises") + "\n"
}

/// A short-lived lock so parallel hooks never see a write and its reseal apart.
pub struct Lock(PathBuf);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl Ctx {
    pub fn lock(&self) -> Option<Lock> {
        let p = self.gate.join(".lock");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&p)
                .is_ok()
            {
                return Some(Lock(p));
            }
            let stale = fs::metadata(&p)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age.as_secs() > 10);
            if stale {
                let _ = fs::remove_file(&p);
                continue;
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

/// The rows of the feature `slug` in the whole ledger `led` (`Ctx::ledger_of`).
pub fn rows_of(led: &[Value], slug: &str) -> Vec<Value> {
    let mut own: Vec<Value> = led.iter().filter(|r| r["job"] == slug).cloned().collect();
    let start = own.iter().rposition(|r| r["gate"] == "init").unwrap_or(0);
    own.split_off(start)
}

/// The last row of `gate` for `task` with seq greater than `after`.
pub fn last<'a>(
    ledger: &'a [Value],
    gate: &str,
    task: &str,
    after: Option<u64>,
) -> Option<&'a Value> {
    ledger.iter().rev().find(|r| {
        r["gate"] == gate
            && r["task"] == task
            && after.is_none_or(|a| r["seq"].as_u64().unwrap_or(0) > a)
    })
}

pub fn sha_file(p: &Path) -> Option<String> {
    fs::read(p).ok().map(|b| hex(&Sha256::digest(&b)))
}

pub fn sha_str(s: &str) -> String {
    hex(&Sha256::digest(s.as_bytes()))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// `text` in at most `max` characters: whole when it fits, or else cut at a word and ended with
/// an ellipsis. Never cut inside a word when a word boundary exists.
pub fn clip_words(text: &str, max: usize) -> String {
    let t = text.trim();
    let chars: Vec<char> = t.chars().collect();
    if chars.len() <= max {
        return t.to_string();
    }
    let head: String = chars[..max.saturating_sub(1)].iter().collect();
    let cut = if chars[max.saturating_sub(1)].is_whitespace() {
        head.len()
    } else {
        head.rfind(char::is_whitespace).unwrap_or(head.len())
    };
    let kept = head[..cut].trim_end_matches(|c: char| c.is_whitespace() || ",;:([".contains(c));
    format!("{kept}…")
}

/// The ASCII letters a lowercase Latin letter with an accent stands for in a slug: `ü` is `u`.
fn fold(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'œ' => "oe",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' => "s",
        'ß' => "ss",
        'ţ' | 'ť' | 'ŧ' => "t",
        'þ' => "th",
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        _ => return None,
    })
}

/// A slug of at most `max` characters, cut at a word boundary when one fits.
pub fn slugify(text: &str, max: usize) -> String {
    let mut s = String::new();
    // An accent is dropped, not the letter under it, whether the letter is one character (`ü`) or
    // a letter and a combining mark, as macOS writes a file name.
    let folded: String = text
        .to_lowercase()
        .chars()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(|c| fold(c).map_or(c.to_string(), String::from))
        .collect();
    for word in folded
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        if s.is_empty() {
            s = word.chars().take(max).collect();
        } else if s.len() + 1 + word.len() <= max {
            s.push('-');
            s.push_str(word);
        } else {
            break;
        }
    }
    if s.is_empty() {
        "feature".into()
    } else {
        s
    }
}

/// UTC timestamp `YYYY-MM-DDTHH:MM:SSZ` without a date crate (Howard Hinnant's civil-from-days).
pub fn now() -> String {
    iso(epoch())
}

/// Seconds since the Unix epoch.
pub fn epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// When `p` was last changed, in seconds since the Unix epoch.
pub fn modified(p: &Path) -> Option<i64> {
    let at = fs::metadata(p).and_then(|m| m.modified()).ok()?;
    Some(at.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64)
}

/// `secs` since the Unix epoch as the UTC timestamp `now` writes.
pub fn iso(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// The seconds since the Unix epoch of a timestamp `now` wrote, or of a date `YYYY-MM-DD`.
pub fn secs(ts: &str) -> Option<i64> {
    let n = |at: usize, len: usize| ts.get(at..at + len)?.parse::<i64>().ok();
    let (y, m, d) = (n(0, 4)?, n(5, 2)?, n(8, 2)?);
    let clock = if ts.len() > 10 {
        n(11, 2)? * 3600 + n(14, 2)? * 60 + n(17, 2)?
    } else {
        0
    };
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86_400 + clock)
}

/// Kill every process of the group `pgid`: the shell and whatever it started.
#[cfg(unix)]
fn kill_group(pgid: u32) {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    if let Ok(pgid) = i32::try_from(pgid) {
        // SIGKILL to the negative id reaches the whole group. A group that is gone is no error.
        unsafe {
            kill(-pgid, 9);
        }
    }
}

#[cfg(not(unix))]
fn kill_group(_pgid: u32) {}

/// The number `command` prints, or why there is none.
pub fn read_number(dir: &Path, command: &str) -> Result<f64, String> {
    let (code, out) = run_shell(dir, command, 600);
    let value = out.trim().parse().ok().filter(|_| code == 0);
    value.ok_or_else(|| {
        format!(
            "`{command}` printed no number (exit {code}): {}",
            tail(&out, 3)
        )
    })
}

/// Run a shell command in the project root with a timeout; returns (exit code, combined output).
///
/// The output is what a terminal would show: stdout and stderr in one stream, in the order the
/// command wrote them (`exec 2>&1` before the command). A check that prints its reason to stdout
/// and a test runner that writes to stderr both end up where they were written, so the end of
/// the output is the end of the run, not the end of stderr.
///
/// The shell runs in a process group of its own. On timeout the whole group is killed, not only
/// `sh`: a command such as `sleep 1; sleep 20` would otherwise keep the output open, and lmc would
/// wait for it past the limit. Output that is still open once the limit is past is not waited for.
pub fn run_shell(root: &Path, command: &str, timeout_s: u64) -> (i32, String) {
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg(format!("exec 2>&1\n{command}"))
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (127, format!("could not start sh: {e}")),
    };
    let (tx, rx) = mpsc::channel::<(usize, String)>();
    fn reader(
        i: usize,
        s: Option<impl std::io::Read + Send + 'static>,
        tx: mpsc::Sender<(usize, String)>,
    ) {
        std::thread::spawn(move || {
            let mut buf = String::new();
            if let Some(mut s) = s {
                let _ = s.read_to_string(&mut buf);
            }
            let _ = tx.send((i, buf));
        });
    }
    reader(0, child.stdout.take(), tx.clone());
    reader(1, child.stderr.take(), tx);
    let deadline = Instant::now() + Duration::from_secs(timeout_s);
    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code().unwrap_or(1),
            Ok(None) if Instant::now() >= deadline => {
                kill_group(child.id());
                let _ = child.kill();
                let _ = child.wait();
                break 124;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break 1,
        }
    };
    // A process the shell left behind may hold the output open: wait for it until the limit at
    // most, then kill the group and give it a moment to close.
    let mut parts = [String::new(), String::new()];
    let mut got = 0;
    let mut killed = code == 124;
    let mut until = if killed {
        Instant::now() + Duration::from_secs(2)
    } else {
        deadline.max(Instant::now() + Duration::from_millis(200))
    };
    while got < 2 {
        match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok((i, buf)) => {
                parts[i] = buf;
                got += 1;
            }
            Err(mpsc::RecvTimeoutError::Timeout) if !killed => {
                kill_group(child.id());
                killed = true;
                until = Instant::now() + Duration::from_secs(2);
            }
            Err(_) => break,
        }
    }
    let [mut text, err] = parts;
    text.push_str(&err);
    if code == 124 {
        text.push_str(&format!("\ntimed out after {timeout_s}s"));
    }
    (code, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secs_reads_what_iso_writes() {
        for at in [0, 951_782_400, 1_709_251_199, 1_797_033_600, 4_102_444_799] {
            assert_eq!(secs(&iso(at)), Some(at), "{}", iso(at));
        }
        assert_eq!(secs("2026-03-02"), secs("2026-03-02T00:00:00Z"));
        assert_eq!(secs("soon"), None);
    }
}
