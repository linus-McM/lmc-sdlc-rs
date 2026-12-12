//! The ladder: the rung the project stands on, what the rung unlocks, and the attestations,
//! guards and limits the human set. They are in `.checkpoint/ladder.json`, which only lmc writes.

use crate::ctx::{fail, Ctx, Res, State, DESK_JOB, LADDER};
use crate::decide;
use crate::signals::{self, Facts};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const RUNGS: [u64; 4] = [2, 5, 10, 100];
const UNLOCKS: [&str; 4] = [
    "one feature at a time",
    "`streams.max` above 1",
    "`--kind batch`",
    "`--kind experiment`",
];
/// What the human attests, with the rung it is a prerequisite of.
const ATTEST: [(&str, u64, &str); 6] = [
    ("ci", 5, "CI runs on every agent branch"),
    ("preview", 5, "each change gets a preview environment"),
    ("flags", 10, "feature flags and staged rollouts exist"),
    (
        "criteria",
        10,
        "success criteria for product quality are written",
    ),
    ("cohorts", 100, "cohorts and trusted metrics exist"),
    ("weekly", 100, "decisions are made weekly"),
];
const CLASSES: [&str; 4] = ["eval", "visual", "perf", "contract"];
/// Each limit with its default and the most the human may set. `inventory.max` has no default of
/// its own: it is `streams.max`.
const LIMITS: [(&str, f64, f64); 8] = [
    ("streams.max", 3.0, 5.0),
    ("variants.max", 5.0, 10.0),
    ("batch.max", 50.0, f64::MAX),
    ("inventory.max", 0.0, f64::MAX),
    ("signals.window", 20.0, f64::MAX),
    ("revert.max", 0.10, 1.0),
    ("latency.max_days", 7.0, f64::MAX),
    ("kill.grace_days", 3.0, f64::MAX),
];
/// `revert.min_sample`: the finished features the revert rate needs before it caps the rung.
const REVERT_MIN_SAMPLE: u64 = 5;

/// A command of one of `CLASSES` that every plan's final checks must run.
#[derive(Serialize, Deserialize, Clone)]
pub struct Guard {
    class: String,
    command: String,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Ladder {
    #[serde(default)]
    attest: BTreeSet<String>,
    #[serde(default)]
    guards: Vec<Guard>,
    #[serde(default)]
    limits: BTreeMap<String, f64>,
}

impl Ladder {
    /// The ladder, or why lmc cannot read it. A ladder lmc cannot read is not an empty one: its
    /// guards and limits would be gone.
    pub fn read(ctx: &Ctx) -> Res<Ladder> {
        ctx.load_own(LADDER)
    }

    /// The ladder of a command, which `main` let run because `read` passed.
    pub fn load(ctx: &Ctx) -> Ladder {
        Ladder::read(ctx).unwrap_or_default()
    }

    pub fn limit(&self, key: &str) -> f64 {
        let default = || LIMITS.iter().find(|l| l.0 == key).map_or(0.0, |l| l.1);
        self.limits.get(key).copied().unwrap_or_else(default)
    }

