//! Writes in another git repository while a feature or a spec session is open. The human allows them
//! in Claude Code's own permission prompt, once for each repository. Reading never asks.
//!
//! The PreToolUse hook records what the human is asked about a call, and the PostToolUse hook of the
//! same call records their yes: a call that they refused never gets there. The text of a shell
//! command does not always show where it writes, so only a plain write is found.

use crate::ctx::{Ctx, Res, State};
use crate::hooks::{absolute, edited, FD_DUP};
use crate::repos::common;
use crate::worktree::WRAPPERS;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// A word of a shell command with its quotes, a redirect, or the end of a command.
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    let word = r#"(?:"(?:\\.|[^"\\])*"|'[^']*'|\\.|[^\s"'\\;&|<>()])+"#;
    Regex::new(&format!(r"(?s)(?:\d+|&)?>+\|?|{word}|<+|[;&|()\n]")).unwrap()
});
/// The git commands that change the files or the branch of the repository they run in.
const GIT_WRITES: [&str; 16] = [
    "add",
    "am",
    "apply",
    "checkout",
    "cherry-pick",
    "clean",
    "commit",
    "merge",
    "mv",
    "pull",
    "rebase",
    "reset",
    "restore",
    "revert",
    "rm",
    "switch",
];

/// The other repositories of a feature or of the spec sessions, by their git folder.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Permits {
    /// The human let Claude write in these.
    pub allowed: BTreeSet<PathBuf>,
    /// What the human was asked about a call that has not run, by the id of the call.
    asked: BTreeMap<String, BTreeSet<PathBuf>>,
}

impl Permits {
    pub fn is_empty(&self) -> bool {
        self.allowed.is_empty() && self.asked.is_empty()
    }

    /// The call `id` ran: the human said yes to what they were asked about it. True when they were
    /// asked.
    fn grant(&mut self, id: &str) -> bool {
        let repos = self.asked.remove(id);
        let asked = repos.is_some();
        self.allowed.extend(repos.into_iter().flatten());
        asked
    }
}

/// The question for the human when the call writes in repositories they have not allowed yet. It
/// names each of them, because a yes covers them all. What it asks is recorded for `wrote`.
pub fn question(ctx: &Ctx, ev: &Value) -> Option<String> {
    let repos: BTreeMap<PathBuf, PathBuf> = unallowed(ctx, ev)
        .into_iter()
        .map(|(file, repo)| (repo, file))
        .collect();
    if repos.is_empty() {
        return None;
    }
    let place = |(repo, file): (&PathBuf, &PathBuf)| {
        let top = match repo.file_name() {
            Some(name) if name == ".git" => repo.parent().unwrap_or(repo),
            _ => repo,
        };
        format!(
            "{} is in another git repository, {}.",
            file.display(),
            top.display()
        )
    };
    let places: Vec<String> = repos.iter().map(place).collect();
    let until = match feature(ctx) {
        Some(_) => "this feature ends.".to_string(),
        None => {
            let open = crate::spec::elsewhere(ctx).0;
            format!(
                "no spec session is open. Open now: `{}`. `/lmc-sdlc:create-spec close <slug>` closes one that you \
                 gave up.",
                open.join("`, `")
            )
        }
    };
    if let Some(id) = ev["tool_use_id"].as_str() {
        let asked = repos.into_keys().collect();
        // A permission that is not recorded is asked for again.
        let _ = change(ctx, |permits| {
            permits.asked.insert(id.into(), asked);
            true
        });
    }
    Some(format!(
        "{} A yes lets Claude write there until {until}",
        places.join(" ")
    ))
}

/// PostToolUse: the call ran, so the human allowed the repositories they were asked about. What else
/// the call shows now, such as a repository that it made, nobody was asked about.
pub fn wrote(ctx: &Ctx, ev: &Value) {
    if let Some(id) = ev["tool_use_id"].as_str() {
        let _ = change(ctx, |permits| permits.grant(id));
    }
}

/// Changes the record of the feature, or else of the spec sessions. `f` says whether it changed it.
fn change(ctx: &Ctx, f: impl FnOnce(&mut Permits) -> bool) -> Res<()> {
    if feature(ctx).is_none() {
        return crate::spec::permit(ctx, f);
    }
    ctx.update(|st| f(&mut st.elsewhere))
}

fn feature(ctx: &Ctx) -> Option<State> {
    ctx.state().ok().filter(|st| st.phase != "done")
}

/// Each file the call writes in another repository that the human has not allowed, and that
/// repository's git folder. A repository of the approved plan counts as allowed, and so does what
/// the human allowed or confirmed in a spec session.
fn unallowed(ctx: &Ctx, ev: &Value) -> Vec<(PathBuf, PathBuf)> {
    let files = written(ctx, ev);
    if files.is_empty() {
        return Vec::new();
    }
    let (open, mut allowed) = crate::spec::elsewhere(ctx);
    match feature(ctx) {
        Some(st) => {
            let planned = st.repos.values();
            allowed.extend(planned.filter_map(|t| common(ctx, Path::new(&t.worktree.dir))));
            allowed.extend(st.elsewhere.allowed);
        }
        None if open.is_empty() => return Vec::new(),
        None => {}
    }
    let own = common(ctx, &ctx.root);
    // The git folder of a submodule is inside the project's own.
    let foreign = |repo: &PathBuf| !own.as_ref().is_some_and(|own| repo.starts_with(own));
    let place = |file: PathBuf| {
        let dir = file.ancestors().find(|dir| dir.is_dir())?;
        let repo = common(ctx, dir)?;
        Some((file, repo))
    };
    files
        .into_iter()
        .filter_map(place)
        .filter(|(_, repo)| foreign(repo) && !allowed.contains(repo))
        .collect()
}

