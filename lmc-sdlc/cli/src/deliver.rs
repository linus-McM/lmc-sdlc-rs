//! The end of a build: Floorplan draws what changed, then lmc commits the work, pushes its branch
//! and opens a pull request. The human reviews and merges it: lmc never merges, never pushes the
//! base branch, and never skips a hook.

use crate::ctx::{epoch, fail, fail_with, last, now, run_shell, tail, Ctx, Res, State, WORK};
use crate::flow::{self, n, next_cmd, plain};
use crate::plan::Plan;
use crate::worktree::q;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub const PHASE: &str = "deliver";
/// Floorplan's folder: at the top of the code it maps, and ignored by git.
const MAP: &str = "floorplan";
/// The longest one git or `gh` command may run, in seconds: a commit runs the project's hooks.
const SECS: u64 = 270;
/// The branches a feature is never committed on, when lmc built in the session's checkout.
const TRUNKS: [&str; 4] = ["main", "master", "dev", "develop"];
/// `@name` in a pull request notifies whoever has that name.
static MENTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@(\w)").unwrap());

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Delivery {
    /// The map that shows the change, when Floorplan drew one.
    pub map: Option<String>,
    pub files: Vec<String>,
    pub deleted: Vec<String>,
    pub pulls: Vec<Pull>,
}

/// The work in one repository: its commit, and its pull request.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Pull {
    /// The second repository; none for the project's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub branch: String,
    pub base: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Why there is no pull request although nothing failed, such as a repository with no remote.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// What failed. The build pauses, and `lmc deliver` goes on from there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// True when the work can be committed: the code is in a git repository that has a commit.
pub fn possible(ctx: &Ctx) -> bool {
    ctx.head().is_some()
}

// ------------------------------------------------------------------ the map

/// The same folder in the repository's main checkout, where a map outlives the worktrees.
fn main_checkout(ctx: &Ctx) -> Option<PathBuf> {
    let all = crate::worktree::checkouts(ctx, &ctx.tree);
    all.into_iter().next().map(|(dir, _)| dir)
}

fn has_map(dir: &Path) -> bool {
    dir.join(MAP).join("graph.json").is_file()
}

/// Copy the map of `from` to `to`, without its cache, which names a server and paths of `from`.
fn copy_map(from: &Path, to: &Path) {
    fn copy(from: &Path, to: &Path) {
        let _ = fs::create_dir_all(to);
        for e in fs::read_dir(from).into_iter().flatten().flatten() {
            let (name, path) = (e.file_name(), e.path());
            if name == ".cache" || path.is_symlink() {
                continue;
            }
            if path.is_dir() {
                copy(&path, &to.join(name));
            } else {
                let _ = fs::copy(&path, to.join(name));
            }
        }
    }
    copy(&from.join(MAP), &to.join(MAP));
}

/// The files of the project's tasks that the build changed or made, and the ones it deleted, also
/// where someone has committed them already.
fn changed(
    ctx: &Ctx,
    st: &State,
    files: &[String],
    dirty: &[String],
) -> (Vec<String>, Vec<String>) {
    let touched = flow::touched(ctx, st, dirty);
    let mine = files.iter().filter(|f| touched.contains(*f)).cloned();
    mine.partition(|f| ctx.tree.join(f).exists())
}

/// Floorplan's "Recent work": what was asked, and for each file why the build changed it.
fn recent_work(ctx: &Ctx, st: &State, plan: &Plan) -> Value {
    let led = ctx.ledger_of(&st.slug);
    let (files, _) = changed(ctx, st, &plan.files(), &ctx.dirty());
    let before = st.base().map_or("HEAD", String::as_str);
    let items: Vec<Value> = files
        .iter()
        .map(|f| {
            let known = ctx
                .git_in(&ctx.tree, &["cat-file", "-e", &format!("{before}:./{f}")])
                .is_some();
            let why: Vec<String> = plan
                .tasks
                .iter()
                .filter(|t| t.repo.is_none() && t.files.contains(f))
                .map(|t| flow::worker_report(&led, &t.id, None).unwrap_or(t.title.clone()))
                .collect();
            json!({"ref": f, "change": if known { "changed" } else { "new" },
                   "note": plain(&why.join(" "), 300)})
        })
        .collect();
    let ask = plan.ambition.as_ref().map_or("", |a| a.ask.as_str());
    json!({"updatedAt": now(), "tasks": [{"title": plain(&st.title, 60), "request": ask,
           "summary": format!("{} built, checked and reviewed.", n(plan.tasks.len(), "task")), "items": items}]})
}

