//! Claude Code hooks: the L3 gates. Each reads the event JSON on stdin and prints a decision.

use crate::ctx::*;
use crate::flow::Planner;
use crate::flow::{
    actionable, cli, load_plan, next_cmd, PLANNER_REPLY_MAX, PRE_APPROVAL, REVIEWER_REPLY_MAX,
    WORKER_REPLY_MAX,
};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

/// Shell calls that could forge a hook event, and so a human answer: the words `lmc hook`, with any
/// quotes and escapes in them, and any redirects between them. A quote or a substitution in the
/// target of a redirect can end at any later one, so this finds too much before too little. The case
/// of the letters does not count here and below: on a disk that ignores it, `LMC` is `lmc`.
static FORGE: LazyLock<Regex> = LazyLock::new(|| {
    let word = |letters: &str| letters.split("").collect::<Vec<_>>().join(r#"["'$\\]*"#);
    let target = r#"(?:\\.|[<>]?["'`(].*["'`)]|[^\s;&|<>"'`()\\])+"#;
    let redirect = format!(r"(?:\d+|&|\{{\w+\}})?[<>]+[-&|!]*[\s\\]*{target}");
    Regex::new(&format!(
        r#"(?si)\b{}(?:{})?(?:[\s"'$\\]|{redirect})+{}\b"#,
        word("lmc"),
        word("-bin"),
        word("hook")
    ))
    .unwrap()
});
/// The folder `.lmc` as a part of a path: the tamper seals and the records of the specs lmc wrote are
/// in it. In the JSON of a connector's input, a line break before it is `\n`. A variable before it can
/// end with the slash.
static HOME_DIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^\w.-]|\\[nrt]|\$\w+)\.lmc(?:$|[^\w.-])|\.lmc/(?:seals|specs)").unwrap()
});
/// A word of a shell command that runs nothing itself and ends where it seems to: no substitution,
/// no escape and no comment.
const WORD: &str =
    r##"(?:"(?:[^"`$\\]|\$(?:\w+|\{\w+\}))*"|'[^']*'|[^\s"'`$\\;&|<>()#]|\$(?:\w+|\{\w+\}))+"##;
