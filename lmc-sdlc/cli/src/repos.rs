//! A second repository a task works in (`Task::repo`). Its worker gets a git worktree there, and
//! the gates judge that worktree as they judge the feature's own.

use crate::ctx::{Ctx, Res, State};
use crate::experiment::Tree;
use crate::plan::{Plan, Task};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The second repositories the plan names.
fn named(plan: &Plan) -> BTreeSet<&str> {
    let removal = plan.keep.iter().flat_map(|k| &k.removal.tasks);
    plan.tasks
        .iter()
        .chain(removal)
        .filter_map(|t| t.repo.as_deref())
        .collect()
}

/// The folder a plan names, from the project's root.
fn dir_of(ctx: &Ctx, repo: &str) -> PathBuf {
    let dir = ctx.root.join(repo);
    dir.canonicalize().unwrap_or(dir)
}

/// The git folder that every worktree of the repository of `dir` shares. `None` outside git.
pub fn common(ctx: &Ctx, dir: &Path) -> Option<PathBuf> {
    let out = ctx.git_in(dir, &["rev-parse", "--git-common-dir"])?;
    dir.join(out.trim()).canonicalize().ok()
}

/// What is wrong with the second repositories of a plan.
pub fn errors(ctx: &Ctx, plan: &Plan) -> Vec<String> {
    let repos = named(plan);
    let mut e = vec![];
    if !repos.is_empty() && (plan.is_batch() || plan.is_experiment()) {
        e.push(
            "`repo` is for a feature: a batch and an experiment build in this repository".into(),
        );
        return e;
    }
    for repo in repos {
        let dir = dir_of(ctx, repo);
        let why = if !dir.is_dir() || common(ctx, &dir).is_none() {
            "is no git repository lmc can read"
        } else if common(ctx, &dir) == common(ctx, &ctx.root)
            || dir.starts_with(&ctx.root)
            || ctx.root.starts_with(&dir)
        {
            "is this project: leave `repo` out"
        } else if !crate::worktree::available() {
            "needs a git worktree, and lmc can make none here (Worktrunk is missing or LMC_WORKTREE=off): plan that \
             work as a feature of its own in that repository"
        } else {
            continue;
        };
        e.push(format!("repo `{repo}` {why}"));
    }
    e
}

/// Each second repository of the plan gets its worktree, once.
pub fn trees(ctx: &Ctx, st: &mut State, plan: &Plan) -> Res<()> {
    let repos = plan.tasks.iter().filter_map(|t| t.repo.as_deref());
    for repo in repos.collect::<BTreeSet<_>>() {
        if let Some(t) = st.repos.get_mut(repo) {
            crate::worktree::list(ctx, &mut t.worktree)?;
            continue;
        }
        let there = Ctx::at(dir_of(ctx, repo));
        let worktree = crate::worktree::second(ctx, &there, &st.slug)?;
        let head = there.with_tree(PathBuf::from(&worktree.dir)).head();
        ctx.record(
            &st.slug,
            "repo",
            "pass",
            repo,
            json!({"worktree": worktree.path, "branch": worktree.branch, "head": head}),
        );
        st.repos.insert(repo.into(), Tree { worktree, head });
        // The worktree is there: a failure after this does not make it a second time.
        ctx.save(st)?;
    }
    Ok(())
}

/// The folder of the feature's own code, also when the call is about a second repository.
pub fn home(ctx: &Ctx, st: &State) -> PathBuf {
    let second = st
        .repos
        .values()
        .any(|t| ctx.tree == Path::new(&t.worktree.dir));
    match crate::worktree::split(st).filter(|_| second) {
        Some(w) => PathBuf::from(&w.dir),
        None if second => ctx.root.clone(),
        None => ctx.tree.clone(),
    }
}

/// Every folder besides `ctx.tree` and the session's checkout whose files are watched while a
/// command runs: the feature's own code, each second repository's worktree, and its checkout.
pub fn watched(ctx: &Ctx, st: &State) -> Vec<PathBuf> {
    let mut dirs: BTreeSet<PathBuf> = BTreeSet::new();
    for (repo, t) in &st.repos {
        dirs.insert(PathBuf::from(&t.worktree.dir));
        dirs.insert(dir_of(ctx, repo));
        dirs.insert(home(ctx, st));
    }
    dirs.into_iter()
        .filter(|d| *d != ctx.tree && *d != ctx.root)
        .collect()
}

/// Where the code at `p` belongs: the second repository it is in (none for the feature's own code),
/// and its path there. `p` is absolute, or relative to the code the call is about. `None` for a
/// path in no worktree of the feature.
fn place<'a>(ctx: &Ctx, st: &'a State, p: &str) -> Option<(Option<&'a str>, String)> {
    let abs = ctx.tree.join(p);
    let under = |dir: &Path| {
        let rel = abs.strip_prefix(dir).ok()?;
        Some(rel.to_string_lossy().replace('\\', "/"))
    };
    let second = st
        .repos
        .iter()
        .find_map(|(repo, t)| Some((Some(repo.as_str()), under(Path::new(&t.worktree.dir))?)));
    second.or_else(|| Some((None, under(&home(ctx, st))?)))
}

/// True when `p` is one of the files of `t`.
pub fn owns(ctx: &Ctx, st: &State, t: &Task, p: &str) -> bool {
    place(ctx, st, p).is_some_and(|(repo, rel)| t.repo.as_deref() == repo && t.files.contains(&rel))
}

/// True when the plan lets a task write `p`: one of its files, or evidence of its check.
pub fn listed(ctx: &Ctx, st: &State, plan: &Plan, p: &str) -> bool {
    place(ctx, st, p).is_some_and(|(repo, rel)| {
        plan.tasks
            .iter()
            .filter(|t| t.repo.as_deref() == repo)
            .any(|t| t.files.iter().chain(&t.evidence).any(|f| *f == rel))
    })
}

/// Why an edit of `abs`, a file outside the project, is refused: it is in the checkout of a second
/// repository, whose work is done in its worktree and only after approval.
pub fn refusal(ctx: &Ctx, st: &State, plan: &Plan, abs: &Path) -> Option<String> {
    if st.phase == "done" {
        return None;
    }
    named(plan).into_iter().find_map(|repo| {
        let rel = abs.strip_prefix(dir_of(ctx, repo)).ok()?;
        Some(match st.repos.get(repo) {
            Some(t) => format!(
                "the work in {repo} is done in its git worktree, and that repository's checkout stays as it is: edit {}",
                Path::new(&t.worktree.dir).join(rel).display()
            ),
            None => format!(
                "no code edits in {repo} before its worktree is made, after the plan is approved (phase {})",
                st.phase
            ),
        })
    })
}

/// The second repositories in the final report: where the work is, and which files changed.
pub fn report(ctx: &Ctx, st: &State, report: &mut Value) {
    if st.repos.is_empty() {
        return;
    }
    let all: Vec<Value> = st
        .repos
        .iter()
        .map(|(repo, t)| {
            let w = &t.worktree;
            let there = ctx.with_tree(PathBuf::from(&w.dir));
            let seen = State {
                worktree: Some(w.clone()),
                first_head: t.head.clone(),
                ..State::default()
            };
            let files = crate::flow::touched(&there, &seen, &there.dirty());
            json!({"repo": repo, "worktree": w.path, "branch": w.branch, "files": files,
                   "message": format!(
                       "The work in {repo} is in the git worktree {} (branch {}). lmc commits nothing there.",
                       w.path, w.branch
                   )})
        })
        .collect();
    report["repos"] = json!(all);
}
