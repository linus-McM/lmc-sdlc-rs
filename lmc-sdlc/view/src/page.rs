//! The page: the worktrees and their agents, then every feature with its plan.

use crate::model::{Feature, Snapshot, Task, Worktree};
use tokio::sync::watch::Sender;
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        Body, page, query_params,
        response::{IntoResponse, Response},
        route,
    },
    runtime::connected,
    view::{View, component, emit, live, view},
};

/// `at` is the id of the one worktree to show.
#[query_params(error = bad_request)]
struct Scope {
    at: Option<String>,
}

#[page("/{key}/")]
pub async fn home(cx: &Cx) -> Result<impl View> {
    let at = query_params::<Scope>(cx)?.at.clone();
    Ok(view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8">
                <meta name="viewport" content="width=device-width, initial-scale=1">
                <meta name="referrer" content="no-referrer">
                <title>"lmc view"</title>
                <link rel="icon" href="data:,">
                <link rel="stylesheet" href="style.css">
                topcoat::runtime::script()
                <script src="clock.js" defer=""></script>
            </head>
            <body>
                <p id="lost" role="status">
                    "The live view has stopped, so this page is as it was. Run /lmc-sdlc:view to start it again."
                </p>
                (live! {
                    let mut state = context::<Sender<Snapshot>>(cx).subscribe();
                    loop {
                        let all = state.borrow_and_update().clone();
                        let now = match &at {
                            Some(id) => all.at(id),
                            None => all,
                        };
                        let token = emit! { everything(now: &now, scoped: at.is_some()) }?;
                        if !connected(cx) || state.changed().await.is_err() {
                            break Ok(token);
                        }
                    }
                })
            </body>
        </html>
    })
}

/// An age, which the browser counts up.
#[component]
async fn age(cx: &Cx, since: i64) -> Result<impl View> {
    Ok(view! { <time data-since=(since.to_string())></time> })
}

#[component]
async fn everything(cx: &Cx, now: &Snapshot, scoped: bool) -> Result<impl View> {
    let (busy, idle): (Vec<&Worktree>, Vec<&Worktree>) = now
        .worktrees
        .iter()
        .partition(|w| !w.agents.is_empty() || now.features.iter().any(|f| f.in_work_at(w)));
    Ok(view! {
        <header>
            <h1>(now.repo.as_deref().unwrap_or("lmc"))</h1>
            if scoped {
                <a href="?">"Show every worktree"</a>
            }
        </header>
        <main>
            if let Some(problem) = &now.problem {
                <p class="problem">"lmc could not read the state: " (problem)</p>
            }
            <section>
                <h2>"Worktrees"</h2>
                if !busy.is_empty() {
                    <ul class="worktrees">
                        for w in busy {
                            worktree(w: w, features: &now.features)
                        }
                    </ul>
                }
                if !idle.is_empty() {
                    <details id="idle">
                        <summary>(idle.len()) " with no work now"</summary>
                        <ul class="worktrees">
                            for w in idle {
                                worktree(w: w, features: &now.features)
                            }
                        </ul>
                    </details>
                }
            </section>
            <section>
                <h2>"Features"</h2>
                if now.features.is_empty() {
                    <p class="quiet">"None yet. /lmc-sdlc:plan starts one."</p>
                }
                for f in &now.features {
                    feature(f: f, worktrees: &now.worktrees)
                }
            </section>
        </main>
    })
}

#[component]
async fn worktree(cx: &Cx, w: &Worktree, features: &[Feature]) -> Result<impl View> {
    Ok(view! {
        <li>
            <b>(w.branch.as_deref().unwrap_or("no branch"))</b>
            " "
            <code>(&w.path)</code>
            for f in features.iter().filter(|f| f.in_work_at(w)) {
                <div>(&f.title)</div>
            }
            for a in &w.agents {
                <div class="agent">
                    (&a.kind) ", started " age(since: a.started) " ago: "
                    <time data-seen=(a.seen.to_string())></time>
                </div>
            }
        </li>
    })
}