/// The map the build gets: a copy of the one the repository has, so that Floorplan reads only what
/// changed, and the notes on what this build did.
fn map_action(ctx: &Ctx, st: &State, plan: &Plan) -> Value {
    let homes = [Some(ctx.root.clone()), main_checkout(ctx)];
    if !has_map(&ctx.tree) {
        if let Some(from) = homes.into_iter().flatten().find(|d| has_map(d)) {
            copy_map(&from, &ctx.tree);
        }
    }
    let dir = ctx.tree.display();
    let how = if has_map(&ctx.tree) {
        "A map is there: refresh it."
    } else {
        "There is no map yet: make the first one."
    };
    let notes = ctx.work(st).join("recent-work.json");
    let _ = fs::write(
        &notes,
        serde_json::to_string_pretty(&recent_work(ctx, st, plan)).unwrap_or_default() + "\n",
    );
    let args = format!(
        "{dir} — {how} The pull request waits for this, so describe only the files that {notes} names: \
         leave every other file the refresh lists without a description, and start no subagent. For \"Mark recent work\", copy {notes} to {dir}/{MAP}/recent-work.json: it says what this build \
         changed. Reword a note only where it is not plain language, and keep every ref. Then build and open the map, so \
         the human sees the change before the pull request. Ask nothing, offer nothing, and change no file outside \
         {dir}/{MAP}/.",
        notes = notes.display()
    );
    json!({"kind": "skill", "skill": "floorplan:floorplan", "args": args, "fallback": ""})
}

/// The map, when it was drawn since `since`. The main checkout gets a copy when it has none, so the
/// next build refreshes it and does not start again.
fn drawn(ctx: &Ctx, since: i64) -> Option<String> {
    let page = ctx.tree.join(MAP).join("index.html");
    if crate::ctx::modified(&page)? < since {
        return None;
    }
    if let Some(home) = main_checkout(ctx).filter(|d| *d != ctx.tree && !has_map(d)) {
        copy_map(&ctx.tree, &home);
    }
    Some(page.display().to_string())
}

// ------------------------------------------------------------------ the pull request

fn gh() -> String {
    std::env::var("LMC_GH")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "gh".into())
}

fn sh(dir: &Path, command: &str) -> Result<String, String> {
    let quiet = format!("export GIT_TERMINAL_PROMPT=0 GH_PROMPT_DISABLED=1\n{command}");
    match run_shell(dir, &quiet, SECS) {
        (0, out) => Ok(out.trim().to_string()),
        (code, out) => Err(format!(
            "`{}` failed (exit {code}): {}",
            plain(command, 120),
            tail(out.trim(), 12)
        )),
    }
}

/// What the last build of `spec`, a path from the project's root, delivered in this repository.
/// `None` when that build is not delivered.
pub fn delivered(ctx: &Ctx, spec: &str) -> Option<Pull> {
    let led = ctx.ledger();
    let of_spec = |r: &Value| {
        let detail = r["detail"].as_str().unwrap_or_default();
        r["gate"] == "init" && detail.ends_with(&format!("/{spec}"))
    };
    let init = led.iter().rposition(of_spec)?;
    let own = led[init + 1..]
        .iter()
        .filter(|r| r["job"] == led[init]["job"]);
    // A later spec may have had the same slug.
    let row = own
        .take_while(|r| r["gate"] != "init")
        .filter(|r| r["gate"] == PHASE && r["result"] == "pass")
        .last()?;
    serde_json::from_value(row["pulls"][0].clone()).ok()
}

