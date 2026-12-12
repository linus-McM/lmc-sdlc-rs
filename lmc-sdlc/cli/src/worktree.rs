//! The feature's git worktree, made and gated with Worktrunk (`wt`).
//!
//! `lmc init` creates the worktree and runs its setup hooks, so the session's checkout stays as it
//! is. The plan's checks run in the worktree, and `lmc verify` ends with its pre-merge gate. lmc
//! never merges, removes or commits: those are the human's, and the PreToolUse hook refuses them
//! to every agent while the feature is active.

use crate::ctx::*;
use crate::flow::{own_path, CLI};
use regex::Regex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;

/// The longest a setup hook or the pre-merge gate may run, in seconds.
const HOOK_SECS: u64 = 1800;
/// The longest a query may run (a fetch, a dry run, the approvals list), in seconds.
const QUICK_SECS: u64 = 60;
/// What `wt hook pre-merge` prints when no gate can run: no hook is configured, or the user-level
/// gate of `wt-auto` does not trust the repository or finds no check in it. The plan's checks are
/// then the only proof, and the report says so.
const NO_GATE: [&str; 3] = [
    "No pre-merge hooks configured",
    "wt-auto gate: untrusted",
    "wt-auto gate: no checks found",
];
/// The user-level gate, which says with `--dry-run` whether it can run.
static AUTO_GATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bwt-auto\s+gate\s*$").unwrap());
static SEGMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"&&|\|\||[;&|\n]").unwrap());
/// Words that may stand before the command of a shell segment.
const WRAPPERS: [&str; 5] = ["command", "exec", "env", "time", "nohup"];

#[derive(PartialEq)]
enum Switch {
    Off,
    On,
    Auto,
}

/// `LMC_WORKTREE`: `off` builds in the session's checkout, `on` refuses when no worktree can be
/// made, and anything else (`auto`) makes one where `wt` is installed and the project is a git
/// repository with a commit.
fn switch() -> Switch {
    match std::env::var("LMC_WORKTREE")
        .unwrap_or_default()
        .trim()
        .to_lowercase()
        .as_str()
    {
        "off" | "0" | "false" | "no" => Switch::Off,
        "on" | "1" | "true" | "yes" => Switch::On,
        _ => Switch::Auto,
    }
}

/// False when `LMC_WORKTREE=off`: lmc then runs no `wt` command at all.
pub fn enabled() -> bool {
    switch() != Switch::Off
}

/// The Worktrunk binary: `wt`, or what `LMC_WT` names.
fn wt() -> String {
    std::env::var("LMC_WT")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "wt".into())
}

