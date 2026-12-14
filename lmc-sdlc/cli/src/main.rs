//! lmc: the gate CLI of lmc-sdlc, a CHECKPOINT-framework runner for Claude Code.
//!
//! Every subcommand prints one JSON verdict. `lmc next` is the coordinator's state machine: it
//! returns the exact actions to perform (spawn an agent, invoke a skill, ask the human, run a
//! command, wait for the human, or done). `lmc hook <event>` runs the Claude Code gates.

mod access;
mod auto;
mod batch;
mod ctx;
mod decide;
mod deliver;
mod diagram;
mod elsewhere;
mod experiment;
mod faults;
mod flow;
mod hooks;
mod impossible;
mod keep;
mod knowledge;
mod ladder;
mod plan;
mod repos;
mod settings;
mod signals;
mod spec;
mod steps;
mod streams;
mod stretch;
mod view;
mod worktree;

use ctx::{Ctx, Res};
use serde_json::{json, Value};

const VERSION: &str = env!("CARGO_PKG_VERSION");

type Cmd = fn(&Ctx, &[String]) -> Res<Value>;

const COMMANDS: &[(&str, Cmd, &str)] = &[
    (
        "init",
        flow::cmd_init,
        "init <spec> [--slug s] [--branch b] [--no-worktree] [--merged] [--kind feature|batch|experiment]\n                              start a feature in its git worktree; protects .checkpoint/",
    ),
    (
        "next",
        flow::cmd_next,
        "next [--stage plan|build]     the coordinator's next actions",
    ),
    (
        "access",
        access::cmd_access,
        "access <tool>[=<state>]... | none   the tools the spec may need, listed before the plan",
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
        "deliver",
        deliver::cmd_deliver,
        "deliver                       commit the finished work, push its branch, open the pull request",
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
    (
        "signals",
        signals::cmd_signals,
        "signals [--json]              revert rate, decision latency, kill discipline, inventory",
    ),
    (
        "revert",
        signals::cmd_revert,
        "revert <slug>                 ask the human to record a finished feature as reverted",
    ),
    (
        "decide",
        keep::cmd_decide,
        "decide <slug>                 decide a watched feature or a funnel stage before its date",
    ),
    (
        "impossible",
        impossible::cmd_impossible,
        "impossible [show <id> | rerun <id> [input] | export]   the tasks no run finished",
    ),
    (
        "ladder",
        ladder::cmd_ladder,
        "ladder [--json | set <key> <value>]   the rung, its prerequisites and the limits",
    ),
    (
        "waiting",
        streams::cmd_waiting,
        "waiting                       every active feature and what it waits on",
    ),
    (
        "view",
        view::cmd_view,
        "view [serve | --json]         the live page of every worktree: open it, run its server, or print what it shows",
    ),
    (
        "shelve",
        streams::cmd_shelve,
        "shelve [--stopped]            set the feature aside because the human asked; another can start",
    ),
    (
        "unshelve",
        streams::cmd_unshelve,
        "unshelve <slug>               go on with a feature that was set aside",
    ),
    (
        "stretch",
        stretch::cmd_stretch,
        "stretch <file> | stretch check <brief>   a stretch brief from a roadmap or a backlog",
    ),
    (
        "spec",
        spec::cmd_spec,
        "spec <idea | idea-file | slug | -> [--target <repo>] [--ref <folder>]... [--source <file>]... [--slug <slug>] [--new] [--again]\n                              an idea into a spec: its open decisions, each with its impact on the code\n  spec note <slug> <text | ->   an instruction of the human during a spec session\n  spec forget <slug> <text | ->   take such an instruction back\n  spec close <slug>             ask the human to end a spec session without a spec\n  spec reopen <slug> <id>... [-]   ask answered decisions of a spec session again",
    ),
    (
        "knowledge",
        knowledge::cmd_knowledge,
        "knowledge bootstrap|status|refresh|check|unhook   the code graph and the OKF bundle",
    ),
];

/// The commands about the repository, not about one feature.
const REPO: &[&str] = &[
    "init",
    "signals",
    "revert",
    "decide",
    "impossible",
    "knowledge",
    "ladder",
    "waiting",
    "view",
    "unshelve",
    "stretch",
    "spec",
];

/// The feature a command is about (PS-3).
fn bound(ctx: Ctx, name: &str, feature: Option<&str>) -> Res<Ctx> {
    match feature {
        None if REPO.contains(&name) => Ok(ctx),
        // `lmc status` lists the features when several are active.
        None if name == "status" => Ok(ctx.resolve(None).unwrap_or(ctx)),
        _ => ctx.resolve(feature),
    }
}

/// The commands that print a report.
const REPORTS: &[&str] = &["signals", "impossible", "ladder", "waiting"];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        None | Some("-h" | "--help") => {
            println!("lmc {VERSION}\n\nusage: lmc <command>\n");
            for (_, _, help) in COMMANDS {
                println!("  {help}");
            }
            println!("  hook <pre-tool|post-edit|post-bash|post-ask|subagent-start|subagent-stop|stop|prompt|session-start>\n  hook post-commit              git's post-commit hook: re-index the knowledge layer\n\nThe plan's open questions and the human decisions (approve, sign-off, retry, replan, abandon)\nare asked with AskUserQuestion; only the PostToolUse hook records an answer.");
            0
        }
        Some("--version") => {
            println!("lmc {VERSION}");
            0
        }
        // Git's hook, not Claude Code's: it has no event on stdin and no gate to run.
        Some("hook") if args.get(1).is_some_and(|e| e == "post-commit") => knowledge::post_commit(),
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
                let mut rest = args[1..].to_vec();
                // `--feature <slug>` at the end names the feature the command is about.
                let feature = (rest.len() >= 2 && rest[rest.len() - 2] == "--feature").then(|| {
                    let slug = rest.pop().unwrap_or_default();
                    rest.pop();
                    slug
                });
                let ctx = Ctx::discover();
                // `knowledge` reads and writes nothing under `.checkpoint/`, and `view` only reads.
                let free = ["init", "status", "next", "knowledge", "view"].contains(&name);
                let newer = (!["status", "knowledge", "view"].contains(&name))
                    .then(|| ctx.newer())
                    .flatten();
                let verdict = match (!free).then(|| ctx.broken_seal()).flatten() {
                    _ if newer.is_some() => json!({"ok": false, "reason": newer}),
                    Some(why) => {
                        json!({"ok": false, "reason": format!("{why}; run `lmc next` so the human can decide")})
                    }
                    None => {
                        // Several features and no name: `lmc status` says what each waits on.
                        let all = name == "status" && feature.is_none() && ctx.active().len() > 1;
                        let f = if all { streams::cmd_waiting } else { *f };
                        ladder::Ladder::read(&ctx)
                            .and_then(|_| bound(ctx, name, feature.as_deref()))
                            .and_then(|ctx| f(&ctx, &rest))
                    }
                    .unwrap_or_else(|b| {
                        let mut v = json!({"ok": false, "reason": b.reason});
                        v.as_object_mut().unwrap().extend(b.extra);
                        v
                    }),
                };
                // A report is for the human to read: text, unless `--json` asks for the verdict.
                let report = REPORTS.contains(&name) && !args.iter().any(|a| a == "--json");
                match verdict["message"].as_str().filter(|_| report) {
                    Some(text) => println!("{text}"),
                    None => println!("{verdict}"),
                }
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