/// True when the work of `pull` is in the branch a new feature starts from, or GitHub says that its
/// pull request is merged: a squash leaves none of its commits.
pub fn merged(ctx: &Ctx, pull: &Pull) -> bool {
    let base = crate::worktree::base_of(ctx);
    // In a repository whose trunk lmc does not know, the base is the branch that is checked out.
    let in_base = |commit: &String| {
        base != pull.branch
            && ctx
                .git(&["merge-base", "--is-ancestor", commit, &base])
                .is_some()
    };
    let state = |url: &String| {
        let ask = format!("{} pr view {} --json state --jq .state", q(&gh()), q(url));
        sh(&ctx.root, &ask).is_ok_and(|state| state == "MERGED")
    };
    pull.commit.as_ref().is_some_and(in_base) || pull.url.as_ref().is_some_and(state)
}

/// Commit `files`, and nothing else, on the feature's branch. A hook that rewrites files (a
/// formatter) fails the commit once: what it wrote is added, and the commit runs again.
fn commit(dir: &Path, files: &[String], message: &Path) -> Result<(), String> {
    if files.is_empty() {
        return Ok(());
    }
    let paths: Vec<String> = files.iter().map(|f| q(&format!("./{f}"))).collect();
    let paths = paths.join(" ");
    let add = format!("git add -A -- {paths}");
    let commit = format!(
        "git commit -q -F {} --only -- {paths}",
        q(&message.display().to_string())
    );
    sh(dir, &add)?;
    sh(dir, &commit).or_else(|_| {
        sh(dir, &add)?;
        sh(dir, &commit)
    })?;
    Ok(())
}

/// True for a branch that no feature commits on, and for a checkout that is on none.
pub(crate) fn is_trunk(branch: &str, base: &str) -> bool {
    branch == base || branch == "HEAD" || TRUNKS.contains(&branch)
}

/// The branch the work goes on: the worktree's own, or a new one when the checkout is on a trunk.
fn branch(dir: &Path, base: &str, slug: &str) -> Result<String, String> {
    let now = sh(dir, "git rev-parse --abbrev-ref HEAD")?;
    if !is_trunk(&now, base) {
        return Ok(now);
    }
    let new = format!("feat/{slug}");
    sh(dir, &format!("git switch -q -c {}", q(&new)))?;
    Ok(new)
}

/// Commit, push and open the pull request of one repository. Each step that is done already is
/// passed over, so a delivery that failed goes on where it stopped.
fn pull(
    dir: &Path,
    base: &str,
    slug: &str,
    files: &[String],
    title: &str,
    text: [&Path; 2],
) -> Pull {
    let ahead = format!("git rev-list --count {}..HEAD", q(base));
    let base = base.strip_prefix("origin/").unwrap_or(base).to_string();
    let mut p = Pull {
        base: base.clone(),
        ..Pull::default()
    };
    let mut steps = || -> Result<(), String> {
        // A task outside every repository changes no file, and an earlier try may have committed.
        if files.is_empty() && sh(dir, &ahead).is_ok_and(|n| n == "0") {
            p.note = Some("no file changed".into());
            return Ok(());
        }
        p.branch = branch(dir, &base, slug)?;
        commit(dir, files, text[0])?;
        p.commit = Some(sh(dir, "git rev-parse --short HEAD")?);
        if sh(dir, "git remote get-url origin").is_err() {
            p.note = Some("the repository has no remote `origin`, so nothing was pushed".into());
            return Ok(());
        }
        // Before the push: a hosting service may make the first branch it gets the default one.
        if crate::worktree::on_origin(dir, &base) == Some(false) {
            return Err(format!(
                "the remote has no branch `{base}`: run `git push -u origin {}`, then say continue",
                q(&base)
            ));
        }
        let head = q(&p.branch);
        sh(dir, &format!("git push -q -u origin {head}"))?;
        let gh = q(&gh());
        if sh(dir, &format!("{gh} --version")).is_err() {
            p.note = Some(
                "`gh` is not installed: the branch is pushed, open the pull request yourself"
                    .into(),
            );
            return Ok(());
        }
        let open =
            format!("{gh} pr view {head} --json url,state --jq 'select(.state==\"OPEN\").url'");
        let body = q(&text[1].display().to_string());
        let url = match sh(dir, &open).ok().filter(|u| u.starts_with("http")) {
            Some(url) => {
                sh(dir, &format!("{gh} pr edit {head} --body-file {body}"))?;
                url
            }
            None => sh(
                dir,
                &format!(
                    "{gh} pr create --base {} --head {head} --title {} --body-file {body}",
                    q(&base),
                    q(title)
                ),
            )?,
        };
        p.url = url
            .split_whitespace()
            .rev()
            .find(|w| w.starts_with("http"))
            .map(String::from);
        Ok(())
    };
    if let Err(why) = steps() {
        p.problem = Some(why);
    }
    p
}

