//! The history of the prompts the panel wrote (#2920, epic #2919): each one the panel shows is
//! kept as one 0600 JSON file in [`dir`], its text as written, secrets included, by the owner's
//! decision. docs/panel.md, "The history of written prompts", holds the format. Nothing here
//! prints or logs an entry's text.
use super::action::sanitize;
use super::app::{Run, WRITE_NOW};
use super::envelope::{Flow, Role};
use super::fill::{Answer, Fill};
use super::parse::Step;
use super::template::Row;
use crate::board::read_small;
use crate::store::{create_file, euid, keep_count, own_leaf, present_dir, remove_names, shown, stamped, state_root};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The entries kept when [`KEEP_OPTION`] is unset.
pub(crate) const KEEP: usize = 50;
/// The largest file read as an entry.
const ENTRY_MAX: u64 = 1024 * 1024;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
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
/// folder is `repo`, in the window named `window`. `None` for a run that asked for nothing.
pub fn entry(r: &Run, wrote: &Wrote, dir: &str, repo: Option<&str>, window: &str) -> Option<Value> {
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
    Some(record((flow, out, request), answers, wrote, dir, repo, window))
}

/// The entry of the text the answers `f` make of their template, for a pane as [`entry`]'s.
pub fn filled(f: &Fill, wrote: &Wrote, dir: &str, repo: Option<&str>, window: &str) -> Value {
    let ask = |r: &Row| {
        if r.question.is_empty() {
            r.name.clone()
        } else {
            r.question.clone()
        }
    };
    let one = |(r, a): (&Row, &Answer)| json!({"question": ask(r), "answer": a.text});
    let answers = f.rows().iter().zip(&f.answers).map(one).collect();
    let request = format!("fill in the template {}", f.id().title());
    record(("template", None, &request), answers, wrote, dir, repo, window)
}

/// An entry's fields. `from` is its flow, a write's type, and the request.
fn record(from: (&str, Option<&str>, &str), answers: Vec<Value>, wrote: &Wrote, dir: &str, repo: Option<&str>, window: &str) -> Value {
    let (flow, out, request) = from;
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
    json!({
        "schema_version": 1,
        "dir": dir,
        "repo": repo,
        "window": window,
        "flow": flow,
        "out": out,
        "request": request,
        "answers": answers,
        "label": label,
        "text": text,
        "steps": steps,
    })
}

/// Keeps `e` in `dir` as a new entry, then prunes to the count `keep`, the option as tmux gave it.
/// `None`, a read tmux cut, prunes nothing, as a bad count does. An entry kept whose prune failed is
/// `Ok` with the reason, and the error is for an entry not kept. It takes no lock: a name holds its panel's pid, so two panels never write one, and two
/// prunes at once pick the same names.
pub fn keep(dir: &Path, mut e: Value, keep: Option<&str>) -> Result<Option<String>, String> {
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
    Ok(pruned.err().map(|why| format!("no old history entry was removed: {why}")))
}

/// When the entry named `name` was written, in ms, and whether it is pinned: `<ms>-<pid>.json` or
/// `<ms>-<pid>.pin.json`. `None` for any other name.
fn named(name: &str) -> Option<(u64, bool)> {
    let (ms, rest) = stamped(name)?;
    let rest = rest.strip_suffix(".json")?;
    let pid = rest.strip_suffix(".pin");
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    digits(pid.unwrap_or(rest)).then_some((ms, pid.is_some()))
}

/// An entry as its file holds it, its texts cleaned as a paste is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub dir: String,
    pub repo: Option<String>,
    /// The name its window had. Empty for a window with no name, and for an entry written before
    /// #3029, which holds none.
    pub window: String,
    pub request: String,
    /// Each question the panel asked, with its answer.
    pub answers: Vec<(String, String)>,
    pub label: String,
    pub text: String,
    /// Empty unless the panel wrote steps.
    pub steps: Vec<Step>,
}

/// One file of the history: its entry, or why it cannot be read.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub name: String,
    pub ms: u64,
    pub pinned: bool,
    pub entry: Result<Entry, String>,
}

/// Every entry in `dir`, in no order. No folder yet is no entries.
pub fn list(dir: &Path) -> Result<Vec<Kept>, String> {
    if !present_dir(dir, euid())? {
        return Ok(vec![]);
    }
    let cannot = |e| format!("cannot read {}: {e}", shown(dir));
    let mut all = vec![];
    for f in std::fs::read_dir(dir).map_err(cannot)? {
        let Ok(name) = f.map_err(cannot)?.file_name().into_string() else {
            continue;
        };
        let Some((ms, pinned)) = named(&name) else { continue };
        let entry = read_small(&dir.join(&name), ENTRY_MAX).and_then(|b| parse(&b));
        all.push(Kept { name, ms, pinned, entry });
    }
    Ok(all)
}

