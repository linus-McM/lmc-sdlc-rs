use serde_json::Value;

/// The state file as the page shows it: the title and phase, and each task with its status.
#[derive(Clone, PartialEq, Default)]
pub struct Snapshot {
    pub title: String,
    pub phase: String,
    pub tasks: Vec<(String, String, u64)>,
}

pub fn read() -> Snapshot {
    let text = std::fs::read_to_string(path()).unwrap_or_default();
    let v: Value = serde_json::from_str(&text).unwrap_or_default();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let tasks = v["tasks"].as_object().into_iter().flatten();
    Snapshot {
        title: text(&v["title"]),
        phase: text(&v["phase"]),
        tasks: tasks
            .map(|(id, t)| {
                (
                    id.clone(),
                    text(&t["status"]),
                    t["since"].as_u64().unwrap_or(0),
                )
            })
            .collect(),
    }
}

pub fn path() -> String {
    std::env::args().nth(1).expect("the state file")
}

/// Sends the snapshot whenever the file holds another one.
pub fn watch() -> tokio::sync::watch::Receiver<Snapshot> {
    let (send, receive) = tokio::sync::watch::channel(read());
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            let now = read();
            send.send_if_modified(|was| {
                let changed = *was != now;
                *was = now;
                changed
            });
        }
    });
    receive
}

/// Counts up the age of every element with `data-since`, in the browser.
pub const CLOCK: &str = "setInterval(()=>document.querySelectorAll('[data-since]').forEach(e=>{e.textContent=Math.max(0,Math.floor(Date.now()/1000)-e.dataset.since)+'s'}),1000)";