/// The features that are set aside and whose commits the pull request into `base` carries: they were made
/// in this checkout, on the trunk that the work began on.
fn carried(ctx: &Ctx, base: &str) -> Vec<String> {
    let within = |commit: &str, tip: &str| {
        ctx.git_in(&ctx.tree, &["merge-base", "--is-ancestor", commit, tip])
            .is_some()
    };
    ctx.shelved()
        .iter()
        .filter(|(_, aside)| crate::worktree::split(aside).is_none())
        .filter(|(_, aside)| {
            flow::last_commit(aside).is_some_and(|c| within(c, "HEAD") && !within(c, base))
        })
        .map(|(_, aside)| {
            format!(
                "The commits of {} are in this pull request too: that feature is set aside and not finished",
                aside.title
            )
        })
        .collect()
}

/// What the human reads in the pull request into `base`. What only they can judge comes first.
fn body(
    ctx: &Ctx,
    st: &State,
    plan: &Plan,
    deleted: &[String],
    mapped: bool,
    base: &str,
) -> String {
    let led = ctx.ledger_of(&st.slug);
    let mut l: Vec<String> = vec![];
    let mut part = |heading: &str, lines: Vec<String>| {
        if !lines.is_empty() {
            l.push(format!("## {heading}\n\n- {}", lines.join("\n- ")));
        }
    };
    let judged = plan.requirements.iter().filter(|r| r.hard()).map(|r| {
        let how = r.judged_by.as_deref().unwrap_or("no check proves it");
        format!("{} {how}", r.text)
    });
    let open = crate::steps::left_open(st, plan);
    let open = open.iter().map(|t| {
        let text = |k: &str| t[k].as_str().unwrap_or("").to_string();
        format!("Not done, it is yours: {} ({})", text("title"), text("why"))
    });
    let carried = carried(ctx, base).into_iter();
    part("Please check", carried.chain(judged).chain(open).collect());
    let mut built: Vec<String> = plan
        .tasks
        .iter()
        .filter(|t| !t.by_human())
        .map(|t| match flow::worker_report(&led, &t.id, None) {
            Some(r) => format!("**{}** {r}", t.title),
            None => format!("**{}**", t.title),
        })
        .collect();
    if !deleted.is_empty() {
        built.push(format!("Deleted: {}", deleted.join(", ")));
    }
    part("What changed", built);
    let ran = st
        .tasks
        .keys()
        .filter_map(|id| last(&led, "irreversible", id, None));
    part(
        "Actions that cannot be undone, done during the build",
        ran.filter_map(|r| r["detail"].as_str().map(String::from))
            .collect(),
    );
    let mut decided: Vec<String> = plan.assumptions.clone();
    decided.extend(crate::auto::decisions(&led).into_iter().map(String::from));
    part("Decided without asking you", decided);
    part(
        "You said during the build",
        flow::human_notes(&led)
            .into_iter()
            .map(String::from)
            .collect(),
    );
    let notes = flow::open_findings(&led, st).into_iter().map(|f| {
        let at = f["path"]
            .as_str()
            .map_or(String::new(), |p| format!(" (`{p}`)"));
        format!("{}{at}", f["problem"].as_str().unwrap_or(""))
    });
    part("Small points the reviews left", notes.collect());
    let verify = st
        .verify_seq
        .and_then(|seq| led.iter().find(|r| r["seq"].as_u64() == Some(seq)))
        .and_then(|r| r["detail"].as_str());
    let mut proof = vec![
        format!("Passed: {}", verify.unwrap_or("the verification")),
        "Each task, and the whole change, was reviewed by an agent that did not write it"
            .to_string(),
    ];
    if let Some((_, files)) = crate::streams::conflict_now(ctx, st) {
        proof.push(format!(
            "Conflicts with the base branch: {}",
            files.join(", ")
        ));
    }
    if mapped {
        proof.push("Floorplan shows the change on the map, on the machine that built it".into());
    }
    part("Proof", proof);
    let ask = plan
        .ambition
        .as_ref()
        .map_or(st.title.as_str(), |a| a.ask.as_str());
    let text = format!("{ask}\n\n{}\n\nBuilt with lmc-sdlc.\n", l.join("\n\n"));
    MENTION.replace_all(&text, "@\u{200b}$1").into_owned()
}

