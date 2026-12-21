//! What `lmc view --json` prints, and the task that follows it.

use serde::Deserialize;
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{process::Command, sync::watch};

/// Reading the state of a repository with nine worktrees takes about 20 ms.
const EVERY: Duration = Duration::from_secs(1);

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub repo: Option<String>,
    pub worktrees: Vec<Worktree>,
    pub features: Vec<Feature>,
    /// Why lmc could not read the state. The rest is then as it was before.
    #[serde(skip)]
    pub problem: Option<String>,
}

#[derive(Clone, Deserialize)]
pub struct Worktree {
    pub id: String,
    pub path: String,
    pub branch: Option<String>,
    pub agents: Vec<Agent>,
}

#[derive(Clone, Deserialize)]
pub struct Agent {
    pub kind: String,
    pub started: i64,
    pub seen: i64,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct Feature {
    pub slug: String,
    pub title: String,
    pub state: String,
    pub over: bool,
    /// The ids of the worktrees it has its state or its code in.
    pub at: Vec<String>,
    pub tree: Option<String>,
    pub started: Option<i64>,
    pub ended: Option<i64>,
    pub waits: Option<Wait>,
    pub tasks: Vec<Task>,
    pub requirements: Vec<Requirement>,
    pub checks: Vec<String>,
    pub pulls: Vec<String>,
}

#[derive(Clone, Deserialize)]
pub struct Wait {
    pub on: String,
    pub owner: String,
    pub since: i64,
}

#[derive(Clone, Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub status: String,
    pub human: bool,
    pub since: Option<i64>,
    pub took: Option<String>,
    pub returns: u32,
    pub depends_on: Vec<String>,
    pub req: Vec<String>,
    pub files: Vec<String>,
    pub check: String,
}

#[derive(Clone, Deserialize)]
pub struct Requirement {
    pub id: String,
    pub text: String,
}

impl Feature {
    /// It is not finished, and its state or its code is in `w`.
    pub fn in_work_at(&self, w: &Worktree) -> bool {
        !self.over && self.at.contains(&w.id)
    }
}

impl Snapshot {
    /// The part that the worktree `id` is about.
    pub fn at(mut self, id: &str) -> Snapshot {
        self.worktrees.retain(|w| w.id == id);
        self.features.retain(|f| f.at.iter().any(|at| at == id));
        self
    }
}

/// How the page runs `lmc`.
pub struct Source {
    pub lmc: PathBuf,
    pub root: PathBuf,
}

impl Source {
    async fn read(&self) -> Result<String, String> {
        let out = Command::new(&self.lmc)
            .args(["view", "--json"])
            .env("LMC_ROOT", &self.root)
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| format!("{}: {e}", self.lmc.display()))?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if out.status.success() {
            Ok(text)
        } else {
            Err(text + &String::from_utf8_lossy(&out.stderr))
        }
    }

    /// Sends a snapshot whenever `lmc` prints another one. While no page is open it reads nothing.
    pub async fn watch(self) -> watch::Sender<Snapshot> {
        let mut last = self.read().await;
        let send = watch::Sender::new(next(Snapshot::default(), &last));
        let pages = send.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(EVERY).await;
                if send.receiver_count() == 0 {
                    continue;
                }
                let now = self.read().await;
                if now != last {
                    send.send_modify(|was| *was = next(std::mem::take(was), &now));
                    last = now;
                }
            }
        });
        pages
    }
}

fn next(was: Snapshot, read: &Result<String, String>) -> Snapshot {
    let parsed = read
        .as_ref()
        .map_err(String::clone)
        .and_then(|text| serde_json::from_str(text).map_err(|e| e.to_string()));
    parsed.unwrap_or_else(|problem| Snapshot {
        problem: Some(problem),
        ..was
    })
}
