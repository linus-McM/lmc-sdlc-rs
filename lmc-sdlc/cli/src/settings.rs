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
    let path = root.join(".claude").join("settings.json");
    let mut v: Value = match fs::read_to_string(&path) {
        Ok(t) if !t.trim().is_empty() => match serde_json::from_str(&t) {
            Ok(v @ Value::Object(_)) => v,
            _ => return fail(
                ".claude/settings.json does not parse as an object; fix it, then rerun `lmc init`",
            ),
        },
        _ => json!({}),
    };
    let perms = v
        .as_object_mut()
        .unwrap()
        .entry("permissions")
        .or_insert_with(|| json!({}));
    let Some(perms) = perms.as_object_mut() else {
        return fail(".claude/settings.json: `permissions` is not an object; fix it by hand");
    };
    let deny = perms.entry("deny").or_insert_with(|| json!([]));
    let Some(deny) = deny.as_array_mut() else {
        return fail(".claude/settings.json: `permissions.deny` is not a list; fix it by hand");
    };
    let mut added = vec![];
    for d in DENIES {
        if !deny.iter().any(|x| x == d) {
            deny.push(json!(d));
            added.push(d);
        }
    }
    if !added.is_empty() {
        io("create .claude", fs::create_dir_all(path.parent().unwrap()))?;
        io(
            "write .claude/settings.json",
            fs::write(&path, serde_json::to_string_pretty(&v).unwrap() + "\n"),
        )?;
    }
    Ok(json!({"path": ".claude/settings.json", "added": added}))
}
