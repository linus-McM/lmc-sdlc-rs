//! Keep or kill (spec 04 §12). A finished feature with a `keep` rule is watched until its
//! decide-by date; then code compares a reading with the threshold. No agent takes part.

use crate::ctx::{epoch, fail, io, now, run_shell, secs, tail, Ctx, Res, State, Watch};
use crate::decide;
use crate::flow::{n, CLI};
use crate::plan::{Keep, Plan};
use crate::signals::DAY;
use serde_json::{json, Value};
use std::fs;

/// What each kill taught, in the human's words. No model writes this file.
pub const LEARNING: &str = "learning.md";

/// The build is done and signed: the feature is watched until its decide-by date (KL-8).
pub fn watch(ctx: &Ctx, st: &mut State, keep: &Keep) {
    ctx.record(
        &st.slug,
        "watch",
        "pass",
        &format!("{} {} by {}", keep.metric, keep.threshold, keep.decide_by),
        json!({"decide_by": keep.decide_by}),
    );
    st.watch = Some(Watch {
        decide_by: keep.decide_by.clone(),
        ..Default::default()
    });
}

/// A reading or a kill is on time through the decide-by day and the grace days after it.
pub fn on_time(ctx: &Ctx, w: &Watch) -> bool {
    let grace = crate::ladder::Ladder::load(ctx).limit("kill.grace_days");
    epoch() <= secs(&w.decide_by).unwrap_or(0) + DAY + (grace * DAY as f64) as i64
}

/// The decision is due on the decide-by date, or earlier when the human asked (KL-9).
pub fn due(w: &Watch) -> bool {
    w.early || secs(&w.decide_by).map_or(true, |d| epoch() >= d)
}

/// The question a watched feature asks now, if any: the reading when the decision is due and
/// `read` gave none (KL-10), then remove or keep after a kill verdict (KL-12).
pub fn step(ctx: &Ctx, st: &mut State, plan: &Plan) -> Option<Value> {
    let (Some(w), Some(keep)) = (st.watch.clone(), plan.keep.as_ref()) else {
        return None;
    };
    if st.held || !(w.verdict.is_some() || due(&w)) {
        return None;
    }
    if w.verdict.is_none() {
        let read = keep
            .read
            .as_ref()
            .map(|c| (c, run_shell(&ctx.tree, c, 600)));
        let value = read
            .as_ref()
            .filter(|(_, (code, _))| *code == 0)
            .and_then(|(_, (_, out))| out.trim().parse::<f64>().ok());
        if value.is_none() && on_time(ctx, &w) {
            let intro = read.map_or(String::new(), |(c, (code, out))| {
                format!("`{c}` printed no number (exit {code}): {}", tail(&out, 3))
            });
            return Some(decide::ask(
                ctx,
                st,
                "reading",
                "Reading",
                intro,
                &format!(
                    "{}: the keep rule is {} {}, decided by {}. Type the reading as a number.",
                    st.title, keep.metric, keep.threshold, keep.decide_by
                ),
                &[
                    (
                        "No reading",
                        "None can be taken: the verdict is kill, and you choose to remove or keep",
                    ),
                    ("Not yet", "Ask again when I say continue"),
                ],
            ));
        }
        judge(ctx, st, keep, value);
    }
    let reading = st.watch.as_ref()?.verdict.clone()?;
    let kill = plan.exposure.as_ref().map_or(String::new(), |x| {
        format!(
            " To turn it off now, run `{}` yourself: lmc never runs it.",
            x.kill
        )
    });
    let removal = format!(
        "Build the {} that take it out; no new approval",
        n(keep.removal.tasks.len(), "removal task")
    );
    Some(decide::ask(
        ctx,
        st,
        "kill",
        "Keep or kill",
        String::new(),
        &format!(
            "{}: {} is {reading}, and the keep rule is {}.{kill} Remove it?",
            st.title, keep.metric, keep.threshold
        ),
        &[
            ("Remove now", &removal),
            (
                "Keep anyway",
                "Type `Keep anyway: <reason>`; the reason goes in the ledger",
            ),
        ],
    ))
}

/// Code compares the reading with the threshold (KL-11). A reading that meets it closes the
/// feature as kept; any other outcome, and no reading, is a kill verdict.
pub fn judge(ctx: &Ctx, st: &mut State, keep: &Keep, value: Option<f64>) {
    let Some(w) = st.watch.as_ref() else { return };
    let on_time = on_time(ctx, w);
    if let Some(v) = value {
        ctx.record(
            &st.slug,
            "reading",
            "pass",
            &format!("{} is {v}", keep.metric),
            json!({"value": v}),
        );
    }
    let met = value.and_then(|v| keep.met(v)).unwrap_or(false);
    let said = value.map_or("no reading".to_string(), |v| v.to_string());
    ctx.record(
        &st.slug,
        "keep",
        if met { "pass" } else { "fail" },
        &format!("{} is {said}, the rule is {}", keep.metric, keep.threshold),
        json!({"value": value, "threshold": keep.threshold, "on_time": on_time}),
    );
    st.watch = st.watch.take().filter(|_| !met).map(|w| Watch {
        verdict: Some(said),
        ..w
    });
}

