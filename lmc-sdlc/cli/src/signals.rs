//! The signals of the ladder: revert rate, decision latency, kill discipline and the inventory.
//! They are read from the ledger and git only.

use crate::ctx::{epoch, fail, secs, Ctx, Res, Reverting, State};
use crate::decide;
use crate::flow::{n, verdict};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

/// How many finished features the signals are read over.
const WINDOW: usize = 20;
/// The rung every project starts on: one feature at a time.
const RUNG: u64 = 2;
const DAY: i64 = 86_400;

static REVERTS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"This reverts commit ([0-9a-f]{7,40})").unwrap());

/// What a plan claimed at approval: its files, the approved commit and the base branch.
struct Claim {
    files: Vec<String>,
    head: String,
    base: String,
}

/// One feature as the ledger tells it, from its `init` row on.
#[derive(Default)]
struct Feature {
    job: String,
    /// The index of its `init` row.
    first: usize,
    claim: Option<Claim>,
    /// When its last verification passed, while that verification stands.
    verified: Option<i64>,
    done: Option<i64>,
    abandoned: bool,
    reverted: bool,
    /// When its keep decision is overdue, while it is watching.
    overdue: Option<i64>,
    kill_verdict: bool,
    killed: bool,
    killed_on_time: bool,
}

fn features(led: &[Value]) -> Vec<Feature> {
    let mut all: Vec<Feature> = vec![];
    for (i, r) in led.iter().enumerate() {
        let (job, gate) = (
            r["job"].as_str().unwrap_or(""),
            r["gate"].as_str().unwrap_or(""),
        );
        if gate == "init" {
            all.push(Feature {
                job: job.into(),
                first: i,
                ..Default::default()
            });
            continue;
        }
        let pass = r["result"] == "pass";
        let ts = r["ts"].as_str().and_then(secs);
        // A revert is found after the feature ended, when its slug may be in use again.
        let found = if gate == "revert" {
            all.iter_mut()
                .rev()
                .find(|f| f.job == job && f.done.is_some() && !f.reverted)
        } else {
            all.iter_mut().rev().find(|f| f.job == job)
        };
        let Some(f) = found else { continue };
        match gate {
            "claim" if pass => {
                f.claim = Some(Claim {
                    files: r["files"]
                        .as_array()
                        .map(|xs| {
                            xs.iter()
                                .filter_map(|x| x.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default(),
                    head: r["head"].as_str().unwrap_or("").into(),
                    base: r["base"].as_str().unwrap_or("").into(),
                })
                .filter(|c| !(c.files.is_empty() || c.head.is_empty() || c.base.is_empty()))
            }
            "verify" => f.verified = ts.filter(|_| pass),
            "replan" => f.verified = None,
            "done" if pass => f.done = ts,
            "abandon" => f.abandoned = true,
            "revert" => f.reverted = true,
            "watch" => f.overdue = r["decide_by"].as_str().and_then(secs).map(|d| d + DAY),
            "keep" if !pass => f.kill_verdict = true,
            "keep" | "override" => f.overdue = None,
            "kill" if pass => {
                f.killed = true;
                f.killed_on_time = r["on_time"] == true;
                f.overdue = None;
            }
            _ => {}
        }
    }
    all
}

/// The last `WINDOW` finished features, oldest first, as indexes into `feats`.
fn window(feats: &[Feature]) -> Vec<usize> {
    let finished: Vec<usize> = (0..feats.len())
        .filter(|&i| feats[i].done.is_some())
        .collect();
    finished[finished.len().saturating_sub(WINDOW)..].to_vec()
}

/// Looks on the base branch for the work of every finished feature of the window. A feature whose
/// claimed files are back at their approved content, or whose commit git reverted, gets its
/// `revert` row. Returns the features whose work never reached the base branch.
fn detect(ctx: &Ctx, feats: &mut [Feature], win: &[usize]) -> Vec<usize> {
    let mut unlanded = vec![];
    let mut owned: HashSet<String> = HashSet::new();
    // Newest first: a revert commit that touches the files of two features is the later one's.
    for &i in win.iter().rev() {
        let f = &feats[i];
        let Some(c) = f.claim.as_ref().filter(|_| !f.reverted && !f.killed) else {
            continue;
        };
        let paths: Vec<&str> = c.files.iter().map(String::as_str).collect();
        let range = format!("{}..{}", c.head, c.base);
        let on = |args: &[&str]| ctx.git(&[args, &["--"], &paths].concat());
        // No answer: the approved commit or the base branch is gone, so nothing can be said.
        let Some(diff) = on(&["diff", "--name-only", &c.head, &c.base]) else {
            continue;
        };
        let same = diff.trim().is_empty();
        let touched = on(&["rev-list", "-n1", &range]).is_some_and(|o| !o.trim().is_empty());
        let how = if same && touched {
            Some(json!({"how": "content"}))
        } else if same {
            unlanded.push(i);
            None
        } else {
            let log = on(&[
                "log",
                "--grep=^This reverts commit",
                "--format=%H%n%b%x00",
                &range,
            ]);
            log.unwrap_or_default()
                .split('\0')
                .filter_map(|entry| {
                    let (sha, body) = entry.trim().split_once('\n')?;
                    let undone = REVERTS.captures(body)?.get(1)?.as_str().to_string();
                    Some((sha.to_string(), undone))
                })
                .find(|(sha, undone)| {
                    !owned.contains(sha)
                        && ctx
                            .git(&["merge-base", "--is-ancestor", &c.head, undone])
                            .is_some()
                })
                .map(|(sha, _)| {
                    owned.insert(sha.clone());
                    json!({"how": "commit", "commit": sha})
                })
        };
        if let Some(extra) = how {
            let detail = format!("its work is no longer on {}", c.base);
            ctx.record(&f.job, "revert", "pass", &detail, extra);
            feats[i].reverted = true;
        }
    }
    unlanded
}

/// The time from each decision's `asked` row to the human's answer, with its kind, over the
/// rows from `from` on. "Not yet" does not stop the clock: it runs on into the question that is
/// asked next for the same kind.
fn latencies(led: &[Value], from: usize) -> Vec<(String, i64)> {
    let mut open: HashMap<(&str, &str), (&str, i64)> = HashMap::new();
    let mut held: HashMap<(&str, &str), i64> = HashMap::new();
    let mut out = vec![];
    for r in &led[from..] {
        let (Some(job), Some(id), Some(ts)) = (
            r["job"].as_str(),
            r["decision"].as_str(),
            r["ts"].as_str().and_then(secs),
        ) else {
            continue;
        };
        match r["gate"].as_str() {
            Some("asked") => {
                let kind = r["kind"].as_str().unwrap_or("");
                let start = held.remove(&(job, kind)).unwrap_or(ts);
                open.insert((job, id), (kind, start));
            }
            Some("human") => {
                if let Some((kind, start)) = open.remove(&(job, id)) {
                    if r["result"] == "pass" {
                        out.push((kind.to_string(), ts - start));
                    } else {
                        held.insert((job, kind), start);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The median and the 90th percentile of `xs`, in seconds, with the sample size.
fn spread(mut xs: Vec<i64>) -> Value {
    xs.sort_unstable();
    let n = xs.len();
    if n == 0 {
        return json!({"sample": 0});
    }
    json!({"median_s": (xs[(n - 1) / 2] + xs[n / 2]) / 2, "p90_s": xs[(n * 9).div_ceil(10) - 1], "sample": n})
}

fn share(part: usize, whole: usize) -> Value {
    json!({"rate": (whole > 0).then(|| part as f64 / whole as f64), "sample": whole})
}

/// A count of waiting features and the age of the oldest, from the moments they began to wait.
fn stock(since: impl Iterator<Item = i64>, now: i64) -> Value {
    let ages: Vec<i64> = since.map(|s| now - s).collect();
    json!({"count": ages.len(), "oldest_s": ages.iter().max()})
}

fn rate_text(v: &Value) -> String {
    v["rate"]
        .as_f64()
        .map_or("n/a".into(), |r| format!("{r:.2}"))
}

/// A duration in its largest whole unit.
fn span(s: i64) -> String {
    match s {
        ..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..DAY => format!("{}h", s / 3600),
        _ => format!("{}d", s / DAY),
    }
}

fn spread_text(v: &Value) -> String {
    match (v["median_s"].as_i64(), v["p90_s"].as_i64()) {
        (Some(m), Some(p)) => format!("median {}, p90 {} ({})", span(m), span(p), v["sample"]),
        _ => "n/a (0)".into(),
    }
}

fn stock_text(v: &Value) -> String {
    match v["oldest_s"].as_i64() {
        Some(age) => format!("{}, oldest {}", v["count"], span(age)),
        None => "0".into(),
    }
}

fn revert_rate(feats: &[Feature], win: &[usize]) -> Value {
    share(
        win.iter().filter(|&&i| feats[i].reverted).count(),
        win.len(),
    )
}

pub fn cmd_signals(ctx: &Ctx, args: &[String]) -> Res<Value> {
    if args.iter().any(|a| a != "--json") {
        return fail("usage: lmc signals [--json]");
    }
    let led = ctx.ledger();
    let mut feats = features(&led);
    let win = window(&feats);
    let unlanded = detect(ctx, &mut feats, &win);
    let now = epoch();

    let revert = revert_rate(&feats, &win);
    let waits = latencies(&led, win.first().map_or(0, |&i| feats[i].first));
    let mut by_kind: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
    for (kind, wait) in &waits {
        by_kind.entry(kind).or_default().push(*wait);
    }
    let kinds: BTreeMap<&str, Value> = by_kind.into_iter().map(|(k, xs)| (k, spread(xs))).collect();
    let mut latency = spread(waits.iter().map(|w| w.1).collect());
    let verdicts: Vec<&Feature> = win
        .iter()
        .map(|&i| &feats[i])
        .filter(|f| f.kill_verdict)
        .collect();
    let kill = share(
        verdicts
            .iter()
            .filter(|f| f.killed && f.killed_on_time)
            .count(),
        verdicts.len(),
    );
    let unsigned = stock(
        feats
            .iter()
            .filter(|f| f.done.is_none() && !f.abandoned)
            .filter_map(|f| f.verified),
        now,
    );
    let unlanded = stock(unlanded.iter().filter_map(|&i| feats[i].done), now);
    let overdue = stock(
        feats.iter().filter_map(|f| f.overdue).filter(|&d| d <= now),
        now,
    );

    let mut lines = vec![
        format!(
            "Signals over the last {} (window {WINDOW})",
            n(win.len(), "finished feature")
        ),
        format!(
            "Revert rate       {} ({})",
            rate_text(&revert),
            revert["sample"]
        ),
        format!("Decision latency  {}", spread_text(&latency)),
    ];
    lines.extend(
        kinds
            .iter()
            .map(|(k, v)| format!("  {k:<16}{}", spread_text(v))),
    );
    lines.extend([
        format!(
            "Kill discipline   {} ({})",
            rate_text(&kill),
            kill["sample"]
        ),
        "Inventory".into(),
        format!("  verified, not signed     {}", stock_text(&unsigned)),
        format!("  done, not on base        {}", stock_text(&unlanded)),
        format!("  watching, past decide_by {}", stock_text(&overdue)),
    ]);
    latency["kinds"] = json!(kinds);
    Ok(
        json!({"ok": true, "window": WINDOW, "features": win.len(), "revert": revert,
              "latency": latency, "kill": kill,
              "inventory": {"unsigned": unsigned, "unlanded": unlanded, "overdue": overdue},
              "message": lines.join("\n")}),
    )
}

/// The last line of `lmc status`: the rung, the revert rate and the decisions the human owes.
pub fn status(ctx: &Ctx, owed: usize, v: &mut Value) {
    let feats = features(&ctx.ledger());
    let win = window(&feats);
    let revert = revert_rate(&feats, &win);
    v["message"] = json!(format!(
        "{}\nRung {RUNG}. Revert rate {} ({}). {} owed.",
        v["message"].as_str().unwrap_or(""),
        rate_text(&revert),
        n(win.len(), "finished feature"),
        n(owed, "decision")
    ));
    v["rung"] = json!(RUNG);
    v["revert"] = revert;
    v["owed"] = json!(owed);
}

pub fn cmd_revert(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let [slug] = args else {
        return fail("usage: lmc revert <slug>");
    };
    if !ctx.has_state() {
        return fail("no feature has run here, so there is none to revert");
    }
    let mut st = ctx.state()?;
    if st.pending.is_some() {
        return fail("a decision is open: answer it first");
    }
    let stands = features(&ctx.ledger())
        .iter()
        .any(|f| f.job == *slug && f.done.is_some() && !f.reverted && !f.killed);
    if !stands {
        return fail(format!(
            "{slug} is not a finished feature that still stands"
        ));
    }
    st.revert = Some(Reverting {
        slug: slug.clone(),
        confirmed: false,
    });
    let a = revert_ask(ctx, &mut st).expect("the revert was just set");
    ctx.save(&st)?;
    Ok(verdict(&st, vec![a]))
}

/// The open question of `lmc revert`: first whether to record it, then what would have caught it.
pub fn revert_ask(ctx: &Ctx, st: &mut State) -> Option<Value> {
    let r = st.revert.clone()?;
    Some(if r.confirmed {
        decide::ask(
            ctx,
            st,
            "caught",
            "Missed check",
            String::new(),
            &format!(
                "What check would have caught the revert of {}? Type it as Other.",
                r.slug
            ),
            &[
                ("No check", "No check would have caught it"),
                ("Not known", "It is not known yet"),
            ],
        )
    } else {
        decide::ask(
            ctx,
            st,
            "revert",
            "Revert",
            String::new(),
            &format!(
                "Record {} as reverted? It counts in the revert rate.",
                r.slug
            ),
            &[
                ("Reverted", "Its work was taken back out"),
                ("Not reverted", "Record nothing"),
            ],
        )
    })
}

/// The human said what would have caught the revert: the `revert` row is written.
pub fn reverted(ctx: &Ctx, st: &mut State, check: &str) {
    if let Some(r) = st.revert.take() {
        ctx.record(
            &r.slug,
            "revert",
            "pass",
            "the human reported the revert",
            json!({"how": "human", "check": check}),
        );
    }
}
