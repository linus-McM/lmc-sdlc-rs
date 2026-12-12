//! The plan diagram: a deterministic draw.io layout, and the check that a drawio-skill drawing
//! shows every task and dependency of plan.json.

use crate::ctx::State;
use crate::plan::{levels, Plan, Question};
use regex::Regex;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

const PHASES: [(&str, &str); 8] = [
    ("planning", "Spec → Plan"),
    ("questions", "Questions"),
    ("ready", "Approve"),
    ("building", "Build"),
    ("verifying", "Verify"),
    ("final_review", "Review"),
    ("signoff", "Sign-off"),
    ("done", "Done"),
];

/// How a file laid out by lmc starts. Any other drawing was made by the drawio skill or by hand.
pub const LMC_HOST: &str = r#"<mxfile host="lmc">"#;

const STATUS: [(&str, &str, &str); 7] = [
    ("pending", "#f5f5f5", "#666666"),
    ("in_progress", "#dae8fc", "#6c8ebf"),
    ("passed", "#d5e8d4", "#82b366"),
    ("escalated", "#ffe6cc", "#d79b00"),
    ("parked", "#ffe6cc", "#d79b00"),
    (crate::ctx::SKIPPED, "#eeeeee", "#999999"),
    ("blocked", "#f8cecc", "#b85450"),
];

/// Escape for HTML text inside a label, then the label is XML-escaped as an attribute.
fn h(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn attr(s: &str) -> String {
    h(s)
}

pub fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n - 1).collect::<String>() + "…"
    }
}

struct Doc {
    cells: Vec<String>,
}

impl Doc {
    #[allow(clippy::too_many_arguments)]
    fn vertex(&mut self, id: &str, html: &str, x: i64, y: i64, w: i64, hgt: i64, style: &str) {
        self.cells.push(format!(
            r#"<mxCell id="{}" value="{}" style="{}" vertex="1" parent="1"><mxGeometry x="{x}" y="{y}" width="{w}" height="{hgt}" as="geometry"/></mxCell>"#,
            attr(id),
            attr(html),
            attr(style)
        ));
    }

