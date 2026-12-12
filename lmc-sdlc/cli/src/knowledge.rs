//! The knowledge layer: the Graphify code graph (`graphify-out/graph.json`) and an Open Knowledge
//! Format v0.2 bundle (`lmc/knowledge/`) generated from that graph and from lmc's own feature
//! artifacts. A block in git's post-commit hook re-indexes both after every commit, in the
//! background.
//!
//! Nothing here calls a model, commits, or writes under `.checkpoint/`: the layer is an index of
//! the project, not a gate. Every step degrades: without Graphify the bundle still holds the
//! features, and without git it is refreshed by hand (`lmc knowledge refresh`).

use crate::ctx::*;
use crate::flow::own_path;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// The bundle's folder under `lmc/`. No feature may take this name as its slug.
pub const BUNDLE: &str = "knowledge";
/// Graphify's output folder, in the project root. Its files are an index, not project code.
pub const GRAPH_DIR: &str = "graphify-out";
const GRAPH_JSON: &str = "graph.json";
const OKF_VERSION: &str = "0.2";
const BLOCK_START: &str = "# lmc-knowledge-start";
const BLOCK_END: &str = "# lmc-knowledge-end";
/// Graphify's own post-commit block (`graphify hook install`). lmc does not install it; when it
/// is there, lmc waits for its rebuild before it rebuilds the graph itself.
const GRAPHIFY_MARKER: &str = "# graphify-hook-start";
const INSTALL_HINT: &str =
    "install it with `uv tool install graphifyy`, or run `lmc knowledge bootstrap --install`";
/// The concept folders, in index order, with the heading of each.
const DIRS: [(&str, &str); 3] = [
    ("features", "Features"),
    ("modules", "Modules"),
    ("hubs", "Hubs"),
];
/// The recommended OKF keys, written first and in this order.
const HEAD_KEYS: [&str; 5] = ["type", "title", "description", "resource", "tags"];
/// Keys that say when and from what a concept was generated. They are not its content: a
/// concept is rewritten only when its content or the digest of a source changes.
const VOLATILE: [&str; 7] = [
    "status",
    "generated",
    "verified",
    "stale_after",
    "source_commit",
    "sources",
    "_raw",
];
/// A code community with fewer code nodes than this is too small for a Module concept.
const MIN_COMMUNITY_NODES: usize = 3;
/// How many of the most connected symbols get a Hub concept.
const GOD_NODES: usize = 10;
/// A concept nobody regenerated or verified for this long is reported as stale; a tombstone
/// this old is removed.
const STALE_AFTER_DAYS: i64 = 90;
/// Entries per section in the top index; the folder's own index lists every one.
const INDEX_ENTRIES: usize = 15;
const INDEX_DESCRIPTION: usize = 90;
/// Lines listed per section of a concept before the rest is counted, not named.
const LIST_MAX: usize = 60;
/// log.md keeps this many lines; older entries go.
const LOG_LINES: usize = 600;
/// How long `lmc init` lets Graphify build the first graph: the coordinator waits for init.
const GRAPHIFY_INIT_SECS: u64 = 90;
/// How long a rebuild may take in the background job and in `lmc knowledge refresh`.
const GRAPHIFY_SECS: u64 = 600;
/// How long the post-commit job waits for Graphify's own hook to stamp the new commit.
const GRAPH_WAIT_SECS: u64 = 60;
/// How long the post-commit job waits for a refresh that is already running.
const LOCK_WAIT_SECS: u64 = 900;
/// A lock older than this belongs to a job that died.
const LOCK_STALE_SECS: u64 = 1200;

fn re(p: &str) -> Regex {
    Regex::new(p).expect("a valid pattern")
}

static BAD: LazyLock<Regex> = LazyLock::new(|| re(r#"[:#\[\]{}",']|^\s|\s$|^[-?&*!|>%@`~]"#));
static NUMBERISH: LazyLock<Regex> =
    LazyLock::new(|| re(r"^[-+]?(\d[\d_]*\.?\d*([eE][-+]?\d+)?|\.\d+)$"));
static INT: LazyLock<Regex> = LazyLock::new(|| re(r"^[-+]?\d+$"));
static TYPE_LINE: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)^type:\s*(.+)$"));
static BLOCK_RE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?s)\n?# lmc-knowledge-start.*?# lmc-knowledge-end\n?"));
static BUILT_AT: LazyLock<Regex> =
    LazyLock::new(|| re(r#""built_at_commit"\s*:\s*"([0-9a-f]{7,40})""#));

/// The layer is on unless `LMC_KNOWLEDGE` says off.
pub fn enabled() -> bool {
    !std::env::var("LMC_KNOWLEDGE")
        .is_ok_and(|v| matches!(v.to_lowercase().as_str(), "off" | "0" | "false" | "no"))
}

fn skipped() -> Value {
    json!({"ok": true, "skipped": "the knowledge layer is off (LMC_KNOWLEDGE=off)"})
}

// ------------------------------------------------------------------ paths

pub fn bundle_rel() -> String {
    format!("{WORK}/{BUNDLE}")
}

fn bundle_dir(ctx: &Ctx) -> PathBuf {
    ctx.root.join(WORK).join(BUNDLE)
}

fn graph_path(ctx: &Ctx) -> PathBuf {
    ctx.root.join(GRAPH_DIR).join(GRAPH_JSON)
}

fn state_path(ctx: &Ctx) -> PathBuf {
    bundle_dir(ctx).join(".state.json")
}

fn read_state(ctx: &Ctx) -> Map<String, Value> {
    fs::read_to_string(state_path(ctx))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// Write `text` to `path` unless the file already holds it; `true` when it was written.
fn write_if_changed(path: &Path, text: &str) -> Res<bool> {
    if fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        io("create the bundle folder", fs::create_dir_all(dir))?;
    }
    io(&format!("write {}", path.display()), fs::write(path, text))?;
    Ok(true)
}

// ------------------------------------------------------------------ frontmatter
//
// The YAML subset OKF needs: scalars, flat lists, `{k: v}` maps and lists of maps.

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::Bool(b) => b.to_string(),
        Value::Number(n) if !n.is_f64() => n.to_string(),
        _ => {
            let text = text_of(v);
            let plain = !text.is_empty()
                && !BAD.is_match(&text)
                && !NUMBERISH.is_match(&text)
                // What YAML 1.1 readers take for a truth value or for nothing.
                && !["true", "false", "null", "yes", "no", "on", "off", "y", "n", "~"]
                    .contains(&text.to_lowercase().as_str());
            if plain {
                text
            } else {
                serde_json::to_string(&text).unwrap_or_default()
            }
        }
    }
}

fn flow(v: &Value) -> String {
    match v {
        Value::Object(m) => format!(
            "{{ {} }}",
            m.iter()
                .map(|(k, v)| format!("{k}: {}", scalar(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(flow).collect::<Vec<_>>().join(", ")
        ),
        other => scalar(other),
    }
}

pub fn dump_frontmatter(data: &Map<String, Value>) -> String {
    let mut lines = vec!["---".to_string()];
    for (key, value) in data {
        match value {
            Value::Array(items) if !items.is_empty() && items.iter().all(Value::is_object) => {
                lines.push(format!("{key}:"));
                lines.extend(items.iter().map(|v| format!("  - {}", flow(v))));
            }
            _ => lines.push(format!("{key}: {}", flow(value))),
        }
    }
    lines.push("---".to_string());
    lines.join("\n") + "\n"
}

struct Unparseable;

fn read_scalar(text: &str) -> Result<Value, Unparseable> {
    let text = text.trim();
    if text.starts_with('"') {
        return serde_json::from_str(text).map_err(|_| Unparseable);
    }
    if text.len() >= 2 && text.starts_with('\'') && text.ends_with('\'') {
        return Ok(Value::String(text[1..text.len() - 1].to_string()));
    }
    if text == "true" || text == "false" {
        return Ok(Value::Bool(text == "true"));
    }
    if INT.is_match(text) {
        if let Ok(n) = text.parse::<i64>() {
            return Ok(json!(n));
        }
    }
    Ok(Value::String(text.to_string()))
}

/// Split at the top-level commas: one inside quotes or nested brackets does not count.
fn split_flow(text: &str) -> Vec<String> {
    let (mut parts, mut depth, mut quote, mut start) = (vec![], 0i32, None, 0);
    let mut escaped = false;
    for (i, ch) in text.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' && q == '"' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '[' || ch == '{' {
            depth += 1;
        } else if ch == ']' || ch == '}' {
            depth -= 1;
        } else if ch == ',' && depth == 0 {
            parts.push(text[start..i].to_string());
            start = i + 1;
        }
    }
    parts.push(text[start..].to_string());
    parts
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

fn read_flow(text: &str) -> Result<Value, Unparseable> {
    let text = text.trim();
    if text.len() >= 2 && text.starts_with('{') && text.ends_with('}') {
        let mut out = Map::new();
        for item in split_flow(&text[1..text.len() - 1]) {
            let (key, value) = item.split_once(':').ok_or(Unparseable)?;
            out.insert(key.trim().to_string(), read_flow(value)?);
        }
        return Ok(Value::Object(out));
    }
    if text.len() >= 2 && text.starts_with('[') && text.ends_with(']') {
        return split_flow(&text[1..text.len() - 1])
            .iter()
            .map(|i| read_flow(i))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array);
    }
    if text.starts_with('[') || text.starts_with('{') {
        return Err(Unparseable);
    }
    read_scalar(text)
}

fn parse_lines(block: &str) -> Result<Map<String, Value>, Unparseable> {
    let mut out = Map::new();
    let mut key: Option<String> = None;
    for line in block.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if let (Some(rest), Some(k)) = (line.strip_prefix("  - "), key.as_ref()) {
            let item = read_flow(rest)?;
            match out.entry(k.clone()).or_insert_with(|| json!([])) {
                Value::Array(list) => list.push(item),
                _ => return Err(Unparseable),
            }
            continue;
        }
        let (name, value) = line.split_once(':').ok_or(Unparseable)?;
        if name.is_empty() || name != name.trim() {
            return Err(Unparseable);
        }
        key = Some(name.to_string());
        let value = if value.trim().is_empty() {
            json!([])
        } else {
            read_flow(value)?
        };
        out.insert(name.to_string(), value);
    }
    Ok(out)
}