    /// Change one attestation, guard or limit, or say why `value` is not one for `key`.
    fn change(&mut self, key: &str, value: &str) -> Res<()> {
        if ATTEST.iter().any(|a| a.0 == key) {
            match value {
                "yes" => self.attest.insert(key.into()),
                "no" => self.attest.remove(key),
                _ => return fail(format!("{key} is an attestation: set it to yes or no")),
            };
            return Ok(());
        }
        if let Some(class) = key.strip_prefix("guard.") {
            if !CLASSES.contains(&class) {
                return fail(format!("a guard is one of {}", CLASSES.join(", ")));
            }
            if value != "none" && crate::plan::no_check(value) {
                return fail(format!("`{value}` is no real check, so it is no guard"));
            }
            self.guards.retain(|g| g.class != class);
            if value != "none" {
                self.guards.push(Guard {
                    class: class.into(),
                    command: value.into(),
                });
            }
            return Ok(());
        }
        let Some((_, _, max)) = LIMITS.iter().find(|l| l.0 == key) else {
            let keys: Vec<&str> = ATTEST
                .iter()
                .map(|a| a.0)
                .chain(LIMITS.iter().map(|l| l.0))
                .collect();
            return fail(format!(
                "unknown key {key}: one of {}, or guard.<{}>",
                keys.join(", "),
                CLASSES.join("|")
            ));
        };
        let whole = key != "revert.max";
        match value.parse::<f64>() {
            Ok(v) if v > 0.0 && v <= *max && (!whole || v.fract() == 0.0) => {
                self.limits.insert(key.into(), v);
                Ok(())
            }
            _ if whole && *max < f64::MAX => {
                fail(format!("{key} is a whole number from 1 to {max}"))
            }
            _ if whole => fail(format!("{key} is a whole number above 0")),
            _ => fail(format!("{key} is a rate above 0, at most {max}")),
        }
    }
}

/// Where the project stands on the ladder.
pub struct Standing {
    pub rung: u64,
    /// The rung the prerequisites give, before a cap.
    earned: u64,
    /// Each prerequisite: its rung, whether it is met, what it is, and what would meet it.
    prerequisites: Vec<(u64, bool, String, String)>,
    caps: Vec<String>,
    ladder: Ladder,
    pub facts: Facts,
}

pub fn standing(ctx: &Ctx) -> Standing {
    let ladder = Ladder::load(ctx);
    let facts = signals::facts(&ctx.ledger(), ladder.limit("signals.window") as usize);
    let last = facts.last.as_ref();
    let mut pre: Vec<(u64, bool, String, String)> = vec![
        (
            5,
            last.is_some_and(|l| l.worktree),
            "the last finished feature was built in a worktree of its own".into(),
            "finish a feature that `lmc init` put in a worktree".into(),
        ),
        (
            5,
            last.is_some_and(|l| l.baseline),
            "the last finished feature had a passing baseline".into(),
            "finish a feature whose plan has a `baseline` that passes".into(),
        ),
        (
            5,
            last.is_some_and(|l| l.gated),
            "its pre-merge gate ran".into(),
            "give the worktrees a pre-merge gate, and finish a feature with it".into(),
        ),
        (
            10,
            !ladder.guards.is_empty(),
            "a guard is declared, and every plan's final checks run it".into(),
            format!("`lmc ladder set guard.<{}> <command>`", CLASSES.join("|")),
        ),
        (
            100,
            facts.kept_on_time,
            "one keep rule was decided on time".into(),
            "keep or kill a watched feature by its decide-by date".into(),
        ),
    ];
    pre.extend(ATTEST.iter().map(|(key, rung, what)| {
        (
            *rung,
            ladder.attest.contains(*key),
            format!("the human attests: {what}"),
            format!("`lmc ladder set {key} yes`"),
        )
    }));
    pre.sort_by_key(|p| p.0);
    let earned = RUNGS
        .into_iter()
        .take_while(|r| pre.iter().all(|p| p.0 > *r || p.1))
        .last()
        .unwrap_or(RUNGS[0]);
    let (mut rung, mut caps) = (earned, vec![]);
    let (rate, sample) = (
        facts.revert["rate"].as_f64().unwrap_or(0.0),
        facts.revert["sample"].as_u64().unwrap_or(0),
    );
    let max = ladder.limit("revert.max");
    if sample >= REVERT_MIN_SAMPLE && rate > max {
        rung = RUNGS
            .into_iter()
            .rev()
            .find(|r| *r < earned)
            .unwrap_or(RUNGS[0]);
        caps.push(format!(
            "the revert rate {rate:.2} over {sample} finished features is above revert.max {max:.2}: \
             one rung below what the prerequisites give"
        ));
    }
    let (days, max) = (
        facts.latency["median_s"].as_f64().unwrap_or(0.0) / signals::DAY as f64,
        ladder.limit("latency.max_days"),
    );
    if days > max {
        rung = rung.min(10);
        caps.push(format!(
            "the median decision latency {days:.1} days is above latency.max_days {max}: no rung above 10"
        ));
    }
    Standing {
        rung,
        earned,
        prerequisites: pre,
        caps,
        ladder,
        facts,
    }
}

impl Standing {
    /// How many features may be active at once (PS-1).
    pub fn streams(&self) -> usize {
        if self.rung < 5 {
            1
        } else {
            self.ladder.limit("streams.max") as usize
        }
    }

    /// What waits on the human, when that is as much as `lmc init` starts a feature on top of
    /// without asking first (SG-7).
    pub fn inventory_full(&self, ctx: &Ctx) -> Option<Vec<String>> {
        let window = self.ladder.limit("signals.window") as usize;
        let lines = crate::signals::inventory_lines(ctx, window);
        (lines.len() >= self.inventory()).then_some(lines)
    }

    fn inventory(&self) -> usize {
        let set = self.ladder.limits.get("inventory.max");
        set.map_or(self.streams(), |v| *v as usize)
    }