    fn edge(&mut self, id: &str, src: &str, dst: &str, style: &str, points: &[(i64, i64)]) {
        let pts = if points.is_empty() {
            String::new()
        } else {
            let p: String = points
                .iter()
                .map(|(x, y)| format!(r#"<mxPoint x="{x}" y="{y}"/>"#))
                .collect();
            format!(r#"<Array as="points">{p}</Array>"#)
        };
        self.cells.push(format!(
            r#"<mxCell id="{}" style="{}" edge="1" parent="1" source="{}" target="{}"><mxGeometry relative="1" as="geometry">{pts}</mxGeometry></mxCell>"#,
            attr(id),
            attr(style),
            attr(src),
            attr(dst)
        ));
    }
}

/// Fill and stroke colour of a task node, by the task's status.
fn colours(st: &State, id: &str) -> (&'static str, &'static str) {
    let status = st.tasks.get(id).map_or("pending", |s| s.status.as_str());
    let (_, fill, stroke) = STATUS
        .iter()
        .find(|(k, _, _)| *k == status)
        .copied()
        .unwrap_or(STATUS[0]);
    (fill, stroke)
}

/// Layered flowchart: phase strip on top, task DAG by dependency depth below, open questions at right.
/// Follows the drawio skill rules: no edge crosses a node (skip-level edges run in the row gutter,
/// vertical runs sit in column gaps) and labels fit their nodes.
pub fn render(p: &Plan, st: &State, open: &[Question]) -> String {
    let (w, hgt, gx, gy) = (220_i64, 90_i64, 110_i64, 80_i64);
    let mut d = Doc { cells: vec![] };
    let cur = PHASES.iter().position(|(k, _)| *k == st.phase).unwrap_or(0);
    d.vertex(
        "title",
        &h(&format!("{} — tier {}", st.title, p.tier())),
        40,
        20,
        900,
        30,
        "text;html=1;fontSize=18;fontStyle=1;align=left;verticalAlign=middle;",
    );
    for (i, (k, name)) in PHASES.iter().enumerate() {
        let fill = if i < cur {
            "#d5e8d4"
        } else if i == cur {
            "#fff2cc"
        } else {
            "#ffffff"
        };
        let bold = if i == cur { 1 } else { 0 };
        d.vertex(
            &format!("ph-{k}"),
            &h(name),
            40 + i as i64 * 150,
            70,
            120,
            44,
            &format!("rounded=1;whiteSpace=wrap;html=1;fillColor={fill};strokeColor=#666666;fontStyle={bold};"),
        );
        if i > 0 {
            d.edge(
                &format!("phe-{i}"),
                &format!("ph-{}", PHASES[i - 1].0),
                &format!("ph-{k}"),
                "endArrow=block;html=1;rounded=0;exitX=1;exitY=0.5;entryX=0;entryY=0.5;",
                &[],
            );
        }
    }

    let lv = levels(&p.tasks);
    let mut cols: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    for t in &p.tasks {
        cols.entry(lv[&t.id]).or_default().push(&t.id);
    }
    let top = 170_i64;
    d.vertex(
        "lane",
        &h("Build tasks (left to right in dependency order)"),
        40,
        top - 34,
        600,
        24,
        "text;html=1;fontStyle=2;align=left;fontColor=#666666;",
    );
    let mut pos: HashMap<&str, (i64, i64)> = HashMap::new();
    for (c, ids) in &cols {
        for (r, id) in ids.iter().enumerate() {
            pos.insert(id, (40 + *c as i64 * (w + gx), top + r as i64 * (hgt + gy)));
        }
    }
    for t in &p.tasks {
        let (x, y) = pos[t.id.as_str()];
        let (fill, stroke) = colours(st, &t.id);
        let label = format!(
            "<b>{}</b> {}<br><font color=\"#666666\">{} · {}</font>",
            h(&t.id),
            h(&clip(&t.title, 60)),
            h(&t.req.join(", ")),
            h(&clip(&t.check, 34))
        );
        d.vertex(
            &format!("task-{}", t.id),
            &label,
            x,
            y,
            w,
            hgt,
            &format!("rounded=1;whiteSpace=wrap;html=1;fillColor={fill};strokeColor={stroke};fontSize=11;"),
        );
    }
    let style = "edgeStyle=orthogonalEdgeStyle;html=1;rounded=1;endArrow=block;exitX=1;exitY=0.5;entryX=0;entryY=0.5;";
    let mut gutter: HashMap<i64, i64> = HashMap::new();
    for t in &p.tasks {
        for dep in &t.depends_on {
            let (Some(&(sx, sy)), Some(&(tx, ty))) =
                (pos.get(dep.as_str()), pos.get(t.id.as_str()))
            else {
                continue;
            };
            let id = format!("dep-{dep}-{}", t.id);
            let (src, dst) = (format!("task-{dep}"), format!("task-{}", t.id));
            if lv[&t.id] == lv[dep] + 1 {
                d.edge(&id, &src, &dst, style, &[]);
            } else {
                let k = gutter.entry(sy).or_insert(0);
                let gy_line = sy + hgt + 20 + (*k % 5) * 10;
                *k += 1;
                d.edge(
                    &id,
                    &src,
                    &dst,
                    style,
                    &[
                        (sx + w + 25, sy + hgt / 2),
                        (sx + w + 25, gy_line),
                        (tx - 25, gy_line),
                        (tx - 25, ty + hgt / 2),
                    ],
                );
            }
        }
    }
    let ncols = cols.keys().max().map_or(1, |m| m + 1) as i64;
    let qx = (40 + ncols * (w + gx)).max(40 + PHASES.len() as i64 * 150 + 20);
    if !open.is_empty() {
        let shown = open.len().min(12);
        let mut body: String = open[..shown]
            .iter()
            .map(|q| format!("<b>{}</b> {}<br>", h(&q.id), h(&clip(&q.text, 110))))
            .collect();
        if open.len() > 12 {
            body.push_str(&h(&format!("… and {} more", open.len() - 12)));
        }
        d.vertex(
            "questions",
            &format!("<b>Open questions ({})</b><br>{body}", open.len()),
            qx,
            top,
            320,
            60 + 34 * shown as i64,
            "shape=note;whiteSpace=wrap;html=1;align=left;verticalAlign=top;spacingLeft=8;fillColor=#fff2cc;strokeColor=#d6b656;fontSize=11;",
        );
    }
    let rows = cols.values().map(Vec::len).max().unwrap_or(1) as i64;
    let ly = top + rows * (hgt + gy) + 10;
    for (i, (k, fill, stroke)) in STATUS.iter().enumerate() {
        d.vertex(
            &format!("legend-{k}"),
            &h(&k.replace('_', " ")),
            40 + i as i64 * 120,
            ly,
            100,
            30,
            &format!("rounded=1;html=1;fillColor={fill};strokeColor={stroke};fontSize=10;"),
        );
    }
    format!(
        concat!(
            "{}",
            r#"<diagram id="plan" name="Plan"><mxGraphModel dx="1200" dy="800" grid="1" "#,
            r#"gridSize="10" guides="1" tooltips="1" connect="1" arrows="1" fold="1" page="0" pageScale="1" "#,
            r#"math="0" shadow="0"><root><mxCell id="0"/><mxCell id="1" parent="0"/>{}</root></mxGraphModel></diagram></mxfile>"#,
            "\n"
        ),
        LMC_HOST,
        d.cells.join("")
    )
}

static CELL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<mxCell\b([^>]*?)/?>").unwrap());
static ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"([A-Za-z_:][\w:.-]*)\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap());
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#xa;", "\n")
        .replace("&#10;", "\n")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

/// The attributes of one `<mxCell ...>`, values as written in the file (still XML-escaped).
fn attrs_of(cell: &str) -> HashMap<String, String> {
    ATTR.captures_iter(cell)
        .map(|a| {
            (
                a[1].to_string(),
                a.get(2).or(a.get(3)).map_or("", |m| m.as_str()).to_string(),
            )
        })
        .collect()
}

/// The text a node shows: its label without markup.
fn label_text(value: &str) -> String {
    TAG.replace_all(&unescape(&unescape(value)), " ")
        .into_owned()
}

fn names(id: &str) -> Regex {
    Regex::new(&format!(r"\b{}\b", regex::escape(id))).expect("escaped id")
}

/// `style` with `key` set to `value`.
fn set_style(style: &str, key: &str, value: &str) -> String {
    let prefix = format!("{key}=");
    let mut parts: Vec<String> = style
        .split(';')
        .filter(|p| !p.is_empty() && !p.starts_with(&prefix))
        .map(String::from)
        .collect();
    parts.push(format!("{prefix}{value}"));
    parts.join(";") + ";"
}

/// Recolour the task nodes of a drawing lmc did not lay out, by task status. A node is a vertex
/// whose label names exactly one task. Everything else stays as drawn.
pub fn recolour(xml: &str, p: &Plan, st: &State) -> String {
    let tasks: Vec<(&str, Regex)> = p
        .tasks
        .iter()
        .map(|t| (t.id.as_str(), names(&t.id)))
        .collect();
    CELL.replace_all(xml, |c: &regex::Captures| {
        let cell = c[0].to_string();
        let attrs = attrs_of(&c[1]);
        if attrs.get("vertex").map(String::as_str) != Some("1") {
            return cell;
        }
        let text = label_text(attrs.get("value").map_or("", String::as_str));
        let mut hits = tasks.iter().filter(|(_, re)| re.is_match(&text));
        let (Some((id, _)), None) = (hits.next(), hits.next()) else {
            return cell;
        };
        let (fill, stroke) = colours(st, id);
        let old = attrs.get("style").cloned().unwrap_or_default();
        let new = set_style(&set_style(&old, "fillColor", fill), "strokeColor", stroke);
        if attrs.contains_key("style") {
            cell.replacen(&format!("style=\"{old}\""), &format!("style=\"{new}\""), 1)
        } else {
            cell.replacen("<mxCell", &format!("<mxCell style=\"{new}\""), 1)
        }
    })
    .into_owned()
}

/// Problems with a drawing: every task needs a node naming its id; every dependency an edge.
pub fn check(xml: &str, p: &Plan) -> Vec<String> {
    if !xml.contains("<mxGraphModel") {
        return vec!["not an uncompressed draw.io file (no <mxGraphModel>)".into()];
    }
    let mut texts = Vec::new();
    let mut edges = Vec::new();
    for c in CELL.captures_iter(xml) {
        let attrs = attrs_of(&c[1]);
        let get = |k: &str| attrs.get(k).cloned().unwrap_or_default();
        if get("vertex") == "1" {
            texts.push((get("id"), label_text(&get("value"))));
        } else if get("edge") == "1" {
            edges.push((get("source"), get("target")));
        }
    }
    let mut owner: HashMap<String, String> = HashMap::new();
    let mut problems = Vec::new();
    for t in &p.tasks {
        let re = names(&t.id);
        let hits: Vec<&String> = texts
            .iter()
            .filter(|(_, tx)| re.is_match(tx))
            .map(|(id, _)| id)
            .collect();
        if hits.is_empty() {
            problems.push(format!("task {} has no node", t.id));
        }
        for hit in hits {
            owner.insert(hit.clone(), t.id.clone());
        }
    }
    let pairs: HashSet<(Option<&String>, Option<&String>)> = edges
        .iter()
        .map(|(s, d)| (owner.get(s), owner.get(d)))
        .collect();
    for t in &p.tasks {
        for dep in &t.depends_on {
            if !pairs.contains(&(Some(dep), Some(&t.id))) {
                problems.push(format!("edge {dep} → {} is missing", t.id));
            }
        }
    }
    problems
}