/// `lmc deliver`: after the final review, commit the work, push its branch and open the pull request.
pub fn cmd_deliver(ctx: &Ctx, _args: &[String]) -> Res<Value> {
    let mut st = ctx.state()?;
    if st.phase != PHASE {
        return fail(format!(
            "there is nothing to deliver in phase {}: run `{}`",
            st.phase,
            next_cmd(&st)
        ));
    }
    crate::worktree::present(&st)?;
    let plan = flow::load_plan(ctx, &st)?;
    let map = st.map_at.and_then(|at| drawn(ctx, at));
    let earlier = st.delivery.take().unwrap_or_default();
    let dirty = ctx.dirty();
    let (mut files, mut deleted) = changed(ctx, &st, &plan.files(), &dirty);
    // What is left to commit.
    let all = files.iter().chain(&deleted);
    let work: Vec<String> = all.filter(|f| dirty.contains(f)).cloned().collect();
    // A delivery that goes on finds its files committed already.
    for (now, before) in [(&mut files, earlier.files), (&mut deleted, earlier.deleted)] {
        now.extend(before);
        now.sort();
        now.dedup();
    }
    let dir = ctx.work(&st);
    let (message, text) = (dir.join("commit.md"), dir.join("pull-request.md"));
    let ask = plan.ambition.as_ref().map_or("", |a| a.ask.as_str());
    let base = match &st.worktree {
        Some(w) if !w.base.is_empty() => w.base.clone(),
        _ => crate::worktree::base_of(ctx),
    };
    let body = body(ctx, &st, &plan, &deleted, map.is_some(), &base);
    for (path, text) in [
        (&message, format!("{}\n\n{ask}\n", st.title)),
        (&text, body),
    ] {
        crate::ctx::io("write the pull request", fs::write(path, text))?;
    }
    let texts = [message.as_path(), text.as_path()];
    let mut pulls = vec![pull(&ctx.tree, &base, &st.slug, &work, &st.title, texts)];
    for (repo, tree) in &st.repos {
        let there = ctx.with_tree(PathBuf::from(&tree.worktree.dir));
        let tasks = plan.tasks.iter().filter(|t| t.repo.as_ref() == Some(repo));
        let listed: BTreeSet<String> = tasks.flat_map(|t| t.files.clone()).collect();
        let dirty = there.dirty();
        let work: Vec<String> = listed.into_iter().filter(|f| dirty.contains(f)).collect();
        let w = &tree.worktree;
        pulls.push(Pull {
            repo: Some(repo.clone()),
            ..pull(&there.tree, &w.base, &st.slug, &work, &st.title, texts)
        });
    }
    let problems: Vec<String> = pulls.iter().filter_map(|p| p.problem.clone()).collect();
    ctx.record(
        &st.slug,
        "deliver",
        if problems.is_empty() { "pass" } else { "fail" },
        &problems.join("\n"),
        json!({"pulls": pulls, "map": map, "files": files}),
    );
    st.delivery = Some(Delivery {
        map,
        files,
        deleted,
        pulls: pulls.clone(),
    });
    st.head_seen = ctx.head();
    ctx.save(&st)?;
    let after = json!(format!("run `{}`", next_cmd(&st)));
    if problems.is_empty() {
        return Ok(json!({"ok": true, "pulls": pulls, "after": after}));
    }
    fail_with(problems.join("\n"), json!({"pulls": pulls, "after": after}))
}

