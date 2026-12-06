//! lmc: the gate CLI of lmc-sdlc, a CHECKPOINT-framework runner for Claude Code.
//!
//! Every subcommand prints one JSON verdict. `lmc next` is the coordinator's state machine: it
//! returns the exact actions to perform (spawn an agent, invoke a skill, ask the human, run a
//! command, wait for the human, or done). `lmc hook <event>` runs the Claude Code gates.

mod ctx;
mod decide;
mod diagram;
mod flow;
mod hooks;
mod plan;
mod settings;

use ctx::{Ctx, Res};
use serde_json::{json, Value};

const VERSION: &str = env!("CARGO_PKG_VERSION");

type Cmd = fn(&Ctx, &[String]) -> Res<Value>;

const COMMANDS: &[(&str, Cmd, &str)] = &[
    (
        "init",
        flow::cmd_init,
        "init <spec> [--slug s]        start a feature; protects .checkpoint/",
    ),
    (
        "next",
        flow::cmd_next,
        "next [--stage plan|build]     the coordinator's next actions",
    ),
    (
        "change",
        flow::cmd_change,
        "change <text>                 a change the human asked for before approval",
    ),
    (
        "summary",
        flow::cmd_summary,
        "summary                       the approval summary",
    ),
    (
        "diagram",
        flow::cmd_diagram,
        "diagram [--check]             lay out plan.drawio, or check a drawing",
    ),
    (
        "task",
        flow::cmd_task,
        "task show|check <id>          task JSON / run its approved check",
    ),
    (
        "verify",
        flow::cmd_verify,
        "verify                        rerun every check after the build",
    ),
    (
        "status",
        flow::cmd_status,
        "status                        phase and task states",
    ),
    (
        "resume",
        flow::cmd_resume,
        "resume                        continue after the human said \"Not yet\"",
    ),
    (
        "pause",
        flow::cmd_pause,
        "pause                         pause because the human asked to stop for now",
    ),
    (
        "replan",
        flow::cmd_replan,
        "replan [<change>]             ask the human to withdraw approval (and make the change)",
    ),
    (
        "abandon",
        flow::cmd_abandon,
        "abandon                       ask the human to end the feature",
    ),
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        None | Some("-h" | "--help") => {
            println!("lmc {VERSION}\n\nusage: lmc <command>\n");
            for (_, _, help) in COMMANDS {
                println!("  {help}");
            }
            println!("  hook <pre-tool|post-edit|post-bash|post-ask|subagent-stop|stop|prompt|session-start>\n\nThe plan's open questions and the human decisions (approve, sign-off, retry, replan, abandon)\nare asked with AskUserQuestion; only the PostToolUse hook records an answer.");
            0
        }
        Some("--version") => {
            println!("lmc {VERSION}");
            0
        }
        Some("hook") => hooks::run(args.get(1).map(String::as_str).unwrap_or("")),
        Some(name) => match COMMANDS.iter().find(|(n, _, _)| *n == name) {
            None => {
                println!(
                    "{}",
                    json!({"ok": false, "reason": format!("unknown command {name}; see `lmc --help`")})
                );
                2
            }
            Some((_, f, _)) => {
                let ctx = Ctx::discover();
                let free = ["init", "status", "next"].contains(&name);
                let verdict = match ctx.broken_seal().filter(|_| !free) {
                    Some(why) => {
                        json!({"ok": false, "reason": format!("{why}; run `lmc next` so the human can decide")})
                    }
                    None => f(&ctx, &args[1..]).unwrap_or_else(|b| {
                        let mut v = json!({"ok": false, "reason": b.reason});
                        v.as_object_mut().unwrap().extend(b.extra);
                        v
                    }),
                };
                println!("{verdict}");
                if verdict["ok"] == true {
                    0
                } else {
                    1
                }
            }
        },
    };
    std::process::exit(code);
}
