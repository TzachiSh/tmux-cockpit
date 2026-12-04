//! #1815, #1816, #1725: the trust an account takes from `main`, when Add account makes it and at
//! each `accounts start` or `accounts switch` onto it. Claude Code keeps each folder's answer to
//! its trust dialog as `projects["<path>"].hasTrustDialogAccepted` in its global config: for
//! `main`, which runs with CLAUDE_CONFIG_DIR unset, `~/.claude.json`, and for an account whose dir
//! is set, `<dir>/.claude.json`. Only those `true` values move, under their exact keys. A project
//! can hold MCP servers with their secrets and the file holds the account's identity, so main's
//! other values are left raw here, never parsed or copied (docs/design/accounts.md).
use serde_json::value::RawValue;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::Path;

/// The key Claude Code keeps a folder's trust under, in that folder's project.
const KEY: &str = "hasTrustDialogAccepted";

/// The keys of the projects whose [`KEY`] is `true` in `main`, a global config's text, in their
/// bytes' order. Every other value stays raw, never parsed. `Err` for a text that is not a JSON
/// object, or whose `projects`, or a project in it, is not one.
fn trusted(main: &str) -> Result<Vec<String>, String> {
    type Raw<'a> = BTreeMap<String, &'a RawValue>;
    let top: Raw<'_> = serde_json::from_str(main).map_err(|e| format!("not a JSON object: {e}"))?;
    let Some(projects) = top.get("projects") else {
        return Ok(vec![]);
    };
    let projects: Raw<'_> = serde_json::from_str(projects.get()).map_err(|e| format!("its projects are not a JSON object: {e}"))?;
    let mut keys = vec![];
    for (k, p) in projects {
        let p: Raw<'_> = serde_json::from_str(p.get()).map_err(|e| format!("its project {k:?} is not a JSON object: {e}"))?;
        if p.get(KEY).is_some_and(|v| v.get() == "true") {
            keys.push(k);
        }
    }
    Ok(keys)
}

/// `target`, a global config's text, with [`KEY`] `true` in the project of each of `keys`. A
/// project it lacks is made with that value alone, as Claude Code 2.1.333 writes a trust record
/// itself. Every other value stays, in its order, and the text is laid out as Claude Code lays it
/// out, two spaces a level. With how many projects it changed. `Err` for a target that is not a
/// JSON object, or whose `projects`, or a project named, is not one.
fn add_trust(target: &str, keys: &[String]) -> Result<(String, usize), String> {
    let mut top: Value = serde_json::from_str(target).map_err(|e| format!("not JSON: {e}"))?;
    let projects = top
        .as_object_mut()
        .ok_or("not a JSON object")?
        .entry("projects")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or("its projects are not a JSON object")?;
    let mut changed = 0;
    for k in keys {
        let p = projects
            .entry(k.as_str())
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| format!("its project {k:?} is not a JSON object"))?;
        if p.get(KEY) != Some(&Value::Bool(true)) {
            p.insert(KEY.into(), Value::Bool(true));
            changed += 1;
        }
    }
    let text = serde_json::to_string_pretty(&top).map_err(|e| format!("cannot write it: {e}"))?;
    Ok((text, changed))
}