/// The files a tool call writes, as far as its input shows them.
fn written(ctx: &Ctx, ev: &Value) -> Vec<PathBuf> {
    let input = &ev["tool_input"];
    let files = if ev["tool_name"] == "Bash" {
        let cwd = ev["cwd"].as_str().map_or(ctx.root.clone(), PathBuf::from);
        by_shell(input["command"].as_str().unwrap_or_default(), cwd)
    } else {
        edited(input).map(PathBuf::from).into_iter().collect()
    };
    files
        .iter()
        .map(|file| absolute(ctx, &file.to_string_lossy()))
        .collect()
}

/// The files a shell command plainly writes: the target of a redirect, and what `cp`, `mv`, `rm`,
/// `sed -i`, `git commit` and the like name. The text of a heredoc is no command.
fn by_shell(cmd: &str, cwd: PathBuf) -> Vec<PathBuf> {
    let plain = format!("{}\n", FD_DUP.replace_all(cmd, " $1"));
    let mut files = Vec::new();
    let mut dir = Some(cwd);
    // The folder before each open `(`: a `cd` inside changes nothing after the `)`.
    let mut outer: Vec<Option<PathBuf>> = Vec::new();
    // The last line of each heredoc that begins on the next line.
    let mut ends: Vec<String> = Vec::new();
    let mut words: Vec<&str> = Vec::new();
    let mut redirect = "";
    let mut at = 0;
    while let Some(found) = TOKEN.find_at(&plain, at) {
        let token = found.as_str();
        at = found.end();
        if token.contains(['<', '>']) && !token.contains(['"', '\'', '\\']) {
            redirect = token;
        } else if [";", "&", "|", "(", ")", "\n"].contains(&token) {
            run(&std::mem::take(&mut words), &mut dir, &mut files);
            redirect = "";
            match token {
                "(" => outer.push(dir.clone()),
                ")" => dir = outer.pop().unwrap_or(dir),
                "\n" => at = ends.drain(..).fold(at, |at, end| after(&plain, at, &end)),
                _ => {}
            }
        } else if redirect.contains('>') {
            files.extend(path(&dir, token));
            redirect = "";
        } else if redirect.is_empty() {
            words.push(token);
        } else {
            if redirect == "<<" {
                ends.push(unquoted(token.trim_start_matches('-')));
            }
            redirect = "";
        }
    }
    files
}

/// Where the text of a heredoc that begins at `at` is over: after its line `end`. A heredoc without
/// that line is not skipped, because what looks like one can be a shift of numbers.
fn after(text: &str, at: usize, end: &str) -> usize {
    let mut next = at;
    for line in text[at..].split_inclusive('\n') {
        next += line.len();
        // With `<<-` the line may begin with tabs.
        if line.trim_start_matches('\t').trim_end_matches('\n') == end {
            return next;
        }
    }
    at
}

/// A text of the shell without its quotes and escapes.
pub(crate) fn unquoted(text: &str) -> String {
    text.replace(['"', '\'', '\\'], "")
}

/// Adds what one simple command writes to `files`. `dir` is the folder it runs in: `cd` changes it,
/// and it is `None` once the text does not say which it is.
fn run(words: &[&str], dir: &mut Option<PathBuf>, files: &mut Vec<PathBuf>) {
    let before = |w: &&&str| w.contains('=') || WRAPPERS.contains(*w);
    let mut words = words.iter().skip_while(before);
    let Some(name) = words.next() else { return };
    let (flags, named): (Vec<&str>, Vec<&str>) = words.partition(|w| w.starts_with('-'));
    let named_files = || named.iter().filter_map(|w| path(dir, w));
    match *name {
        "cd" => *dir = named.first().and_then(|w| path(dir, w)),
        // The other files of a copy are only read.
        "cp" => files.extend(named.last().and_then(|w| path(dir, w))),
        "mv" | "rm" | "tee" | "touch" | "mkdir" => files.extend(named_files()),
        "sed"
            if flags
                .iter()
                .any(|f| f.starts_with("-i") || f.starts_with("--in-place")) =>
        {
            files.extend(named_files())
        }
        "git" => {
            // `-C <folder>` and `-c <key>=<value>` stand before the command.
            let mut named = named.iter().filter(|w| !w.contains('='));
            let at = if flags.contains(&"-C") {
                named.next().and_then(|w| path(dir, w))
            } else {
                dir.clone()
            };
            if named.next().is_some_and(|w| GIT_WRITES.contains(w)) {
                files.extend(at);
            }
        }
        _ => {}
    }
}

/// The path a word names from `dir`. `None` when the shell makes it from something else.
fn path(dir: &Option<PathBuf>, word: &str) -> Option<PathBuf> {
    let word = unquoted(word);
    if word.contains(['$', '`']) {
        return None;
    }
    match word.strip_prefix('~') {
        Some("") => Some(crate::ctx::own_home("")),
        Some(rest) => Some(crate::ctx::own_home(rest.strip_prefix('/')?)),
        None if Path::new(&word).is_absolute() => Some(word.into()),
        None => Some(dir.as_ref()?.join(word)),
    }
}
