//! The history of the prompts the panel wrote (#2920, epic #2919): each one the panel shows is
//! kept as one 0600 JSON file in [`dir`], its text as written, secrets included, by the owner's
//! decision. docs/panel.md, "The history of written prompts", holds the format. Nothing here
//! prints or logs an entry's text.
use super::app::{Run, WRITE_NOW};
use super::envelope::{Flow, Role};
use super::parse::Step;
use crate::store::{create_file, euid, keep_count, own_leaf, remove_names, shown, stamped, state_root};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The entries kept when [`KEEP_OPTION`] is unset.
const KEEP: usize = 50;
const KEEP_OPTION: &str = "@cockpit_panel_history_keep";

/// `$XDG_STATE_HOME/tmux-cockpit/panel/history`. `None` with no absolute state or home folder.
pub fn dir() -> Option<PathBuf> {
    let var = |k| std::env::var(k).ok();
    let root = state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref())?;
    Some(root.join("panel/history"))
}

/// What the panel wrote: its label, and its text or its steps.
pub enum Wrote<'a> {
    Text(&'a str, &'a str),
    Steps(&'a str, &'a [Step]),
}

/// The entry of what `r` wrote in the pane's work folder `dir`, of the repo whose common git
/// folder is `repo`. `None` for a run that asked for nothing.
pub fn entry(r: &Run, wrote: &Wrote, dir: &str, repo: Option<&str>) -> Option<Value> {
    // the user's turn the first question came after, or the last one with no question asked
    let asked = || match r.qstack.first() {
        Some(q) => r.turns.get(..q.turns.len().checked_sub(1)?)?.last(),
        None => r.turns.iter().rfind(|t| t.role == Role::User),
    };
    let (flow, out, request) = match &r.flow {
        Flow::Write { draft, out } => ("write", Some(out.as_str()), draft.as_str()),
        Flow::Fix { draft } => ("fix", None, draft.as_str()),
        Flow::Explain => ("explain", None, asked()?.text.as_str()),
        Flow::Ask(_) => ("ask", None, asked()?.text.as_str()),
    };
    let answers: Vec<Value> = r
        .qstack
        .iter()
        .filter_map(|q| {
            let a = &r.turns.get(q.turns.len())?.text;
            // what the panel told the model after the answer is not the user's
            let a = a.strip_suffix(WRITE_NOW).map_or(a.as_str(), str::trim_end);
            Some(json!({"question": q.text, "answer": a}))
        })
        .collect();
    let (label, text, steps) = match wrote {
        Wrote::Text(label, text) => (label, text.to_string(), Value::Null),
        Wrote::Steps(label, items) => {
            let lines = |s: &Step| {
                [s.note.as_str(), s.cmd.as_str()]
                    .into_iter()
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let steps = items
                .iter()
                .map(|s| json!({"lang": s.lang, "note": s.note, "cmd": s.cmd}))
                .collect();
            (label, items.iter().map(lines).collect::<Vec<_>>().join("\n\n"), steps)
        }
    };
    Some(json!({
        "schema_version": 1,
        "dir": dir,
        "repo": repo,
        "flow": flow,
        "out": out,
        "request": request,
        "answers": answers,
        "label": label,
        "text": text,
        "steps": steps,
    }))
}

/// Keeps `e` in `dir` as a new entry, then prunes to the count `keep`, the option as tmux gave it.
/// `None`, a read tmux cut, prunes nothing, as a bad count does. The error says which of the two
/// failed. It takes no lock: a name holds its panel's pid, so two panels never write one, and two
/// prunes at once pick the same names.
pub fn keep(dir: &Path, mut e: Value, keep: Option<&str>) -> Result<(), String> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let ms = now.map_err(|_| "not kept in the history: the clock is before 1970")?.as_millis() as u64;
    e["at_ms"] = ms.into();
    let name = format!("{ms:013}-{}.json", std::process::id());
    let not_kept = |why: String| format!("not kept in the history: {why}");
    own_leaf(dir, euid()).map_err(not_kept)?;
    match create_file(
        dir,
        &dir.join(format!(".{name}.new")),
        &dir.join(&name),
        format!("{e}\n").as_bytes(),
    ) {
        Ok(true) => {}
        Ok(false) => return Err(not_kept(format!("an entry named {name} is there already"))),
        Err((p, e)) => return Err(not_kept(format!("cannot write {}: {e}", shown(&p)))),
    }
    let pruned = keep
        .ok_or_else(|| format!("tmux cut the read of {KEEP_OPTION}"))
        .and_then(|k| keep_count(KEEP_OPTION, "entries", k, KEEP))
        .and_then(|n| prune(dir, n, &name));
    pruned.map_err(|why| format!("no old history entry was removed: {why}"))
}

/// Removes the oldest entries past the newest `keep`. A pinned one, `<ms>-<pid>.pin.json`, is no
/// name it counts or removes, and neither is `own`, the entry just written, when the clock went
/// back.
fn prune(dir: &Path, keep: usize, own: &str) -> Result<(), String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", shown(dir)))?;
    let unpinned = |n: &String| {
        let pid = stamped(n).and_then(|(_, rest)| rest.strip_suffix(".json"));
        pid.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    };
    let mut names: Vec<String> = rd.filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(unpinned).collect();
    names.sort();
    let old = names.len().saturating_sub(keep);
    let gone: Vec<&str> = names[..old].iter().map(String::as_str).filter(|n| *n != own).collect();
    remove_names(dir, &gone)
}

#[cfg(test)]
mod tests {
    /// A pinned entry and the newest N are never pruned, nor is the one just written (#2920).
    #[test]
    fn a_prune_keeps_the_pinned_the_newest_and_its_own() {
        let d = std::env::temp_dir().join(format!("cockpit-history-{}", std::process::id()));
        std::fs::create_dir(&d).unwrap();
        let (pin, own) = ("1000000000001-7.pin.json", "1000000000002-7.json");
        let (old, new) = ("1000000000003-8.json", ["1000000000004-7.json", "1000000000005-7.json"]);
        for n in [pin, own, old, new[0], new[1], "notes.json"] {
            std::fs::write(d.join(n), "").unwrap();
        }
        let pruned = super::prune(&d, 2, own);
        let left = [pin, own, old, new[0], new[1], "notes.json"].map(|n| d.join(n).exists());
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!((pruned, left), (Ok(()), [true, true, false, true, true, true]));
    }
}