/// A call of lmc with the assignments before it (group 1).
static ANY_CALL: LazyLock<String> = LazyLock::new(|| {
    format!(
        r#"((?:[A-Za-z_]\w*={WORD}[ \t]+)*)(?:"(?:[^"`$\\]|\$\{{\w+\}})*/lmc(?:-bin)?"|(?:{WORD}/)?lmc(?:-bin)?)[ \t]+"#
    )
});
/// The first `lmc spec` or `lmc init` (group 2) of a command, where a command can begin. Text in
/// quotes is no call.
static BEGINS: LazyLock<Regex> = LazyLock::new(|| {
    let before = r#"^(?:'[^']*'|"(?:\\.|[^"\\])*"|\\.|[^'"\\])*?(?:^|[;&|\n])\s*"#;
    Regex::new(&format!(r"(?s){before}{}(spec|init)(?:\s|$)", *ANY_CALL)).unwrap()
});
/// A command that begins with `lmc spec` and gives it the idea as a heredoc the shell changes
/// nothing in.
static IDEA: LazyLock<Regex> = LazyLock::new(|| {
    let call = &*ANY_CALL;
    Regex::new(&format!(
        r"^\s*{call}spec(?:[ \t]+{WORD})*[ \t]+<<'LMC_IDEA'[ \t]*\n"
    ))
    .unwrap()
});
static CD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[;&|\n(])\s*cd[ \t]+([^;&|\n]+)").unwrap());
static ROOT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bLMC_ROOT=("[^"]*"|'[^']*'|[^\s;&|]*)"#).unwrap());
/// A shell segment that touches `.checkpoint` is allowed only as a bare `lmc` call or a plain read.
static LMC_CALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\./)?\.checkpoint/lmc(\s|$)").unwrap());
static READ_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(cat|head|tail|grep|rg|jq|ls|wc|less|stat|file|find|git check-ignore)(?:[\s<]|$)")
        .unwrap()
});
/// The options with which `find` only reads. Every other one is refused: some run a command, delete,
/// or write a file.
const FIND_READS: [&str; 24] = [
    "-name",
    "-iname",
    "-path",
    "-ipath",
    "-type",
    "-maxdepth",
    "-mindepth",
    "-depth",
    "-newer",
    "-mtime",
    "-mmin",
    "-size",
    "-empty",
    "-print",
    "-print0",
    "-ls",
    "-not",
    "-o",
    "-or",
    "-a",
    "-and",
    "-prune",
    "-L",
    "-H",
];
/// A quoted text in which the shell changes nothing.
static LITERAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"'[^']*'|"[^"$`\\]*""#).unwrap());
/// The feature an lmc command names at its end.
static FEATURE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"--feature\s+([a-z0-9-]+)").unwrap());
/// Where a command inside another one starts: `$(`, a backtick, `<(` and `>(`.
static NESTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$\(|`|[<>]\(").unwrap());
static SEGMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"&&|\|\||[;&|\n]").unwrap());
/// A file-descriptor duplication such as `2>&1`: it writes no file, and its `&` ends no command.
/// `>&` followed by anything but a descriptor number is a redirect into a file and is not matched.
pub(crate) static FD_DUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\d*>&\d+(\s|$|[;|&)])").unwrap());

fn emit(v: Value) -> i32 {
    println!("{v}");
    0
}

/// What a PreToolUse hook prints: `deny`, or `ask` for Claude Code's own permission prompt.
fn permission(decision: &str, reason: &str) -> Value {
    json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": decision,
            "permissionDecisionReason": format!("lmc-sdlc: {reason}")}})
}

fn deny(reason: &str) -> i32 {
    emit(permission("deny", reason))
}

/// No gate refuses the call: the human is asked for the reason there is, if there is one.
fn ask(why: Option<String>) -> i32 {
    why.map_or(0, |why| emit(permission("ask", &why)))
}

const UNANSWERED: &str =
    "a question goes to the human unanswered; call AskUserQuestion without `answers`";

/// How to take back what a shell command wrote. Reverting the whole file to HEAD would also drop
/// the human's own uncommitted edits in it.
const UNDO: &str =
    "Do not run `git checkout`, `git restore` or `git stash` on it: that also drops \
                    uncommitted edits the human made in the file.";

fn block(reason: &str) -> i32 {
    emit(json!({"decision": "block", "reason": format!("lmc-sdlc: {reason}")}))
}

/// What a hook after a tool call says to Claude. For a call that failed, Claude Code takes only
/// `additionalContext`.
fn tell(ev: &Value, reason: &str) -> i32 {
    if ev["hook_event_name"] != "PostToolUseFailure" {
        return block(reason);
    }
    emit(
        json!({"hookSpecificOutput": {"hookEventName": "PostToolUseFailure",
                 "additionalContext": format!("lmc-sdlc: {reason}")}}),
    )
}

/// The path a tool names, absolute and with its links resolved.
pub(crate) fn absolute(ctx: &Ctx, p: &str) -> PathBuf {
    let path = Path::new(p);
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        ctx.root.join(path)
    };
    abs.canonicalize().unwrap_or_else(|_| {
        // Not on disk yet: drop its `.` and `..` parts as the tools do, and resolve the folders that
        // are there.
        let mut plain = PathBuf::new();
        for part in abs.components() {
            match part {
                Component::ParentDir => {
                    plain.pop();
                }
                Component::CurDir => {}
                part => plain.push(part),
            }
        }
        let mut dir = plain.as_path();
        while let Some(up) = dir.parent() {
            dir = up;
            if let Ok(real) = dir.canonicalize() {
                return real.join(plain.strip_prefix(dir).unwrap_or(&plain));
            }
        }
        plain
    })
}

/// The file an Edit, Write or NotebookEdit names.
pub(crate) fn edited(ti: &Value) -> Option<&str> {
    ti["file_path"].as_str().or(ti["notebook_path"].as_str())
}

/// The feature a hook event is about when several are active (PS-3): the one a question, a file
/// or a command names, then the one of the session. With it, why the edit the event carries is
/// not this session's to make (PS-6).
fn bind(ctx: Ctx, ev: &Value) -> (Ctx, Option<String>) {
    if ctx.single() {
        return (ctx, None);
    }
    let feats = ctx.active();
    // A finished feature that lmc still asks about is named by its question or its command.
    let watched = ctx.watching();
    // The feature whose folder under `lmc/` or whose worktree the path is in.
    let owner = |p: &str| {
        let abs = absolute(&ctx, p);
        let work = ctx.root.join(WORK);
        let planned = abs.strip_prefix(work).ok().and_then(|r| r.iter().next());
        let planned = feats
            .iter()
            .find(|f| planned.is_some_and(|s| s == f.1.slug.as_str()));
        let housed = feats
            .iter()
            .filter(|f| {
                abs.starts_with(f.0.tree.canonicalize().unwrap_or(f.0.tree.clone()))
                    || crate::experiment::houses(&f.1, &abs)
            })
            .max_by_key(|f| f.0.tree.as_os_str().len());
        planned.or(housed).map(|f| f.1.slug.clone())
    };
    let sid = ev["session_id"].as_str().filter(|s| !s.is_empty());
    let mut bound = feats
        .iter()
        .filter(|f| sid.is_some() && f.1.session.as_deref() == sid);
    let mine = match (bound.next(), bound.next()) {
        (Some(f), None) => Some(f.1.slug.clone()),
        _ => None,
    };
    let ti = &ev["tool_input"];
    let mut foreign = None;
    let named = match ev["tool_name"].as_str().unwrap_or("") {
        "AskUserQuestion" => {
            let asked = ti["questions"].to_string();
            let asks = |st: &State| {
                st.open()
                    .any(|p| asked.contains(&format!("[lmc {}]", p.id)))
            };
            let (desk, at_desk) = ctx.desk();
            if asks(&at_desk) {
                return (desk, None);
            }
            let mut all = feats.iter().chain(&watched);
            all.find(|f| asks(&f.1)).map(|f| f.1.slug.clone())
        }
        "Edit" | "Write" | "NotebookEdit" => {
            let path = edited(ti);
            let theirs = path.and_then(owner);
            if let (Some(p), Some(o), Some(m)) = (path, &theirs, &mine) {
                foreign = (o != m).then(|| {
                    format!("{p} belongs to the feature `{o}`, and this session works on `{m}`: a session writes only in its own feature")
                });
            }
            theirs
        }
        "Bash" => named_feature(
            ti["command"].as_str().unwrap_or(""),
            &ctx.root.display().to_string(),
        ),
        _ => None,
    };
    let slug = named
        .or(mine)
        .or_else(|| ev["cwd"].as_str().and_then(owner))
        .or_else(|| match &feats[..] {
            [only] => Some(only.1.slug.clone()),
            _ => None,
        });
    let mut all = feats.into_iter().chain(watched);
    let found = all.find(|f| Some(&f.1.slug) == slug.as_ref());
    (found.map_or(ctx, |f| f.0), foreign)
}

/// Why no tool writes `r`, a file under `.checkpoint/`.
fn gate_owned(r: &str) -> Option<String> {
    (r == GATE || r.starts_with(&format!("{GATE}/")))
        .then(|| ".checkpoint/ is gate-owned; only lmc writes there".into())
}

/// Why no tool writes `path`, if it is one of lmc's own files under the home folder. The permission
/// deny of `lmc init` is not there yet in a project that has only a spec session.
fn home_owned(ctx: &Ctx, path: &str) -> Option<String> {
    // The disk tells the name of a file only once it is there.
    let place = |p: &str| PathBuf::from(absolute(ctx, p).to_string_lossy().to_lowercase());
    let file = place(path);
    [SEAL_DIR, crate::spec::RECORDS]
        .iter()
        .any(|dir| file.starts_with(place(&own_home(dir).to_string_lossy())))
        .then(|| "only lmc writes its seals and records".into())
}

/// The file a tool names, relative to the project, and whether it lies in the feature's own
/// worktree rather than in the session's checkout. `None` for a file outside both.
fn locate(ctx: &Ctx, p: &str) -> Option<(String, bool)> {
    let abs = absolute(ctx, p);
    let under = |dir: &Path| {
        abs.strip_prefix(dir)
            .ok()
            .map(|r| r.to_string_lossy().replace('\\', "/"))
    };
    // The worktree first: its folder may lie inside the session's checkout.
    if ctx.tree != ctx.root {
        if let Some(r) = under(&ctx.tree) {
            return Some((r, true));
        }
    }
    under(&ctx.root).map(|r| (r, false))
}

/// The role of the agent a hook event names: `worker`, `reviewer`, `planner`, `stretcher`,
/// `griller` or `researcher` for the plugin's agents (`lmc-sdlc:reviewer`), and empty for the
/// coordinator, whose events name no agent.
pub(crate) fn role(ev: &Value) -> &str {
    ev["agent_type"]
        .as_str()
        .unwrap_or("")
        .rsplit(':')
        .next()
        .unwrap_or("")
}

/// A stretcher writes under `lmc/stretch/`, a griller and a researcher under `lmc/specs/`, and
/// nothing else (ST-2). Their events are about no feature (ST-1), so no other gate judges them. A connector's
/// call is refused only when it names lmc's own files or hooks: the agent reads with it where the project's hooks say
/// so. A griller that a later one has followed writes nothing more.
fn confined(ctx: &Ctx, ev: &Value, dir: &str) -> i32 {
    if ev["tool_name"]
        .as_str()
        .is_some_and(|t| t.starts_with("mcp__"))
    {
        return connector_refusal(&ev["tool_input"]).map_or(0, |why| deny(&why));
    }
    let own = ev["tool_input"]["file_path"]
        .as_str()
        .and_then(|p| locate(ctx, p))
        .is_some_and(|(r, in_tree)| !in_tree && r.starts_with(&format!("{dir}/")));
    if !own {
        return deny(&format!(
            "a {} writes under {dir}/ and nothing else",
            role(ev)
        ));
    }
    if crate::spec::followed(ctx, ev) {
        return deny(
            "a later griller writes this tree now, and knows what the human said since. Write nothing more, and end",
        );
    }
    0
}

/// The tools a reviewer never gets. Its agent file withholds them (`disallowedTools`); this gate
/// holds when the file is changed or the host ignores the line.
const REVIEWER_DENIED: [&str; 5] = ["Edit", "Write", "MultiEdit", "NotebookEdit", "Bash"];

/// True when the shell segment is a bare call of this project's `lmc`: by the relative path, or
/// by the absolute path of the same file. Another folder's `.checkpoint/lmc` is not this one.
fn lmc_call(seg: &str, root: &str) -> bool {
    LMC_CALL.is_match(seg)
        || seg
            .strip_prefix(&format!("{root}/{GATE}/lmc"))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// True when the shell segment only reads.
fn read_only(seg: &str) -> bool {
    READ_ONLY.is_match(seg) && (!seg.starts_with("find") || find_reads(seg))
}

/// True when `find` has only options that read, and no text that the shell turns into other words: a
/// variable, a command, braces, a pattern outside quotes, or an escape.
fn find_reads(seg: &str) -> bool {
    let plain = |c: char| c.is_alphanumeric() || " \t./_-+,:=@%!".contains(c);
    let unquoted = crate::elsewhere::unquoted(seg);
    let mut options = unquoted
        .split_whitespace()
        .filter(|w| w.starts_with('-') && !w[1..].starts_with(|c: char| c.is_ascii_digit()));
    LITERAL.replace_all(seg, "").chars().all(plain) && options.all(|w| FIND_READS.contains(&w))
}

/// The feature a Bash command names: a lone call of lmc names one at its end. Words in any other
/// command do not choose the feature whose gates judge it.
fn named_feature(cmd: &str, root: &str) -> Option<String> {
    let cmd = FD_DUP.replace_all(cmd.trim(), " $1");
    let alone =
        lmc_call(&cmd, root) && !SEGMENT.is_match(&cmd) && !cmd.contains(['`', '$', '(', '>']);
    FEATURE
        .captures(&cmd)
        .filter(|_| alone)
        .map(|m| m[1].to_string())
}

/// True when a text names `.checkpoint`, in any case of its letters.
fn names_gate(text: &str) -> bool {
    text.to_lowercase().contains(GATE)
}

/// Why a Bash command may not run, if it may not.
pub fn bash_refusal(cmd: &str, root: &str) -> Option<String> {
    // The shell takes quotes and escapes away before it reads a word.
    if FORGE.is_match(cmd) || HOME_DIR.is_match(&crate::elsewhere::unquoted(cmd)) {
        return Some(format!(
            "only Claude Code runs lmc hooks, and only lmc touches its seals and records; refused in {root}. \
             Use `.checkpoint/lmc <command>`."
        ));
    }
    if names_gate(cmd) {
        let plain = FD_DUP.replace_all(cmd, " $1");
        for seg in SEGMENT.split(&plain) {
            let seg = seg.trim();
            if !names_gate(seg) {
                continue;
            }
            let ok = (lmc_call(seg, root) || read_only(seg)) && !seg.contains('>');
            if !ok {
                // The whole command as it was sent, so the refusal names what the caller ran.
                let sent: String = cmd.chars().take(300).collect();
                return Some(format!(
                    "{GATE}/ is gate-owned; only bare `.checkpoint/lmc ...` calls and plain reads may touch it (CHECKPOINT D-3). \
                     Refused: `{sent}`. Run the lmc command on its own, by the relative path `.checkpoint/lmc` from the project \
                     root ({root}): no redirect into a file, no `cd`, no wrapper, no other path to lmc. \
                     `2>&1` and a pipe into a reader such as `tail` are allowed."
                ));
            }
        }
    }
    None
}

/// True when a connector's input can run `lmc hook`: as a command in one string, as a list of words,
/// or as a program in one field and its arguments in another. A field with the one word `hook` is a
/// search for it.
fn forges(input: &Value) -> bool {
    let text = |v: &Value| {
        let mut out = String::new();
        crate::decide::strings(v, &mut out);
        out
    };
    match input {
        Value::String(s) => FORGE.is_match(s),
        Value::Array(xs) => FORGE.is_match(&text(input)) || xs.iter().any(forges),
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            forges(value)
                || value.as_str().is_some_and(|program| {
                    fields
                        .iter()
                        .filter(|(other, args)| *other != key && !args.is_object())
                        .map(|(_, args)| text(args))
                        .filter(|args| args.split_whitespace().nth(1).is_some())
                        .any(|args| FORGE.is_match(&format!("{program} {args}")))
                })
        }),
        _ => false,
    }
}