/// The subset reader. A block it cannot read comes back as `_raw`, with `type` when one is there.
pub fn parse_frontmatter(block: &str) -> Map<String, Value> {
    parse_lines(block).unwrap_or_else(|Unparseable| {
        let mut out = Map::new();
        out.insert("_raw".into(), block.into());
        if let Some(t) = TYPE_LINE
            .captures(block)
            .and_then(|c| read_scalar(&c[1]).ok())
        {
            out.insert("type".into(), t);
        }
        out
    })
}

/// A document's frontmatter and its body. No frontmatter gives an empty map and the whole text.
pub fn split_document(text: &str) -> (Map<String, Value>, String) {
    let Some(rest) = text.strip_prefix("---\n") else {
        return (Map::new(), text.to_string());
    };
    let Some(end) = rest.find("\n---\n") else {
        return (Map::new(), text.to_string());
    };
    let body = &rest[end + 5..];
    (
        parse_frontmatter(&rest[..end + 1]),
        body.strip_prefix('\n').unwrap_or(body).to_string(),
    )
}

// ------------------------------------------------------------------ git and Graphify

fn head_full(ctx: &Ctx) -> Option<String> {
    ctx.git(&["rev-parse", "HEAD"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn short(commit: &str) -> &str {
    &commit[..commit.len().min(7)]
}

/// The commit the graph was built at, as Graphify stamps it into graph.json.
fn graph_commit(ctx: &Ctx) -> Option<String> {
    let text = fs::read_to_string(graph_path(ctx)).ok()?;
    BUILT_AT.captures(&text).map(|c| c[1].to_string())
}

/// The commit the code graph stands for. Graphify stamps a graph only when it writes one, and it
/// writes none after a commit that changed no symbol and no edge. So the commit at which lmc
/// last ran Graphify without an error (`graph_commit` in the bundle's state) counts too, as long
/// as the graph is still there.
fn graph_stands_at(ctx: &Ctx, head: Option<&str>, state: &Map<String, Value>) -> Option<String> {
    let stamp = graph_commit(ctx);
    let checked = state.get("graph_commit").and_then(Value::as_str);
    if head.is_some() && checked == head && graph_path(ctx).is_file() {
        return head.map(String::from);
    }
    stamp
}

/// Commits between `since` and HEAD; `None` when git cannot say (no repository, unknown commit).
fn behind(ctx: &Ctx, since: &str) -> Option<i64> {
    ctx.git(&["rev-list", "--count", &format!("{since}..HEAD")])
        .and_then(|s| s.trim().parse().ok())
}

fn home_dir() -> Option<PathBuf> {
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|c| c.is_file())
}

/// The Graphify launcher: `LMC_GRAPHIFY` when set, the one on PATH, or uv's tool folder. A git
/// client with a short PATH still finds an install made by `uv tool install`.
fn graphify_bin() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("LMC_GRAPHIFY") {
        if !p.is_empty() {
            return Some(PathBuf::from(p)).filter(|p| p.is_file());
        }
    }
    on_path("graphify").or_else(|| {
        home_dir()
            .map(|h| h.join(".local").join("bin").join("graphify"))
            .filter(|p| p.is_file())
    })
}

/// `text` as one single-quoted POSIX shell word.
fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Rebuild the code graph with `graphify update .`: code files only, no model. `Err` holds the
/// end of its output.
fn build_graph(ctx: &Ctx, bin: &Path, timeout_s: u64) -> Result<(), String> {
    let cmd = format!("{} update .", sh_quote(&bin.display().to_string()));
    let (code, out) = run_shell(&ctx.root, &cmd, timeout_s);
    if code == 0 && graph_path(ctx).is_file() {
        Ok(())
    } else {
        let end = tail(out.trim(), 3);
        Err(format!(
            "`graphify update .` exited {code}{}",
            if end.is_empty() {
                String::new()
            } else {
                format!(": {end}")
            }
        ))
    }
}

struct Graph {
    nodes: Vec<Value>,
    links: Vec<Value>,
}

fn load_graph(ctx: &Ctx) -> Graph {
    let v: Value = fs::read_to_string(graph_path(ctx))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let list = |k: &str| v[k].as_array().cloned().unwrap_or_default();
    let mut links = list("links");
    if links.is_empty() {
        links = list("edges");
    }
    Graph {
        nodes: list("nodes"),
        links,
    }
}

/// Only code nodes of the project make Module and Hub concepts.
fn is_code(node: &Value) -> bool {
    let code = match node.get("file_type") {
        Some(t) => t == "code",
        None => node["_origin"] == "ast",
    };
    code && node["source_file"]
        .as_str()
        .is_some_and(|f| !f.is_empty() && !own_path(f))
}

fn has_alnum(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_alphanumeric())
}

/// `file:L12`, or the file alone for a node that stands for the whole file.
fn location(node: &Value) -> String {
    let file = text_of(&node["source_file"]);
    match node["source_location"].as_str().filter(|l| !l.is_empty()) {
        Some(l) => format!("{file}:{l}"),
        None => file,
    }
}

fn line_of(node: &Value) -> u64 {
    node["source_location"]
        .as_str()
        .map(|l| {
            l.chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        })
        .and_then(|d| d.parse().ok())
        .unwrap_or(0)
}

/// The folder every file of `files` lies in, or `.` for the project root.
fn common_dir(files: &[String]) -> String {
    let mut common: Option<Vec<&str>> = None;
    for f in files {
        let mut parts: Vec<&str> = f.split('/').collect();
        parts.pop();
        common = Some(match common {
            None => parts,
            Some(c) => c
                .iter()
                .zip(&parts)
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| *a)
                .collect(),
        });
    }
    match common {
        Some(c) if !c.is_empty() => c.join("/"),
        _ => ".".into(),
    }
}

// ------------------------------------------------------------------ concepts

/// One generated concept: its path in the bundle, its content frontmatter, the files it
/// describes and its body.
struct Concept {
    path: String,
    front: Map<String, Value>,
    sources: Vec<String>,
    body: String,
    /// A status the data decides, with its `verified` events: a feature that passed its gates.
    /// `None` for a concept read off the graph: it is a draft, and one a human verified by
    /// hand keeps that mark until its content or a source changes.
    status: Option<(String, Vec<Value>)>,
}

impl Concept {
    fn new(
        path: String,
        title: &str,
        description: &str,
        resource: &str,
        tags: &[String],
        sources: Vec<String>,
        body: &str,
    ) -> Concept {
        let description = clip_words(
            &description.split_whitespace().collect::<Vec<_>>().join(" "),
            200,
        );
        // The folder says what kind of concept it is.
        let kind = match path.split('/').next() {
            Some("features") => "Feature",
            Some("modules") => "Module",
            _ => "Hub",
        };
        let mut front = Map::new();
        front.insert("type".into(), json!(kind));
        front.insert("title".into(), json!(title.trim()));
        front.insert("description".into(), json!(description));
        front.insert("resource".into(), json!(resource));
        front.insert("tags".into(), json!(tags));
        let body = body
            .trim_end_matches('\n')
            .lines()
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        Concept {
            path,
            front,
            sources,
            body,
            status: None,
        }
    }

    fn title(&self) -> String {
        text_of(&self.front["title"])
    }

    fn link(&self) -> String {
        link(&self.title(), &self.path)
    }
}

/// A link inside the bundle: OKF resolves a leading `/` against the bundle root.
fn link(title: &str, path: &str) -> String {
    format!("[{}](/{path})", title.replace(['[', ']'], ""))
}

fn section(heading: &str, mut lines: Vec<String>, empty: &str) -> String {
    if lines.is_empty() {
        return format!("# {heading}\n- {empty}\n\n");
    }
    if lines.len() > LIST_MAX {
        let more = lines.len() - LIST_MAX;
        lines.truncate(LIST_MAX);
        lines.push(format!("- … and {more} more"));
    }
    format!("# {heading}\n{}\n\n", lines.join("\n"))
}

/// What `lmc/<slug>/` and the ledger say about one feature.
struct Feature {
    slug: String,
    title: String,
    summary: String,
    phase: String,
    tier: Option<i64>,
    requirements: Vec<(String, String)>,
    /// Task id, title and files.
    tasks: Vec<(String, String, Vec<String>)>,
    signoffs: Vec<String>,
    done_at: Option<String>,
    /// What its kill taught: the last line of learning.md.
    learned: Option<String>,
    documents: Vec<String>,
    sources: Vec<String>,
}

impl Feature {
    fn path(&self) -> String {
        format!("features/{}.md", self.slug)
    }
}