    /// Why `what` may not start when it needs `rung`: each missing prerequisite and each cap.
    pub fn refusal(&self, rung: u64, what: &str) -> Option<String> {
        if self.rung >= rung {
            return None;
        }
        let missing: Vec<String> = self
            .prerequisites
            .iter()
            .filter(|p| p.0 <= rung && !p.1)
            .map(|p| format!("{} ({})", p.2, p.3))
            .chain(self.caps.iter().map(|c| format!("cap: {c}")))
            .collect();
        Some(format!(
            "{what} needs rung {rung}, and the project is on rung {}. Missing: {}. `lmc ladder` shows the ladder.",
            self.rung,
            missing.join("; ")
        ))
    }

    fn report(&self) -> Value {
        let mut lines = vec![format!(
            "Rung {} (the prerequisites give rung {}). Up to {} at once.",
            self.rung,
            self.earned,
            crate::flow::n(self.streams(), "feature")
        )];
        lines.extend(self.caps.iter().map(|c| format!("Cap: {c}")));
        for (rung, unlocks) in RUNGS.iter().zip(UNLOCKS).skip(1) {
            lines.push(format!("Rung {rung} unlocks {unlocks}"));
            for p in self.prerequisites.iter().filter(|p| p.0 == *rung) {
                lines.push(if p.1 {
                    format!("  met      {}", p.2)
                } else {
                    format!("  missing  {}: {}", p.2, p.3)
                });
            }
        }
        let limits: BTreeMap<&str, f64> = LIMITS
            .iter()
            .map(|l| match l.0 {
                "streams.max" => (l.0, self.streams() as f64),
                "inventory.max" => (l.0, self.inventory() as f64),
                key => (key, self.ladder.limit(key)),
            })
            .collect();
        let shown: Vec<String> = limits.iter().map(|(k, v)| format!("{k} {v}")).collect();
        lines.push(format!("Limits: {}", shown.join(", ")));
        for g in &self.ladder.guards {
            lines.push(format!("Guard {}: {}", g.class, g.command));
        }
        if !self.facts.checks.is_empty() {
            lines.push("Checks to build".into());
            lines.extend(self.facts.checks.iter().map(|c| format!("  - {c}")));
        }
        let prerequisites: Vec<Value> = self
            .prerequisites
            .iter()
            .map(|p| json!({"rung": p.0, "met": p.1, "what": p.2, "how": p.3}))
            .collect();
        json!({"ok": true, "rung": self.rung, "earned": self.earned, "prerequisites": prerequisites,
               "caps": self.caps, "limits": limits, "guards": self.ladder.guards,
               "checks": self.facts.checks, "message": lines.join("\n")})
    }
}

/// A plan whose final checks lack a declared guard is rejected (SG-10).
pub fn guard_errors(ctx: &Ctx, checks: &[String]) -> Vec<String> {
    Ladder::load(ctx)
        .guards
        .iter()
        .filter(|g| !checks.iter().any(|c| c.trim() == g.command))
        .map(|g| {
            format!(
                "checks lacks the {} guard of this project: add `{}` to `checks`",
                g.class, g.command
            )
        })
        .collect()
}

pub fn cmd_ladder(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        [] | ["--json"] => Ok(standing(ctx).report()),
        ["set", key, ..] if args.len() > 2 => {
            let value = args[2..].join(" ");
            Ladder::load(ctx).change(key, &value)?;
            let (desk, mut st) = ctx.desk();
            st.memo = Some(format!("{key} {value}"));
            let a = decide::ask(
                &desk,
                &mut st,
                "ladder",
                "Ladder",
                String::new(),
                &format!("Set {key} to `{value}` on the ladder of this project?"),
                &[
                    ("Confirm", "lmc writes it to .checkpoint/ladder.json"),
                    ("Cancel", "The ladder stays as it is"),
                ],
            );
            desk.save(&st)?;
            Ok(json!({"ok": true, "actions": [a]}))
        }
        _ => fail("usage: lmc ladder [--json] | lmc ladder set <key> <value>"),
    }
}

/// The human confirmed the change the desk asked about: write it, with its `ladder` row.
pub fn confirm(ctx: &Ctx, st: &mut State) -> Res<()> {
    let memo = st.memo.take().unwrap_or_default();
    let (key, value) = memo.split_once(' ').unwrap_or_default();
    let mut ladder = Ladder::read(ctx)?;
    ladder.change(key, value)?;
    ctx.save_own(LADDER, &ladder)?;
    ctx.record(
        DESK_JOB,
        "ladder",
        "pass",
        &format!("{key} = {value}"),
        json!({"key": key, "value": value}),
    );
    Ok(())
}