/// Why a connector call may not run, if it may not. Its input has no fixed shape, so every string
/// of it is searched.
fn connector_refusal(input: &Value) -> Option<String> {
    let json = input.to_string();
    let named = json.to_lowercase().contains(&format!("{GATE}/")) || HOME_DIR.is_match(&json);
    (named || forges(input)).then(|| {
        format!(
            "{GATE}/ is gate-owned, only lmc touches its seals and records, and only Claude Code runs lmc hooks; \
             a connector call may not name them (CHECKPOINT D-3). Use `.checkpoint/lmc <command>`, or a plain read in the shell such as `cat`."
        )
    })
}

/// Why a tool may not run in a project without a feature, if it may not. What lmc keeps there,
/// such as the ladder and the human's answers to a spec session, is still its own.
fn refusal_without_feature(ctx: &Ctx, ev: &Value) -> Option<String> {
    let input = &ev["tool_input"];
    match ev["tool_name"].as_str().unwrap_or("") {
        "Bash" => bash_refusal(
            input["command"].as_str().unwrap_or(""),
            &ctx.root.display().to_string(),
        ),
        tool if tool.starts_with("mcp__") => connector_refusal(input),
        _ => {
            let path = edited(input)?;
            home_owned(ctx, path).or_else(|| gate_owned(&locate(ctx, path)?.0))
        }
    }
}

/// The command without the idea it gives `lmc spec`: the idea is the human's text, and nothing in
/// it runs. What follows the heredoc stays.
fn without_idea(cmd: &str) -> String {
    let Some(call) = IDEA.find(cmd) else {
        return cmd.to_string();
    };
    let after = cmd[call.end()..]
        .split_inclusive('\n')
        .skip_while(|line| line.trim_end_matches('\n') != "LMC_IDEA")
        .skip(1);
    std::iter::once(call.as_str()).chain(after).collect()
}

/// Why a call of `lmc spec` or `lmc init` may not run: it would keep its session or its feature in
/// another project than the one whose hooks record the human's answers. The command cannot know that
/// project, so the hook compares. A folder the hook cannot tell from the text is not judged.
fn begins_elsewhere(ev: &Value) -> Option<String> {
    if set("LMC_ROOT") || !set("CLAUDE_PROJECT_DIR") {
        return None; // both find the same project
    }
    let cmd = ev["tool_input"]["command"].as_str()?;
    let found = BEGINS.captures(cmd)?;
    let call = found.get(1)?;
    let folder = |from: &Path, word: &str| {
        let word = word.trim().trim_matches(['"', '\'']);
        let known = !word.contains(['$', '`', '~']);
        known.then(|| from.join(word))?.canonicalize().ok()
    };
    let cwd = Path::new(ev["cwd"].as_str()?).canonicalize().ok()?;
    let dir = CD
        .captures_iter(&cmd[..call.start()])
        .try_fold(cwd, |dir, cd| folder(&dir, &cd[1]))?;
    let there = match ROOT.captures_iter(&cmd[..call.end()]).last() {
        Some(root) => Ctx::at(folder(&dir, &root[1])?),
        None => Ctx::from(&dir),
    }
    .root;
    let here = Ctx::discover().root;
    if here == there {
        return None;
    }
    let way = if here.starts_with(&there) {
        format!(
            " {} is a folder inside {}: put `LMC_ROOT=\"{0}\"` before the command.",
            here.display(),
            there.display()
        )
    } else {
        String::new()
    };
    let (what, instead) = if &found[2] == "spec" {
        (
            "spec session",
            format!(
                "Run it from {}, and name the repository to build in with `--target \"{}\"`.",
                here.display(),
                there.display()
            ),
        )
    } else {
        (
            "feature",
            format!("To plan in {}, start Claude Code there.", there.display()),
        )
    };
    Some(format!(
        "a {what} belongs to the project of this Claude Code session, {}, and this command would use {}: its answers \
         could not be recorded. {instead}{way}",
        here.display(),
        there.display()
    ))
}

fn pre_tool(ctx: &Ctx, ev: &Value) -> Res<i32> {
    let st = ctx.state()?;
    let tool = ev["tool_name"].as_str().unwrap_or("");
    let ti = &ev["tool_input"];
    if tool == "AskUserQuestion" {
        if crate::decide::prefilled(&st, ev) {
            return Ok(deny(UNANSWERED));
        }
        if let Some(id) = crate::decide::stale(&st, ev) {
            return Ok(deny(&format!(
                "the question [lmc {id}] is stale: lmc is not waiting on it, so its answer could not be recorded. \
                 Do not ask it. Run `{}` and ask exactly what it returns.",
                next_cmd(&st)
            )));
        }
        return Ok(0);
    }
    let root = ctx.root.display().to_string();
    let reviewer = role(ev) == "reviewer";
    if reviewer && REVIEWER_DENIED.contains(&tool) {
        return Ok(deny(
            "a reviewer is read-only: it writes no file and runs no command. Report what you found as a finding",
        ));
    }
    if tool == "Bash" {
        let cmd = ti["command"].as_str().unwrap_or("");
        let refusal = bash_refusal(cmd, &root).or_else(|| crate::worktree::bash_refusal(cmd, &st));
        if let Some(r) = refusal {
            return Ok(deny(&r));
        }
        // After `/reload-plugins` no session starts, and this plugin may be newer than the shim.
        if SEGMENT.split(cmd).any(|seg| lmc_call(seg.trim(), &root)) {
            crate::flow::refresh_shim(ctx)?;
        }
        note_session(ctx, ev, &root);
    }
    if tool.starts_with("mcp__") {
        if let Some(why) = connector_refusal(ti) {
            return Ok(deny(&why));
        }
    }
    let rule = irreversible_rule(ctx, &st, tool, ti, &root);
    if let Some((true, out)) = rule {
        return Ok(emit(out));
    }
    // An `ask` rule hands the call to the human; the edit gates below still judge it.
    // A yes to the rule also covers the other repository that the call writes in, so both are said.
    let pass = |rule: Option<(bool, Value)>| match (rule, crate::elsewhere::question(ctx, ev)) {
        (Some((_, mut out)), Some(why)) => {
            let reason = &mut out["hookSpecificOutput"]["permissionDecisionReason"];
            *reason = json!(format!("{} {why}", reason.as_str().unwrap_or_default()));
            emit(out)
        }
        (Some((_, out)), None) => emit(out),
        (None, why) => ask(why),
    };
    if tool.starts_with("mcp__") {
        // A connector call may write files, and its input does not say which. The edit gates
        // judge it as they judge a shell command: the tree is kept now, and `post-mcp` compares.
        // A reviewer's call is judged in every phase: it changes no file at any time.
        if reviewer || edits_are_gated(&st) {
            save_tree(ctx, &st, ev);
        }
        return Ok(pass(rule));
    }
    if tool == "Bash" {
        let cmd = ti["command"].as_str().unwrap_or("");
        // A shell command names no file, so the edit gates cannot judge it before it runs. They
        // judge it afterwards: the tree as it is now is kept, and `post-bash` compares.
        if edits_are_gated(&st) && !lmc_only(cmd, &root) {
            save_tree(ctx, &st, ev);
        }
        return Ok(pass(rule));
    }
    Ok(match edit_refusal(ctx, &st, ti) {
        Some((reason, pre_approval)) => {
            if let Some(file) = pre_approval {
                note_denied_edit(ctx, &st, tool, &file);
            }
            deny(&reason)
        }
        None => pass(rule),
    })
}

/// A code edit denied before approval is a `pre-approval-edit` failure in the ledger, as a shell
/// command's write is. `denied` tells it from the Bash row: this call never ran, so there is
/// nothing to take back. A retry of the same denied edit adds no second row.
fn note_denied_edit(ctx: &Ctx, st: &State, tool: &str, file: &str) {
    let again = ctx.ledger().last().is_some_and(|r| {
        r["job"] == st.slug.as_str()
            && r["gate"] == "pre-approval-edit"
            && r["denied"] == true
            && r["tool"] == tool
            && r["detail"] == file
    });
    if !again {
        ctx.record(
            &st.slug,
            "pre-approval-edit",
            "fail",
            file,
            json!({"tool": tool, "phase": st.phase, "denied": true}),
        );
    }
}

/// The session a hook event names, when the event is the coordinator's own: an agent's call
/// carries `agent_id`, and its session is the coordinator's.
fn session_of(ev: &Value) -> Option<&str> {
    ev["session_id"]
        .as_str()
        .filter(|s| !s.is_empty() && ev["agent_id"].is_null())
}

/// The question lmc waits on, when the human has not answered it and has not said "not now".
fn open_question(st: &State, led: &[Value]) -> Option<String> {
    st.open()
        .filter(|_| !st.held)
        .find(|p| {
            !led.iter()
                .any(|r| r["gate"] == "human" && r["decision"] == p.id.as_str())
        })
        .map(|p| p.id.clone())
}

/// What a session left unfinished, in words: the tasks its agents worked on, its open question,
/// and the open points of the plan it had asked (`points`).
fn unfinished(tasks: &[String], open: &Option<String>, points: &[String]) -> Vec<String> {
    let mut what = vec![];
    if !tasks.is_empty() {
        what.push(format!("{} in progress", tasks.join(", ")));
    }
    if let Some(id) = open {
        what.push(format!("the question [lmc {id}] open"));
    }
    match points {
        [] => {}
        [one] => what.push(format!("open point {one} of the plan unanswered")),
        many => what.push(format!(
            "open points {} of the plan unanswered",
            many.join(", ")
        )),
    }
    what
}

/// `points` as a ledger field: left out when there are none.
fn points_field(points: Vec<String>) -> Option<Vec<String>> {
    Some(points).filter(|p| !p.is_empty())
}

