//! `settings export` and `settings import` (#3166): the changed settings in one file, of the form of
//! settings.json, to take to another computer or to get back after a reset. An import shows each change and
//! asks, and [`saved::take`] writes it. docs/reference/options.md, "Export and import".
use super::saved::{self, Values};
use super::{ALL, Change, Setting, safe};
use crate::store::shown;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, IsTerminal, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// Why `v` goes into no file and comes from none, or None. What a screen hides, the user can't check.
fn why_not(option: &str, v: &str) -> Option<String> {
    saved::left_out(option, v).or_else(|| (safe(v) != v).then(|| "looks like a secret".into()))
}

/// `settings export`: each setting with a value that is not its default, wherever it comes from, and each
/// saved one. A saved default can hide a value of tmux.conf.
pub fn export(file: &Path) -> Result<String, String> {
    let (live, was) = saved::live()?;
    let (mut set, mut out, mut left) = (Values::new(), Vec::new(), Vec::new());
    for s in &ALL {
        let Some(v) = live.get(s.option) else { continue };
        if was.contains_key(s.option) || !["", s.default].contains(&v.as_str()) {
            match why_not(s.option, v) {
                Some(why) => left.push(format!("left out: {} {why}\n", s.option)),
                None => {
                    out.push(format!("{}: {} ({})\n", s.name, s.shown(v), saved::source(s, v, &was).said()));
                    set.insert(s.option.into(), v.clone());
                }
            }
        }
    }
    let (n, name) = (set.len(), shown(file));
    if n == 0 {
        return Err(format!("{}nothing written: no changed setting to export", left.concat()));
    }
    let text = saved::text(set)?;
    // a file that is there is never replaced, a link neither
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
    let (out, without) = (out.concat(), left.concat());
    Ok(format!("{out}{without}{n} setting{s} written to {name}, {} left out\n", left.len()))
}

/// One change that an import makes.
pub(super) struct Taken {
    pub s: &'static Setting,
    /// The option's value when the list was made, which was shown as the old one.
    pub old: Option<String>,
    pub new: String,
}

impl Taken {
    /// The old and the new value, as they are shown.
    fn both(&self) -> [String; 2] {
        let old = self.old.as_deref().filter(|v| !v.is_empty()).unwrap_or(self.s.default);
        [old, &self.new].map(|v| self.s.shown(v))
    }
}

/// What the import of a file would change, and a text for each thing it leaves out.
struct Offer {
    changes: Vec<Taken>,
    left: Vec<String>,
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

fn offer(file: &Path) -> Result<Offer, String> {
    let (mut all, mut left) = values(file)?;
    all.retain(|o, v| {
        let why = why_not(o, v);
        left.extend(why.iter().map(|why| format!("{} {why}", crate::pick::clean(o))));
        why.is_none()
    });
    let now = saved::now()?;
    let has = |s: &Setting| now.live.get(s.option).filter(|v| !v.is_empty()).map_or(s.default, String::as_str);
    all.retain(|o, v| ALL.iter().any(|s| s.option == o && has(s) != v));
    // judged together, so that two keys can change places
    while let Some((this, other, k)) = now.clash_with(&all) {
        let (ours, held) = if all.contains_key(this) { (this, other) } else { (other, this) };
        if all.remove(ours).is_none() {
            break;
        }
        left.push(format!("{ours} {}", super::on_one_key(held, &k)));
    }
    let one = |s: &'static Setting| {
        Some(Taken {
            s,
            old: now.live.get(s.option).cloned(),
            new: all.remove(s.option)?,
        })
    };
    Ok(Offer {
        changes: ALL.iter().filter_map(one).collect(),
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
    let mut offer = offer(file).map_err(|why| format!("nothing changed: {}: {why}", shown(file)))?;
    for why in &offer.left {
        crate::out::line(format_args!("left out: {why}"));
    }
    let asks = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let command = |t: &Taken| t.s.change == Change::AfterShowing && !t.new.is_empty();
    for t in offer.changes.iter().filter(|t| !command(t)) {
        let [old, new] = t.both();
        crate::out::line(format_args!("{}: {old} to {new}", t.s.name));
    }
    offer.changes.retain(|t| {
        let [old, new] = t.both();
        !command(t) || {
            crate::out::line(format_args!(
                "{}: {old} to a command that cockpit runs as it is:\n    {new}",
                t.s.name
            ));
            !asks || yes("Take this command?")
        }
    });
    let n = offer.changes.len();
    if n == 0 {
        return Err("nothing changed: there is no change to import".into());
    }
    if !asks {
        return Err("nothing changed: an import asks first, and this is no terminal".into());
    }
    let s = if n == 1 { "" } else { "s" };
    if !yes(&format!("Import {n} setting{s}?")) {
        return Err("nothing changed".into());
    }
    saved::take(&offer.changes)
}