/// Why an entry is not there by the name it had: a pin is in the name too.
const ELSEWHERE: &str = "it was deleted, pinned or unpinned elsewhere, see the list";

/// Pins the entry named `name`, or unpins a pinned one, by its name alone, and gives the new name.
/// link(2) never writes over a file that has it already.
pub fn flip_pin(dir: &Path, name: &str) -> Result<String, String> {
    let to = match name.strip_suffix(".pin.json") {
        Some(n) => format!("{n}.json"),
        None => format!("{}.pin.json", name.trim_end_matches(".json")),
    };
    let old = dir.join(name);
    std::fs::hard_link(&old, dir.join(&to)).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => ELSEWHERE.into(),
        _ => format!("cannot rename {}: {e}", shown(&old)),
    })?;
    // the old name may be gone by now, by another panel's prune: the new one is there
    remove_names(dir, &[name])?;
    Ok(to)
}

/// Deletes the one entry named `name`. One that is not there is an error: another panel may have
/// pinned it, and its text is still on disk.
pub fn delete(dir: &Path, name: &str) -> Result<(), String> {
    match remove_names(dir, &[name])? {
        0 => Err(ELSEWHERE.into()),
        _ => Ok(()),
    }
}

fn parse(body: &str) -> Result<Entry, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| "not a whole JSON file")?;
    if v["schema_version"] != 1 {
        return Err("not a version 1 entry".into());
    }
    let text = |v: &Value, k: &str| v[k].as_str().map(sanitize).ok_or(format!("no {k} in it"));
    let list = |k: &str| v[k].as_array().map(Vec::as_slice).unwrap_or_default();
    Ok(Entry {
        dir: text(&v, "dir")?,
        repo: v["repo"].as_str().map(String::from),
        window: v["window"].as_str().map(sanitize).unwrap_or_default(),
        request: text(&v, "request")?,
        answers: list("answers")
            .iter()
            .map(|a| Ok((text(a, "question")?, text(a, "answer")?)))
            .collect::<Result<_, String>>()?,
        label: text(&v, "label")?,
        text: text(&v, "text")?,
        steps: list("steps")
            .iter()
            .map(|s| {
                Ok(Step {
                    note: text(s, "note")?,
                    cmd: text(s, "cmd")?,
                    lang: text(s, "lang")?,
                })
            })
            .collect::<Result<_, String>>()?,
    })
}

/// Removes the oldest entries past the newest `keep`. A pinned one, `<ms>-<pid>.pin.json`, is no
/// name it counts or removes, and neither is `own`, the entry just written, when the clock went
/// back. A panel that ended in the middle of a write leaves its temp file, `.<entry>.new`, text
/// and all: one more than a day older than `own` goes too.
fn prune(dir: &Path, keep: usize, own: &str) -> Result<(), String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", shown(dir)))?;
    let time = |n: &str| named(n).and_then(|(ms, pinned)| (!pinned).then_some(ms));
    let now = time(own).unwrap_or(0);
    let left = |n: &str| n.strip_prefix('.').and_then(|n| n.strip_suffix(".new")).and_then(time);
    let all: Vec<String> = rd.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect();
    let mut names: Vec<&str> = all.iter().map(String::as_str).filter(|n| time(n).is_some()).collect();
    names.sort_unstable();
    names.truncate(names.len().saturating_sub(keep));
    names.retain(|n| *n != own);
    names.extend(
        all.iter()
            .map(String::as_str)
            .filter(|n| left(n).is_some_and(|ms| ms + DAY_MS < now)),
    );
    remove_names(dir, &names).map(|_| ())
}

#[cfg(test)]
mod tests {
    /// A pinned entry and the newest N are never pruned, nor is the one just written (#2920). A
    /// temp file goes once it is a day old, and no file of another name does.
    #[test]
    fn a_prune_keeps_the_pinned_the_newest_and_its_own() {
        let d = std::env::temp_dir().join(format!("cockpit-history-{}", std::process::id()));
        std::fs::create_dir(&d).unwrap();
        // the clock went back: `own` is older than the two newest
        let (own, old) = ("1000090000000-7.json", "1000000000003-8.json");
        let kept = [
            own,
            "1000000000001-7.pin.json",
            "1000090000004-7.json",
            "1000090000005-7.json",
            ".1000080000000-9.json.new",
            ".1000000000001-9.pin.json.new",
            ".notes.json.new",
            "notes.json",
        ];
        let gone = [old, ".1000000000002-9.json.new"];
        for n in kept.iter().chain(&gone) {
            std::fs::write(d.join(n), "").unwrap();
        }
        let pruned = super::prune(&d, 2, own);
        let lost: Vec<_> = kept.iter().filter(|n| !d.join(n).exists()).collect();
        let left: Vec<_> = gone.iter().filter(|n| d.join(n).exists()).collect();
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!((pruned, lost, left), (Ok(()), vec![], vec![]));
    }
}