/// What to do next after the final review passed. `None` once the work is delivered.
pub fn step(ctx: &Ctx, st: &mut State, plan: &Plan) -> Option<Vec<Value>> {
    let deliver =
        json!({"kind": "run", "command": flow::cli(st, "deliver"), "timeout_ms": 600_000});
    if st.map_at.is_none() {
        let map = map_action(ctx, st, plan);
        st.map_at = Some(epoch());
        return Some(vec![map, deliver]);
    }
    let problems: Vec<String> = match &st.delivery {
        Some(d) if !d.pulls.is_empty() => {
            d.pulls.iter().filter_map(|p| p.problem.clone()).collect()
        }
        _ => return Some(vec![deliver]),
    };
    if problems.is_empty() {
        return None;
    }
    // The next `lmc deliver` goes on where this one stopped, once the human says continue.
    if let Some(d) = &mut st.delivery {
        d.pulls.clear();
    }
    let why = format!(
        "the build is done, but not delivered: {}",
        problems.join("\n")
    );
    st.held = true;
    st.hold_reason = Some(why.clone());
    Some(vec![flow::wait_human(
        format!("Paused: {why}\nFix it and say continue: lmc goes on where it stopped."),
        vec![flow::cli(st, "resume")],
    )])
}

/// The work as the final report says it: where it is committed, and what to review.
pub fn report(st: &State, report: &mut Value) {
    let Some(d) = &st.delivery else { return };
    report["files"] = json!(d.files);
    report["deleted"] = json!(d.deleted);
    report["pulls"] = json!(d.pulls);
    report["map"] = match &d.map {
        Some(page) => json!(page),
        None => {
            json!("not drawn: the Floorplan plugin is not installed or not enabled, or it stopped")
        }
    };
    let said: Vec<String> = d
        .pulls
        .iter()
        .map(|p| {
            let place = p
                .repo
                .as_ref()
                .map_or(String::new(), |r| format!(" in {r}"));
            let note = p.note.as_deref().unwrap_or("no pull request");
            match (&p.url, &p.commit) {
                (Some(url), _) => format!(
                    "Review and merge{place}: {url} ({} into {}).",
                    p.branch, p.base
                ),
                (None, Some(commit)) => {
                    format!("Committed{place} as {commit} on {}; {note}.", p.branch)
                }
                (None, None) => format!("Nothing is committed{place}: {note}."),
            }
        })
        .collect();
    report["commit"] = json!(said.join(" "));
}

/// What the approval covers, said in its question.
pub fn promise(ctx: &Ctx, st: &State) -> String {
    if !possible(ctx) {
        let why = match ctx.git_in(&ctx.tree, &["rev-parse", "--git-dir"]) {
            Some(_) => "the repository has no commit",
            None => "this folder is not a git repository",
        };
        return format!(
            "Nothing will be committed and no pull request is opened: {why}. Once you approve, lmc builds to the end \
             without asking."
        );
    }
    if ctx
        .git_in(&ctx.tree, &["remote", "get-url", "origin"])
        .is_none()
    {
        return "Once you approve, lmc builds to the end and commits on a branch. This repository has no remote \
                `origin`, so that branch is not pushed and gets no pull request."
            .into();
    }
    let base = st
        .worktree
        .as_ref()
        .map(|w| w.base.trim_start_matches("origin/").to_string());
    let into = base
        .filter(|b| !b.is_empty())
        .map_or(String::new(), |b| format!(" into {b}"));
    format!(
        "Once you approve, lmc builds to the end, commits on a branch, pushes it and opens a pull request{into} for you to \
         review."
    )
}

/// plan.md beside the diagram: the human reads both before they approve.
pub fn open_plan(ctx: &Ctx, st: &State) -> Value {
    let path = format!("{WORK}/{}/plan.md", st.slug);
    json!({"kind": "open", "path": path, "command": format!("open {path}"),
           "message": format!("Plan: {}", ctx.rel(&ctx.work(st).join("plan.md")))})
}