/// A Bash call of `lmc next` by the coordinator of another Claude Code session than the one
/// before: that session drives the feature now, and the agents and the open question of the
/// session before are gone. A `session` row says so and what that session left unfinished;
/// `lmc next` then starts a cut-off worker again without counting a return. The first session of
/// a feature is noted without a row. A session that only reads (`lmc status`) takes nothing over.
fn note_session(ctx: &Ctx, ev: &Value, root: &str) {
    let cmd = ev["tool_input"]["command"].as_str().unwrap_or("");
    let plain = FD_DUP.replace_all(cmd, " $1");
    let drives = |seg: &str| lmc_call(seg, root) && seg.split_whitespace().nth(1) == Some("next");
    if !SEGMENT.split(&plain).any(|seg| drives(seg.trim())) {
        return;
    }
    let (Some(sid), Ok(mut st)) = (session_of(ev), ctx.state()) else {
        return;
    };
    if st.session.as_deref() == Some(sid) || ctx.broken_seal().is_some() {
        return;
    }
    let before = st.session.replace(sid.to_string());
    st.idle = false;
    if ctx.save(&st).is_err() || before.is_none() || st.phase == "done" {
        return;
    }
    let tasks = crate::flow::in_flight(ctx, &st);
    let led = ctx.ledger_of(&st.slug);
    let open = open_question(&st, &led);
    let points = crate::flow::open_points(ctx, &st);
    let mut what = unfinished(&tasks, &open, &points);
    if crate::flow::planner(&st, &led) == Planner::AtWork {
        what.push("the planner at work".into());
    }
    let detail = if what.is_empty() {
        "another Claude Code session runs lmc".to_string()
    } else {
        format!(
            "another Claude Code session runs lmc; the session before ended with {}",
            what.join(" and ")
        )
    };
    let tasks = Some(tasks).filter(|t| !t.is_empty());
    ctx.record(
        &st.slug,
        "session",
        "pass",
        &detail,
        json!({"session": sid, "before": before, "tasks": tasks, "open": open,
               "points": points_field(points)}),
    );
}

/// How much of a message of the human the state keeps (`State::said`).
const SAID_MAX: usize = 8000;

/// UserPromptSubmit. Every prompt starts a turn, so the session is no longer idle (`State::idle`).
/// A message from the human while a task is in progress, or while a question is open, and with no
/// turn ended by the Stop hook since the last prompt, means the turn before was cut off. An
/// `interrupt` row says so, and its `why` says how: `restart` when Claude Code was killed and
/// resumed (the SessionStart hook noted it; the agents died with the process), else `turn` (the
/// human pressed Esc, or wrote while the turn ran; an agent in the background goes on). A message
/// typed while the session sat idle, waiting on agents in the background or paused by the human
/// (`lmc pause`), cuts nothing off: no row. The hook notes in the state that the human wrote,
/// which lets `lmc pause` pause and lets the next `lmc next` end a pause, and whether the turn
/// began with the human or with an agent's hand-back (`State::human_turn`). It prints nothing and
/// never blocks.
fn prompt(ctx: &Ctx, ev: &Value) -> i32 {
    let (Some(sid), Ok(mut st)) = (session_of(ev), ctx.state()) else {
        return 0;
    };
    let was = (st.idle, st.restarted, st.human_turn, st.prompted);
    // A message in another session starts no turn of the one that drives the build.
    let idle = st.driven_by(sid) && std::mem::take(&mut st.idle);
    // Claude Code delivers a background agent's result and its messages as a prompt of their own;
    // the human typed none of it.
    let text = ev["prompt"].as_str().unwrap_or("").trim_start();
    if ["<task-notification", "<agent-message"].iter().any(|t| {
        text.strip_prefix(t)
            .is_some_and(|rest| rest.starts_with(|c: char| c == '>' || c.is_whitespace()))
    }) {
        st.human_turn = false;
        if was != (st.idle, st.restarted, st.human_turn, st.prompted) {
            let _ = ctx.save(&st);
        }
        return 0;
    }
    let restarted = std::mem::take(&mut st.restarted);
    st.human_turn = true;
    let said = clip_words(text, SAID_MAX);
    let news = st.said.replace(said.clone()) != Some(said);
    if st.phase != "done" || st.watch.is_some() {
        st.prompted = true;
    }
    if news || was != (st.idle, st.restarted, st.human_turn, st.prompted) {
        let _ = ctx.save(&st);
    }
    // Another session's first `lmc` call records the change of session, with the same facts.
    if idle || st.session.as_deref() != Some(sid) || st.phase == "done" || st.paused {
        return 0;
    }
    let tasks = crate::flow::in_flight(ctx, &st);
    let open = open_question(&st, &ctx.ledger_of(&st.slug));
    let points = crate::flow::open_points(ctx, &st);
    let what = unfinished(&tasks, &open, &points);
    if !what.is_empty() {
        let tasks = Some(tasks).filter(|t| !t.is_empty());
        ctx.record(
            &st.slug,
            "interrupt",
            "pass",
            &format!("the human sent a message with {}", what.join(" and ")),
            json!({"session": sid, "tasks": tasks, "open": open, "points": points_field(points),
                   "why": if restarted { "restart" } else { "turn" }}),
        );
    }
    0
}

/// Why Edit, Write or NotebookEdit may not write the file it names, if it may not, and the
/// project-relative file when the reason is a code edit before approval.
fn edit_refusal(ctx: &Ctx, st: &State, ti: &Value) -> Option<(String, Option<String>)> {
    let path = edited(ti)?;
    if let Some(why) = home_owned(ctx, path) {
        return Some((why, None));
    }
    let found = locate(ctx, path);
    if found.is_none() {
        // Outside the project: Worktrunk's own configuration and the checkout of a second
        // repository are lmc's concern there.
        let checkout = || {
            let plan = load_plan(ctx, st).ok()?;
            crate::repos::refusal(ctx, st, &plan, &absolute(ctx, path))
        };
        return crate::worktree::config_refusal(st, Path::new(path), None, false)
            .or_else(checkout)
            .map(|why| (why, None));
    }
    let (r, in_tree) = found?;
    // Asked only where an edit would be refused: it starts git.
    let apart = || ignored(ctx, if in_tree { &ctx.tree } else { &ctx.root }, &r);
    if let Some(why) = crate::experiment::misplaced(ctx, st, &r).filter(|_| !apart()) {
        return Some((why, None));
    }
    let work = format!("{WORK}/{}/", st.slug);
    let before_approval = PRE_APPROVAL.contains(&st.phase.as_str());
    let no_code_yet = || {
        format!(
            "no code edits before the plan is approved (phase {}); write only under {work}",
            st.phase
        )
    };
    // The repository's own hooks and gate: changed only when a task of the plan says so.
    let wt_config = |r: &str| {
        let planned = r == ".config/wt.toml"
            && load_plan(ctx, st)
                .is_ok_and(|p| p.tasks.iter().any(|t| t.files.iter().any(|f| f == r)));
        crate::worktree::config_refusal(st, Path::new(path), Some(r), planned)
            .map(|why| (why, None))
    };
    if in_tree {
        if [GATE, WORK]
            .iter()
            .any(|d| r == *d || r.starts_with(&format!("{d}/")))
        {
            return Some((
                format!(
                    "{GATE}/ and {WORK}/ are lmc's, and they are in the session's checkout {}, not in the worktree",
                    ctx.root.display()
                ),
                None,
            ));
        }
        if before_approval && !apart() {
            return Some((no_code_yet(), Some(r.clone())));
        }
        return wt_config(&r);
    }
    if let Some(why) = gate_owned(&r) {
        return Some((why, None));
    }
    let own = [
        crate::keep::LEARNING,
        crate::batch::RELEASE,
        crate::batch::EJECTED,
        crate::experiment::WINNER,
        crate::steps::FILE,
    ];
    if let Some(name) = own.iter().find(|f| r == format!("{work}{f}")) {
        return Some((format!("{name} is lmc's record: only lmc writes it"), None));
    }
    let planned = r.starts_with(&format!("{WORK}/"));
    if before_approval && !planned && !apart() {
        return Some((no_code_yet(), Some(r.clone())));
    }
    if st.phase == "building" && ctx.tree != ctx.root && !planned && !apart() {
        return Some((
            format!(
                "this feature is built in its git worktree, and the session's checkout stays as it is: edit {}",
                ctx.tree.join(&r).display()
            ),
            None,
        ));
    }
    if let Some(refusal) = wt_config(&r) {
        return Some(refusal);
    }
    if !PRE_APPROVAL.contains(&st.phase.as_str())
        && st.phase != "done"
        && (r == format!("{work}plan.json") || r == format!("{work}spec.md"))
    {
        return Some((
            "the plan is approved and pinned; ask the human to replan (`.checkpoint/lmc replan`)"
                .into(),
            None,
        ));
    }
    None
}

