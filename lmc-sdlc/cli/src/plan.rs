//! plan.json: the model, structural validation, and the deterministic ambiguity finder.

use crate::ctx::{iso, secs, sha_str, Answer, GATE};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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
    /// A rule that limits the whole change (which files, tools or languages are allowed). No task
    /// cites it: every worker is shown it, the final checks test it once, and the FINAL review
    /// judges it once.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub global: bool,
    /// How the requirement is proven: one of `MODES`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<String>,
    /// For `human`: what the human looks at and what counts as good, in one sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judged_by: Option<String>,
    /// What users or support must be told: documentation, a change note, a support reply.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collateral: bool,
}

impl Req {
    pub fn by_human(&self) -> bool {
        self.verify.as_deref() == Some("human")
    }

    /// True when something other than a check proves the requirement.
    pub fn hard(&self) -> bool {
        self.verify.as_deref().is_some_and(|m| m != "check")
    }

    /// The stretch question's requirement: its `spec` names the stretch (`Stretch S1`).
    pub fn stretch(&self) -> bool {
        STRETCH_REQ.is_match(&self.spec)
    }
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
    /// `human`: the human does this step themselves, such as an irreversible action the plan
    /// denies to agents. lmc asks them, then runs the check; no worker is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// Why no agent can do a `human` step: one of `HUMAN_REASONS`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_reason: Option<String>,
    /// `external`: what the task changes is outside every repository (a worktree, a table, a
    /// service), so it may list no file and its check is the proof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<String>,
    /// The path of a second repository the task works in. `files` are relative to it, and the
    /// worker gets a worktree there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// A step of the human that waits for no agent: lmc asks it with the first workers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lead: bool,
    /// Files the check writes, such as a screenshot or a report. A passing check must leave each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    /// A batch task builds one item: its line of the spec's list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// An experiment task builds one variant: its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

impl Task {
    pub fn by_human(&self) -> bool {
        self.by.as_deref() == Some("human")
    }

    /// Why the step is the human's, in words. Empty for a plan that states no reason.
    pub fn why_human(&self) -> &'static str {
        HUMAN_REASONS
            .iter()
            .find(|(k, _)| self.human_reason.as_deref() == Some(k))
            .map_or("", |(_, why)| why)
    }

    /// True when what the task does is outside every repository.
    pub fn external(&self) -> bool {
        self.effects.as_deref() == Some(EXTERNAL)
    }
}

/// Why a step is the human's and no agent's, and how the human reads it.
const HUMAN_REASONS: [(&str, &str); 5] = [
    ("denied", "a rule denies it to every agent"),
    ("physical-device", "it needs your device"),
    ("personal-account", "it needs your own account"),
    ("purchase", "it spends money"),
    ("judgement", "it needs your judgement"),
];
const EXTERNAL: &str = "external";

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Irreversible {
    pub action: String,
    #[serde(default)]
    pub rule: Option<String>,
    /// The task that performs the action: an id, or null when no task of the plan does. The
    /// planner must say which (`None` here is a missing field).
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    pub task: Option<Option<String>>,
}

impl Irreversible {
    /// The rule as written, when there is one.
    pub fn rule_text(&self) -> Option<&str> {
        self.rule
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty())
    }

    /// The id of the task that performs the action, when a task does.
    pub fn task_id(&self) -> Option<&str> {
        self.task.as_ref().and_then(|t| t.as_deref())
    }
}

/// A field that was written, even as null: `Some(None)` for null, `None` only when it is absent.
fn stated<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

/// The rule of an irreversible action: `deny` or `ask`, and the Claude Code permission rule that
/// names the tool call (`Bash(rm exports/legacy-*)`, `mcp__claude_ai_Gmail__send_message`).
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub mode: String,
    pub tool: String,
    pub spec: Option<String>,
}

static RULE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(deny|ask)\s+([A-Za-z][\w*-]*)(?:\((.+)\))?$").unwrap());
const RULE_FORM: &str = "write it as `deny <permission rule>` or `ask <permission rule>`, where the permission rule \
     is a Claude Code tool rule that names the tool call, such as `deny Bash(rm exports/legacy-*)` or \
     `ask mcp__claude_ai_Gmail__send_message`";

impl Rule {
    pub fn parse(text: &str) -> Result<Rule, String> {
        let m = RULE
            .captures(text.trim())
            .ok_or_else(|| format!("rule {text:?} is not a rule lmc can enforce: {RULE_FORM}"))?;
        let rule = Rule {
            mode: m[1].to_string(),
            tool: m[2].to_string(),
            spec: m.get(3).map(|s| s.as_str().trim().to_string()),
        };
        // A Bash rule with no command text would stop every shell call, lmc's own included.
        let literal = rule
            .spec
            .as_deref()
            .is_some_and(|s| s.chars().any(|c| !"*: \t".contains(c)));
        if rule.tool == "Bash" && !literal {
            return Err(format!(
                "rule {text:?} names no command: a Bash rule needs the command it stops, such as `Bash(rm exports/legacy-*)`"
            ));
        }
        Ok(rule)
    }

    /// The rule as `.claude/settings.json` holds it under `permissions.deny` or `permissions.ask`.
    pub fn permission(&self) -> String {
        match &self.spec {
            Some(s) => format!("{}({s})", self.tool),
            None => self.tool.clone(),
        }
    }

    /// True when a call of `tool` is the call this rule names. `segments` are the commands of a
    /// Bash call. A Bash rule is read as Claude Code reads it (`prefix:*`, `*` as a wildcard), and
    /// a rule with no wildcard also stops a longer command that starts with its text. A rule with
    /// a specifier for another tool is left to Claude Code's own permission check.
    pub fn stops(&self, tool: &str, segments: &[&str]) -> bool {
        if self.tool != "Bash" {
            let named = if self.tool.contains('*') {
                glob(&self.tool).is_match(tool)
            } else {
                tool == self.tool
                    || (self.tool.starts_with("mcp__")
                        && tool.starts_with(&format!("{}__", self.tool)))
            };
            return named && self.spec.is_none();
        }
        let Some(spec) = self.spec.as_deref().filter(|_| tool == "Bash") else {
            return false;
        };
        let prefix = |p: &str, seg: &str| seg == p || seg.starts_with(&format!("{p} "));
        let matches = |spec: &str, seg: &str| match spec.strip_suffix(":*") {
            Some(p) => seg.starts_with(p.trim_end()),
            None if spec.contains('*') => {
                glob(spec).is_match(seg)
                    || spec
                        .strip_suffix(" *")
                        .is_some_and(|p| !p.contains('*') && seg == p)
            }
            None => prefix(spec, seg),
        };
        // The same command spelled another way is the same command: `sh x.sh`, `bash x.sh`,
        // `./x.sh` and `/abs/path/x.sh` all run `x.sh`, and `python -m m` runs `python3 -m m`.
        let (body, tail) = spec.strip_suffix(":*").map_or((spec, ""), |b| (b, ":*"));
        let body = spoken(body, "");
        let first = body.split(' ').next().unwrap_or("");
        let head = format!("{body}{tail}");
        segments
            .iter()
            .any(|seg| matches(spec, seg) || matches(&head, &spoken(seg, first)))
    }
}

