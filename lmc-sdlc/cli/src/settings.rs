//! Keeps Claude's file tools out of `.checkpoint/` and the tamper seals, with a permission deny in
//! `<project>/.claude/settings.json`. The PreToolUse hook covers shell commands, and the seal
//! catches anything that slips past both.

use crate::ctx::{fail, io, Res};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

pub const DENIES: [&str; 2] = ["Edit(/.checkpoint/**)", "Edit(~/.lmc/**)"];

/// Merge the denies into `<root>/.claude/settings.json`; never clobber a file that does not parse.
pub fn protect(root: &Path) -> Res<Value> {
    let rules: Vec<(&str, String)> = DENIES.iter().map(|d| ("deny", d.to_string())).collect();
    let added = install(root, &rules)?;
    let added: Vec<&String> = added.iter().map(|(_, r)| r).collect();
    Ok(json!({"path": ".claude/settings.json", "added": added}))
}

fn read(root: &Path) -> Res<Value> {
    match fs::read_to_string(root.join(".claude").join("settings.json")) {
        Ok(t) if !t.trim().is_empty() => match serde_json::from_str(&t) {
            Ok(v @ Value::Object(_)) => Ok(v),
            _ => fail(".claude/settings.json does not parse as an object; fix it by hand"),
        },
        _ => Ok(json!({})),
    }
}

fn write(root: &Path, v: &Value) -> Res<()> {
    let path = root.join(".claude").join("settings.json");
    io("create .claude", fs::create_dir_all(path.parent().unwrap()))?;
    io(
        "write .claude/settings.json",
        fs::write(&path, serde_json::to_string_pretty(v).unwrap() + "\n"),
    )
}

/// `permissions.<list>` of the settings, created when absent.
fn list<'a>(v: &'a mut Value, name: &str) -> Res<&'a mut Vec<Value>> {
    let perms = v
        .as_object_mut()
        .unwrap()
        .entry("permissions")
        .or_insert_with(|| json!({}));
    let Some(perms) = perms.as_object_mut() else {
        return fail(".claude/settings.json: `permissions` is not an object; fix it by hand");
    };
    match perms
        .entry(name)
        .or_insert_with(|| json!([]))
        .as_array_mut()
    {
        Some(l) => Ok(l),
        None => fail(format!(
            ".claude/settings.json: `permissions.{name}` is not a list; fix it by hand"
        )),
    }
}

/// Add each `(deny|ask, permission rule)` to `permissions.deny` or `permissions.ask` of
/// `<root>/.claude/settings.json`. Returns the ones that were not there before.
pub fn install(root: &Path, rules: &[(&str, String)]) -> Res<Vec<(String, String)>> {
    let mut v = read(root)?;
    let mut added = vec![];
    for (mode, rule) in rules {
        let l = list(&mut v, mode)?;
        if !l.iter().any(|x| x == rule) {
            l.push(json!(rule));
            added.push((mode.to_string(), rule.clone()));
        }
    }
    if !added.is_empty() {
        write(root, &v)?;
    }
    Ok(added)
}

/// Take rules lmc added back out of `<root>/.claude/settings.json`. An empty `ask` list that only
/// held them goes too. Returns how many rules were removed.
pub fn remove(root: &Path, rules: &[(&str, String)]) -> Res<usize> {
    let mut v = read(root)?;
    let mut removed = 0;
    for (mode, rule) in rules {
        let l = list(&mut v, mode)?;
        let before = l.len();
        l.retain(|x| x != rule);
        removed += before - l.len();
    }
    if removed > 0 {
        if let Some(perms) = v["permissions"].as_object_mut() {
            let empty = |v: &Value| v.as_array().is_some_and(Vec::is_empty);
            // Lists lmc may have made: one it emptied goes, as it came.
            for mode in ["ask", "additionalDirectories"] {
                if perms.get(mode).is_some_and(empty) {
                    perms.remove(mode);
                }
            }
        }
        write(root, &v)?;
    }
    Ok(removed)
}
