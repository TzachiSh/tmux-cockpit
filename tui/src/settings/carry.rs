//! `settings export` and `settings import` (#3166): the changed settings in one file, of the form of
//! settings.json, to take to another computer or to get back after a reset. An import shows each change and
//! asks, and [`saved::take`] writes it. docs/reference/options.md, "Export and import".
use super::saved::{self, Saw, Values};
use super::{ALL, Change, Setting, has_value, hides};
use crate::store::shown;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, IsTerminal, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// Why `v` goes into no file and comes from none, or None. What a screen hides, the user can't check.
fn why_not(option: &str, v: &str) -> Option<String> {
    saved::left_out(option, v).or_else(|| hides(v).then(|| "looks like a secret".into()))
}

/// What an export writes, and what it says of each setting.
pub(super) struct Out {
    pub set: Values,
    /// Each setting in it, with its value and where that comes from.
    pub lines: Vec<String>,
    pub left: Vec<String>,
}

/// Each setting with a value that is not its default, wherever it comes from, and each saved one. A saved
/// default can hide a value of tmux.conf.
pub(super) fn gather(saw: &Saw) -> Out {
    let (mut set, mut lines, mut left) = (Values::new(), Vec::new(), Vec::new());
    for s in &ALL {
        let Some(v) = saw.live.get(s.option) else { continue };
        if saw.was.contains_key(s.option) || has_value(s, v) {
            match why_not(s.option, v) {
                Some(why) => left.push(format!("left out: {} {why}", s.option)),
                None => {
                    lines.push(format!("{}: {} ({})", s.name, s.shown(v), saved::source(s, v, &saw.was).said()));
                    set.insert(s.option.into(), v.clone());
                }
            }
        }
    }
    Out { set, lines, left }
}

/// Writes `set` to a new file. One that is there is never replaced, a link neither.
pub(super) fn write(file: &Path, set: Values) -> Result<String, String> {
    let (n, name) = (set.len(), shown(file));
    if n == 0 {
        return Err("nothing written: no changed setting to export".into());
    }
    if file.is_dir() {
        return Err(format!("nothing written: {name} is a folder, so give a file name in it"));
    }
    let text = saved::text(set)?;
    let made = OpenOptions::new().write(true).create_new(true).mode(0o600).open(file);
    let mut f = made.map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => format!("nothing written: {name} is there already, so give another name"),
        _ => format!("nothing written: {name}: {e}"),
    })?;
    if let Err(e) = f.write_all(text.as_bytes()).and_then(|()| f.sync_all()) {
        let rest = std::fs::remove_file(file).map_or_else(|e| format!(", and a part of it is still there: {e}"), |()| String::new());
        return Err(format!("not exported: {name}: {e}{rest}"));
    }
    let s = if n == 1 { "" } else { "s" };
    Ok(format!("{n} setting{s} written to {name}"))
}

/// `settings export`.
pub fn export(file: &Path) -> Result<String, String> {
    let out = gather(&saved::saw(crate::data::every_global()?));
    let text = |all: &[String]| all.iter().map(|l| format!("{l}\n")).collect::<String>();
    let left = text(&out.left);
    match write(file, out.set) {
        Ok(said) => Ok(format!("{}{left}{said}, {} left out\n", text(&out.lines), out.left.len())),
        Err(why) => Err(format!("{left}{why}")),
    }
}

/// What the import of a file would change, and a text for each thing it leaves out.
pub(super) struct Offer {
    pub changes: Vec<(&'static Setting, String)>,
    pub left: Vec<String>,
}

/// The value of `s` that a change takes away, as it is shown.
pub(super) fn old(s: &Setting, saw: &Saw) -> String {
    s.shown(has(s, &saw.live))
}

/// Whether cockpit runs `v`, so that it needs a yes of its own.
pub(super) fn runs((s, v): &(&Setting, String)) -> bool {
    s.change == Change::AfterShowing && !v.is_empty()
}

/// The value of `s` that counts.
fn has<'a>(s: &Setting, live: &'a Values) -> &'a str {
    live.get(s.option).filter(|v| !v.is_empty()).map_or(s.default, String::as_str)
}