/// Programs that run the command after them: a rule names the command, not how it was started.
const RUNNERS: &[&str] = &[
    "sh", "bash", "zsh", "dash", "ksh", "exec", "command", "nohup", "python", "python3", "node",
    "perl", "ruby",
];

/// `cmd` in one spelling: single spaces, no leading runner, no leading `./`, and a path whose
/// tail is the rule's own command (`first`) written as the rule writes it.
fn spoken(cmd: &str, first: &str) -> String {
    let mut w: Vec<&str> = cmd.split_whitespace().collect();
    while w.len() > 1 && RUNNERS.contains(&w[0].rsplit('/').next().unwrap_or(w[0])) {
        w.remove(0);
    }
    if let Some(f) = w.first_mut() {
        while let Some(rest) = f.strip_prefix("./") {
            *f = rest;
        }
        if !first.is_empty() && f.contains('/') && f.ends_with(&format!("/{first}")) {
            *f = first;
        }
    }
    w.join(" ")
}

/// `pattern` with `*` as "anything", anchored at both ends.
fn glob(pattern: &str) -> Regex {
    let body = pattern
        .split('*')
        .map(regex::escape)
        .collect::<Vec<_>>()
        .join(".*");
    Regex::new(&format!("(?s)^{body}$")).expect("an escaped pattern is valid")
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct PlanQuestion {
    pub id: String,
    /// What the human reads above the question: one or two words, 12 characters or fewer.
    #[serde(default)]
    pub header: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub options: Vec<String>,
    /// Each option is behaviour the plan could build and a criterion could tell apart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub testable: bool,
}

/// One obstacle between the spec and a finished build, and the pile it belongs to.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Pile {
    #[serde(default)]
    pub pile: String,
    #[serde(default)]
    pub text: String,
    /// `real`: the human's lead step. `verification`: the task that builds the missing check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// `inherited`: the question that asks the human to keep or drop the step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// `inherited`: the check that can replace the step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    /// `inherited`: what `Drop` takes out of the plan: requirement ids, task ids, `F<n>` for a
    /// final check, or the `action` of an irreversible action.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drops: Vec<String>,
    /// `inherited`: the human's answer, once they gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Ambition {
    /// What the spec asks for, in one sentence.
    #[serde(default)]
    pub ask: String,
    #[serde(default)]
    pub piles: Vec<Pile>,
}

/// The model and effort of a plan that names none.
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
pub const DEFAULT_EFFORT: &str = "medium";
const KINDS: [&str; 3] = ["feature", "batch", "experiment"];
/// The verify modes: how one requirement is proven.
pub const MODES: [&str; 4] = ["check", "exposure", "signal", "human"];
/// The piles, and the heading the human reads each under.
const PILES: [(&str, &str); 3] = [
    ("real", "Starts now, yours"),
    ("inherited", "Process steps dropped"),
    ("verification", "Checks built first"),
];
const KEEP: &str = "Keep";
const DROP: &str = "Drop";
const REPLACE: &str = "Replace with a check";
/// The first option of the stretch question.
const AS_SPECIFIED: &str = "As specified";
const NO_COLLATERAL: &str = "No collateral:";
static STRETCH_REQ: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bStretch S\d+\b").unwrap());

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Plan {
    #[serde(default)]
    pub title: String,
    /// One of `KINDS`. The human chooses it; without it the plan is a feature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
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
    /// The project's own suite or build, as it exists before this work: lmc runs it once after
    /// approval, before the first task, and it must pass on the project as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<BaselineCheck>,
    /// True when a user can observe the change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_facing: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ambition: Option<Ambition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exposure: Option<Exposure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<Keep>,
    /// A batch: the items of the spec that the plan leaves out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triage: Option<Triage>,
    /// An experiment: the answers it builds, and the stages that decide between them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<Variant>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub funnel: Vec<Stage>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Variant {
    pub id: String,
    #[serde(default)]
    pub hypothesis: String,
}

/// One stage of an experiment's funnel: `advance` variants go on from it.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Stage {
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub due: String,
    #[serde(default)]
    pub advance: usize,
    /// People outside the team see the variants in this stage.
    #[serde(default)]
    pub users: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank_by: Option<String>,
    #[serde(default)]
    pub criteria: Vec<Criterion>,
}

/// `pass`: the human answers Pass or Fail. `number`: a reading is compared with `threshold`.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Criterion {
    pub id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<String>,
    /// A command that prints the reading as one number. Without it lmc asks the human.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Triage {
    #[serde(default)]
    pub out: Vec<Out>,
}

/// An item a batch leaves out: its line of the spec, why, and its quadrant of the routing grid.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Out {
    #[serde(default)]
    pub item: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub quadrant: String,
}

/// How the change reaches its first users. lmc runs the two checks at verify (`X1`, `X2`) and
/// never runs `kill`: that command is the human's.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Exposure {
    #[serde(default)]
    pub flag: String,
    #[serde(default)]
    pub cohort: String,
    #[serde(default)]
    pub off_check: String,
    #[serde(default)]
    pub on_check: String,
    #[serde(default)]
    pub kill: String,
}

/// The rule that decides whether the change stays, and the tasks that take it out when not.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Keep {
    #[serde(default)]
    pub metric: String,
    #[serde(default)]
    pub threshold: String,
    #[serde(default)]
    pub decide_by: String,
    /// A command that prints the metric as one number. Without it lmc asks the human.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<String>,
    #[serde(default)]
    pub removal: Removal,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Removal {
    #[serde(default)]
    pub tasks: Vec<Task>,
}

static THRESHOLD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(>=|>|<=|<)\s*(-?\d+(?:\.\d+)?)$").unwrap());

/// True when `value` meets `threshold` (`>= 0.3`). `None`: the threshold is no comparison.
pub fn meets(threshold: &str, value: f64) -> Option<bool> {
    let c = THRESHOLD.captures(threshold.trim())?;
    let limit: f64 = c[2].parse().ok()?;
    Some(match &c[1] {
        ">=" => value >= limit,
        ">" => value > limit,
        "<=" => value <= limit,
        _ => value < limit,
    })
}

/// The first second of `date`, a calendar date (`2026-12-19`).
pub fn day(date: &str) -> Option<i64> {
    let at = secs(date).filter(|_| date.len() == 10)?;
    (iso(at)[..10] == *date).then_some(at)
}