/// Every feature that has a folder under `lmc/`, by slug.
fn features(ctx: &Ctx) -> Vec<Feature> {
    let work = ctx.root.join(WORK);
    let mut slugs: Vec<String> = fs::read_dir(&work)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("spec.md").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|s| s != BUNDLE)
        .collect();
    slugs.sort();
    let ledger = ctx.ledger();
    let active = ctx.state().ok();
    slugs
        .into_iter()
        .map(|slug| {
            let dir = work.join(&slug);
            let spec = fs::read_to_string(dir.join("spec.md")).unwrap_or_default();
            let plan = fs::read_to_string(dir.join("plan.json"))
                .ok()
                .and_then(|t| crate::plan::parse(&t).ok());
            let heading = spec
                .lines()
                .find_map(|l| l.strip_prefix("# ").map(|t| t.trim().to_string()))
                .filter(|t| !t.is_empty());
            let title = heading
                .or_else(|| {
                    plan.as_ref()
                        .map(|p| p.title.clone())
                        .filter(|t| !t.is_empty())
                })
                .unwrap_or_else(|| slug.clone());
            // The first paragraph that is not a heading says what the feature is.
            let summary = spec
                .split("\n\n")
                .map(str::trim)
                .find(|p| !p.is_empty() && !p.starts_with('#'))
                .unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            // The feature's own rows, from its latest init on: a spec can be planned twice.
            let mut rows: Vec<&Value> = ledger
                .iter()
                .filter(|r| r["job"] == slug.as_str())
                .collect();
            let start = rows.iter().rposition(|r| r["gate"] == "init").unwrap_or(0);
            let rows = rows.split_off(start);
            let done = rows
                .iter()
                .rev()
                .find(|r| r["gate"] == "done" && r["result"] == "pass");
            let killed = rows
                .iter()
                .any(|r| r["gate"] == "kill" && r["result"] == "pass");
            let phase = match (&done, &active) {
                _ if killed => "killed".to_string(),
                (Some(_), _) => "done".to_string(),
                (None, Some(st)) if st.slug == slug => st.phase.clone(),
                _ => "inactive".to_string(),
            };
            let signoffs = done
                .and_then(|r| r["signoffs"].as_array())
                .map(|a| a.iter().map(text_of).collect())
                .unwrap_or_default();
            let files = [
                "spec.md",
                "plan.md",
                "plan.json",
                "plan.drawio",
                "signoff.md",
            ];
            let documents: Vec<String> = files
                .iter()
                .filter(|f| dir.join(f).is_file())
                .map(|f| format!("{WORK}/{slug}/{f}"))
                .collect();
            let sources = ["spec.md", "plan.json"]
                .iter()
                .filter(|f| dir.join(f).is_file())
                .map(|f| format!("{WORK}/{slug}/{f}"))
                .collect();
            Feature {
                title,
                summary,
                phase,
                tier: plan.as_ref().map(crate::plan::Plan::tier),
                requirements: plan
                    .iter()
                    .flat_map(|p| p.requirements.iter())
                    .map(|r| (r.id.clone(), r.text.clone()))
                    .collect(),
                tasks: plan
                    .iter()
                    .flat_map(|p| p.tasks.iter())
                    .map(|t| {
                        // The files of a second repository are no module of this one.
                        let here = t.files.iter().filter(|_| t.repo.is_none());
                        (t.id.clone(), t.title.clone(), here.cloned().collect())
                    })
                    .collect(),
                signoffs,
                done_at: done.map(|r| text_of(&r["ts"])),
                learned: fs::read_to_string(dir.join(crate::keep::LEARNING))
                    .ok()
                    .and_then(|t| {
                        t.lines()
                            .rev()
                            .find_map(|l| l.strip_prefix("- ").map(String::from))
                    }),
                documents,
                sources,
                slug,
            }
        })
        .collect()
}

/// A code community that is big enough for a Module concept.
struct Community {
    title: String,
    path: String,
    files: Vec<String>,
    nodes: Vec<Value>,
}

fn communities(g: &Graph) -> Vec<Community> {
    let mut groups: BTreeMap<i64, Vec<&Value>> = BTreeMap::new();
    for node in g.nodes.iter().filter(|n| is_code(n)) {
        if let Some(cid) = node["community"].as_i64() {
            groups.entry(cid).or_default().push(node);
        }
    }
    let mut taken = BTreeSet::new();
    let mut out = vec![];
    for (cid, members) in groups {
        if members.len() < MIN_COMMUNITY_NODES {
            continue;
        }
        let title = members
            .iter()
            .find_map(|n| {
                n["community_name"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
            })
            .map_or(format!("Community {cid}"), |s| s.trim().to_string());
        let base = if has_alnum(&title) {
            slugify(&title, 48)
        } else {
            format!("community-{cid}")
        };
        let slug = if taken.contains(&base) {
            format!("{base}-{cid}")
        } else {
            base
        };
        taken.insert(slug.clone());
        let files: BTreeSet<String> = members.iter().map(|n| text_of(&n["source_file"])).collect();
        out.push(Community {
            title,
            path: format!("modules/{slug}.md"),
            files: files.into_iter().collect(),
            nodes: members.into_iter().cloned().collect(),
        });
    }
    out
}

/// How many edges go from one module to another, and of which relations.
#[derive(Default)]
struct Tally {
    count: usize,
    relations: BTreeSet<String>,
}

fn tally_lines(comms: &[Community], tally: &BTreeMap<usize, Tally>, what: &str) -> Vec<String> {
    let mut rows: Vec<(&usize, &Tally)> = tally.iter().collect();
    rows.sort_by(|a, b| b.1.count.cmp(&a.1.count).then(a.0.cmp(b.0)));
    rows.into_iter()
        .map(|(i, t)| {
            let rel = t.relations.iter().cloned().collect::<Vec<_>>().join(", ");
            format!(
                "- {}: {} {what}{}{}",
                link(&comms[*i].title, &comms[*i].path),
                t.count,
                if t.count == 1 { "" } else { "s" },
                if rel.is_empty() {
                    String::new()
                } else {
                    format!(" ({rel})")
                }
            )
        })
        .collect()
}

fn module_concepts(
    g: &Graph,
    comms: &[Community],
    module_of: &HashMap<String, usize>,
    feats: &[Feature],
) -> Vec<Concept> {
    type Cross = BTreeMap<usize, BTreeMap<usize, Tally>>;
    let (mut uses, mut used_by, mut inferred): (Cross, Cross, Cross) = Default::default();
    for edge in &g.links {
        let (Some(&a), Some(&b)) = (
            module_of.get(&text_of(&edge["source"])),
            module_of.get(&text_of(&edge["target"])),
        ) else {
            continue;
        };
        if a == b {
            continue;
        }
        let relation = text_of(&edge["relation"]);
        let add = |map: &mut Cross, from: usize, to: usize| {
            let t = map.entry(from).or_default().entry(to).or_default();
            t.count += 1;
            if !relation.is_empty() {
                t.relations.insert(relation.clone());
            }
        };
        if matches!(edge["confidence"].as_str(), Some("INFERRED" | "AMBIGUOUS")) {
            add(&mut inferred, a, b);
        } else {
            add(&mut uses, a, b);
            add(&mut used_by, b, a);
        }
    }
    let none = BTreeMap::new();
    comms
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let mut symbols: Vec<&Value> = c
                .nodes
                .iter()
                .filter(|n| n["source_location"].as_str().is_some_and(|l| !l.is_empty()))
                .filter(|n| !is_file_node(n))
                .collect();
            symbols.sort_by_key(|n| (text_of(&n["source_file"]), line_of(n)));
            let touching: Vec<String> = feats
                .iter()
                .filter_map(|f| {
                    let ids: Vec<&str> = f
                        .tasks
                        .iter()
                        .filter(|(_, _, files)| files.iter().any(|p| c.files.contains(p)))
                        .map(|(id, _, _)| id.as_str())
                        .collect();
                    (!ids.is_empty())
                        .then(|| format!("- {}: {}", link(&f.title, &f.path()), ids.join(", ")))
                })
                .collect();
            let body = section(
                "Files",
                c.files.iter().map(|f| format!("- `{f}`")).collect(),
                "none",
            ) + &section(
                "Symbols",
                symbols
                    .iter()
                    .map(|n| format!("- `{}`: `{}`", text_of(&n["label"]), location(n)))
                    .collect(),
                "none",
            ) + &section(
                "Depends on",
                tally_lines(comms, uses.get(&i).unwrap_or(&none), "edge"),
                "no other module",
            ) + &section(
                "Used by",
                tally_lines(comms, used_by.get(&i).unwrap_or(&none), "edge"),
                "no other module",
            ) + &section(
                "Inferred",
                tally_lines(comms, inferred.get(&i).unwrap_or(&none), "inferred edge"),
                "nothing: every edge to another module was parsed from the code",
            ) + &section("Features", touching, "no planned feature lists these files");
            let dir = common_dir(&c.files);
            let mut tags = vec!["module".to_string()];
            let exts: BTreeSet<String> = c
                .files
                .iter()
                .filter_map(|f| Path::new(f).extension())
                .map(|e| e.to_string_lossy().to_lowercase())
                .collect();
            tags.extend(exts.into_iter().take(4));
            Concept::new(
                c.path.clone(),
                &c.title,
                &format!(
                    "{} in {} under {dir}: a code community of the Graphify graph.",
                    count(symbols.len(), "symbol"),
                    count(c.files.len(), "file"),
                ),
                &dir,
                &tags,
                c.files.clone(),
                &body,
            )
        })
        .collect()
}

fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// A node that stands for a whole file: Graphify labels it with the file's name.
fn is_file_node(node: &Value) -> bool {
    let file = text_of(&node["source_file"]);
    file.rsplit('/').next() == node["label"].as_str()
}

/// The most connected code symbols by degree: change one and much of the project feels it.
fn hub_concepts(
    g: &Graph,
    comms: &[Community],
    module_of: &HashMap<String, usize>,
) -> Vec<Concept> {
    let code: HashMap<String, &Value> = g
        .nodes
        .iter()
        .filter(|n| is_code(n))
        .map(|n| (text_of(&n["id"]), n))
        .collect();
    let label = |id: &str| {
        code.get(id)
            .map(|n| text_of(&n["label"]))
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| id.to_string())
    };
    let (mut incoming, mut outgoing): (HashMap<String, Vec<String>>, HashMap<String, Vec<String>>) =
        Default::default();
    for edge in &g.links {
        let (s, t) = (text_of(&edge["source"]), text_of(&edge["target"]));
        outgoing.entry(s.clone()).or_default().push(t.clone());
        incoming.entry(t).or_default().push(s);
    }
    let degree =
        |id: &str| incoming.get(id).map_or(0, Vec::len) + outgoing.get(id).map_or(0, Vec::len);
    let mut ranked: Vec<(usize, &String)> = code
        .keys()
        .map(|id| (degree(id), id))
        .filter(|(d, id)| *d > 1 && !is_file_node(code[*id]))
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    let mut taken = BTreeSet::new();
    ranked
        .into_iter()
        .take(GOD_NODES)
        .map(|(d, id)| {
            let node = code[id];
            let name = label(id);
            let file = text_of(&node["source_file"]);
            let base = if has_alnum(id) {
                slugify(id, 64)
            } else {
                "hub".to_string()
            };
            let mut slug = base.clone();
            let mut n = 2;
            while !taken.insert(slug.clone()) {
                slug = format!("{base}-{n}");
                n += 1;
            }
            let names = |ids: Option<&Vec<String>>| {
                let set: BTreeSet<String> = ids.into_iter().flatten().map(|i| label(i)).collect();
                let mut list: Vec<String> = set.into_iter().take(8).map(|l| format!("`{l}`")).collect();
                if list.is_empty() {
                    list.push("nothing".into());
                }
                list.join(", ")
            };
            let (ins, outs) = (incoming.get(id), outgoing.get(id));
            let module = match module_of.get(id) {
                Some(i) => format!("- {}", link(&comms[*i].title, &comms[*i].path)),
                None => "- in no module: its community is too small for one".to_string(),
            };
            let body = section("Where", vec![format!("- `{}`", location(node))], "unknown")
                + &section("Module", vec![module], "none")
                + &section(
                    "Why it matters",
                    vec![
                        format!(
                            "- Degree {d}: {} incoming and {} outgoing.",
                            count(ins.map_or(0, Vec::len), "edge"),
                            count(outs.map_or(0, Vec::len), "edge"),
                        ),
                        format!("- Reached from: {}.", names(ins)),
                        format!("- Reaches: {}.", names(outs)),
                    ],
                    "nothing",
                );
            Concept::new(
                format!("hubs/{slug}.md"),
                &name,
                &format!("`{name}` in {file}: degree {d}, one of the most connected symbols of the code graph."),
                &location(node),
                &["hub".to_string()],
                vec![file],
                &body,
            )
        })
        .collect()
}

fn feature_concepts(
    feats: &[Feature],
    files: &BTreeMap<String, Vec<String>>,
    titles: &HashMap<String, String>,
) -> Vec<Concept> {
    feats
        .iter()
        .map(|f| {
            let mut status = match f.tier {
                Some(t) => format!("- Phase: {} (tier {t}).", f.phase),
                None => format!("- Phase: {}.", f.phase),
            };
            if !f.signoffs.is_empty() {
                status += &format!("\n- Signed off by {}.", f.signoffs.join(" and "));
            }
            if let Some(l) = &f.learned {
                status += &format!("\n- Learned: {l}");
            }
            let mut touched: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
            for (id, _, paths) in &f.tasks {
                for p in paths {
                    touched.entry(p).or_default().push(id);
                }
            }
            let file_lines = touched
                .iter()
                .map(|(p, ids)| {
                    let modules: Vec<String> = files
                        .get(*p)
                        .into_iter()
                        .flatten()
                        .map(|m| link(titles.get(m).map_or(m.as_str(), String::as_str), m))
                        .collect();
                    format!(
                        "- `{p}` ({}){}",
                        ids.join(", "),
                        if modules.is_empty() {
                            String::new()
                        } else {
                            format!(": {}", modules.join(", "))
                        }
                    )
                })
                .collect();
            let body = section(
                "Summary",
                if f.summary.is_empty() {
                    vec![]
                } else {
                    vec![clip_words(&f.summary, 600)]
                },
                "The spec has no summary paragraph.",
            ) + &section("Status", vec![status], "unknown")
                + &section(
                    "Requirements",
                    f.requirements
                        .iter()
                        .map(|(id, text)| {
                            format!(
                                "- {id}: {}",
                                text.split_whitespace().collect::<Vec<_>>().join(" ")
                            )
                        })
                        .collect(),
                    "no plan yet",
                )
                + &section(
                    "Tasks",
                    f.tasks
                        .iter()
                        .map(|(id, title, _)| format!("- {id}: {title}"))
                        .collect(),
                    "no plan yet",
                )
                + &section("Files", file_lines, "no plan yet")
                + &section(
                    "Documents",
                    f.documents.iter().map(|d| format!("- `{d}`")).collect(),
                    "none",
                );
            let description = if f.summary.is_empty() {
                &f.title
            } else {
                &f.summary
            };
            let mut c = Concept::new(
                f.path(),
                &f.title,
                description,
                &format!("{WORK}/{}/spec.md", f.slug),
                &["feature".to_string(), f.phase.clone()],
                f.sources.clone(),
                &body,
            );
            // A feature that passed its gates is not a draft: the human who signed it off
            // verified it, or the gates did when its tier needs no sign-off.
            c.status = Some(match &f.done_at {
                Some(at) => {
                    let by: Vec<String> = if f.signoffs.is_empty() {
                        vec!["process:lmc-checkpoint".into()]
                    } else {
                        f.signoffs
                            .iter()
                            .map(|s| format!("human:{}", slugify(s, 48)))
                            .collect()
                    };
                    (
                        "stable".to_string(),
                        by.into_iter().map(|b| json!({"by": b, "at": at})).collect(),
                    )
                }
                None => ("draft".to_string(), vec![]),
            });
            c
        })
        .collect()
}

// ------------------------------------------------------------------ refresh

/// What one refresh stamps on every concept it writes.
struct Run<'a> {
    ctx: &'a Ctx,
    commit: Option<String>,
    stamp: String,
    stale_after: String,
    digests: HashMap<String, String>,
    /// When each file last changed, from one `git log`; read at the first concept written.
    modified: Option<HashMap<String, String>>,
}

impl Run<'_> {
    fn by() -> String {
        format!("lmc/{}", env!("CARGO_PKG_VERSION"))
    }

    /// The first 16 hex digits of the file's SHA-256, or `absent`.
    fn digest(&mut self, rel: &str) -> String {
        if let Some(d) = self.digests.get(rel) {
            return d.clone();
        }
        let d = sha_file(&self.ctx.root.join(rel))
            .map_or("absent".to_string(), |h| h[..16].to_string());
        self.digests.insert(rel.to_string(), d.clone());
        d
    }

    /// The date of the last commit that changed the file, or the file's own time when git does
    /// not know it (a new file, a file of `lmc/`).
    fn last_modified(&mut self, rel: &str) -> String {
        let ctx = self.ctx;
        let known = self.modified.get_or_insert_with(|| {
            let mut out = HashMap::new();
            let prefix = ctx
                .git(&["rev-parse", "--show-prefix"])
                .map(|p| p.trim().to_string())
                .unwrap_or_default();
            let log = ctx
                .git(&[
                    "-c",
                    "core.quotepath=false",
                    "log",
                    "-n",
                    "2000",
                    "--format=%x00%cI",
                    "--name-only",
                ])
                .unwrap_or_default();
            for chunk in log.split('\0') {
                let mut lines = chunk.lines();
                let Some(date) = lines.next().filter(|d| !d.is_empty()) else {
                    continue;
                };
                for f in lines.filter_map(|l| l.strip_prefix(prefix.as_str())) {
                    if !f.is_empty() {
                        out.entry(f.to_string()).or_insert_with(|| date.to_string());
                    }
                }
            }
            out
        });
        if let Some(d) = known.get(rel) {
            return d.clone();
        }
        fs::metadata(ctx.root.join(rel))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or_else(|| self.stamp.clone(), |d| iso(d.as_secs() as i64))
    }

    fn sources(&mut self, files: &[String]) -> Vec<Value> {
        files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                json!({"id": format!("S{}", i + 1), "resource": f, "last_modified": self.last_modified(f),
                       "digest": self.digest(f)})
            })
            .collect()
    }

    /// True when the files, or the content of one, differ from what the concept recorded.
    fn sources_changed(&mut self, front: &Map<String, Value>, files: &[String]) -> bool {
        let recorded: BTreeMap<String, String> = front
            .get("sources")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|s| (text_of(&s["resource"]), text_of(&s["digest"])))
            .collect();
        let now: BTreeMap<String, String> =
            files.iter().map(|f| (f.clone(), self.digest(f))).collect();
        recorded != now
    }
}

