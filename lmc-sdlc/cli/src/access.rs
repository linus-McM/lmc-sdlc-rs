//! What the session can reach, listed before the plan is written: a step an agent could do with a
//! tool that only needs a sign-in is not a step for the human.
//!
//! The coordinator names the tools, because only the session knows its MCP servers. lmc finds the
//! state of the command-line tools it knows itself, and asks the human to sign in once.

use crate::ctx::{fail, run_shell, Ctx, Res, State};
use crate::decide;
use crate::flow::{cli, is_pre, next_cmd, verdict};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const READY: &str = "ready";
const SIGN_IN: &str = "needs-sign-in";
const MISSING: &str = "missing";
const STATES: [&str; 3] = [READY, SIGN_IN, MISSING];
/// The longest one probe may run, in seconds.
const PROBE_SECS: u64 = 20;
const NAME_MAX: usize = 60;

/// A tool lmc finds the state of itself: its name, the command that exits 0 when it is ready, and
/// the command that signs in (none when there is nothing to sign in to).
const KNOWN: [(&str, &str, Option<&str>); 5] = [
    ("gh", "gh auth status", Some("gh auth login")),
    ("aws", "aws sts get-caller-identity", Some("aws sso login")),
    ("eas", "eas whoami", Some("eas login")),
    (
        "simulators",
        "xcrun simctl list devices available | grep -q '(' || emulator -list-avds | grep -q .",
        None,
    ),
    (
        "devices",
        "xcrun devicectl list devices | grep -Eqw 'connected|available' || adb devices | grep -qw device",
        None,
    ),
];

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Tool {
    pub tool: String,
    /// One of `STATES`.
    pub state: String,
    /// The human chose to plan without this sign-in.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub declined: bool,
}

/// Only a build that asks every question lists the tools first, unless `LMC_ACCESS=off`: otherwise a
/// tool is used as if it works, and a sign-in is asked for when a worker meets it.
fn enabled() -> bool {
    !crate::auto::on() && std::env::var("LMC_ACCESS").map_or(true, |v| v != "off")
}

fn known(tool: &str) -> Option<&'static (&'static str, &'static str, Option<&'static str>)> {
    KNOWN.iter().find(|k| k.0 == tool)
}

fn probe(ctx: &Ctx, command: &str, sign_in: Option<&str>) -> &'static str {
    match (run_shell(&ctx.root, command, PROBE_SECS).0, sign_in) {
        (0, _) => READY,
        (127, _) | (_, None) => MISSING,
        _ => SIGN_IN,
    }
}

/// `lmc access <tool>[=<state>] ...`, or `lmc access none`: the tools the spec may need.
pub fn cmd_access(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let mut st = ctx.state()?;
    if !is_pre(&st) {
        return fail("the plan is approved: the tools are listed before it is written");
    }
    if args.is_empty() {
        return fail("usage: lmc access <tool>[=ready|needs-sign-in|missing] ... | none");
    }
    let mut tools: Vec<Tool> = vec![];
    for arg in args.iter().filter(|a| *a != "none") {
        let (name, said) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(n, s)| (n, Some(s)));
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() || name.chars().count() > NAME_MAX {
            return fail(format!(
                "{arg:?} names no tool (1 to {NAME_MAX} characters)"
            ));
        }
        let state = match (known(&name), said) {
            (Some((_, command, sign_in)), _) => probe(ctx, command, *sign_in).to_string(),
            (None, Some(s)) if STATES.contains(&s) => s.to_string(),
            (None, _) => {
                return fail(format!(
                    "say the state of {name}: `{name}={}`. lmc finds it itself only for {}",
                    STATES.join("|"),
                    KNOWN.map(|k| k.0).join(", ")
                ))
            }
        };
        tools.retain(|t| t.tool != name);
        tools.push(Tool {
            tool: name,
            state,
            declined: false,
        });
    }
    let listed: Vec<String> = tools.iter().map(line).collect();
    ctx.record(
        &st.slug,
        "access",
        "pass",
        &listed.join("; "),
        json!({"tools": tools}),
    );
    st.access = Some(tools);
    ctx.save(&st)?;
    Ok(json!({"ok": true, "access": st.access, "after": format!("run `{}`", next_cmd(&st))}))
}

fn line(t: &Tool) -> String {
    match (t.state.as_str(), t.declined) {
        (SIGN_IN, true) => format!("{} needs a sign-in the human declined", t.tool),
        (SIGN_IN, false) => format!("{} needs a sign-in", t.tool),
        (state, _) => format!("{} {state}", t.tool),
    }
}

/// Before the planner is sent: the coordinator lists the tools, then the human signs in to the
/// ones that only need that. `None` when the planner can go on. `unplanned`: there is no plan yet.
pub fn step(ctx: &Ctx, st: &mut State, unplanned: bool) -> Option<Value> {
    if st.access.is_none() && unplanned && enabled() {
        if !st.access_asked {
            st.access_asked = true;
            let names = KNOWN.map(|k| k.0);
            let action = json!({"kind": "access", "command": cli(st, "access"), "known": names,
                "spec": format!("{}/{}/spec.md", crate::ctx::WORK, st.slug), "states": STATES});
            return Some(verdict(st, vec![action]));
        }
        // Asked once, and the list never came: the planner goes on without it.
        ctx.record(
            &st.slug,
            "access",
            "fail",
            "the coordinator listed no tool; the plan is written without the list",
            json!({}),
        );
        st.access = Some(vec![]);
    }
    let open: Vec<&Tool> = st
        .access
        .iter()
        .flatten()
        .filter(|t| t.state == SIGN_IN && !t.declined)
        .collect();
    if open.is_empty() {
        return None;
    }
    let names: Vec<&str> = open.iter().map(|t| t.tool.as_str()).collect();
    let how: Vec<String> = open
        .iter()
        .map(|t| match known(&t.tool).and_then(|k| k.2) {
            Some(cmd) => format!("- {}: type `! {cmd}`", t.tool),
            None => format!("- {}: run `/mcp` and sign in", t.tool),
        })
        .collect();
    let question = format!(
        "Sign in to {} now? An agent can then do the steps that need it, and the plan does not give them to you.\n{}",
        names.join(" and "),
        how.join("\n")
    );
    let a = decide::ask(
        ctx,
        st,
        "access",
        "Sign in",
        String::new(),
        &question,
        &[
            (SIGNED_IN, "I signed in: the plan counts on it"),
            (
                "Go on without",
                "Plan without it: a step that needs it may be yours",
            ),
            ("Not yet", "Pause; sign in, then say continue"),
        ],
    );
    Some(verdict(st, vec![a]))
}

pub const SIGNED_IN: &str = "Signed in";

/// The human's answer. After a sign-in lmc looks again where it can, and asks again when the tool
/// still refuses.
pub fn answered(ctx: &Ctx, st: &mut State, signed_in: bool) {
    let open = st
        .access
        .iter_mut()
        .flatten()
        .filter(|t| t.state == SIGN_IN);
    for t in open {
        if !signed_in {
            t.declined = true;
            continue;
        }
        t.state = known(&t.tool)
            .map_or(READY, |(_, command, sign_in)| probe(ctx, command, *sign_in))
            .into();
    }
}

/// What the planner is told of the session's access.
pub fn planner(st: &State) -> String {
    let lines: Vec<String> = st.access.iter().flatten().map(line).collect();
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "\nAccess of this session: {}. A worker has every ready tool, so a step that a ready tool can do is a \
         worker's task and never the human's.\n",
        lines.join("; ")
    )
}