impl Keep {
    pub fn met(&self, value: f64) -> Option<bool> {
        meets(&self.threshold, value)
    }

    pub fn due(&self) -> Option<i64> {
        day(&self.decide_by)
    }
}

/// The plan's `baseline`: a command and an optional timeout, as a task declares its check.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct BaselineCheck {
    #[serde(default)]
    pub check: String,
    #[serde(default)]
    pub timeout: Option<u64>,
}

impl Plan {
    pub fn task(&self, id: &str) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }

    pub fn is_batch(&self) -> bool {
        self.kind.as_deref() == Some("batch")
    }

    pub fn is_experiment(&self) -> bool {
        self.kind.as_deref() == Some("experiment")
    }

    /// The plan without the tasks a batch ejected, and without the requirements only they cite.
    pub fn without(mut self, ids: &[String]) -> Plan {
        if !ids.is_empty() {
            self.tasks.retain(|t| !ids.contains(&t.id));
            let tasks = &self.tasks;
            self.requirements
                .retain(|r| r.global || tasks.iter().any(|t| t.req.contains(&r.id)));
        }
        self
    }

    /// The plan with the steps `ids`, which the human handed to an agent, as workers' tasks.
    pub fn handed(mut self, ids: &BTreeSet<String>) -> Plan {
        for t in self.tasks.iter_mut().filter(|t| ids.contains(&t.id)) {
            t.by = None;
            t.human_reason = None;
            t.lead = false;
        }
        self
    }

    pub fn tier(&self) -> i64 {
        self.tier.unwrap_or(1)
    }

    /// The plan that takes the change out: the removal tasks of `keep` as its tasks, under the
    /// same tier, final checks and irreversible actions. One requirement stands for the removal.
    pub fn removal(mut self) -> Plan {
        let Some(keep) = self.keep.take() else {
            return self;
        };
        self.requirements = vec![Req {
            id: "R1".into(),
            text: format!(
                "{} is removed: {} did not reach {}",
                self.title, keep.metric, keep.threshold
            ),
            verify: Some("check".into()),
            ..Default::default()
        }];
        self.tasks = keep.removal.tasks;
        for t in &mut self.tasks {
            t.req = vec!["R1".into()];
        }
        self.exposure = None;
        self.baseline = None;
        self.ambition = None;
        self.questions.clear();
        self
    }

    /// True when something other than a check proves one of the requirements.
    pub fn hard(&self) -> bool {
        self.requirements.iter().any(Req::hard)
    }

    /// How many requirements each verify mode proves, and the quadrant of the routing grid that
    /// the tier and the modes give: `Verify: 2 check, 1 human. Route: human time (high risk, hard
    /// to verify).` `None` for a plan of 0.6, which states no mode.
    pub fn routing(&self) -> Option<String> {
        let count = |m: &str| {
            let of = |r: &&Req| r.verify.as_deref() == Some(m);
            self.requirements.iter().filter(of).count()
        };
        let modes: Vec<String> = MODES
            .iter()
            .map(|m| (m, count(m)))
            .filter(|(_, c)| *c > 0)
            .map(|(m, c)| format!("{c} {m}"))
            .collect();
        let route = match (self.tier() >= 2, self.hard()) {
            (false, false) => "batch (low risk, easy to verify)",
            (false, true) => "ship small (low risk, hard to verify)",
            (true, false) => "review evidence (high risk, easy to verify)",
            (true, true) => "human time (high risk, hard to verify)",
        };
        (!modes.is_empty()).then(|| format!("Verify: {}. Route: {route}.", modes.join(", ")))
    }

    /// The piles as the human reads them: each heading that has entries, and its lines. An
    /// inherited step is listed once the human dropped or replaced it.
    pub fn piles(&self) -> Vec<(&'static str, Vec<String>)> {
        let entries = self.ambition.as_ref().map_or(&[][..], |a| &a.piles);
        let line = |x: &Pile| match (x.pile.as_str(), x.answer.as_deref(), &x.task) {
            ("inherited", Some(DROP), _) => Some(x.text.clone()),
            ("inherited", Some(REPLACE), _) => Some(format!(
                "{} (replaced with the check `{}`)",
                x.text,
                x.check.as_deref().unwrap_or_default()
            )),
            ("inherited", ..) => None,
            (_, _, Some(t)) => Some(format!("{} ({t})", x.text)),
            _ => Some(x.text.clone()),
        };
        PILES
            .iter()
            .map(|(pile, heading)| {
                let of = entries.iter().filter(|x| x.pile == *pile);
                (*heading, of.filter_map(line).collect::<Vec<_>>())
            })
            .filter(|(_, lines)| !lines.is_empty())
            .collect()
    }

    /// The plan's claim: every file of this repository a task may touch, once.
    pub fn files(&self) -> Vec<String> {
        let here = self.tasks.iter().filter(|t| t.repo.is_none());
        let all: BTreeSet<&String> = here.flat_map(|t| &t.files).collect();
        all.into_iter().cloned().collect()
    }
}

/// One option of a question: the label the human picks, what it means, and the answer lmc
/// records when it is picked.
#[derive(Serialize, Clone, Debug)]
pub struct Choice {
    pub label: String,
    pub description: String,
    pub answer: String,
}