/// The content of a concept, without the keys that only say when it was generated.
fn content_signature(front: &Map<String, Value>, body: &str) -> String {
    let content: Map<String, Value> = front
        .iter()
        .filter(|(k, _)| !VOLATILE.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    sha_str(&(dump_frontmatter(&content) + body))
}

fn render(c: &Concept, run: &mut Run) -> String {
    let mut front = Map::new();
    for k in HEAD_KEYS {
        if let Some(v) = c.front.get(k) {
            front.insert(k.to_string(), v.clone());
        }
    }
    let (status, verified) = c.status.clone().unwrap_or(("draft".into(), vec![]));
    front.insert("status".into(), json!(status));
    front.insert(
        "generated".into(),
        json!({"by": Run::by(), "at": run.stamp}),
    );
    if !verified.is_empty() {
        front.insert("verified".into(), json!(verified));
    }
    front.insert("stale_after".into(), json!(run.stale_after));
    if let Some(commit) = &run.commit {
        front.insert("source_commit".into(), json!(commit));
    }
    front.insert("sources".into(), json!(run.sources(&c.sources)));
    dump_frontmatter(&front) + "\n" + &c.body
}

/// Every concept file of the bundle: each `.md` under a concept folder but its index.
fn concept_files(home: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut stack: Vec<PathBuf> = DIRS.iter().map(|(d, _)| home.join(d)).collect();
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "md")
                && p.file_name().is_some_and(|n| n != "index.md")
            {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

fn rel_in(home: &Path, p: &Path) -> String {
    p.strip_prefix(home)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

/// A concept this run did not produce: its sources are gone, or the graph no longer makes it.
/// It becomes a `deprecated` tombstone, so a link to it still resolves, and the tombstone goes
/// once it is stale. A concept lmc did not generate is a human's and is left as it is.
fn reconcile(
    home: &Path,
    produced: &BTreeSet<String>,
    run: &Run,
    log: &mut Vec<String>,
) -> Res<(usize, usize)> {
    let (mut tombstoned, mut removed) = (0, 0);
    for path in concept_files(home) {
        let rel = rel_in(home, &path);
        if produced.contains(&rel) {
            continue;
        }
        let (front, body) = split_document(&fs::read_to_string(&path).unwrap_or_default());
        // `get`, not an index: a concept a human wrote may lack any key, and a Map panics on one.
        let ours = front
            .get("generated")
            .is_some_and(|g| text_of(&g["by"]).starts_with("lmc/"));
        if !ours {
            continue;
        }
        if front.get("status") == Some(&json!("deprecated")) {
            if front
                .get("stale_after")
                .is_some_and(|s| text_of(s).as_str() < run.stamp.as_str())
            {
                io("remove an old tombstone", fs::remove_file(&path))?;
                removed += 1;
            }
            continue;
        }
        let mut next = Map::new();
        for (k, v) in &front {
            if !["status", "generated", "verified", "stale_after"].contains(&k.as_str()) {
                next.insert(k.clone(), v.clone());
            }
            if k == "tags" || (k == "resource" && !front.contains_key("tags")) {
                next.insert("status".into(), json!("deprecated"));
                next.insert(
                    "generated".into(),
                    json!({"by": Run::by(), "at": run.stamp}),
                );
                next.insert("stale_after".into(), json!(run.stale_after));
            }
        }
        if !next.contains_key("status") {
            next.insert("status".into(), json!("deprecated"));
        }
        let at = run
            .commit
            .as_deref()
            .map_or(String::new(), |c| format!(" at commit {}", short(c)));
        let text = format!(
            "{}\n# Deprecated\n- Since {}{at}, neither the code graph nor a feature produces this concept. This file \
             is removed after {}.\n\n{body}",
            dump_frontmatter(&next),
            &run.stamp[..10],
            &run.stale_after[..10],
        );
        io("write a tombstone", fs::write(&path, text))?;
        log.push(format!(
            "**Deprecation**: {}.",
            link(&front.get("title").map_or(rel.clone(), text_of), &rel)
        ));
        tombstoned += 1;
    }
    Ok((tombstoned, removed))
}

fn index_line(c: &Concept, clip: Option<usize>) -> String {
    let d = text_of(&c.front["description"]);
    format!(
        "* {} - {}",
        c.link(),
        clip.map_or(d.clone(), |n| clip_words(&d, n))
    )
}

fn write_indexes(ctx: &Ctx, home: &Path, concepts: &[Concept]) -> Res<()> {
    let name = ctx
        .root
        .file_name()
        .map_or("Project".to_string(), |n| n.to_string_lossy().into_owned());
    let mut front = Map::new();
    front.insert("okf_version".into(), json!(OKF_VERSION));
    let mut top = format!(
        "{}\n# {name} knowledge base\n\nGenerated by lmc-sdlc from `{GRAPH_DIR}/{GRAPH_JSON}` (the Graphify code graph) and the \
         feature folders under `{WORK}/`, and re-indexed after every commit. Read this file first and follow links \
         only as deep as the task needs. A Module or a Hub is a draft read off the code; a Feature is stable once it \
         passed its gates. `graphify query \"<question>\"` answers call-graph questions: an EXTRACTED edge is a parsed \
         fact, an INFERRED edge is a hint.\n",
        dump_frontmatter(&front)
    );
    for (dir, heading) in DIRS {
        let mut own: Vec<&Concept> = concepts
            .iter()
            .filter(|c| c.path.starts_with(&format!("{dir}/")))
            .collect();
        own.sort_by_key(|c| (c.title().to_lowercase(), c.path.clone()));
        let sub = home.join(dir).join("index.md");
        if own.is_empty() {
            let _ = fs::remove_file(&sub);
            continue;
        }
        top += &format!("\n## {heading}\n\n");
        for c in own.iter().take(INDEX_ENTRIES) {
            top += &(index_line(c, Some(INDEX_DESCRIPTION)) + "\n");
        }
        if own.len() > INDEX_ENTRIES {
            top += &format!(
                "* … and {} more in {}\n",
                own.len() - INDEX_ENTRIES,
                link(&format!("{dir}/index.md"), &format!("{dir}/index.md"))
            );
        }
        let lines: Vec<String> = own.iter().map(|c| index_line(c, None)).collect();
        write_if_changed(&sub, &format!("# {heading}\n\n{}\n", lines.join("\n")))?;
    }
    if concepts.is_empty() {
        top += "\nNo concept yet: there is no code graph and no feature.\n";
    }
    write_if_changed(&home.join("index.md"), &top)?;
    Ok(())
}

/// log.md: one block per day, the newest last.
fn append_log(home: &Path, stamp: &str, entries: &[String]) -> Res<()> {
    let path = home.join("log.md");
    let mut text = fs::read_to_string(&path).unwrap_or_default();
    if text.is_empty() {
        text = format!(
            "# Knowledge Update Log\n\n## {}\n* **Initialization**: Created the bundle.\n",
            &stamp[..10]
        );
    }
    if entries.is_empty() {
        write_if_changed(&path, &text)?;
        return Ok(());
    }
    let today = format!("## {}", &stamp[..10]);
    let new_day = text.lines().rev().find(|l| l.starts_with("## ")) != Some(today.as_str());
    if !text.ends_with('\n') {
        text.push('\n');
    }
    if new_day {
        text += &format!("\n{today}\n");
    }
    for e in entries {
        text += &format!("* {e}\n");
    }
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() > LOG_LINES {
        // The title stays; the oldest entries go, up to the first heading that is kept.
        let from = lines.len() - LOG_LINES;
        let start = (from..lines.len())
            .find(|i| lines[*i].starts_with("## "))
            .unwrap_or(from);
        text = format!("# Knowledge Update Log\n\n{}\n", lines[start..].join("\n"));
    }
    write_if_changed(&path, &text)?;
    Ok(())
}

/// One refresh at a time: the post-commit job, `lmc init` and a refresh by hand never write
/// the bundle together.
struct RefreshLock(PathBuf);

impl Drop for RefreshLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn refresh_lock(ctx: &Ctx, wait_s: u64) -> Option<RefreshLock> {
    let home = bundle_dir(ctx);
    fs::create_dir_all(&home).ok()?;
    let p = home.join(".refresh.lock");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(wait_s);
    loop {
        if fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
            .is_ok()
        {
            return Some(RefreshLock(p));
        }
        let stale = fs::metadata(&p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() > LOCK_STALE_SECS);
        if stale {
            let _ = fs::remove_file(&p);
            continue;
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// Rebuild the graph when it is behind, then bring the bundle in line with the graph and the
/// feature folders. A concept is rewritten only when its content or a source changed.
pub fn refresh(ctx: &Ctx, graph_secs: u64) -> Res<Value> {
    let Some(_lock) = refresh_lock(ctx, 60) else {
        return fail(
            "another refresh of the knowledge bundle is running; try again when it has ended",
        );
    };
    refresh_locked(ctx, graph_secs)
}

fn refresh_locked(ctx: &Ctx, graph_secs: u64) -> Res<Value> {
    let home = bundle_dir(ctx);
    io("create the bundle folder", fs::create_dir_all(&home))?;
    let previous = read_state(ctx);
    let head = head_full(ctx);
    // The graph is rebuilt when there is none, or when it was built at another commit.
    let behind_head = head.is_some() && graph_stands_at(ctx, head.as_deref(), &previous) != head;
    let mut built = false;
    let graph_note = match graphify_bin() {
        Some(bin) if behind_head || !graph_path(ctx).is_file() => {
            let outcome = build_graph(ctx, &bin, graph_secs);
            built = outcome.is_ok();
            outcome.err()
        }
        Some(_) => None,
        None => Some(format!(
            "Graphify is not installed, so the code graph is not rebuilt: {INSTALL_HINT}"
        )),
    };
    let g = load_graph(ctx);
    let comms = communities(&g);
    let mut module_of: HashMap<String, usize> = HashMap::new();
    let mut files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut titles: HashMap<String, String> = HashMap::new();
    for (i, c) in comms.iter().enumerate() {
        for n in &c.nodes {
            module_of.insert(text_of(&n["id"]), i);
        }
        for f in &c.files {
            files.entry(f.clone()).or_default().push(c.path.clone());
        }
        titles.insert(c.path.clone(), c.title.clone());
    }
    let feats = features(ctx);
    let mut concepts = feature_concepts(&feats, &files, &titles);
    concepts.extend(module_concepts(&g, &comms, &module_of, &feats));
    concepts.extend(hub_concepts(&g, &comms, &module_of));

    let stamp = now();
    let mut run = Run {
        ctx,
        commit: head.clone(),
        stale_after: iso(epoch() + STALE_AFTER_DAYS * 86_400),
        stamp: stamp.clone(),
        digests: HashMap::new(),
        modified: None,
    };
    let (mut created, mut updated, mut log) = (0, 0, vec![]);
    for c in &concepts {
        let path = home.join(&c.path);
        let existing = fs::read_to_string(&path).ok().map(|t| split_document(&t));
        let unchanged = existing.as_ref().is_some_and(|(front, body)| {
            let decided = c.status.as_ref().map_or(true, |(status, verified)| {
                front.get("status") == Some(&json!(status))
                    && front.get("verified").cloned().unwrap_or(json!([])) == json!(verified)
            });
            !front.contains_key("_raw")
                && decided
                && content_signature(front, body) == content_signature(&c.front, &c.body)
                && !run.sources_changed(front, &c.sources)
        });
        if unchanged {
            continue;
        }
        let text = render(c, &mut run);
        if let Some(dir) = path.parent() {
            io("create a concept folder", fs::create_dir_all(dir))?;
        }
        io(&format!("write {}", c.path), fs::write(&path, text))?;
        if existing.is_some() {
            updated += 1;
            log.push(format!("**Update**: {}.", c.link()));
        } else {
            created += 1;
            log.push(format!("**Creation**: {}.", c.link()));
        }
    }
    let produced: BTreeSet<String> = concepts.iter().map(|c| c.path.clone()).collect();
    let (tombstoned, removed) = reconcile(&home, &produced, &run, &mut log)?;
    write_indexes(ctx, &home, &concepts)?;
    append_log(&home, &stamp, &log)?;
    // Graphify ran on this commit without an error: the graph stands for HEAD, stamped or not.
    let graph_at = if built && head.is_some() {
        head.clone()
    } else {
        graph_stands_at(ctx, head.as_deref(), &previous)
    };
    let mut state = Map::new();
    state.insert("commit".into(), json!(head));
    state.insert("graph_commit".into(), json!(graph_at));
    state.insert("ts".into(), json!(stamp));
    state.insert("by".into(), json!(Run::by()));
    state.insert("files".into(), json!(files));
    // The time alone is no change: a refresh that found nothing new leaves every file as it was.
    let same = ["commit", "graph_commit", "by", "files"]
        .iter()
        .all(|k| previous.get(*k) == state.get(*k));
    if !same || created + updated + tombstoned + removed > 0 {
        let body = serde_json::to_string_pretty(&Value::Object(state)).unwrap_or_default() + "\n";
        io("write the bundle state", fs::write(state_path(ctx), body))?;
    }
    let mut v = json!({"ok": true, "bundle": bundle_rel(), "index": format!("{}/index.md", bundle_rel()),
        "concepts": concepts.len(), "created": created, "updated": updated, "tombstoned": tombstoned,
        "removed": removed, "commit": head.as_deref().map(short), "graph_commit": graph_at.as_deref().map(short),
        "nodes": g.nodes.len(), "modules": comms.len()});
    if let Some(note) = graph_note {
        v["graph_note"] = json!(note);
    }
    Ok(v)
}

/// The module concepts that describe `files`, and the index, for a task's JSON. `None` when the
/// bundle does not exist: the layer is off, or nothing built it yet.
pub fn concepts_for(ctx: &Ctx, files: &[String]) -> Option<Value> {
    if !enabled() || !bundle_dir(ctx).join("index.md").is_file() {
        return None;
    }
    let state = read_state(ctx);
    let modules: BTreeSet<String> = files
        .iter()
        .filter_map(|f| state.get("files")?.get(f)?.as_array())
        .flatten()
        .map(|m| format!("{}/{}", bundle_rel(), text_of(m)))
        .collect();
    Some(json!({"index": format!("{}/index.md", bundle_rel()), "modules": modules}))
}

// ------------------------------------------------------------------ status and check

fn is_stale(front: &Map<String, Value>, stamp: &str) -> bool {
    front
        .get("stale_after")
        .and_then(Value::as_str)
        .is_some_and(|s| s < stamp)
}

fn bundle_counts(home: &Path, stamp: &str) -> Value {
    let (mut total, mut draft, mut stable, mut deprecated, mut stale, mut unverified) =
        (0, 0, 0, 0, 0, 0);
    for path in concept_files(home) {
        let (front, _) = split_document(&fs::read_to_string(&path).unwrap_or_default());
        total += 1;
        match front.get("status").and_then(Value::as_str) {
            Some("draft") => draft += 1,
            Some("stable") => stable += 1,
            Some("deprecated") => deprecated += 1,
            _ => {}
        }
        stale += usize::from(is_stale(&front, stamp));
        unverified += usize::from(
            front
                .get("verified")
                .and_then(Value::as_array)
                .map_or(true, Vec::is_empty),
        );
    }
    json!({"concepts": total, "draft": draft, "stable": stable, "deprecated": deprecated, "stale": stale,
           "unverified": unverified})
}

pub fn status(ctx: &Ctx) -> Res<Value> {
    let home = bundle_dir(ctx);
    let state = read_state(ctx);
    let head = head_full(ctx);
    let graph_at = graph_stands_at(ctx, head.as_deref(), &state);
    let bundle_at = state
        .get("commit")
        .and_then(Value::as_str)
        .map(String::from);
    let lag = |at: &Option<String>| match (at, &head) {
        (Some(a), Some(h)) if a == h => Some(0),
        (Some(a), Some(_)) => behind(ctx, a),
        _ => None,
    };
    let (graph_behind, bundle_behind) = (lag(&graph_at), lag(&bundle_at));
    let bin = graphify_bin();
    let hook = post_commit_path(ctx);
    let hook_text = hook
        .as_ref()
        .and_then(|p| fs::read_to_string(p).ok())
        .unwrap_or_default();
    let installed = hook_text.contains(BLOCK_START);
    let mut reasons = vec![];
    if bin.is_none() {
        reasons.push(format!("Graphify is not installed: {INSTALL_HINT}"));
    }
    if !graph_path(ctx).is_file() {
        reasons.push(format!(
            "there is no code graph ({GRAPH_DIR}/{GRAPH_JSON}): run `lmc knowledge refresh`"
        ));
    } else if head.is_some() && graph_behind != Some(0) {
        reasons.push(match graph_behind {
            Some(n) => format!(
                "the code graph is {} behind HEAD",
                count(n as usize, "commit")
            ),
            None if graph_at.is_none() => {
                "the code graph names no commit: run `lmc knowledge refresh`".into()
            }
            None => "the code graph was built at a commit this branch does not have".into(),
        });
    }
    if !home.join("index.md").is_file() {
        reasons.push("there is no bundle: run `lmc knowledge bootstrap`".into());
    } else if head.is_some() && bundle_behind != Some(0) {
        reasons.push(match bundle_behind {
            Some(n) => format!("the bundle is {} behind HEAD", count(n as usize, "commit")),
            None => "the bundle was built at a commit this branch does not have".into(),
        });
    }
    if head.is_some() && !installed {
        reasons.push("the post-commit block is not installed, so a commit re-indexes nothing: run `lmc knowledge bootstrap`".into());
    }
    let mut bundle = json!({"path": bundle_rel(), "commit": bundle_at.as_deref().map(short), "behind": bundle_behind,
                            "refreshed": state.get("ts")});
    if let (Value::Object(b), Value::Object(c)) = (&mut bundle, bundle_counts(&home, &now())) {
        b.extend(c);
    }
    Ok(json!({"ok": true, "current": reasons.is_empty(),
        "graphify": {"installed": bin.is_some(), "path": bin},
        "graph": {"path": format!("{GRAPH_DIR}/{GRAPH_JSON}"), "commit": graph_at.as_deref().map(short), "behind": graph_behind},
        "bundle": bundle,
        "hook": {"installed": installed, "path": hook, "graphify_hook": hook_text.contains(GRAPHIFY_MARKER)},
        "log": log_path(), "reasons": reasons}))
}

/// Three lists. `conformance` is what OKF v0.2 requires (a concept has parseable frontmatter with
/// a `type`) and is the only one that fails the check; `policy` is what this bundle asks of its
/// own concepts; `trust` counts who verified what.
pub fn check(ctx: &Ctx) -> Res<Value> {
    let home = bundle_dir(ctx);
    let stamp = now();
    let (mut conformance, mut policy) = (vec![], vec![]);
    let (mut human, mut process, mut unverified) = (0, 0, 0);
    let top = fs::read_to_string(home.join("index.md")).unwrap_or_default();
    if split_document(&top).0.get("okf_version").is_none() {
        conformance.push(format!(
            "index.md: no `okf_version` in its frontmatter (expected \"{OKF_VERSION}\")"
        ));
    }
    let files = concept_files(&home);
    for path in &files {
        let rel = rel_in(&home, path);
        let (front, _) = split_document(&fs::read_to_string(path).unwrap_or_default());
        if text_of(front.get("type").unwrap_or(&Value::Null))
            .trim()
            .is_empty()
        {
            conformance.push(format!("{rel}: no parseable frontmatter with a `type`"));
            continue;
        }
        if front.contains_key("_raw") {
            policy.push(format!("{rel}: frontmatter outside the subset lmc reads"));
            continue;
        }
        for key in ["title", "description"] {
            if text_of(front.get(key).unwrap_or(&Value::Null))
                .trim()
                .is_empty()
            {
                policy.push(format!("{rel}: no `{key}`"));
            }
        }
        match front.get("status").and_then(Value::as_str) {
            Some("draft" | "stable" | "deprecated") => {}
            other => policy.push(format!(
                "{rel}: status {:?} is not draft, stable or deprecated",
                other.unwrap_or("")
            )),
        }
        if is_stale(&front, &stamp) {
            policy.push(format!(
                "{rel}: stale since {}",
                text_of(&front["stale_after"])
            ));
        }
        let by: Vec<String> = front
            .get("verified")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|e| text_of(&e["by"]))
            .collect();
        if by.iter().any(|b| b.starts_with("human:")) {
            human += 1;
        } else if by.is_empty() {
            unverified += 1;
        } else {
            process += 1;
        }
    }
    let mut v = json!({"ok": conformance.is_empty(), "bundle": bundle_rel(), "concepts": files.len(),
        "conformance": conformance, "policy": policy,
        "trust": {"human_verified": human, "process_verified": process, "unverified": unverified}});
    if !conformance.is_empty() {
        v["reason"] = json!(format!(
            "{} break OKF v{OKF_VERSION}: {}",
            count(conformance.len(), "file"),
            conformance[0]
        ));
    }
    Ok(v)
}

// ------------------------------------------------------------------ the git post-commit block

fn log_path() -> Option<PathBuf> {
    home_dir().map(|h| h.join(".cache").join("lmc-knowledge.log"))
}

/// Git's own folder for this checkout and the one all its worktrees share, both absolute.
fn git_dirs(ctx: &Ctx) -> Option<(PathBuf, PathBuf)> {
    let dir = |arg: &str| {
        let p = ctx.root.join(ctx.git(&["rev-parse", arg])?.trim());
        Some(p.canonicalize().unwrap_or(p))
    };
    Some((dir("--git-dir")?, dir("--git-common-dir")?))
}

fn hooks_dir(ctx: &Ctx) -> Option<PathBuf> {
    let p = ctx
        .root
        .join(ctx.git(&["rev-parse", "--git-path", "hooks"])?.trim());
    Some(p.canonicalize().unwrap_or(p))
}

fn post_commit_path(ctx: &Ctx) -> Option<PathBuf> {
    hooks_dir(ctx).map(|d| d.join("post-commit"))
}

/// `text` as one double-quoted POSIX shell word.
fn sh_word(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        if matches!(c, '\\' | '"' | '$' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// The block: one background call of the project's shim. The rules (which commits re-index,
/// and when) live in `post_commit`, so a new lmc changes them without a new block. It never
/// exits the hook: whatever follows it still runs.
fn hook_block(ctx: &Ctx) -> String {
    let root = sh_word(&ctx.root.display().to_string());
    let shim = sh_word(&ctx.gate.join("lmc").display().to_string());
    format!(
        "{BLOCK_START}\n\
         # Re-indexes the Graphify code graph and the OKF bundle ({bundle}/) after each commit, in the\n\
         # background. Installed by lmc-sdlc (`lmc knowledge bootstrap`); remove it with `lmc knowledge unhook`.\n\
         # LMC_SKIP_HOOK=1 skips one commit. Log: ~/.cache/lmc-knowledge.log\n\
         if [ \"${{LMC_SKIP_HOOK:-0}}\" != \"1\" ] && [ -x {shim} ]; then\n\
         \x20 mkdir -p \"${{HOME}}/.cache\" 2>/dev/null\n\
         \x20 LMC_ROOT={root} {shim} hook post-commit </dev/null >>\"${{HOME}}/.cache/lmc-knowledge.log\" 2>&1 &\n\
         fi\n\
         {BLOCK_END}\n",
        bundle = bundle_rel()
    )
}

/// Install the block, or replace the one that is there: `(state, detail)`. Nothing is installed
/// from a linked worktree (the hook is the primary checkout's), into a hooks folder the project
/// tracks (`core.hooksPath`: that would edit a project file), or into a hook that is not a
/// shell script.
fn install_hook(ctx: &Ctx) -> (&'static str, String) {
    let (Some((git_dir, common)), Some(hook)) = (git_dirs(ctx), post_commit_path(ctx)) else {
        return (
            "skipped",
            "not a git repository: run `lmc knowledge refresh` to re-index by hand".into(),
        );
    };
    if git_dir != common {
        return (
            "skipped",
            "a linked worktree shares the hook of its primary checkout: bootstrap there".into(),
        );
    }
    if !hook.starts_with(&common) {
        return (
            "skipped",
            format!(
                "core.hooksPath points at {}, outside git's own folder, and lmc edits no project file. To re-index \
                 per commit, add this line to its post-commit hook: LMC_ROOT={} {} hook post-commit >/dev/null 2>&1 &",
                hook.parent().map_or(String::new(), |d| d.display().to_string()),
                sh_word(&ctx.root.display().to_string()),
                sh_word(&ctx.gate.join("lmc").display().to_string()),
            ),
        );
    }
    let block = hook_block(ctx);
    let old = fs::read_to_string(&hook).ok();
    if old.as_ref().is_some_and(|t| t.contains(&block)) {
        return ("present", ctx.rel(&hook));
    }
    let shell = |t: &str| {
        let first = t.lines().next().unwrap_or("");
        !first.starts_with("#!") || first.trim_end().ends_with("sh")
    };
    if old
        .as_ref()
        .is_some_and(|t| !t.trim().is_empty() && !shell(t))
    {
        return (
            "skipped",
            format!("{} is not a shell script", ctx.rel(&hook)),
        );
    }
    let rest = old
        .as_ref()
        .map(|t| BLOCK_RE.replace_all(t, "\n").into_owned())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "#!/bin/sh\n".to_string());
    let text = rest.trim_end_matches('\n').to_string() + "\n" + &block;
    if let Some(dir) = hook.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Err(e) = fs::write(&hook, text) {
        return ("failed", format!("cannot write {}: {e}", hook.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&hook).map_or(0o644, |m| m.permissions().mode());
        let _ = fs::set_permissions(&hook, fs::Permissions::from_mode(mode | 0o755));
    }
    let state = if old.is_some_and(|t| t.contains(BLOCK_START)) {
        "updated"
    } else {
        "installed"
    };
    (state, ctx.rel(&hook))
}

/// Take the block out of the post-commit hook. The bundle and the graph stay.
pub fn unhook(ctx: &Ctx) -> Res<Value> {
    let Some(hook) = post_commit_path(ctx) else {
        return Ok(json!({"ok": true, "removed": false, "detail": "not a git repository"}));
    };
    let mut removed = false;
    if let Ok(text) = fs::read_to_string(&hook) {
        if text.contains(BLOCK_START) {
            let left = BLOCK_RE.replace_all(&text, "\n").into_owned();
            let left = left.trim_end_matches('\n').to_string() + "\n";
            io("write the post-commit hook", fs::write(&hook, left))?;
            removed = true;
        }
    }
    Ok(json!({"ok": true, "removed": removed, "path": hook,
              "detail": "the bundle and the graph stay; `lmc knowledge refresh` re-indexes by hand"}))
}

/// Why this commit re-indexes nothing, if it does not.
fn skip_reason(ctx: &Ctx) -> Option<String> {
    let (git_dir, common) = git_dirs(ctx)?;
    if git_dir != common {
        return Some("a linked worktree: the primary checkout owns the index".into());
    }
    // A rebase or a merge makes many commits in a row and may leave files unmerged.
    for mark in [
        "rebase-merge",
        "rebase-apply",
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
    ] {
        if git_dir.join(mark).exists() {
            return Some(format!("{mark} is in progress"));
        }
    }
    let changed = ctx
        .git(&[
            "-c",
            "core.quotepath=false",
            "diff",
            "--name-only",
            "HEAD~1",
            "HEAD",
        ])
        .or_else(|| {
            ctx.git(&[
                "-c",
                "core.quotepath=false",
                "show",
                "--name-only",
                "--format=",
                "HEAD",
            ])
        })
        .unwrap_or_default();
    let prefix = ctx
        .git(&["rev-parse", "--show-prefix"])
        .map(|p| p.trim().to_string())
        .unwrap_or_default();
    let own = [
        format!("{prefix}{}/", bundle_rel()),
        format!("{prefix}{GRAPH_DIR}/"),
    ];
    let mut files = changed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .peekable();
    if files.peek().is_none() {
        return Some("the commit changed no file".into());
    }
    // A commit of the index itself must not start the next re-index.
    files
        .all(|f| own.iter().any(|o| f.starts_with(o)))
        .then(|| "the commit changed only the index".into())
}

/// `lmc hook post-commit`: what the block runs in the background after every commit. It prints
/// one line per outcome; the block appends them to the log. It never fails a commit.
pub fn post_commit() -> i32 {
    // Git names its own folder, index and prefix to a hook. The job outlives the commit and
    // runs git from the project root, so it finds them again from there.
    for key in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
        std::env::remove_var(key);
    }
    let flag = |k: &str| std::env::var(k).is_ok_and(|v| v == "1");
    if !enabled() || flag("LMC_SKIP_HOOK") || flag("GRAPHIFY_SKIP_HOOK") {
        return 0;
    }
    let ctx = Ctx::discover();
    let Some(head) = head_full(&ctx) else {
        return 0;
    };
    let say = |what: &str| println!("[lmc knowledge] {} {} {what}", now(), short(&head));
    if let Some(why) = skip_reason(&ctx) {
        say(&format!("skipped: {why}"));
        return 0;
    }
    let Some(_lock) = refresh_lock(&ctx, LOCK_WAIT_SECS) else {
        say("skipped: another refresh still holds the lock");
        return 0;
    };
    // Commits made while an earlier job ran: only the newest is worth an index.
    if head_full(&ctx).as_deref() != Some(head.as_str()) {
        say("skipped: a newer commit re-indexes");
        return 0;
    }
    // Graphify's own hook, when the project has it, rebuilds the graph for this commit: wait
    // for its stamp instead of building the graph a second time.
    let graphify_hook = post_commit_path(&ctx)
        .and_then(|p| fs::read_to_string(p).ok())
        .is_some_and(|t| t.contains(GRAPHIFY_MARKER));
    let mut waited = 0;
    while graphify_hook
        && waited < GRAPH_WAIT_SECS
        && graph_commit(&ctx).as_deref() != Some(head.as_str())
    {
        std::thread::sleep(std::time::Duration::from_secs(2));
        waited += 2;
    }
    match refresh_locked(&ctx, GRAPHIFY_SECS) {
        Ok(v) => say(&format!("re-indexed: {v}")),
        Err(b) => say(&format!("failed: {}", b.reason)),
    }
    0
}

// ------------------------------------------------------------------ bootstrap and the command

fn step(name: &str, state: &str, detail: impl Into<String>) -> Value {
    json!({"step": name, "state": state, "detail": detail.into()})
}

/// Put the layer in place, in a fixed order, and say what became of each step: Graphify, git's
/// exclude list, the post-commit block, then the graph and the bundle. Every step is safe to
/// repeat. Nothing here fails: a step that cannot run says why and the next one goes on.
pub fn bootstrap(ctx: &Ctx, install: bool, graph_secs: u64) -> Vec<Value> {
    let mut steps = vec![];
    steps.push(match graphify_bin() {
        Some(bin) => step("graphify", "present", bin.display().to_string()),
        None if install => match on_path("uv") {
            Some(_) => {
                let (code, out) = run_shell(&ctx.root, "uv tool install graphifyy", 300);
                match graphify_bin() {
                    Some(bin) if code == 0 => step("graphify", "installed", bin.display().to_string()),
                    _ => step("graphify", "failed", format!("`uv tool install graphifyy` exited {code}: {}", tail(out.trim(), 3))),
                }
            }
            None => step("graphify", "failed", "uv is not installed, so lmc cannot install Graphify: install uv, or Graphify itself (`pip install graphifyy`)"),
        },
        None => step("graphify", "missing", INSTALL_HINT),
    });
    let excluded = crate::flow::exclude_own_paths(ctx, false);
    steps.push(if excluded.is_empty() {
        step("exclude", "present", "")
    } else {
        step("exclude", "added", excluded.join(", "))
    });
    let (state, detail) = install_hook(ctx);
    steps.push(step("hook", state, detail));
    steps.push(match refresh(ctx, graph_secs) {
        Ok(v) => {
            let graph = match (v["graph_note"].as_str(), v["graph_commit"].as_str()) {
                (Some(note), _) => note.to_string(),
                (None, Some(c)) => format!("graph built at {c}"),
                (None, None) => "graph built".to_string(),
            };
            step(
                "bundle",
                "built",
                format!(
                    "{}: {}, {} new, {} updated; {graph}",
                    v["index"].as_str().unwrap_or(""),
                    count(v["concepts"].as_u64().unwrap_or(0) as usize, "concept"),
                    v["created"],
                    v["updated"]
                ),
            )
        }
        Err(b) => step("bundle", "failed", b.reason),
    });
    steps
}

/// What `lmc init` reports of the layer: one short line per step, since the coordinator reads it.
pub fn bootstrap_at_init(ctx: &Ctx) -> Value {
    if !enabled() {
        return json!({"skipped": "LMC_KNOWLEDGE=off"});
    }
    let mut out = Map::new();
    for s in bootstrap(ctx, false, GRAPHIFY_INIT_SECS) {
        let (state, detail) = (text_of(&s["state"]), text_of(&s["detail"]));
        let line = if detail.is_empty() || state == "present" {
            state
        } else {
            format!("{state}: {detail}")
        };
        out.insert(text_of(&s["step"]), json!(line));
    }
    Value::Object(out)
}

pub fn cmd_knowledge(ctx: &Ctx, args: &[String]) -> Res<Value> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    if sub == "unhook" {
        return unhook(ctx);
    }
    if !["bootstrap", "status", "refresh", "check"].contains(&sub) {
        return fail("usage: lmc knowledge <bootstrap [--install]|status|refresh|check|unhook>");
    }
    if !enabled() {
        return Ok(skipped());
    }
    match sub {
        "bootstrap" => {
            if !ctx.gate.join("lmc").is_file() {
                return fail("this project has no .checkpoint/lmc yet, and the post-commit block calls it: plan a feature first (/lmc-sdlc:plan), which bootstraps the knowledge layer itself");
            }
            let steps = bootstrap(ctx, args.iter().any(|a| a == "--install"), GRAPHIFY_SECS);
            let ok = !steps.iter().any(|s| s["state"] == "failed");
            let mut v = json!({"ok": ok, "bundle": bundle_rel(), "steps": steps});
            if !ok {
                v["reason"] = json!("a bootstrap step failed: see `steps`");
            }
            Ok(v)
        }
        "status" => status(ctx),
        "refresh" => refresh(ctx, GRAPHIFY_SECS),
        _ => check(ctx),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn front(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn frontmatter_round_trips_through_the_subset() {
        let data = front(json!({
            "type": "Module",
            "title": "Store: the \"cache\" #1",
            "description": "yes",
            "resource": "src/pkg",
            "tags": ["module", "py", "2026"],
            "status": "draft",
            "generated": {"by": "lmc/0.5.0", "at": "2026-12-09T00:00:00Z"},
            "verified": [{"by": "human:lin", "at": "2026-12-01T00:00:00Z"}],
            "sources": [
                {"id": "S1", "resource": "src/pkg/a, b.py", "last_modified": "2026-12-01T10:00:00+10:00",
                 "digest": "0123456789abcdef"},
                {"id": "S2", "resource": "src/pkg/c.py", "last_modified": "2026-12-02T10:00:00Z",
                 "digest": "1234567890123456"}
            ],
            "empty": []
        }));
        let text = dump_frontmatter(&data) + "\n# Files\n- one\n";
        let (read, body) = split_document(&text);
        assert_eq!(Value::Object(read), Value::Object(data), "{text}");
        assert_eq!(body.trim_start(), "# Files\n- one\n");
        // Text that reads as a number, a truth value or a date stays text.
        assert!(text.contains("description: \"yes\"\n"), "{text}");
        assert!(text.contains("\"2026\""), "{text}");
        assert!(text.contains("digest: \"1234567890123456\""), "{text}");
    }

    #[test]
    fn frontmatter_outside_the_subset_keeps_its_type() {
        let (read, body) = split_document("---\ntype: Note\nnested:\n    deep: [1\n---\n\nText.\n");
        assert_eq!(read["type"], "Note");
        assert!(read.contains_key("_raw"));
        assert_eq!(body.trim_start(), "Text.\n");
        let (read, body) = split_document("No frontmatter.\n");
        assert!(read.is_empty());
        assert_eq!(body, "No frontmatter.\n");
    }

    #[test]
    fn the_signature_of_a_concept_ignores_what_changes_with_every_run() {
        let a = front(json!({"type": "Hub", "title": "x", "status": "draft",
            "generated": {"by": "lmc/1", "at": "2026-01-01T00:00:00Z"}, "source_commit": "aaa"}));
        let mut b = a.clone();
        b.insert(
            "generated".into(),
            json!({"by": "lmc/2", "at": "2026-02-02T00:00:00Z"}),
        );
        b.insert("source_commit".into(), json!("bbb"));
        b.insert("status".into(), json!("stable"));
        assert_eq!(
            content_signature(&a, "body\n"),
            content_signature(&b, "body\n")
        );
        assert_ne!(
            content_signature(&a, "body\n"),
            content_signature(&a, "other\n")
        );
        b.insert("title".into(), json!("y"));
        assert_ne!(
            content_signature(&a, "body\n"),
            content_signature(&b, "body\n")
        );
    }
}