/// The values of an exported file, and what in it is none. A newer cockpit's file gives what this one knows.
fn values(file: &Path) -> Result<(Values, Vec<String>), String> {
    let m = std::fs::metadata(file).map_err(|e| e.to_string())?;
    if !m.is_file() || m.len() > saved::FILE_MAX {
        return Err("it is not a small regular file".into());
    }
    let mut body = String::new();
    let f = File::open(file).map_err(|e| e.to_string())?;
    f.take(saved::FILE_MAX).read_to_string(&mut body).map_err(|e| e.to_string())?;
    let json: serde_json::Value = serde_json::from_str(&body).map_err(|e| format!("it is no JSON, line {}", e.line()))?;
    let (Some(schema @ 1..), Some(set)) = (json["schema"].as_u64(), json["set"].as_object()) else {
        return Err("it does not hold a schema and a set".into());
    };
    let (mut all, mut left) = (Values::new(), Vec::new());
    if schema > 1 {
        left.push("what only a newer cockpit knows, as one wrote this file".into());
    }
    for (o, v) in set {
        match v.as_str() {
            Some(v) => _ = all.insert(o.clone(), v.into()),
            None => left.push(format!("{} has no text as its value", crate::pick::clean(o))),
        }
    }
    Ok((all, left))
}

/// Reads `file` once and holds it against what the user `saw`.
pub(super) fn offer(file: &Path, saw: &Saw) -> Result<Offer, String> {
    let (mut all, mut left) = values(file).map_err(|why| format!("{}: {why}", shown(file)))?;
    all.retain(|o, v| {
        let why = why_not(o, v);
        left.extend(why.iter().map(|why| format!("{} {why}", crate::pick::clean(o))));
        why.is_none()
    });
    let kept = saw.saved.as_ref();
    let kept = kept.map_err(|why| format!("no value in the settings file counts: {why}"))?;
    all.retain(|o, v| ALL.iter().any(|s| s.option == o && has(s, &saw.live) != v));
    // judged together, so that two keys can change places
    while let Some((this, other, k)) = saved::clash_with(saw, kept, &all) {
        let (ours, held) = if all.contains_key(this) { (this, other) } else { (other, this) };
        if all.remove(ours).is_none() {
            break;
        }
        left.push(format!("{ours} {}", super::on_one_key(held, &k)));
    }
    Ok(Offer {
        changes: ALL.iter().filter_map(|s| Some((s, all.remove(s.option)?))).collect(),
        left,
    })
}

/// Whether the user says yes. The end of the input is a no.
fn yes(question: &str) -> bool {
    crate::out::print(format_args!("{question} [y/N] "));
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).is_ok() && matches!(line.trim(), "y" | "yes")
}

/// `settings import`. The file is read once, so what was shown is what is written.
pub fn import(file: &Path) -> Result<String, String> {
    let saw = saved::saw(crate::data::every_global()?);
    let offer = offer(file, &saw).map_err(|why| format!("nothing changed: {why}"))?;
    for why in &offer.left {
        crate::out::line(format_args!("left out: {why}"));
    }
    let none = offer.changes.is_empty();
    let asks = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let (commands, mut changes): (Vec<_>, Vec<_>) = offer.changes.into_iter().partition(runs);
    for (s, v) in &changes {
        crate::out::line(format_args!("{}: {} to {}", s.name, old(s, &saw), s.shown(v)));
    }
    for (s, v) in commands {
        let old = old(s, &saw);
        crate::out::line(format_args!("{}: {old} to a command that cockpit runs as it is:\n    {v}", s.name));
        if !asks || yes("Take this command?") {
            changes.push((s, v));
        }
    }
    let n = changes.len();
    if n == 0 {
        let why = if none { ": there is no change to import" } else { "" };
        return Err(format!("nothing changed{why}"));
    }
    if !asks {
        return Err("nothing changed: an import asks first, and this is no terminal".into());
    }
    let s = if n == 1 { "" } else { "s" };
    if !yes(&format!("Import {n} setting{s}?")) {
        return Err("nothing changed".into());
    }
    saved::take(&changes, &saw)
}