/// A question for the human: from the planner, or derived from the plan's structure. `id` is what
/// the answer is recorded under; `header` is what the human reads above the question.
#[derive(Serialize, Clone, Debug)]
pub struct Question {
    pub id: String,
    pub kind: String,
    pub header: String,
    pub text: String,
    pub options: Vec<Choice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

/// The longest option label AskUserQuestion shows well.
pub(crate) const LABEL_MAX: usize = 40;
/// A label cut where a phrase ends keeps at least this much of the option.
const LABEL_MIN: usize = 12;

/// An option as a label of at most `LABEL_MAX` characters that reads as a whole phrase: the option
/// itself when it fits, or else cut where a phrase ends, or else at a word. Never inside a word.
pub fn label(option: &str) -> String {
    let o = option.trim();
    let chars: Vec<char> = o.chars().collect();
    if chars.len() <= LABEL_MAX {
        return o.to_string();
    }
    let head: String = chars[..LABEL_MAX].iter().collect();
    let phrase = [" (", ", ", "; ", ": ", ". ", " - ", " — "]
        .iter()
        .filter_map(|b| head.rfind(b))
        .max();
    if let Some(i) = phrase {
        let mut cut = head[..i].trim_end();
        // Never end inside a bracket: `order (code point` reads worse than `order`.
        while cut.matches('(').count() > cut.matches(')').count() {
            cut = cut[..cut.rfind('(').unwrap_or(0)].trim_end();
        }
        if cut.chars().count() >= LABEL_MIN {
            return cut.to_string();
        }
    }
    let head: String = chars[..LABEL_MAX - 1].iter().collect();
    let cut = if chars[LABEL_MAX - 1].is_whitespace() {
        head.len()
    } else {
        head.rfind(char::is_whitespace).unwrap_or(head.len())
    };
    format!("{}…", head[..cut].trim_end())
}

/// The longest header AskUserQuestion shows.
pub(crate) const HEADER_MAX: usize = 12;

/// The header of a planner question: the planner's own, cut to whole words that fit, or else
/// `Question`. Never the id (`Q1`), which tells the human nothing.
fn header(q: &PlanQuestion) -> String {
    let mut out = String::new();
    for word in q.header.as_deref().unwrap_or("").split_whitespace() {
        let len = out.chars().count() + word.chars().count() + usize::from(!out.is_empty());
        if len > HEADER_MAX {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.is_empty() {
        "Question".into()
    } else {
        out
    }
}

/// The planner's options as choices: a short label, the full option as its description when the
/// label had to be cut (a description that only repeats the label is left empty), and the full
/// option as the recorded answer. Labels are unique within a question.
fn choices(options: &[String]) -> Vec<Choice> {
    let mut seen = HashSet::new();
    options
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let mut l = label(o);
            if !seen.insert(l.clone()) {
                let short: String = l.chars().take(LABEL_MAX - 4).collect();
                l = format!("{short} ({})", i + 1);
                seen.insert(l.clone());
            }
            let full = o.trim().to_string();
            Choice {
                description: if l == full {
                    String::new()
                } else {
                    full.clone()
                },
                label: l,
                answer: full,
            }
        })
        .collect()
}

static PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(TBD|TODO|FIXME)\b|\?\?\?").unwrap());
/// The commands of a shell line, split as the PreToolUse hook splits a Bash call.
static SEGMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"&&|\|\||[;&|\n]").unwrap());
static NULL_CHECK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(true|:|exit 0|echo\b.*)\s*$").unwrap());
/// True for a command that is a placeholder or proves nothing.
pub fn no_check(cmd: &str) -> bool {
    PLACEHOLDER.is_match(cmd) || NULL_CHECK.is_match(cmd)
}

/// `R1`, or `P1` when the spec numbers its own rules with `R`.
static RID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[RP]\d+$").unwrap());
static TID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^T\d+$").unwrap());
static QID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^Q\d+$").unwrap());
/// A final check, as plan.md numbers it.
static FID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^F\d+$").unwrap());

/// Parse plan.json text. A parse failure is a planner error, not a refusal.
pub fn parse(text: &str) -> Result<Plan, String> {
    serde_json::from_str(text).map_err(|e| format!("plan.json does not parse: {e}"))
}