#[component]
async fn feature(cx: &Cx, f: &Feature, worktrees: &[Worktree]) -> Result<impl View> {
    let passed = f.tasks.iter().filter(|t| t.status == "passed").count();
    let tree = worktrees.iter().find(|w| Some(&w.path) == f.tree.as_ref());
    let place = tree.and_then(|w| w.branch.as_ref()).or(f.tree.as_ref());
    // What the human opened stays open by its id (`clock.js`).
    let key = format!("{}-{}", f.at.concat(), f.slug);
    Ok(view! {
        <article class=(if f.over { "over" } else { "active" })>
            <h3>(&f.title)</h3>
            <p class="facts">
                <span class="badge">(&f.state)</span>
                if let Some(place) = place {
                    <code>(place)</code>
                }
                if let Some(at) = f.ended {
                    <span>"ended " age(since: at) " ago"</span>
                } else if let Some(at) = f.started {
                    <span>"started " age(since: at) " ago"</span>
                }
                for url in f.pulls.iter().filter(|url| url.starts_with("https://")) {
                    <a href=(url)>(url)</a>
                }
            </p>
            if let Some(w) = &f.waits {
                <p class=(if w.owner == "human" { "waits you" } else { "waits" })>
                    (if w.owner == "human" { "Waits on you: " } else { "Waits on " })
                    (&w.on) ", for " age(since: w.since)
                </p>
            }
            if !f.tasks.is_empty() {
                <p class="progress">
                    <progress value=(passed.to_string()) max=(f.tasks.len().to_string())></progress>
                    " " (passed) " of " (f.tasks.len()) " tasks passed"
                </p>
                <ol class="tasks">
                    for t in &f.tasks {
                        task(t: t, f: f, key: &key)
                    }
                </ol>
            }
            if !f.requirements.is_empty() {
                <details id=(format!("{key}-requirements"))>
                    <summary>(f.requirements.len()) " requirements"</summary>
                    <dl>
                        for r in &f.requirements {
                            <dt>(&r.id)</dt>
                            <dd>(&r.text)</dd>
                        }
                    </dl>
                </details>
            }
            if !f.checks.is_empty() {
                <details id=(format!("{key}-checks"))>
                    <summary>"Final checks"</summary>
                    for c in &f.checks {
                        <pre>(c)</pre>
                    }
                </details>
            }
        </article>
    })
}

#[component]
async fn task(cx: &Cx, t: &Task, f: &Feature, key: &str) -> Result<impl View> {
    Ok(view! {
        <li class=(&t.status)>
            <details id=(format!("{key}-{}", t.id))>
                <summary>
                    <span class="id">(&t.id)</span>
                    <span>(&t.title)</span>
                    <span class="status">
                        (t.status.replace('_', " "))
                        if t.human { ", your step" }
                        if t.returns > 0 { ", returned " (t.returns) "×" }
                    </span>
                    <span class="age">
                        if let Some(took) = &t.took {
                            "took " (took)
                        } else if let Some(at) = t.since {
                            age(since: at)
                        }
                    </span>
                </summary>
                <dl>
                    for r in f.requirements.iter().filter(|r| t.req.contains(&r.id)) {
                        <dt>(&r.id)</dt>
                        <dd>(&r.text)</dd>
                    }
                    if !t.depends_on.is_empty() {
                        <dt>"After"</dt>
                        <dd>(t.depends_on.join(", "))</dd>
                    }
                    if !t.files.is_empty() {
                        <dt>"Files"</dt>
                        <dd><code>(t.files.join(", "))</code></dd>
                    }
                    <dt>"Check"</dt>
                    <dd><pre>(&t.check)</pre></dd>
                </dl>
            </details>
        </li>
    })
}

#[route(GET "/{key}/topcoat.js")]
pub async fn runtime(cx: &Cx) -> Result<File> {
    Ok(File("text/javascript", include_str!("topcoat.js")))
}

#[route(GET "/{key}/clock.js")]
pub async fn clock(cx: &Cx) -> Result<File> {
    Ok(File("text/javascript", include_str!("clock.js")))
}

#[route(GET "/{key}/style.css")]
pub async fn style(cx: &Cx) -> Result<File> {
    Ok(File("text/css", include_str!("style.css")))
}

pub struct File(&'static str, &'static str);

impl IntoResponse for File {
    fn into_response(self, _cx: &Cx) -> Result<Response> {
        Ok(Response::builder()
            .header("Content-Type", self.0)
            .body(Body::from(self.1))?)
    }
}