/// Main's trust values copied into the account at `dir`: `<home>/.claude.json`'s, by [`trusted`],
/// into `<dir>/.claude.json`, by [`add_trust`]. The new text goes to a temp file beside it, which
/// is renamed over it, and the file's mode is put back. A line saying what it did: with no
/// `<home>/.claude.json`, no folder trusted there, or no `<dir>/.claude.json`, which is never made
/// here, nothing is written. `Err` for a file that cannot be read, parsed or written.
pub(crate) fn copy_trust(home: &Path, dir: &Path) -> Result<String, String> {
    use crate::store::shown;
    let main = super::global_config(home, None);
    let keys = match std::fs::read_to_string(&main) {
        Ok(text) => trusted(&text).map_err(|e| format!("{}: {e}", shown(&main)))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(format!("{} is not there, so no trust was copied", shown(&main)));
        }
        Err(e) => return Err(format!("cannot read {}: {e}", shown(&main))),
    };
    if keys.is_empty() {
        return Ok(format!("{} trusts no folder, so no trust was copied", shown(&main)));
    }
    let target = super::global_config(home, Some(dir));
    let mode = match std::fs::symlink_metadata(&target) {
        Ok(m) if m.is_file() => m.permissions(),
        Ok(_) => return Err(format!("{} is not a file, so no trust was copied", shown(&target))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(format!("{} is not there, so no trust was copied", shown(&target)));
        }
        Err(e) => return Err(format!("cannot read {}: {e}", shown(&target))),
    };
    let now = std::fs::read_to_string(&target).map_err(|e| format!("cannot read {}: {e}", shown(&target)))?;
    let (text, n) = add_trust(&now, &keys).map_err(|e| format!("{}: {e}", shown(&target)))?;
    let folders = |n: usize| {
        if n == 1 {
            "1 more folder".to_string()
        } else {
            format!("{n} more folders")
        }
    };
    if n == 0 {
        return Ok(format!("{} trusts each folder {} trusts already", shown(&target), shown(&main)));
    }
    let tmp = dir.join(format!(".claude.json.cockpit-{}", std::process::id()));
    crate::store::replace_file(dir, &tmp, &target, text.as_bytes()).map_err(|(p, e)| format!("cannot write {}: {e}", shown(&p)))?;
    std::fs::set_permissions(&target, mode).map_err(|e| format!("cannot keep the mode of {}: {e}", shown(&target)))?;
    Ok(format!(
        "{}: {} trusted, as {} trusts them",
        shown(&target),
        folders(n),
        shown(&main)
    ))
}

#[cfg(test)]
mod tests {
    use super::{add_trust, trusted};

    /// Only a `true` value counts, under its key as written; a project's other values, and the
    /// file's own, are never read.
    #[test]
    fn main_trusts_the_folders_whose_value_is_true() {
        let main = concat!(
            r#"{"oauthAccount":{"x":1},"projects":{"/b/":{"hasTrustDialogAccepted":true,"mcpServers":{}},"#,
            r#""/a":{"hasTrustDialogAccepted":true},"/c":{"hasTrustDialogAccepted":false},"/d":{},"#,
            r#""/e":{"hasTrustDialogAccepted":"true"},"/f":{"hasTrustDialogAccepted":1},"/é":{"hasTrustDialogAccepted":true}}}"#
        );
        assert_eq!(trusted(main), Ok(vec!["/a".to_string(), "/b/".to_string(), "/é".to_string()]));
        assert_eq!(trusted(r#"{"numStartups":3}"#), Ok(vec![]), "no projects");
        assert!(trusted("[]").is_err(), "not an object");
        assert!(trusted(r#"{"projects":[]}"#).is_err(), "projects not an object");
        assert!(trusted(r#"{"projects":{"/a":true}}"#).is_err(), "a project not an object");
    }

    /// A project there gets the value and keeps the rest; one not there is made with it alone,
    /// after the others; one trusted already is not counted.
    #[test]
    fn the_account_gets_the_value_and_keeps_its_own() {
        let keys = ["/a".to_string(), "/b".to_string(), "/c".to_string()];
        let target = r#"{"z":1,"projects":{"/c":{"hasTrustDialogAccepted":true},"/b":{"x":[],"hasTrustDialogAccepted":false}},"y":2}"#;
        let (text, n) = add_trust(target, &keys).unwrap();
        let want = r#"{
  "z": 1,
  "projects": {
    "/c": {
      "hasTrustDialogAccepted": true
    },
    "/b": {
      "x": [],
      "hasTrustDialogAccepted": true
    },
    "/a": {
      "hasTrustDialogAccepted": true
    }
  },
  "y": 2
}"#;
        assert_eq!((text.as_str(), n), (want, 2));
        let (text, n) = add_trust("{}", &keys[..1]).unwrap();
        assert_eq!(
            (text.as_str(), n),
            (
                "{\n  \"projects\": {\n    \"/a\": {\n      \"hasTrustDialogAccepted\": true\n    }\n  }\n}",
                1
            )
        );
        assert!(add_trust("[]", &keys).is_err(), "not an object");
        assert!(add_trust(r#"{"projects":{"/a":1}}"#, &keys).is_err(), "a project not an object");
    }
}