/// The rules of the approved plan's irreversible actions, enforced here from approval until the
/// feature ends: a `deny` rule refuses the tool call for every agent, an `ask` rule hands it to
/// the human. A bare `lmc` call is never the action: it runs an approved check, not the step.
/// Each hit is a `rule` row in the ledger.
///
/// Returns whether the call is denied, and the decision to print.
fn irreversible_rule(
    ctx: &Ctx,
    st: &State,
    tool: &str,
    ti: &Value,
    root: &str,
) -> Option<(bool, Value)> {
    if st.rules.is_empty() {
        return None;
    }
    let cmd = ti["command"].as_str().unwrap_or("");
    let plain = FD_DUP.replace_all(cmd, " $1");
    let mut segments: Vec<&str> = SEGMENT
        .split(&plain)
        .flat_map(|s| NESTED.split(s))
        .map(|s| s.trim_matches(|c: char| c.is_whitespace() || "(){}".contains(c)))
        .filter(|s| !s.is_empty() && !lmc_call(s, root))
        .collect();
    if !lmc_only(cmd, root) {
        segments.push(cmd.trim());
    }
    let mut hits: Vec<(&ActiveRule, bool)> = st
        .rules
        .iter()
        .filter_map(|a| {
            let rule = crate::plan::Rule::parse(&a.rule).ok()?;
            rule.stops(tool, &segments)
                .then_some((a, rule.mode == "deny"))
        })
        .collect();
    hits.sort_by_key(|(_, denied)| !denied); // a deny rule outranks an ask rule
    let (a, denied) = *hits.first()?;
    let what: String = if tool == "Bash" { cmd } else { tool }
        .chars()
        .take(300)
        .collect();
    ctx.record(
        &st.slug,
        "rule",
        if denied { "fail" } else { "ask" },
        &what,
        json!({"rule": a.rule, "action": a.action, "task": a.task, "tool": tool}),
    );
    let (decision, reason) = if denied {
        (
            "deny",
            format!(
                "the approved plan denies this irreversible action to every agent: {} (rule `{}`). Do not run \
                 it another way. A human does this step. If your task cannot finish without it, end with \
                 `BLOCKED: <id> a human must do this step`.",
                a.action, a.rule
            ),
        )
    } else {
        (
            "ask",
            format!(
                "irreversible action: {} (rule `{}`). The approved plan asks you before each call.",
                a.action, a.rule
            ),
        )
    };
    Some((denied, permission(decision, &reason)))
}

/// True when git ignores `r`, a file of `dir`: it is no part of the change, and the shell gate never
/// sees it. What lmc and Claude Code own is ignored too, and stays guarded. So does the code of another
/// checkout in an ignored folder, such as a worktree.
fn ignored(ctx: &Ctx, dir: &Path, r: &str) -> bool {
    let mut folders = Path::new(r).ancestors().skip(1);
    !crate::flow::own_path(r)
        && ctx.git_in(dir, &["check-ignore", "-q", "--", r]).is_some()
        && !folders.any(|f| f != Path::new("") && dir.join(f).join(".git").exists())
}

fn post_edit(ctx: &Ctx, ev: &Value) -> Res<i32> {
    let st = ctx.state()?;
    if st.phase != "building" {
        return Ok(0);
    }
    let ti = &ev["tool_input"];
    let Some(path) = edited(ti) else {
        return Ok(0);
    };
    let Some((r, in_tree)) = locate(ctx, path) else {
        return Ok(0);
    };
    // A feature in a worktree: its code is there, and PreToolUse let nothing of the session's
    // checkout through but lmc's own folder.
    if r.starts_with(&format!("{WORK}/")) || (ctx.tree != ctx.root && !in_tree) {
        return Ok(0);
    }
    let plan = load_plan(ctx, &st)?;
    if !crate::repos::listed(ctx, &st, &plan, &r) && !ignored(ctx, &ctx.tree, &r) {
        ctx.record(&st.slug, "plan-sync", "fail", &r, json!({}));
        return Ok(block(&format!(
            "{r} is not in any task's files. Revert it, or end with `BLOCKED: <id> needs {r}: <reason>`: \
             lmc sends the fault to the task that owns the file, or asks the human."
        )));
    }
    Ok(0)
}

// ------------------------------------------------------------------ edits made through Bash

/// The phases in which a file edit is judged: before approval (no code edits at all) and during
/// the build (only files of the plan), as for Edit and Write.
fn edits_are_gated(st: &State) -> bool {
    PRE_APPROVAL.contains(&st.phase.as_str()) || st.phase == "building"
}

/// True when every part of the command is a bare `lmc` call or a plain read and nothing is
/// redirected or substituted. Such a command writes no project file of its own; what an approved
/// check writes while `lmc task check` runs it is the plan's doing, not the caller's.
fn lmc_only(cmd: &str, root: &str) -> bool {
    let plain = FD_DUP.replace_all(cmd, " $1");
    SEGMENT
        .split(&plain)
        .map(str::trim)
        .filter(|seg| !seg.is_empty())
        .all(|seg| {
            (lmc_call(seg, root) || read_only(seg))
                && !seg.contains(['>', '`'])
                && !seg.contains("$(")
        })
}

/// Files an interpreter or a package manager writes by itself. They are not code a task wrote.
const BYPRODUCTS: [&str; 4] = ["__pycache__", ".pytest_cache", "node_modules", ".DS_Store"];

pub(crate) fn byproduct(p: &str) -> bool {
    p.split('/').any(|part| BYPRODUCTS.contains(&part))
}

/// The changed and new files of `dir` (the session's checkout, or the feature's worktree) as git
/// sees them, each with its size and time of change. Empty outside a git repository.
pub(crate) fn signatures(ctx: &Ctx, dir: &Path) -> BTreeMap<String, String> {
    ctx.dirty_in(dir)
        .into_iter()
        .map(|p| {
            let sig = fs::metadata(dir.join(&p))
                .map(|m| format!("{}:{:?}", m.len(), m.modified().ok()))
                .unwrap_or_else(|_| "absent".into());
            (p, sig)
        })
        .collect()
}

/// The changed and new files of the feature's code, each with its size and time of change. lmc's
/// own folders and the code graph (`graphify-out/`, which the knowledge layer rebuilds in the
/// background after a commit) are left out.
///
/// A feature in a worktree leaves the session's checkout as it is, so that checkout's files are
/// watched too. They are named by absolute path: no task lists one.
fn tree(ctx: &Ctx, st: &State) -> BTreeMap<String, String> {
    let own = |p: &str| {
        [GATE, WORK, crate::knowledge::GRAPH_DIR]
            .iter()
            .any(|d| p.starts_with(&format!("{d}/")))
    };
    let mut out: BTreeMap<String, String> = signatures(ctx, &ctx.tree)
        .into_iter()
        .filter(|(p, _)| !own(p))
        .collect();
    if ctx.tree != ctx.root {
        for (p, sig) in signatures(ctx, &ctx.root) {
            let abs = ctx.root.join(&p);
            if !own(&p) && !abs.starts_with(&ctx.tree) {
                out.insert(abs.display().to_string(), sig);
            }
        }
    }
    // The worktrees and the checkouts of the second repositories, by absolute path too.
    for dir in crate::repos::watched(ctx, st) {
        for (p, sig) in signatures(ctx, &dir) {
            if !own(&p) {
                out.insert(dir.join(&p).display().to_string(), sig);
            }
        }
    }
    out
}

/// Where the tree of one Bash or connector call is kept between its PreToolUse and PostToolUse
/// events.
fn tree_path(ctx: &Ctx, ev: &Value) -> PathBuf {
    let id: String = ev["tool_use_id"]
        .as_str()
        .unwrap_or("call")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(80)
        .collect();
    ctx.gate.join("tree").join(format!("{id}.json"))
}

fn save_tree(ctx: &Ctx, st: &State, ev: &Value) {
    let path = tree_path(ctx, ev);
    let Some(dir) = path.parent() else { return };
    let _ = fs::create_dir_all(dir);
    // A call that never reached PostToolUse (denied later, or killed) leaves its file behind.
    for old in fs::read_dir(dir).into_iter().flatten().flatten() {
        let stale = old
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() > 3600);
        if stale {
            let _ = fs::remove_file(old.path());
        }
    }
    let _ = fs::write(path, json!(tree(ctx, st)).to_string());
}