/// The irreversible actions whose rule stops `cmd`, a command lmc runs itself, each with true
/// when the rule denies it.
fn stopped<'a>(p: &'a Plan, cmd: &str) -> Vec<(&'a str, bool)> {
    let mut segments: Vec<&str> = SEGMENT
        .split(cmd)
        .map(|s| s.trim_matches(|c: char| c.is_whitespace() || "(){}".contains(c)))
        .filter(|s| !s.is_empty())
        .collect();
    segments.push(cmd);
    p.irreversible
        .iter()
        .filter_map(|a| {
            let rule = Rule::parse(a.rule_text()?).ok()?;
            rule.stops("Bash", &segments)
                .then(|| (a.action.as_str(), rule.mode == "deny"))
        })
        .collect()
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

/// The first worker's task that `t` depends on, directly or through other tasks.
fn worker_before<'a>(p: &'a Plan, t: &'a Task) -> Option<&'a str> {
    let mut seen = HashSet::new();
    let mut todo: Vec<&str> = t.depends_on.iter().map(String::as_str).collect();
    while let Some(id) = todo.pop() {
        let Some(d) = p.task(id).filter(|_| seen.insert(id)) else {
            continue;
        };
        if !d.by_human() {
            return Some(&d.id);
        }
        todo.extend(d.depends_on.iter().map(String::as_str));
    }
    None
}

/// The ambition pass: each obstacle is in one pile, and each pile names what acts on it.
fn ambition(p: &Plan, e: &mut Vec<String>) {
    let Some(a) = &p.ambition else {
        e.push(
            "ambition is missing: give `ask` (what the spec asks for, in one sentence) and `piles` (the \
             obstacles; the list may be empty)"
                .into(),
        );
        return;
    };
    if a.ask.trim().is_empty() {
        e.push("ambition.ask is empty".into());
    }
    for (i, x) in a.piles.iter().enumerate() {
        let at = format!("ambition.piles[{i}]");
        if x.text.trim().is_empty() {
            e.push(format!("{at}: text is empty"));
        }
        let task = x.task.as_deref().and_then(|id| p.task(id));
        match (x.pile.as_str(), task) {
            ("real", Some(t)) if t.by_human() && t.lead => {}
            ("real", _) => e.push(format!(
                "{at}: a real entry names a task with `\"by\": \"human\"` and `\"lead\": true`"
            )),
            ("inherited", _) => inherited(p, x, &at, e),
            ("verification", None) => e.push(format!(
                "{at}: a verification entry names the task that builds the missing check"
            )),
            ("verification", Some(t)) => {
                let built_on = p.tasks.iter().any(|o| o.depends_on.contains(&t.id));
                let run = |c: &String| t.files.iter().any(|f| c.contains(f.as_str()));
                if !built_on && !p.checks.iter().any(run) {
                    e.push(format!(
                        "{at}: nothing uses the check {id} builds. Make a task depend on {id}, or name one of its \
                         files in a final check",
                        id = t.id
                    ));
                }
            }
            (other, _) => e.push(format!(
                "{at}: pile {other:?} is not real, inherited or verification"
            )),
        }
    }
}

/// An inherited step: the human keeps or drops it, and `Drop` never takes out a gate.
fn inherited(p: &Plan, x: &Pile, at: &str, e: &mut Vec<String>) {
    let Some(qid) = x.question.as_deref() else {
        e.push(format!(
            "{at}: an inherited entry names the question that asks the human to keep or drop the step"
        ));
        return;
    };
    let mut want = vec![KEEP, DROP];
    if x.check.is_some() {
        want.push(REPLACE);
    }
    match (p.questions.iter().find(|q| q.id == qid), &x.answer) {
        (Some(q), _) if q.options.iter().map(|o| o.trim()).ne(want.iter().copied()) => {
            e.push(format!(
                "{at}: the options of {qid} are {}, in that order",
                want.join(", ")
            ))
        }
        (None, None) => e.push(format!("{at}: its question {qid} is not in questions")),
        _ => {}
    }
    if x.drops.is_empty() {
        e.push(format!(
            "{at}: `drops` is empty. Name what `{DROP}` takes out of the plan: requirement ids and task ids"
        ));
    }
    let dropped = x.answer.as_deref() == Some(DROP);
    for d in &x.drops {
        let req = p.requirements.iter().find(|r| r.id == *d);
        let performs = |a: &Irreversible| a.action == *d || a.task_id() == Some(d);
        let gate = if req.is_some_and(|r| r.global) {
            Some("a requirement marked global")
        } else if p.irreversible.iter().any(performs) {
            Some("the rule of an irreversible action")
        } else if FID.is_match(d) {
            Some("a final check")
        } else {
            None
        };
        if let Some(gate) = gate {
            e.push(format!(
                "{at}: {d} is {gate}, which is never an inherited step: take the entry and {qid} out"
            ));
        } else if req.is_none() && p.task(d).is_none() && !dropped {
            e.push(format!(
                "{at}: drops names {d}, which is no requirement and no task"
            ));
        } else if dropped && (req.is_some() || p.task(d).is_some()) {
            e.push(format!(
                "{at}: the human dropped the step, so take {d} out of the plan"
            ));
        }
    }
}

fn derived_id(kind: &str, key: &str) -> String {
    format!("A-{}", &sha_str(&format!("{kind}:{key}"))[..6])
}

/// The id of the question that asks the human for the rule of the irreversible `action`.
pub fn rule_question(action: &str) -> String {
    derived_id("rule", action)
}

fn derived(
    kind: &str,
    key: &str,
    header: &str,
    text: String,
    options: &[(&str, &str)],
) -> Question {
    Question {
        id: derived_id(kind, key),
        kind: kind.into(),
        header: header.into(),
        text,
        options: options
            .iter()
            .map(|(l, d)| Choice {
                label: l.to_string(),
                description: d.to_string(),
                answer: l.to_string(),
            })
            .collect(),
        answer: None,
    }
}

/// A step is the human's only when no agent can do it: the plan says why, and `denied` holds only
/// when a rule denies the action. An `ask` rule lets an agent act after the human confirms.
fn human_reason(p: &Plan, t: &Task, e: &mut Vec<String>) {
    let reasons = || HUMAN_REASONS.map(|(k, _)| k).join(", ");
    match t.human_reason.as_deref() {
        None if !t.by_human() => {}
        Some(_) if !t.by_human() => e.push(format!(
            "{}: `human_reason` is for a step the human does (`\"by\": \"human\"`)",
            t.id
        )),
        None => e.push(format!(
            "{}: `human_reason` is missing. Say why no agent can do the step: {}. If none holds, take `by` out: an \
             agent does it",
            t.id,
            reasons()
        )),
        Some(r) if !HUMAN_REASONS.iter().any(|(k, _)| *k == r) => e.push(format!(
            "{}: human_reason {r:?} is not one of {}",
            t.id,
            reasons()
        )),
        Some("denied") => {
            // An action with no rule yet waits for the human's choice, which may be to deny it.
            let may_deny = |a: &Irreversible| {
                a.rule_text()
                    .map_or(true, |r| !Rule::parse(r).is_ok_and(|r| r.mode == "ask"))
            };
            let mut acts = p
                .irreversible
                .iter()
                .filter(|a| a.task_id() == Some(&t.id));
            if !acts.any(may_deny) {
                e.push(format!(
                    "{}: no rule denies the step to agents. An `ask` rule lets an agent run it after the human \
                     confirms each call: take `by` and `human_reason` out, or give the reason that holds",
                    t.id
                ));
            }
        }
        Some(_) => {}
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
            e.push(format!("requirement id {:?} must look like R1 or P1", r.id));
        } else if !rids.insert(r.id.as_str()) {
            e.push(format!("duplicate requirement {}", r.id));
        }
        if r.text.trim().is_empty() {
            e.push(format!("{}: text is empty", r.id));
        }
        match r.verify.as_deref() {
            Some(m) if MODES.contains(&m) => {}
            Some(m) => e.push(format!(
                "{}: verify {m:?} is not one of {}",
                r.id,
                MODES.join(", ")
            )),
            None => e.push(format!(
                "{}: verify is missing. Say how the requirement is proven: {}",
                r.id,
                MODES.join(", ")
            )),
        }
        if r.by_human() && r.judged_by.as_deref().map_or(true, |j| j.trim().is_empty()) {
            e.push(format!(
                "{}: a human requirement needs `judged_by`: one sentence that says what the human looks at and \
                 what counts as good",
                r.id
            ));
        }
    }
    // The routing grid: what a plan that is hard to verify must carry, by its risk.
    let hard: Vec<&str> = p
        .requirements
        .iter()
        .filter(|r| r.hard())
        .map(|r| r.id.as_str())
        .collect();
    if p.tier() >= 2 {
        for r in p.requirements.iter().filter(|r| r.hard() && !r.by_human()) {
            e.push(format!(
                "{}: verify {:?} is not for a tier 2 plan, where the human judges what no check proves: use \
                 `human` with `judged_by`",
                r.id,
                r.verify.as_deref().unwrap_or_default()
            ));
        }
        if matches!(p.kind.as_deref(), Some("batch" | "experiment")) {
            e.push(
                "a tier 2 plan is never a batch or an experiment: the human starts it as a feature"
                    .into(),
            );
        }
    } else if !hard.is_empty() {
        let why = format!(
            "{} hard to verify at tier {}, so the change ships small",
            match hard.as_slice() {
                [one] => format!("{one} is"),
                many => format!("{} are", many.join(", ")),
            },
            p.tier()
        );
        if !p
            .exposure
            .as_ref()
            .is_some_and(|x| !x.cohort.trim().is_empty())
        {
            e.push(format!(
                "{why}: add an `exposure` block whose `cohort` names who gets it first"
            ));
        }
        // An experiment's funnel decides what stays.
        if p.keep.is_none() && !p.is_experiment() {
            e.push(format!(
                "{why}: add a `keep` block, the rule that decides whether the change stays"
            ));
        }
    }
    if p.kind.as_deref().is_some_and(|k| !KINDS.contains(&k)) {
        e.push(format!("kind is one of {}", KINDS.join(", ")));
    }
    // The removal tasks of `keep` are tasks like any other, with ids of their own; only the
    // requirement they serve is lmc's to name.
    let removal: &[Task] = p.keep.as_ref().map_or(&[], |k| &k.removal.tasks);
    let built = p.tasks.iter().map(|t| (t, true));
    let mut tids = HashSet::new();
    for (t, built) in built.chain(removal.iter().map(|t| (t, false))) {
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
        if built && t.req.is_empty() {
            e.push(format!(
                "{}: req is empty (cite at least one requirement id)",
                t.id
            ));
        }
        if !built && no_check(&t.check) {
            e.push(format!(
                "{}: `{}` is no real check for a removal task",
                t.id, t.check
            ));
        }
        for r in &t.req {
            if !rids.contains(r.as_str()) {
                e.push(format!("{}: cites unknown requirement {r}", t.id));
            }
        }
        // A step outside every repo (a rollout, a cleanup of worktrees) touches no repo file. A
        // worker's task must say so, and its check is then the only proof.
        if t.effects.is_some() && !t.external() {
            e.push(format!(
                "{}: `effects` is \"{EXTERNAL}\" for a task that changes something outside every repository, or absent",
                t.id
            ));
        }
        if t.files.is_empty() && !t.by_human() {
            if !t.external() {
                e.push(format!(
                    "{}: files is empty (a worker's task that changes no repo file takes \"effects\": \"{EXTERNAL}\"; \
                     a step only the human can do takes \"by\": \"human\")",
                    t.id
                ));
            } else if no_check(&t.check) {
                e.push(format!(
                    "{}: `{}` is no real check, and it is the only proof of a task with no file",
                    t.id, t.check
                ));
            }
        }
        human_reason(p, t, &mut e);
        if t.by.as_deref().is_some_and(|b| b != "human") {
            e.push(format!(
                "{}: `by` is \"human\" for a step the human does themselves, or absent for a worker",
                t.id
            ));
        }
        if t.lead && !t.by_human() {
            e.push(format!(
                "{}: `lead` is for a step the human does (`\"by\": \"human\"`)",
                t.id
            ));
        }
        for f in t.files.iter().chain(&t.evidence) {
            let path = Path::new(f);
            if path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
                e.push(format!("{}: file {f:?} must be repo-relative", t.id));
            }
            if f.starts_with(GATE) {
                e.push(format!("{}: file {f:?} is gate-owned", t.id));
            }
        }
    }
    for group in [&p.tasks[..], removal] {
        let ids: HashSet<&str> = group.iter().map(|t| t.id.as_str()).collect();
        for t in group {
            for d in &t.depends_on {
                if !ids.contains(d.as_str()) {
                    e.push(format!("{}: depends on unknown task {d}", t.id));
                }
            }
        }
        if let Some(hit) = cycle(group) {
            e.push(format!("dependency cycle through {hit}"));
        }
    }
    for t in p.tasks.iter().filter(|t| t.lead) {
        if let Some(w) = worker_before(p, t) {
            e.push(format!(
                "{}: a lead step starts the build, so it cannot depend on {w}, a worker's task",
                t.id
            ));
        }
    }
    // A requirement no task cites is the planner's to fix, never the human's to drop: every spec
    // rule is a requirement. A rule that limits the whole change is marked `global` instead of
    // being cited (and tested) by every task: the final checks and the FINAL review cover it once.
    let cited: HashSet<&str> = p
        .tasks
        .iter()
        .flat_map(|t| t.req.iter().map(String::as_str))
        .collect();
    for r in &p.requirements {
        if !cited.contains(r.id.as_str()) && !r.global {
            e.push(format!(
                "{}: no task cites it. Add it to the `req` of the task that delivers it, or set `\"global\": true` on it \
                 when it limits the whole change; never drop a requirement",
                r.id
            ));
        }
    }
    if p.checks.is_empty() {
        e.push("checks is empty: list the full-suite commands the final verify runs".into());
    }
    match p.user_facing {
        None => e.push(
            "user_facing is missing: true when a user can observe the change, or else false".into(),
        ),
        Some(true) => {
            let told = |r: &Req| r.collateral && cited.contains(r.id.as_str());
            let none = |a: &String| a.trim_start().starts_with(NO_COLLATERAL);
            if !p.requirements.iter().any(told) && !p.assumptions.iter().any(none) {
                e.push(format!(
                    "user_facing is true: add a requirement with `\"collateral\": true` for what users or support \
                     must be told, cited by a task, or an assumption that starts with `{NO_COLLATERAL}` and gives \
                     the reason"
                ));
            }
        }
        Some(false) => {}
    }
    ambition(p, &mut e);
    let stretch: Vec<&str> = p
        .questions
        .iter()
        .filter(|q| q.options.first().is_some_and(|o| o.trim() == AS_SPECIFIED))
        .map(|q| q.id.as_str())
        .collect();
    if stretch.len() > 1 {
        e.push(format!(
            "{} are stretch questions (first option `{AS_SPECIFIED}`): a plan asks one",
            stretch.join(" and ")
        ));
    }
    // The baseline runs before the build with no human in the loop: it must be a real command,
    // and never one an irreversible action's deny rule stops.
    if let Some(b) = &p.baseline {
        let cmd = b.check.trim();
        if cmd.is_empty() {
            e.push(
                "baseline: check is empty. Set the command that runs the project's own suite or build, \
                 or leave `baseline` out when the project has none"
                    .into(),
            );
        } else if no_check(cmd) {
            e.push(format!(
                "baseline: `{cmd}` is no real check. Set the command the project documents for its suite or build, \
                 or leave `baseline` out"
            ));
        }
        for (action, denied) in stopped(p, cmd) {
            if denied {
                e.push(format!(
                    "baseline: `{cmd}` performs `{action}`, which its rule denies: lmc runs the baseline before the \
                     build, so name another command or leave `baseline` out"
                ));
            } else {
                // An `ask` rule hands the call to the human each time; lmc runs the baseline itself.
                e.push(format!(
                    "baseline: `{cmd}` performs `{action}`, which its rule hands to the human: lmc runs the baseline \
                     itself, with no question, so name another command or leave `baseline` out"
                ));
            }
        }
    }
    if let Some(x) = &p.exposure {
        let fields = [
            ("flag", &x.flag),
            ("cohort", &x.cohort),
            ("off_check", &x.off_check),
            ("on_check", &x.on_check),
            ("kill", &x.kill),
        ];
        for (name, v) in fields {
            if v.trim().is_empty() {
                e.push(format!("exposure: `{name}` is missing"));
            }
        }
        // lmc runs both checks itself at verify, as it runs the baseline.
        for (name, cmd) in [
            ("off_check", x.off_check.trim()),
            ("on_check", x.on_check.trim()),
        ] {
            if !cmd.is_empty() && no_check(cmd) {
                e.push(format!("exposure: {name} `{cmd}` is no real check"));
            }
            for (action, _) in stopped(p, cmd) {
                e.push(format!(
                    "exposure: {name} `{cmd}` performs `{action}`, which its rule stops: lmc runs the check itself"
                ));
            }
        }
    }
    if let Some(k) = &p.keep {
        if k.metric.trim().is_empty() {
            e.push("keep: `metric` is missing: name what is measured".into());
        }
        if k.met(0.0).is_none() {
            e.push(
                "keep: `threshold` is `>=`, `>`, `<=` or `<` and a number, such as `>= 0.15`"
                    .into(),
            );
        }
        if k.due().is_none() {
            e.push("keep: `decide_by` is a date, such as 2027-01-31".into());
        }
        if k.read.as_deref().is_some_and(|r| r.trim().is_empty()) {
            e.push(
                "keep: `read` is empty: set the command that prints the metric, or leave it out"
                    .into(),
            );
        }
        if removal.is_empty() {
            e.push(
                "keep: `removal.tasks` is empty: list the tasks that take the change out, each with files and a check"
                    .into(),
            );
        }
    }
    // An irreversible action's rule is enforced, so it must name a tool call, and lmc must know
    // which task performs the action: a step denied to agents is the human's to do.
    for a in &p.irreversible {
        let rule = match a.rule_text().map(Rule::parse) {
            Some(Err(why)) => {
                e.push(format!("irreversible `{}`: {why}", a.action));
                None
            }
            Some(Ok(r)) => Some(r),
            None => None,
        };
        let Some(task) = &a.task else {
            e.push(format!(
                "irreversible `{}`: say which task performs it with `\"task\": \"T<n>\"`, or `\"task\": null` \
                 when no task of this plan performs it",
                a.action
            ));
            continue;
        };
        let Some(id) = task.as_deref() else { continue };
        let Some(t) = p.task(id) else {
            e.push(format!(
                "irreversible `{}`: its task {id} is not in tasks",
                a.action
            ));
            continue;
        };
        if rule.is_some_and(|r| r.mode == "deny") && !t.by_human() {
            e.push(format!(
                "{id} performs `{}`, which its rule denies to every agent: set `\"by\": \"human\"` on {id} (the human \
                 does the step, then lmc runs the check; no worker is sent), or take the action out of the plan",
                a.action
            ));
        }
    }
    let mut qids = HashSet::new();
    for q in &p.questions {
        if !QID.is_match(&q.id) {
            e.push(format!("question id {:?} must look like Q1", q.id));
        } else if !qids.insert(q.id.as_str()) {
            e.push(format!("duplicate question {}", q.id));
        }
        // An answer is matched to its question by the question's text.
        let same = |o: &&PlanQuestion| o.text.trim() == q.text.trim();
        if q.text.trim().is_empty() {
            e.push(format!("{}: text is empty", q.id));
        } else if p.questions.iter().filter(same).count() > 1 {
            e.push(format!(
                "{}: another question has the same text; ask each question once",
                q.id
            ));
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
    for t in &p.tasks {
        if no_check(&t.check) {
            d.push(derived(
                "check",
                &t.id,
                &format!("{} check", t.id),
                format!(
                    "{} ({}) has no real pass/fail check (`{}`). What proves it is done?",
                    t.id, t.title, t.check
                ),
                &[
                    (
                        "A dedicated test for this task",
                        "The planner adds a focused test and makes it the task's check",
                    ),
                    (
                        "The existing test suite for its files",
                        "The check runs the tests that already cover the task's files",
                    ),
                ],
            ));
        }
    }
    for a in &p.irreversible {
        if a.rule_text().is_none() {
            d.push(derived(
                "rule",
                &a.action,
                "Irreversible",
                format!(
                    "`{}` cannot be undone. Deny it to every agent, or let an agent run it after you confirm each time?",
                    a.action
                ),
                &[
                    (
                        "Deny",
                        "No agent may run it: lmc blocks the call. If the plan needs the step, you do it yourself when lmc asks, and lmc then runs the check",
                    ),
                    (
                        "Ask",
                        "An agent may run it, and you confirm each call before it runs",
                    ),
                ],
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
                "Unresolved",
                format!("{where_} is unresolved: \"{short}\". What should it say?"),
                &[
                    ("Remove it", "The planner deletes the unresolved text"),
                    (
                        "Planner proposes text",
                        "The planner writes the text; you see it in the plan before you approve",
                    ),
                ],
            ));
        }
    }
    // An assumption is not a question: the approval question lists every one, and the approval
    // covers them. The human rejects one as they ask for any change, in their own words.
    (vec![], d)
}

/// Split questions into open (ask the human) and pending (answered, the plan still shows the issue).
pub fn triage(
    p: &Plan,
    answers: &BTreeMap<String, Answer>,
) -> (Vec<String>, Vec<Question>, Vec<Question>) {
    let (mut errors, derived) = validate(p);
    // Deny or Ask is the human's choice: the planner writes the rule, and its mode is theirs.
    let valid = errors.is_empty();
    for a in p.irreversible.iter().filter(|_| valid) {
        let chosen = answers
            .get(&rule_question(&a.action))
            .map(|x| {
                let first = x.text.split(|c: char| !c.is_alphabetic()).next();
                first.unwrap_or("").to_lowercase()
            })
            .filter(|c| c == "deny" || c == "ask");
        let mode = a
            .rule_text()
            .and_then(|r| Rule::parse(r).ok())
            .map(|r| r.mode);
        if let (Some(chosen), Some(mode)) = (chosen, mode) {
            if chosen != mode {
                errors.push(format!(
                    "irreversible `{}`: the human chose {chosen}, but the rule starts with `{mode}`; write a `{chosen}` rule",
                    a.action
                ));
            }
        }
    }
    // The planner never answers its own question: an inherited entry holds what the human said.
    let piles = p.ambition.iter().flat_map(|a| &a.piles).filter(|_| valid);
    for x in piles {
        let (Some(qid), Some(held)) = (&x.question, &x.answer) else {
            continue;
        };
        if answers.get(qid).map(|a| a.text.trim()) != Some(held.trim()) {
            errors.push(format!(
                "ambition: the entry of {qid} holds the answer {held:?}, which is not what the human answered. \
                 Leave `answer` out until the human answers {qid}, then copy their answer"
            ));
        }
    }
    let (mut open, mut pending) = (Vec::new(), Vec::new());
    for q in &p.questions {
        let mut out = Question {
            id: q.id.clone(),
            kind: "planner".into(),
            header: header(q),
            text: q.text.trim().to_string(),
            options: choices(&q.options),
            answer: None,
        };
        match answers.get(&q.id) {
            None => open.push(out),
            // Answered, and still a question in the plan: the planner has not applied the answer.
            Some(a) => {
                out.answer = Some(a.text.clone());
                pending.push(out);
            }
        }
    }
    for mut q in derived {
        match answers.get(&q.id) {
            None => open.push(q),
            Some(a) => {
                q.answer = Some(a.text.clone());
                pending.push(q);
            }
        }
    }
    // A state written when each assumption was asked on its own may hold one the human rejected.
    // While the plan still holds it, the planner has not applied the answer.
    for a in &p.assumptions {
        let id = derived_id("assumption", a);
        if let Some(x) = answers
            .get(&id)
            .filter(|x| !x.text.to_lowercase().starts_with("confirm"))
        {
            pending.push(Question {
                id,
                kind: "assumption".into(),
                header: "Assumption".into(),
                text: x.question.clone(),
                options: vec![],
                answer: Some(x.text.clone()),
            });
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

/// `body` as a fenced code block. The fence is longer than any run of backticks in the body, so
/// a command that holds `|` or backticks is shown as written.
pub(crate) fn fenced(body: &str) -> Vec<String> {
    let (mut run, mut longest) = (0, 0);
    for c in body.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest.max(2) + 1);
    vec![format!("{fence}sh"), body.to_string(), fence, String::new()]
}

/// An irreversible action as the human reads it: the action, its rule, and who performs it.
pub fn irreversible_line(p: &Plan, a: &Irreversible) -> String {
    let mut s = format!("{} → {}", a.action, a.rule_text().unwrap_or("UNDECIDED"));
    if let Some(id) = a.task_id() {
        s += &if p.task(id).is_some_and(Task::by_human) {
            format!(" ({id}, your step)")
        } else {
            format!(" ({id})")
        };
    }
    s
}

/// plan.md: the plan as the human reads it before approving. `title` is the feature's one name.
/// Tasks are a list, not a table: a check command holds `|`, which splits a table row.
pub fn render_md(p: &Plan, title: &str, answers: &BTreeMap<String, Answer>) -> String {
    let mut l = vec![
        format!("# Plan: {title}"),
        String::new(),
        format!(
            "Tier {} · generated by lmc from plan.json — do not edit",
            p.tier()
        ),
        String::new(),
        p.routing().unwrap_or_default(),
        String::new(),
        "## Requirements".into(),
        String::new(),
    ];
    l.extend(p.requirements.iter().map(|r| {
        let mut s = format!("- **{}** {}", r.id, r.text);
        if r.global {
            s += " (global)";
        }
        if !r.spec.is_empty() {
            s += &format!(" (spec: {})", r.spec);
        }
        match (r.verify.as_deref(), r.judged_by.as_deref()) {
            (Some("human"), Some(j)) => s += &format!(" (verify: you judge it at sign-off. {j})"),
            (Some(m), _) => s += &format!(" (verify: {m})"),
            _ => {}
        }
        s
    }));
    if let Some(a) = &p.ambition {
        l.extend(["".into(), "## Ambition".into(), "".into(), a.ask.clone()]);
        for (heading, lines) in p.piles() {
            l.extend(["".into(), format!("{heading}:"), "".into()]);
            l.extend(lines.iter().map(|x| format!("- {x}")));
        }
    }
    if p.requirements.iter().any(|r| r.global) {
        l.extend([
            String::new(),
            "A requirement marked (global) limits the whole change. No task cites it: every worker is shown it, \
             and the final checks and the FINAL review test it."
                .into(),
        ]);
    }
    l.extend(crate::experiment::md(p));
    l.extend(["".into(), "## Tasks".into(), "".into()]);
    for t in &p.tasks {
        l.extend([format!("### {} {}", t.id, t.title), String::new()]);
        l.push(format!("- Requirements: {}", t.req.join(", ")));
        if let Some(item) = &t.item {
            l.push(format!("- Item: {item}"));
        }
        if let Some(variant) = &t.variant {
            l.push(format!("- Variant: {variant}"));
        }
        if t.by_human() {
            l.push(
                "- Done by: you. No agent is sent: lmc asks you to do the step, then runs the check."
                    .into(),
            );
            if !t.why_human().is_empty() {
                l.push(format!("- Why you: {}.", t.why_human()));
            }
        }
        if let Some(repo) = &t.repo {
            l.push(format!(
                "- Repository: `{repo}`. The files are relative to it, and the task is built in a git worktree there."
            ));
        }
        if t.external() {
            l.push("- Changes something outside every repository: its check is the proof.".into());
        }
        if t.lead {
            l.push("- Asked when the build starts, with the first workers.".into());
        }
        if !t.evidence.is_empty() {
            let files: Vec<String> = t.evidence.iter().map(|f| format!("`{f}`")).collect();
            l.push(format!("- Evidence the check writes: {}", files.join(", ")));
        }
        if !t.depends_on.is_empty() {
            l.push(format!("- After: {}", t.depends_on.join(", ")));
        }
        l.push(format!(
            "- Files: {}",
            t.files
                .iter()
                .map(|f| format!("`{f}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        if let Some(n) = t.notes.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            let n = n.split_whitespace().collect::<Vec<_>>().join(" ");
            l.push(format!("- Notes for the worker: {n}"));
        }
        l.extend(["- Check:".into(), String::new()]);
        l.extend(fenced(&t.check));
    }
    if let Some(t) = p.triage.as_ref().filter(|t| !t.out.is_empty()) {
        l.extend(["## Left out".into(), String::new()]);
        let line = |o: &Out| format!("- {} ({}, {})", o.item, o.reason, o.quadrant);
        l.extend(t.out.iter().map(line));
        l.push(String::new());
    }
    l.extend(["## Final checks".into(), String::new()]);
    for (i, c) in p.checks.iter().enumerate() {
        l.extend([format!("F{}:", i + 1), String::new()]);
        l.extend(fenced(c));
    }
    if let Some(b) = &p.baseline {
        l.extend([
            "## Baseline".into(),
            String::new(),
            "lmc runs it once after approval, before the first task, on the project as it is now. If it fails, \
             lmc asks you before the build starts: you fix the project and retry, or you accept the failure."
                .into(),
            String::new(),
        ]);
        l.extend(fenced(&b.check));
    }
    if !p.irreversible.is_empty() {
        l.extend(["## Irreversible actions".into(), String::new()]);
        l.extend(
            p.irreversible
                .iter()
                .map(|a| format!("- {}", irreversible_line(p, a))),
        );
        l.extend([
            String::new(),
            "From approval until the feature ends, lmc enforces each rule: a `deny` rule blocks the tool call for every \
             agent, and an `ask` rule makes Claude Code ask you before each call."
                .into(),
            String::new(),
        ]);
    }
    if !p.assumptions.is_empty() {
        l.extend(["## Assumptions".into(), String::new()]);
        l.extend(p.assumptions.iter().map(|a| format!("- {a}")));
        l.push(String::new());
    }
    if !answers.is_empty() {
        l.extend(["## Answers".into(), String::new()]);
        // Oldest first: where two answers disagree, the later one is the decision in force.
        let mut order: Vec<(&String, &Answer)> = answers.iter().collect();
        order.sort_by_key(|(_, a)| a.seq);
        l.extend(
            order
                .iter()
                .map(|(k, a)| format!("- **{k}** {} → {}", a.question, a.text)),
        );
        l.push(String::new());
    }
    l.join("\n").trim_end().to_string() + "\n"
}