/// `Keep anyway` needs a typed reason (KL-13). Returns what Claude is told when there is none.
pub fn keep_anyway(ctx: &Ctx, st: &mut State, answer: &str) -> Option<String> {
    let reason = answer["Keep anyway".len()..]
        .trim_start_matches([':', ' '])
        .trim();
    if reason.is_empty() {
        return Some(
            "lmc did not accept `Keep anyway` without a reason. Tell the human that the question comes again, \
             and that they type `Keep anyway: <reason>`."
                .into(),
        );
    }
    ctx.record(
        &st.slug,
        "override",
        "pass",
        reason,
        json!({"reason": reason}),
    );
    st.watch = None;
    None
}

/// One line on what the kill taught (KL-16), asked once the removal is done.
pub fn learned_ask(ctx: &Ctx, st: &mut State) -> Option<Value> {
    (st.learn && !st.held).then(|| {
        decide::ask(
            ctx,
            st,
            "learned",
            "Learned",
            String::new(),
            &format!("{} is removed. What did it teach? Type one line.", st.title),
            &[
                ("Nothing new", "Write that it taught nothing new"),
                ("Not yet", "Ask again when I say continue"),
            ],
        )
    })
}

/// The human's line goes to `lmc/<slug>/learning.md`.
pub fn learned(ctx: &Ctx, st: &mut State, line: &str) -> Res<()> {
    log(ctx, st, &format!("killed: {line}"))?;
    st.learn = false;
    Ok(())
}

/// One dated entry of `lmc/<slug>/learning.md`, on one line.
pub fn log(ctx: &Ctx, st: &State, entry: &str) -> Res<()> {
    let file = ctx.work(st).join(LEARNING);
    let mut text =
        fs::read_to_string(&file).unwrap_or_else(|_| format!("# What {} taught\n", st.title));
    let entry = entry.split_whitespace().collect::<Vec<_>>().join(" ");
    text += &format!("\n- {} {entry}\n", &now()[..10]);
    io("write learning.md", fs::write(&file, text))
}

/// Where the keep rule of a finished feature stands, from its rows since `init`.
pub fn line(ctx: &Ctx, st: &State) -> Option<String> {
    let led = ctx.ledger_of(&st.slug);
    let row = led
        .iter()
        .rev()
        .take_while(|r| r["gate"] != "init")
        .find(|r| {
            ["watch", "keep", "override", "kill"]
                .iter()
                .any(|g| r["gate"] == *g)
        })?;
    let detail = row["detail"].as_str().unwrap_or("");
    Some(match (row["gate"].as_str()?, row["result"] == "pass") {
        ("watch", _) => format!(
            "Watched: {detail}. `{CLI} decide {}` decides earlier.",
            st.slug
        ),
        ("keep", true) => format!("Kept: {detail}."),
        ("keep", false) => format!("Kill verdict: {detail}."),
        ("override", _) => format!("Kept by override: {detail}."),
        _ => format!("Killed: {detail}."),
    })
}

/// One line for `lmc status`: every watched feature, and whether its decision is due (KL-9).
pub fn status(ctx: &Ctx) -> Option<String> {
    let all: Vec<String> = ctx
        .watching()
        .iter()
        .filter_map(|(_, st)| {
            let w = st.watch.as_ref()?;
            Some(if due(w) {
                format!("{}: keep decision due ({})", st.slug, w.decide_by)
            } else {
                format!("{}: watched until {}", st.slug, w.decide_by)
            })
        })
        .collect();
    (!all.is_empty()).then(|| all.join("; "))
}

/// `lmc decide <slug>`: the human asks for the keep decision before its date (KL-9). As with
/// `lmc pause`, only a message the human wrote since the last `lmc next` allows it.
pub fn cmd_decide(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let [slug] = args else {
        return fail("usage: lmc decide <slug>");
    };
    let watched = ctx.watching().into_iter().find(|f| f.1.slug == *slug);
    let funnel = ctx
        .features()
        .into_iter()
        .find(|f| f.1.slug == *slug && f.1.phase == "funnel");
    let Some((c, mut st)) = funnel.or(watched.filter(|f| f.1.watch.is_some())) else {
        return fail(format!("no feature `{slug}` is watched here"));
    };
    if !ctx.features().iter().any(|f| f.1.prompted) {
        return fail(
            "lmc decides before the date only when the human asks, and the human has written nothing since the \
             last `lmc next`",
        );
    }
    if let Some(w) = st.watch.as_mut() {
        w.early = true;
    }
    if let Some(e) = st.exp.as_mut().filter(|_| st.phase == "funnel") {
        e.early = true;
    }
    st.held = false;
    c.save(&st)?;
    Ok(
        json!({"ok": true, "message": format!("The decision of {} is due now.", st.title),
              "after": format!("run `{CLI} next --feature {slug}`")}),
    )
}