/// PostToolUse and PostToolUseFailure on Bash and on a connector (`mcp__`) call: the files that
/// changed while it ran are judged as an Edit of them would be. Before approval any project file is a code edit; during
/// the build a file outside every task's `files` is a `plan-sync` failure. Such a call cannot be
/// denied a write it has not made yet, so the gate records the write and tells the caller to
/// take it back.
///
/// A reviewer changes no file in any phase. A file of the plan that changed while its call ran
/// is a `review-write` failure, and `subagent-stop` records that review as failed. The files of
/// a task whose worker may still be at work are left out: that worker writes them.
fn post_run(ctx: &Ctx, ev: &Value) -> Res<i32> {
    let st = ctx.state()?;
    let path = tree_path(ctx, ev);
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(0); // no tree was kept: an lmc call, or a phase without an edit gate
    };
    let _ = fs::remove_file(&path);
    let reviewer = role(ev) == "reviewer";
    if !edits_are_gated(&st) && !reviewer {
        return Ok(0);
    }
    let tool = ev["tool_name"].as_str().unwrap_or("Bash");
    // What ran, and the short name the message uses for it afterwards.
    let (ran, it) = if tool == "Bash" {
        ("this Bash command".to_string(), "the command")
    } else {
        (format!("the call of `{tool}`"), "the call")
    };
    let before: BTreeMap<String, String> = serde_json::from_str(&text).unwrap_or_default();
    let mut changed: Vec<String> = tree(ctx, &st)
        .into_iter()
        .filter(|(p, sig)| before.get(p) != Some(sig))
        .map(|(p, _)| p)
        .filter(|p| !byproduct(p))
        .collect();
    // A file of the session's checkout, when the feature is built in a worktree.
    let home = crate::repos::home(ctx, &st);
    let outside = |p: &String| {
        let p = Path::new(p);
        p.starts_with(&ctx.root) && !p.starts_with(&home)
    };
    let elsewhere = if changed.iter().any(outside) {
        format!(
            " This feature is built in the git worktree {}: the session's checkout stays as it is.",
            home.display()
        )
    } else {
        String::new()
    };
    let list = |files: &[String]| {
        let mut s = files.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
        if files.len() > 8 {
            s += &format!(" and {} more", files.len() - 8);
        }
        s
    };
    if PRE_APPROVAL.contains(&st.phase.as_str()) {
        if changed.is_empty() {
            return Ok(0);
        }
        ctx.record(
            &st.slug,
            "pre-approval-edit",
            "fail",
            &list(&changed),
            json!({"tool": tool, "phase": st.phase}),
        );
        return Ok(tell(ev, &format!(
            "{} changed while {ran} ran, before the plan is approved (phase {}). No code edits before \
             approval: if {it} wrote it, undo only what it wrote, with a shell command that removes just that \
             (Edit and Write are blocked before approval). {UNDO} Write only under {WORK}/{}/.{elsewhere}",
            list(&changed),
            st.phase,
            st.slug
        )));
    }
    let plan = load_plan(ctx, &st)?;
    if reviewer {
        let led = ctx.ledger_of(&st.slug);
        let at_work = |id: &str| {
            st.tasks.get(id).is_some_and(|s| {
                s.status == "in_progress" && last(&led, "task-report", id, s.start).is_none()
            })
        };
        let judged: Vec<String> = changed
            .iter()
            .filter(|p| {
                let owns = |t: &&crate::plan::Task| crate::repos::owns(ctx, &st, t, p);
                let mut owners = plan.tasks.iter().filter(owns).peekable();
                owners.peek().is_some() && !owners.any(|t| at_work(&t.id))
            })
            .cloned()
            .collect();
        if !judged.is_empty() {
            ctx.record(
                &st.slug,
                "review-write",
                "fail",
                &list(&judged),
                json!({"tool": tool, "agent_id": ev["agent_id"], "files": judged}),
            );
            return Ok(tell(ev, &format!(
                "{} changed while {ran} ran. A reviewer is read-only: it judges the files and changes none. If {it} \
                 wrote it, take back exactly what it wrote. {UNDO} This review is recorded as failed, because a file \
                 it judges changed under it.",
                list(&judged)
            )));
        }
        if st.phase != "building" {
            return Ok(0);
        }
    }
    changed.retain(|p| !crate::repos::listed(ctx, &st, &plan, p));
    if changed.is_empty() {
        return Ok(0);
    }
    for p in &changed {
        ctx.record(&st.slug, "plan-sync", "fail", p, json!({"tool": tool}));
    }
    let after = if tool == "Bash" {
        "Write files with Edit or Write, not through the shell."
    } else {
        "If the call wrote nothing, go on."
    };
    Ok(tell(ev, &format!(
        "{} changed while {ran} ran, and no task lists it in its files. If {it} wrote it, undo \
         only what it wrote, or end with `BLOCKED: <id> needs <file>: <reason>`. {UNDO} {after}{elsewhere}",
        list(&changed)
    )))
}

/// Every top-level JSON object in `text` that decodes, in order.
pub(crate) fn json_objects(text: &str) -> Vec<Value> {
    let mut out = vec![];
    for (i, _) in text.match_indices('{') {
        let mut de = serde_json::Deserializer::from_str(&text[i..]).into_iter::<Value>();
        if let Some(Ok(v @ Value::Object(_))) = de.next() {
            out.push(v);
        }
    }
    out
}

/// The longest review finding kept in the ledger and shown, whole, in the sign-off question.
const FINDING_MAX: usize = 300;
/// The longest worker report kept in the ledger (a reply the size gate let through after its tries).
const REPORT_MAX: usize = 1200;

static TASK_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^TASK:\s*(T\d+)\b").unwrap());
static BLOCKED_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^BLOCKED:\s*(T\d+)\s*[:-]?\s*(.*)$").unwrap());