fn installed() -> bool {
    Command::new(wt())
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// A word for `sh`, quoted only when it holds a character the shell reads.
pub(crate) fn q(s: &str) -> String {
    let plain = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./=:@+,".contains(c));
    if plain {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn files(count: usize) -> String {
    if count == 1 {
        "1 file".into()
    } else {
        format!("{count} files")
    }
}

fn some(list: &[String]) -> String {
    let mut s = list.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
    if list.len() > 8 {
        s += &format!(" and {} more", list.len() - 8);
    }
    s
}

/// The line of `out` that says no gate can run, without its leading symbol.
fn no_gate(out: &str) -> Option<String> {
    out.lines()
        .find(|l| NO_GATE.iter().any(|p| l.contains(p)))
        .map(|l| {
            l.trim_start_matches(|c: char| !c.is_alphanumeric())
                .trim()
                .chars()
                .take(200)
                .collect()
        })
}

/// The worktree that is not the session's checkout, if the feature has one.
pub fn split(st: &State) -> Option<&Worktree> {
    st.worktree.as_ref().filter(|w| !w.here)
}

// ------------------------------------------------------------------ init

/// What `lmc init` made of the worktree: the record the state keeps, and what its verdict says.
pub struct Prepared {
    pub worktree: Option<Worktree>,
    pub report: Value,
}

/// True when the session's checkout is itself a linked worktree: its git folder is not the
/// repository's own.
fn linked(ctx: &Ctx) -> bool {
    let dir = |what: &str| {
        ctx.git(&["rev-parse", what]).map(|d| {
            let p = ctx.root.join(d.trim());
            p.canonicalize().unwrap_or(p)
        })
    };
    matches!((dir("--git-dir"), dir("--git-common-dir")), (Some(a), Some(b)) if a != b)
}

/// The branch a feature starts from and is compared with: the one the repository's pull requests
/// target. That is `develop` or `dev` where it exists, else the default branch; the remote's copy
/// after a fetch, or the local branch when there is no remote.
pub(crate) fn base_of(ctx: &Ctx) -> String {
    let git = |a: &[&str]| ctx.git(a).map(|s| s.trim().to_string());
    let has = |r: &str| git(&["rev-parse", "--verify", "--quiet", r]).is_some();
    if git(&["remote", "get-url", "origin"]).is_some() {
        // A fetch that fails (no network, no login) leaves the copy lmc already has.
        let _ = run_shell(
            &ctx.root,
            "GIT_TERMINAL_PROMPT=0 git fetch --quiet origin",
            QUICK_SECS,
        );
        for b in ["origin/develop", "origin/dev"] {
            if has(b) {
                return b.into();
            }
        }
        let head = git(&[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ]);
        if let Some(h) = head.filter(|h| !h.is_empty()) {
            return h;
        }
        for b in ["origin/main", "origin/master"] {
            if has(b) {
                return b.into();
            }
        }
    }
    for b in ["develop", "dev", "main", "master"] {
        if has(&format!("refs/heads/{b}")) {
            return b.into();
        }
    }
    git(&["rev-parse", "--abbrev-ref", "HEAD"])
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| "HEAD".into())
}

/// A repository with its own `.config/wt.toml` runs its hooks only after the human approved them.
/// lmc asks first, so that no hook stops for an approval nobody can give in the middle of a run.
fn approved(ctx: &Ctx, top: &str) -> Res<()> {
    if !Path::new(top).join(".config").join("wt.toml").exists() {
        return Ok(());
    }
    let cmd = format!(
        "{} -C {} config approvals list --format=json",
        q(&wt()),
        q(top)
    );
    let (_, out) = run_shell(&ctx.root, &cmd, QUICK_SECS);
    let waiting = crate::hooks::json_objects(&out)
        .iter()
        .any(|v| v["state"] == "approval_required");
    if waiting {
        return fail(
            "this repository's Worktrunk hooks (`.config/wt.toml`) are not approved. Run `wt config approvals add` in \
             your own terminal, then plan again. lmc never passes `--yes` or `--no-hooks` to get past an approval.",
        );
    }
    Ok(())
}

/// What the pre-merge gate will run, from `wt hook pre-merge --dry-run` (which runs nothing), and
/// a sentence for the human that says whether a gate will run at all.
fn preview(ctx: &Ctx, w: &Worktree) -> (Vec<String>, String) {
    let cmd = format!("{} -C {} hook pre-merge --dry-run", q(&wt()), q(&w.path));
    let (_, out) = run_shell(&ctx.root, &cmd, QUICK_SECS);
    let runs: Vec<String> = out
        .lines()
        .filter_map(|l| l.split_once("would run:"))
        .map(|(_, c)| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .collect();
    let only = "the plan's checks are the only proof";
    if runs.is_empty() {
        return (runs, format!(" It has no pre-merge gate: {only}."));
    }
    for c in runs.iter().filter(|c| AUTO_GATE.is_match(c)) {
        let (_, out) = run_shell(Path::new(&w.dir), &format!("{c} --dry-run"), QUICK_SECS);
        if let Some(why) = no_gate(&out) {
            return (
                runs,
                format!(" Its pre-merge gate will not run ({why}): {only}."),
            );
        }
    }
    let said = format!(
        " `lmc verify` ends with its pre-merge gate: `{}`.",
        runs.join("`, `")
    );
    (runs, said)
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

/// Enter the worktree of `branch`, made from `base` when the branch is new, and run its setup
/// hooks. True when the branch was there already.
fn enter(ctx: &Ctx, branch: String, base: String) -> Res<(Worktree, bool)> {
    let git = |a: &[&str]| ctx.git(a).map(|s| s.trim().to_string());
    let top = git(&["rev-parse", "--show-toplevel"]).unwrap_or_default();
    let prefix = git(&["rev-parse", "--show-prefix"]).unwrap_or_default();
    let exists = git(&[
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("refs/heads/{branch}"),
    ])
    .is_some();
    let wt = q(&wt());
    let command = if exists {
        format!("{wt} switch {} --no-cd --format=json", q(&branch))
    } else {
        format!(
            "{wt} switch --create {} --base {} --no-cd --format=json",
            q(&branch),
            q(&base)
        )
    };
    let without = "`lmc init <spec> --no-worktree` builds in this checkout instead";
    let (code, out) = run_shell(&ctx.root, &command, HOOK_SECS);
    let made = crate::hooks::json_objects(&out)
        .iter()
        .rev()
        .find_map(|v| v["path"].as_str().map(PathBuf::from));
    let Some(path) = made else {
        return fail_with(
            format!("`{command}` made no worktree (exit {code})"),
            json!({"tail": tail(&out, 12), "without": without}),
        );
    };
    let path = path.canonicalize().unwrap_or(path);
    // A setup hook that failed leaves the worktree in place, and a worktree that was there may
    // never have been set up. The hook runs here, once more; the worktree is not made again.
    if code != 0 || exists {
        let setup = format!("{wt} -C {} hook pre-start", q(&path.display().to_string()));
        let (code, out) = run_shell(&ctx.root, &setup, HOOK_SECS);
        if code != 0 {
            return fail_with(
                format!(
                    "the worktree {} is there, but its setup hook fails (`{setup}`, exit {code}). Fix what it reports and \
                     plan again: lmc enters the worktree as it is and runs the hook again.",
                    path.display()
                ),
                json!({"tail": tail(&out, 12), "without": without}),
            );
        }
    }
    let top = PathBuf::from(&top);
    // The session's folder inside the worktree: `--show-prefix` is empty at the top of the
    // repository and ends with a slash below it.
    let dir = match prefix.trim_end_matches('/') {
        "" => path.clone(),
        sub => path.join(sub),
    };
    let w = Worktree {
        dir: dir.display().to_string(),
        // The branch is checked out in the session's own checkout: there is nothing to split.
        here: path == top.canonicalize().unwrap_or(top),
        path: path.display().to_string(),
        branch,
        base,
        listed: false,
    };
    Ok((w, exists))
}

/// One more worktree of the feature, on `branch` from `base`: a variant of an experiment.
pub fn extra(ctx: &Ctx, branch: &str, base: &str) -> Res<Worktree> {
    let (mut w, _) = enter(ctx, branch.into(), base.into())?;
    list(ctx, &mut w)?;
    Ok(w)
}

/// True when lmc can make a worktree here.
pub fn available() -> bool {
    enabled() && installed()
}

/// The worktree of the feature in a second repository (`there`), listed for the session of `ctx`.
pub fn second(ctx: &Ctx, there: &Ctx, slug: &str) -> Res<Worktree> {
    let top = there
        .git(&["rev-parse", "--show-toplevel"])
        .unwrap_or_default();
    approved(there, top.trim())?;
    let (mut w, _) = enter(there, format!("feat/{slug}"), base_of(there))?;
    // `here` says that the session's checkout is the worktree, and this is never that checkout.
    w.here = false;
    list(ctx, &mut w)?;
    Ok(w)
}

/// `lmc init`: the worktree the feature is built in. lmc makes it with `wt switch --create` from
/// the integration branch and runs its setup hooks, or enters the one its branch already has.
/// Nothing of lmc's is written before this returns, so a refusal leaves no feature behind.
pub fn prepare(ctx: &Ctx, slug: &str, spec: &Path, args: &[String]) -> Res<Prepared> {
    let sw = switch();
    let none = |why: String| -> Res<Prepared> {
        Ok(Prepared {
            worktree: None,
            report: json!({"used": false, "why": why}),
        })
    };
    if sw == Switch::Off || args.iter().any(|a| a == "--no-worktree") {
        return none("switched off (`--no-worktree` or LMC_WORKTREE=off)".into());
    }
    // `auto` builds in the session's checkout where no worktree can be made; `on` refuses.
    let cannot = |why: String| -> Res<Prepared> {
        if sw == Switch::On {
            fail(format!("LMC_WORKTREE=on, but {why}"))
        } else {
            none(why)
        }
    };
    let git = |a: &[&str]| ctx.git(a).map(|s| s.trim().to_string());
    let Some(top) = git(&["rev-parse", "--show-toplevel"]) else {
        return cannot("this folder is not a git repository".into());
    };
    if git(&["rev-parse", "--verify", "--quiet", "HEAD"]).is_none() {
        return cannot("the repository has no commit yet".into());
    }
    if !installed() {
        return cannot(format!("`{}` (Worktrunk) is not installed", wt()));
    }
    let base = base_of(ctx);
    if linked(ctx) {
        let w = Worktree {
            path: top,
            dir: ctx.root.display().to_string(),
            branch: git(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default(),
            base,
            here: true,
            listed: false,
        };
        let (gate, said) = preview(ctx, &w);
        let message = format!(
            "This checkout is already a git worktree (branch {}): the feature is built here.{said}",
            w.branch
        );
        return Ok(Prepared {
            report: json!({"used": true, "here": true, "path": w.path, "branch": w.branch, "base": w.base,
                           "gate": gate, "message": message}),
            worktree: Some(w),
        });
    }
    approved(ctx, &top)?;
    let branch = flag(args, "--branch")
        .map(str::to_string)
        .unwrap_or_else(|| format!("feat/{slug}"));
    let (w, exists) = enter(ctx, branch, base)?;
    let spec = ctx.rel(spec);
    let left: Vec<String> = ctx
        .dirty_in(&ctx.root)
        .into_iter()
        .filter(|f| *f != spec && !own_path(f))
        .collect();
    let (gate, said) = preview(ctx, &w);
    let mut message = if w.here {
        format!(
            "Branch {} is checked out here: the feature is built in this checkout.",
            w.branch
        )
    } else {
        format!(
            "The feature is built in the git worktree {} (branch {}, from {}); this checkout stays as it is.",
            w.path, w.branch, w.base
        )
    };
    if exists && !w.here {
        message += " The branch was there: lmc entered its worktree and made none.";
    }
    if !left.is_empty() && !w.here {
        message += &format!(
            " {} uncommitted here {} not in the worktree: {}.",
            files(left.len()),
            if left.len() == 1 { "is" } else { "are" },
            some(&left)
        );
    }
    message += &said;
    Ok(Prepared {
        report: json!({"used": true, "created": !exists, "path": w.path, "branch": w.branch, "base": w.base,
                       "gate": gate, "left_behind": left, "message": message}),
        worktree: Some(w),
    })
}

/// The session may read and edit the worktree's folder: lmc lists it in
/// `permissions.additionalDirectories` of `.claude/settings.json`, which Claude Code reads again
/// while it runs.
pub fn list(ctx: &Ctx, w: &mut Worktree) -> Res<()> {
    if w.here {
        return Ok(());
    }
    let added = crate::settings::install(&ctx.root, &[("additionalDirectories", w.path.clone())])?;
    w.listed |= !added.is_empty();
    Ok(())
}

/// The feature ended: lmc takes its folder, and the folder of every variant of its experiment and
/// of every second repository, back out of the settings, if it put them there. The worktrees stay,
/// because the human commits in them.
pub fn release(ctx: &Ctx, st: &mut State) {
    let variants = st
        .exp
        .iter_mut()
        .flat_map(|e| e.trees.values_mut())
        .map(|t| &mut t.worktree);
    let repos = st.repos.values_mut().map(|t| &mut t.worktree);
    for w in st.worktree.iter_mut().chain(variants).chain(repos) {
        unlist(ctx, w);
    }
}

/// Take `w` back out of the settings, if lmc put it there.
pub fn unlist(ctx: &Ctx, w: &mut Worktree) {
    if w.listed {
        let _ = crate::settings::remove(&ctx.root, &[("additionalDirectories", w.path.clone())]);
        w.listed = false;
    }
}

/// A feature whose worktree is gone cannot be built or checked: every check would run nowhere.
pub fn present(st: &State) -> Res<()> {
    match &st.worktree {
        Some(w) if st.phase != "done" && !Path::new(&w.dir).is_dir() => fail(format!(
            "the worktree of this feature, {}, is gone. Bring it back with `wt switch {}`, or tell Claude to abandon \
             the feature.",
            w.path, w.branch
        )),
        _ => Ok(()),
    }
}

// ------------------------------------------------------------------ prompts

/// Where the code is, for the prompt of an agent. Empty when the feature is built in the
/// session's checkout.
pub fn note(st: &State, role: &str) -> String {
    let Some(w) = split(st) else {
        return String::new();
    };
    let dir = &w.dir;
    match role {
        "worker" => format!(
            "\nThe code is in the git worktree `{dir}`, not in the session's folder: edit its files by absolute path \
             there, and run their commands as `cd {dir} && <command>`. `{WORK}/` and `{CLI}` stay where they are."
        ),
        "reviewer" => {
            format!("\nCode: the git worktree `{dir}`. A file the task names is under it.")
        }
        _ => format!(
            "\nThe code is in the git worktree `{dir}`: read it there. plan.json names files relative to it, and lmc \
             runs every check in it."
        ),
    }
}

// ------------------------------------------------------------------ verify

pub enum Verdict {
    Pass,
    Fail,
    /// No gate could run, and why: the plan's checks are the only proof.
    NoGate(String),
}

/// One run of the worktree's pre-merge gate at the end of `lmc verify`.
pub struct Gate {
    pub command: String,
    pub exit: i32,
    pub out: String,
    pub verdict: Verdict,
    /// The files the gate rewrote, which lmc staged before it ran the gate again.
    pub staged: Vec<String>,
    pub runs: u32,
}

/// Run the pre-merge gate in the worktree. A gate that rewrites files (a formatter) is run once
/// more with those files staged, as a pre-commit hook expects; files it only created are left
/// alone. lmc changes no check and passes no flag that skips one.
pub fn gate(ctx: &Ctx, w: &Worktree) -> Gate {
    let command = format!("{} -C {} hook pre-merge", q(&wt()), q(&w.path));
    if !installed() {
        return Gate {
            command,
            exit: 127,
            out: String::new(),
            verdict: Verdict::NoGate(format!("`{}` (Worktrunk) is not installed", wt())),
            staged: vec![],
            runs: 0,
        };
    }
    let before = crate::hooks::signatures(ctx, &ctx.tree);
    let (mut exit, mut out) = run_shell(&ctx.tree, &command, HOOK_SECS);
    let mut staged = vec![];
    let mut runs = 1;
    if no_gate(&out).is_none() {
        let tracked = |f: &str| {
            ctx.git_in(&ctx.tree, &["ls-files", "--error-unmatch", "--", f])
                .is_some()
        };
        let rewrote: Vec<String> = crate::hooks::signatures(ctx, &ctx.tree)
            .into_iter()
            .filter(|(p, sig)| before.get(p) != Some(sig))
            .map(|(p, _)| p)
            .filter(|p| !own_path(p) && !crate::hooks::byproduct(p))
            .filter(|p| before.contains_key(p) || tracked(p))
            .collect();
        let added = !rewrote.is_empty()
            && Command::new("git")
                .current_dir(&ctx.tree)
                .args(["add", "--"])
                .args(&rewrote)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
        if added {
            (exit, out) = run_shell(&ctx.tree, &command, HOOK_SECS);
            staged = rewrote;
            runs = 2;
        }
    }
    let verdict = match no_gate(&out) {
        Some(why) => Verdict::NoGate(why),
        None if exit == 0 => Verdict::Pass,
        None => Verdict::Fail,
    };
    Gate {
        command,
        exit,
        out,
        verdict,
        staged,
        runs,
    }
}

/// How many commits the base has that the worktree lacks: the gate does not rebase, so the human
/// is told. `None` when git cannot say.
pub fn behind(ctx: &Ctx, w: &Worktree, fetch: bool) -> Option<u64> {
    if w.base.is_empty() {
        return None;
    }
    if fetch && w.base.starts_with("origin/") {
        let _ = run_shell(
            &ctx.tree,
            "GIT_TERMINAL_PROMPT=0 git fetch --quiet origin",
            QUICK_SECS,
        );
    }
    ctx.git_in(
        &ctx.tree,
        &["rev-list", "--count", &format!("HEAD..{}", w.base)],
    )?
    .trim()
    .parse()
    .ok()
}

// ------------------------------------------------------------------ report

/// The worktree in the status and in the final report: where the work is, what the gate said, how
/// far the branch is behind its base, and what the human does with it.
pub fn summary(ctx: &Ctx, st: &State, led: &[Value]) -> Option<Value> {
    let w = st.worktree.as_ref()?;
    let mut v = json!({"path": w.path, "branch": w.branch, "base": w.base});
    let mut message = if w.here {
        format!("The work is in this worktree (branch {}).", w.branch)
    } else {
        format!(
            "The work is in the git worktree {} (branch {}), not in this checkout.",
            w.path, w.branch
        )
    };
    let row = led
        .iter()
        .rev()
        .find(|r| r["gate"] == "wt-gate" || (r["gate"] == "verify" && r["id"] == "GATE"));
    if let Some(r) = row {
        let (gate, said) = match (r["gate"].as_str(), r["result"].as_str()) {
            (Some("wt-gate"), Some("pass")) => (
                "passed".to_string(),
                " Its pre-merge gate passed.".to_string(),
            ),
            (Some("wt-gate"), _) => {
                let why = r["detail"].as_str().unwrap_or("");
                (
                    format!("none: {why}"),
                    format!(" No pre-merge gate ran ({why}): the plan's checks are the proof."),
                )
            }
            _ => (
                "failed".to_string(),
                " Its pre-merge gate failed.".to_string(),
            ),
        };
        v["gate"] = json!(gate);
        message += &said;
        let staged = r["staged"].as_array().map_or(0, Vec::len);
        if staged > 0 {
            message += &format!(
                " The gate rewrote {}, and lmc staged {} (`git add`) and ran the gate again; nothing is committed.",
                files(staged),
                if staged == 1 { "it" } else { "them" }
            );
        }
    }
    if let Some(n) = behind(ctx, w, false).filter(|n| *n > 0) {
        v["behind"] = json!(n);
        message += &format!(
            " {} is {n} commit{} ahead of the branch: the gate does not rebase.",
            w.base,
            if n == 1 { "" } else { "s" }
        );
    }
    if st.phase == "done" && !w.here {
        let first = match st.delivery {
            Some(_) => "",
            None => "commit there, and ",
        };
        message += &format!(
            " The worktree is left in place: {first}run `wt remove {}` after the pull request merges.",
            w.branch
        );
    }
    v["message"] = json!(message);
    Some(v)
}

// ------------------------------------------------------------------ hooks

/// Why a Bash command may not run while a feature is built in a worktree, if it may not. Merging,
/// removing the feature's worktree and committing through `wt` are the human's, and no agent gets
/// past an approval or a hook with a flag.
pub fn bash_refusal(cmd: &str, st: &State) -> Option<String> {
    let w = st.worktree.as_ref().filter(|_| st.phase != "done")?;
    let bin = wt();
    for seg in SEGMENT.split(cmd) {
        let words: Vec<&str> = seg
            .split_whitespace()
            .map(|x| x.trim_matches(|c| "()\"'".contains(c)))
            .filter(|x| !x.is_empty())
            .collect();
        let is_wt = |x: &str| x == "wt" || x.ends_with("/wt") || x == bin;
        let Some(at) = words.iter().position(|x| is_wt(x)) else {
            continue;
        };
        // `wt` is the command only when nothing but assignments and wrappers stands before it.
        if !words[..at]
            .iter()
            .all(|x| x.contains('=') || WRAPPERS.contains(x))
        {
            continue;
        }
        let rest = &words[at + 1..];
        // The subcommand and what follows it, without `-C <path>`.
        let mut plain = vec![];
        let mut skip = false;
        for x in rest {
            if skip {
                skip = false;
            } else if *x == "-C" {
                skip = true;
            } else if !x.starts_with('-') {
                plain.push(*x);
            }
        }
        let has = |x: &str| rest.contains(&x);
        let why = if has("--yes") || has("-y") || has("--no-hooks") {
            "lmc-sdlc passes no `--yes` and no `--no-hooks` to `wt`: the human approves a hook in their own terminal \
             (`wt config approvals add`), and a hook that fails is fixed, not skipped"
                .to_string()
        } else {
            match plain.as_slice() {
                ["merge", ..] => {
                    "`wt merge` is the human's to run, when the feature is done and committed"
                        .to_string()
                }
                ["step", "commit" | "squash", ..] => {
                    "lmc-sdlc commits nothing: the human reviews the change and commits it"
                        .to_string()
                }
                ["remove", names @ ..]
                    if names.is_empty()
                        || names.contains(&w.branch.as_str())
                        || has("--force")
                        || has("-D") =>
                {
                    format!(
                        "the feature is built in this worktree; the human runs `wt remove {}` after the pull request \
                         merges",
                        w.branch
                    )
                }
                _ => continue,
            }
        };
        return Some(format!(
            "{why}. Refused while {} is active in the worktree {}: `{}`.",
            st.title,
            w.path,
            seg.trim().chars().take(200).collect::<String>()
        ));
    }
    None
}

/// Why Edit or Write may not change a file of Worktrunk's configuration, if it may not: the
/// user-level `~/.config/worktrunk/` decides which repositories are trusted and what the gate
/// runs, and the repository's `.config/wt.toml` defines its hooks. Neither is changed to make a
/// gate pass. `planned` says that a task of the approved plan lists the file.
pub fn config_refusal(st: &State, path: &Path, rel: Option<&str>, planned: bool) -> Option<String> {
    st.worktree.as_ref().filter(|_| st.phase != "done")?;
    let text = path.to_string_lossy().replace('\\', "/");
    if text.contains("/.config/worktrunk/") {
        return Some(
            "Worktrunk's user configuration decides which repositories are trusted and what the gate runs; it is the \
             human's to change, never a way to make a gate pass"
                .into(),
        );
    }
    if rel == Some(".config/wt.toml") && !planned {
        return Some(
            "`.config/wt.toml` defines this repository's hooks and gate, and no task of the plan lists it; a gate is \
             made to pass by fixing the code. If the feature is about the hooks, the human replans \
             (`.checkpoint/lmc replan`)"
                .into(),
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active(branch: &str) -> State {
        State {
            title: "Add greeting".into(),
            phase: "building".into(),
            worktree: Some(Worktree {
                path: "/w/repo.feat-x".into(),
                dir: "/w/repo.feat-x".into(),
                branch: branch.into(),
                ..Worktree::default()
            }),
            ..State::default()
        }
    }

    #[test]
    fn words_are_quoted_only_when_the_shell_reads_them() {
        assert_eq!(q("feat/add-greeting"), "feat/add-greeting");
        assert_eq!(q("/a/repo.feat-x"), "/a/repo.feat-x");
        assert_eq!(q("a b"), "'a b'");
        assert_eq!(q("it's"), "'it'\\''s'");
        assert_eq!(q(""), "''");
    }

    #[test]
    fn a_missing_gate_is_told_from_a_failing_one() {
        assert_eq!(
            no_gate("▲ No pre-merge hooks configured\n").as_deref(),
            Some("No pre-merge hooks configured")
        );
        assert!(no_gate("x\n✗ wt-auto gate: untrusted: it has no remote\n")
            .is_some_and(|w| w.starts_with("wt-auto gate: untrusted")));
        assert!(no_gate("wt-auto gate: no checks found; add a gate recipe").is_some());
        assert_eq!(no_gate("test result: FAILED. 1 failed"), None);
    }

    #[test]
    fn wt_commands_that_are_the_humans_are_refused() {
        let st = active("feat/x");
        for cmd in [
            "wt merge",
            "cd /w/repo.feat-x && wt merge main",
            "wt -C /w/repo.feat-x step commit",
            "wt step squash",
            "wt remove",
            "wt remove feat/x",
            "wt remove other --force",
            "wt remove -D other",
            "wt switch --create y --yes",
            "wt -C /w/repo.feat-x hook pre-merge --no-hooks",
            "FOO=1 wt merge",
            "(wt merge)",
            "/home/u/.cargo/bin/wt merge",
        ] {
            assert!(bash_refusal(cmd, &st).is_some(), "{cmd}");
        }
        for cmd in [
            "wt list",
            "wt -C /w/repo.feat-x hook pre-merge",
            "wt -C /w/repo.feat-x hook pre-merge --dry-run",
            "wt remove other",
            "wt switch other --no-cd",
            "echo wt merge",
            "git merge main",
            "cargo test",
        ] {
            assert_eq!(bash_refusal(cmd, &st), None, "{cmd}");
        }
    }

    #[test]
    fn wt_commands_are_free_without_an_active_worktree_feature() {
        let mut st = active("feat/x");
        st.phase = "done".into();
        assert_eq!(bash_refusal("wt merge", &st), None);
        st.phase = "building".into();
        st.worktree = None;
        assert_eq!(bash_refusal("wt merge", &st), None);
    }

    #[test]
    fn worktrunk_configuration_is_not_edited_to_pass_a_gate() {
        let st = active("feat/x");
        let user = Path::new("/home/u/.config/worktrunk/auto.toml");
        assert!(config_refusal(&st, user, None, false).is_some());
        let repo = Path::new("/w/repo.feat-x/.config/wt.toml");
        assert!(config_refusal(&st, repo, Some(".config/wt.toml"), false).is_some());
        assert_eq!(
            config_refusal(&st, repo, Some(".config/wt.toml"), true),
            None
        );
        let code = Path::new("/w/repo.feat-x/src/a.rs");
        assert_eq!(config_refusal(&st, code, Some("src/a.rs"), false), None);
    }
}