/// The agent an event names, when the name is safe in a path.
pub(crate) fn agent_id(ev: &Value) -> Option<&str> {
    ev["agent_id"].as_str().filter(|id| {
        !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

/// The agent's own transcript: the path the event names, or the one Claude Code keeps beside the
/// session transcript (`<session>/subagents/agent-<agent_id>.jsonl`).
pub(crate) fn agent_transcript(ev: &Value) -> Option<PathBuf> {
    if let Some(p) = ev["agent_transcript_path"]
        .as_str()
        .filter(|p| !p.is_empty())
    {
        return Some(PathBuf::from(p));
    }
    let id = agent_id(ev)?;
    let session = Path::new(ev["transcript_path"].as_str()?);
    Some(
        session
            .with_extension("")
            .join("subagents")
            .join(format!("agent-{id}.jsonl")),
    )
}

/// The message of the agent's last `SubagentHandback` call. An agent the host runs in the
/// background hands its result back through that tool, so its final message holds no verdict
/// and no `TASK:` line. The transcript is the one of the agent this event names, so a handback
/// is read only for the agent whose role the event gives.
fn handback(ev: &Value) -> Option<String> {
    let text = fs::read_to_string(agent_transcript(ev)?).ok()?;
    text.lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| e["type"] == "assistant")
        .flat_map(|e| {
            let content = e["message"]["content"].as_array().cloned();
            content.unwrap_or_default().into_iter().rev()
        })
        .filter(|c| c["type"] == "tool_use" && c["name"] == "SubagentHandback")
        .find_map(|c| c["input"]["message"].as_str().map(String::from))
}

/// The event with the agent's result as its final message: the final message when it holds a
/// verdict or a `TASK:` or `BLOCKED:` line, else the message of the agent's last handback.
fn with_handback(ev: &Value) -> Value {
    let mut ev = ev.clone();
    let msg = ev["last_assistant_message"].as_str().unwrap_or("");
    let has_result =
        msg.contains("\"verdict\"") || TASK_LINE.is_match(msg) || BLOCKED_LINE.is_match(msg);
    if !has_result {
        if let Some(m) = handback(&ev) {
            ev["last_assistant_message"] = json!(m);
        }
    }
    ev
}

fn subagent_stop(ctx: &Ctx, ev: &Value) -> Res<i32> {
    let ev = &with_handback(ev);
    let mut st = ctx.state()?;
    let agent = ev["agent_type"].as_str().unwrap_or("");
    let role = agent.rsplit(':').next().unwrap_or("");
    let msg = ev["last_assistant_message"].as_str().unwrap_or("");
    if role == "reviewer" {
        // A finding names a file relative to the project, whatever path the reviewer wrote.
        let mut msg = msg.to_string();
        let repos = st.repos.values().map(|t| Some(t.worktree.dir.clone()));
        for root in [
            Some(ctx.tree.display().to_string()),
            Some(ctx.root.display().to_string()),
            ev["cwd"].as_str().map(String::from),
        ]
        .into_iter()
        .chain(repos)
        .flatten()
        .filter(|r| r.len() > 1)
        {
            msg = msg.replace(&format!("{}/", root.trim_end_matches('/')), "");
        }
        let msg = msg.as_str();
        let Some(v) = json_objects(msg)
            .into_iter()
            .rev()
            .find(|o| o.get("verdict").is_some() && o.get("task").is_some())
        else {
            return Ok(block(
                r#"end with one JSON object {"task": "<T id or FINAL>", "verdict": "PASS"|"FAIL", "passed": [...], "criteria": [...], "findings": [...], "reopen": [...]}"#,
            ));
        };
        // The coordinator keeps the reply and uses none of it: the verdict is recorded here.
        if let Some(b) = oversize(
            ctx,
            &st,
            ev,
            REVIEWER_REPLY_MAX,
            "one JSON object: `passed` as a list of requirement ids, `criteria` only for a requirement that fails, \
             `evidence` as `path:line`, and each `problem` as one sentence",
        ) {
            return Ok(b);
        }
        let is = |x: &Value, want: &str| x.as_str().is_some_and(|s| s.eq_ignore_ascii_case(want));
        let all = |list: &Value, key: &str, want: &str| {
            list.as_array()
                .is_none_or(|a| a.iter().all(|x| is(&x[key], want)))
        };
        // The verdict is not taken on trust: a PASS stands only when every criterion passed and
        // every finding is a nit. Anything else is recorded as a failed review.
        let clean = all(&v["criteria"], "result", "PASS") && all(&v["findings"], "severity", "nit");
        // Nor does a review count when a file it judged changed while this reviewer's own call
        // ran (`post_run`): the files it passed are not the files that are there now.
        let led = ctx.ledger_of(&st.slug);
        let wrote: Vec<&Value> = led
            .iter()
            .filter(|r| {
                r["gate"] == "review-write"
                    && ev["agent_id"].is_string()
                    && r["agent_id"] == ev["agent_id"]
            })
            .collect();
        let pass = is(&v["verdict"], "PASS") && clean && wrote.is_empty();
        let mut body =
            json!({"passed": v["passed"], "criteria": v["criteria"], "findings": v["findings"]});
        let mut reopen = v["reopen"].clone();
        if !wrote.is_empty() {
            let mut files: Vec<&str> = wrote
                .iter()
                .flat_map(|r| r["files"].as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .collect();
            files.sort();
            files.dedup();
            body = json!({"gate": format!(
                              "{} changed while the reviewer's own tool calls ran. A reviewer changes no file, so this \
                               review is recorded as FAIL. Read each file named, restore what the task needs, and run \
                               the check again", files.join(", ")),
                          "passed": v["passed"], "criteria": v["criteria"], "findings": v["findings"]});
            // The final review reopens the tasks that own the files, with those it named itself.
            if is(&v["task"], "FINAL") {
                let mut ids: Vec<String> = reopen
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect();
                for t in &load_plan(ctx, &st)?.tasks {
                    let owns = |f: &&str| crate::repos::owns(ctx, &st, t, f);
                    if files.iter().any(owns) && !ids.contains(&t.id) {
                        ids.push(t.id.clone());
                    }
                }
                reopen = json!(ids);
            }
        } else if is(&v["verdict"], "PASS") && !clean {
            body = json!({"gate": "the reviewer said PASS with a failed criterion or a finding that is not a nit; recorded as FAIL",
                          "passed": v["passed"], "criteria": v["criteria"], "findings": v["findings"]});
        }
        let task = v["task"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| v["task"].to_string());
        let detail: String = serde_json::to_string(&body)
            .unwrap_or_default()
            .chars()
            .take(4000)
            .collect();
        // The findings as a field of their own: `detail` is cut at 4000 characters, and the
        // sign-off question and the final report list what a passing review left open. A problem
        // is one sentence; a longer one is cut at a word, never inside one.
        let findings: Vec<Value> = v["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .take(20)
            .map(|f| {
                let problem = clip_words(f["problem"].as_str().unwrap_or(""), FINDING_MAX);
                json!({"severity": f["severity"], "problem": problem, "path": f["path"], "line": f["line"]})
            })
            .collect();
        ctx.record(
            &st.slug,
            "review",
            if pass { "pass" } else { "fail" },
            &detail,
            json!({"task": task, "reopen": reopen, "agent_id": ev["agent_id"],
                   "findings": if findings.is_empty() { Value::Null } else { json!(findings) }}),
        );
        return ended(ctx, role);
    }
    if role == "planner" {
        if let Some(b) = oversize(
            ctx,
            &st,
            ev,
            PLANNER_REPLY_MAX,
            "one line, `<n> tasks`. What the human must know goes in the plan's `questions` or `assumptions`",
        ) {
            return Ok(b);
        }
        return ended(ctx, role);
    }
    if role != "worker" || st.phase != "building" {
        return Ok(0);
    }
    let long = |ctx: &Ctx, st: &State| {
        oversize(
            ctx,
            st,
            ev,
            WORKER_REPLY_MAX,
            "at most three short sentences, 400 characters or fewer in all (what changed, and anything you assumed or could \
             not reach), then the `TASK:` or `BLOCKED:` line. The ledger already holds the check result",
        )
    };
    if let Some(m) = BLOCKED_LINE.captures(msg) {
        if let Some(b) = long(ctx, &st) {
            return Ok(b);
        }
        let id = m[1].to_string();
        if let Some(s) = st.tasks.get_mut(&id) {
            s.status = "blocked".into();
            st.ended = true;
            st.ended_n += 1;
            ctx.save(&st)?;
            ctx.record(
                &st.slug,
                "task-blocked",
                "fail",
                m[2].trim(),
                json!({"task": id, "needs": crate::faults::needs(&m[2])}),
            );
            return Ok(0);
        }
    }
    let Some(id) = TASK_LINE
        .captures(msg)
        .map(|m| m[1].to_string())
        .filter(|id| st.tasks.contains_key(id))
    else {
        return Ok(block("end your final message with `TASK: <id>` (or `BLOCKED: <id> <reason>` if you cannot finish)"));
    };
    let start = st.tasks[&id].start;
    let led = ctx.ledger_of(&st.slug);
    let passing = last(&led, "task-check", &id, start).is_some_and(|r| r["result"] == "pass");
    if !passing {
        return Ok(block(&format!(
            "{id} has no passing check. Run `.checkpoint/lmc task check {id}`, fix the code until it passes, then finish."
        )));
    }
    if let Some(b) = long(ctx, &st) {
        return Ok(b);
    }
    // What the worker said it changed, assumed or could not reach. The coordinator does not pass
    // it on, so it is kept here: the task's reviewer and the workers of dependent tasks read it.
    let report = TASK_LINE.replace_all(msg, "");
    ctx.record(
        &st.slug,
        "task-report",
        "pass",
        &clip_words(
            &report
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
            REPORT_MAX,
        ),
        json!({"task": id, "agent_id": ev["agent_id"]}),
    );
    ended(ctx, role)
}

/// The agent has ended and its result is recorded: `lmc next` takes it (see `State::ended`). The
/// state is read again, so a `lmc next` that ran meanwhile for another agent is not undone.
fn ended(ctx: &Ctx, role: &str) -> Res<i32> {
    ctx.update(|st| {
        st.ended = true;
        st.ended_n += 1;
        if role == "planner" {
            st.planner_at = None;
            st.awaiting.remove(crate::flow::PLAN);
        } else if st.planner_at.is_some() {
            // An agent from before a replan: the planner is still at work.
            st.awaiting.insert(crate::flow::PLAN.into());
        }
        true
    })?;
    Ok(0)
}

/// How often one agent is sent back for an over-long reply before the hook lets it through.
const REPLY_TRIES: usize = 2;

/// Block a final message longer than `max` characters: the coordinator keeps every agent reply in
/// its context for the rest of the session. Each block is a `reply-size` ledger row; after
/// `REPLY_TRIES` of them for one agent the reply passes, so an agent can never loop here.
fn oversize(ctx: &Ctx, st: &State, ev: &Value, max: usize, want: &str) -> Option<i32> {
    let len = ev["last_assistant_message"]
        .as_str()
        .unwrap_or("")
        .chars()
        .count();
    if len <= max {
        return None;
    }
    let tries = ctx
        .ledger()
        .iter()
        .filter(|r| r["gate"] == "reply-size" && r["agent_id"] == ev["agent_id"])
        .count();
    if tries >= REPLY_TRIES {
        return None;
    }
    ctx.record(
        &st.slug,
        "reply-size",
        "fail",
        &format!("{len} characters, limit {max}"),
        json!({"agent": ev["agent_type"], "agent_id": ev["agent_id"]}),
    );
    Some(block(&format!(
        "your final message is {len} characters and the limit is {max}. Send it again as {want}."
    )))
}

/// How many lmc agents the coordinator has started since its last `lmc next`: the `Agent` calls
/// after it in the session transcript. 0 when the transcript does not show one.
fn launched(ev: &Value) -> u64 {
    let Some(text) = ev["transcript_path"]
        .as_str()
        .and_then(|p| fs::read_to_string(p).ok())
    else {
        return 0;
    };
    let mut n = 0;
    let calls = text
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| e["type"] == "assistant" && e["isSidechain"] != true)
        .flat_map(|e| {
            let content = e["message"]["content"].as_array().cloned();
            content.unwrap_or_default().into_iter().rev()
        })
        .filter(|c| c["type"] == "tool_use");
    for c in calls {
        match c["name"].as_str() {
            Some("Agent" | "Task")
                if c["input"]["subagent_type"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("lmc-sdlc:")) =>
            {
                n += 1
            }
            Some("Bash")
                if c["input"]["command"]
                    .as_str()
                    .is_some_and(|s| s.contains("lmc next")) =>
            {
                break
            }
            _ => {}
        }
    }
    n
}

/// The Stop hook lets the turn end: the session is idle until the next prompt (`State::idle`).
/// The state is read again, so the rows and the state written since are kept.
fn let_end(ctx: &Ctx) -> Res<i32> {
    ctx.update(|st| !std::mem::replace(&mut st.idle, true))?;
    Ok(0)
}

fn stop(ctx: &Ctx, ev: &Value) -> Res<i32> {
    let mut st = ctx.state()?;
    // Another session drives the build: the end of this one's turn says nothing about it.
    if session_of(ev).is_some_and(|sid| !st.driven_by(sid)) {
        return Ok(0);
    }
    if !actionable(ctx, &st) {
        return let_end(ctx);
    }
    let done = st.tasks.values().filter(|s| s.status == "passed").count();
    let state = format!("{done}/{} tasks, phase {}", st.tasks.len(), st.phase);
    let agents = crate::flow::in_flight(ctx, &st);
    // An agent in the background is still at work: `lmc next` now would start it a second time.
    let waiting = !agents.is_empty() || !st.review_sent.is_empty();
    let seq = ctx.ledger().len() as u64;
    let hold = |why: &str, detail: String| {
        let agents = Some(&agents).filter(|a| !a.is_empty());
        ctx.record(
            &st.slug,
            "stop",
            "hold",
            &detail,
            json!({"session": ev["session_id"], "tasks": agents, "why": why}),
        );
    };
    // The coordinator started the agents `lmc next` sent, and fewer have ended since than it
    // started: the turn ends to wait, and the hand-back or notification of the agents still at
    // work wakes it. A block would make it say so twice, and `lmc next` now would start those
    // agents a second time. Without that proof (no transcript, or the agent was never started)
    // the hook blocks once as below.
    let more = launched(ev) > st.ended_n;
    // `lmc next` left every agent that is out to its work, because it may still be at work after
    // the human's message (`State::awaiting`), and no agent's result waits to be taken: also a
    // wait. The agents that are out: the worker or reviewer of each task in progress, and the
    // reviewer of FINAL.
    let left = agents
        .iter()
        .chain(st.review_sent.keys())
        .all(|a| st.awaiting.contains(a))
        && !st.ended;
    // `lmc verify` outlived the session's time limit for a command and goes on in the
    // background: its end wakes the coordinator, and a second one would run every check twice.
    if ctx.verify_running().is_some() {
        hold(
            "wait",
            format!("the turn ended to wait for the verification at work ({state})"),
        );
        return let_end(ctx);
    }
    if waiting && (more || left) {
        hold(
            "wait",
            format!("the turn ended to wait for the agents at work ({state})"),
        );
        return let_end(ctx);
    }
    // The turn goes on because this hook blocked it already, and it tries to end again with
    // nothing recorded in between (the ledger has no new row): the human asked to stop, or the
    // coordinator will not go on. Another block would only repeat itself until Claude Code
    // overrides it; the ledger records that the turn ended here instead. A turn that did build
    // since the last block is held again.
    if ev["stop_hook_active"].as_bool() == Some(true) && st.stop_seq == Some(seq) {
        hold(
            "stop",
            format!("the turn ended with the build loop not complete ({state})"),
        );
        return let_end(ctx);
    }
    st.stop_seq = Some(seq);
    st.idle = false; // the block keeps the turn going
    ctx.save(&st)?;
    let pre = crate::flow::PRE_APPROVAL.contains(&st.phase.as_str());
    let (work, resume) = if pre {
        ("plan", "/lmc-sdlc:plan")
    } else {
        ("build", "/lmc-sdlc:run")
    };
    let head = if st.ended && !more {
        format!(
            "an agent you started has ended and its result is recorded: its hand-back or its notification is its \
             end. Run `{}` now and do its actions.",
            next_cmd(&st)
        )
    } else {
        let wait = if !waiting {
            ""
        } else {
            " If an agent you started is still running in the background, end your turn now and run nothing: its \
             hand-back or notification wakes you with its result, and that command would start it a second time. \
             Do not sleep or poll for it."
        };
        format!(
            "the build loop is not complete ({state}). Run `{}` and do its actions.{wait}",
            next_cmd(&st)
        )
    };
    Ok(block(&format!(
        "{head} If the human asked to stop, run `{pause}` instead: it records the pause, and the {work} \
         goes on when they run `{resume}`. Show its `message` in one line, then end your turn.",
        pause = cli(&st, "pause")
    )))
}

/// A Claude Code process that starts or resumes (`claude --resume` keeps the session id) has no
/// agent of the process before: they died with it.
fn new_process(ev: &Value) -> bool {
    matches!(ev["source"].as_str(), Some("startup" | "resume"))
}

/// SessionStart. In a new process no agent of that session is at work (`new_process`). The session is no longer
/// idle, so the next message from the human writes an `interrupt` row, which says `why: restart`,
/// and a task in progress starts again. A compaction or a `/clear` keeps the process and its
/// agents. Prints one line when tasks on the impossible list are worth another run.
fn session_start(ctx: &Ctx, ev: &Value) -> Res<i32> {
    if new_process(ev) {
        let lines = [crate::impossible::due(ctx), crate::streams::owed(ctx)];
        for line in lines.into_iter().flatten() {
            println!("{line}");
        }
        crate::flow::refresh_shim(ctx)?;
        // Another session may still be at work with its agents. When this one takes the feature over, its
        // `session` row says that they are gone (`note_session`).
        let own = |st: &State| {
            let sid = st.session.as_deref();
            sid.is_none_or(|sid| ev["session_id"] == sid)
        };
        for (c, mut st) in ctx.active() {
            if !std::mem::replace(&mut st.unsure, true) {
                c.save(&st)?;
            }
            if own(&st) && crate::flow::planner(&st, &c.ledger_of(&st.slug)) == Planner::AtWork {
                c.record(
                    &st.slug,
                    "interrupt",
                    "pass",
                    "Claude Code started again with the planner at work: it is gone",
                    json!({"session": ev["session_id"], "why": "restart"}),
                );
            }
        }
        if !ctx.has_state() {
            return Ok(0);
        }
        let mut st = ctx.state()?;
        if own(&st) && (st.idle || !st.restarted) {
            st.idle = false;
            st.restarted = true;
            ctx.save(&st)?;
        }
    }
    Ok(0)
}

/// True when the environment variable has a value.
fn set(key: &str) -> bool {
    std::env::var(key).is_ok_and(|v| !v.is_empty())
}

pub fn run(name: &str) -> i32 {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    // With the project named in the environment the payload cannot change where the state is,
    // so a project without a feature skips parsing it (a Write payload can be megabytes). The
    // first call of `lmc spec` or `lmc init` is judged there too: nothing of lmc is in the project yet.
    let begins = name == "pre-tool"
        && input.contains("\"Bash\"")
        && [" spec", " init"].iter().any(|word| input.contains(word));
    if (set("LMC_ROOT") || set("CLAUDE_PROJECT_DIR")) && !begins && !Ctx::discover().in_use() {
        return 0;
    }
    let mut ev: Value = serde_json::from_str(&input).unwrap_or(json!({}));
    if begins && ev["tool_name"] == "Bash" {
        if let Some(why) = begins_elsewhere(&ev) {
            return deny(&why);
        }
        // Every check below reads the command without the idea.
        if let Some(cmd) = ev["tool_input"]["command"].as_str().map(without_idea) {
            ev["tool_input"]["command"] = json!(cmd);
        }
    }
    if !set("CLAUDE_PROJECT_DIR") {
        if let Some(cwd) = ev["cwd"].as_str() {
            let _ = std::env::set_current_dir(cwd);
        }
    }
    let ctx = Ctx::discover();
    if !ctx.in_use() {
        return 0;
    }
    if let Some(why) = ctx.newer() {
        return if name == "pre-tool" { deny(&why) } else { 0 };
    }
    match name {
        "subagent-start" => {
            crate::view::agent_began(&bind(ctx, &ev).0, &ev);
            return 0;
        }
        "subagent-stop" => crate::view::agent_ended(&ctx, &ev),
        "session-start" if new_process(&ev) => crate::view::session_began(&ctx, &ev),
        _ => {}
    }
    let own = match role(&ev) {
        "stretcher" => Some(crate::stretch::DIR),
        "griller" => Some(crate::spec::DIR),
        // Other plugins and the human have agents of this name too.
        "researcher" if ev["agent_type"] == "lmc-sdlc:researcher" => Some(crate::spec::DIR),
        _ => None,
    };
    if let Some(dir) = own {
        return match name {
            "pre-tool" => confined(&ctx, &ev, dir),
            "post-edit" | "post-mcp" if role(&ev) == "griller" => crate::spec::wrote(&ctx, &ev)
                .map_or(0, |errors| {
                    block(&format!(
                        "The tree fails its check:\n- {}",
                        errors.join("\n- ")
                    ))
                }),
            "subagent-stop" if dir == crate::spec::DIR => {
                crate::spec::ended(&ctx, &ev);
                0
            }
            _ => 0,
        };
    }
    // A spec session's questions are about no feature: its own record takes the answers.
    if name == "pre-tool" {
        if let Some(open) = crate::spec::asking(&ctx, &ev) {
            return if crate::decide::filled(&ev["tool_input"]) {
                deny(UNANSWERED)
            } else if open {
                0
            } else {
                deny(
                    "a call with a `[lmc spec-<n>]` question asks only the questions a spec session waits on: no \
                     other answer could be recorded. Run `lmc spec <slug>` and ask exactly what it returns.",
                )
            };
        }
    }
    if name == "post-ask" {
        match crate::spec::record(&ctx, &ev) {
            Ok(false) => {}
            Ok(true) => return 0,
            Err(b) => return closed(&b),
        }
    }
    if name == "session-start" && new_process(&ev) {
        crate::spec::restarted(&ctx);
    }
    let (ctx, foreign) = bind(ctx, &ev);
    if let Some(why) = foreign.filter(|_| name == "pre-tool") {
        return deny(&why);
    }
    let ctx = crate::experiment::rebind(ctx, &ev);
    if ["post-edit", "post-bash"].contains(&name) {
        crate::elsewhere::wrote(&ctx, &ev);
    }
    if !ctx.has_state() && name != "session-start" {
        if name != "pre-tool" {
            return 0;
        }
        return match refusal_without_feature(&ctx, &ev) {
            Some(why) => deny(&why),
            None => ask(crate::elsewhere::question(&ctx, &ev)),
        };
    }
    if !["pre-tool", "post-ask"].contains(&name) && ctx.broken_seal().is_some() {
        return 0; // `lmc next` reports the broken seal to the human; gates record nothing on top of it
    }
    let r = match name {
        "pre-tool" => pre_tool(&ctx, &ev),
        "post-edit" => post_edit(&ctx, &ev),
        "post-bash" | "post-mcp" => post_run(&ctx, &ev),
        "post-ask" => crate::flow::on_answer(&ctx, &ev).map(|m| m.map_or(0, |m| block(&m))),
        "subagent-stop" => subagent_stop(&ctx, &ev),
        "stop" => stop(&ctx, &ev),
        "session-start" => session_start(&ctx, &ev),
        "prompt" => Ok(prompt(&ctx, &ev)),
        other => {
            eprintln!("lmc: unknown hook {other}");
            return 2;
        }
    };
    match r {
        Ok(code) => code,
        Err(b) => closed(&b),
    }
}

/// Fail closed: a gate that cannot read its state blocks (exit 2 feeds stderr back).
fn closed(b: &Blocked) -> i32 {
    eprintln!("lmc-sdlc gate error: {}", b.reason);
    2
}
