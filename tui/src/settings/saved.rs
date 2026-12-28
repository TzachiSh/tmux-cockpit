//! The settings the user changed, kept over a tmux restart (#3129): `settings.json` in cockpit's config
//! folder, `{"schema":1,"set":{"@cockpit_panel_key":"g"}}`. `cockpit-tui settings load`, which
//! `cockpit.tmux` runs before it reads an option, sets each value there, so a saved value wins over
//! tmux.conf and every reader still asks tmux alone. docs/reference/options.md, "Saved settings".
use super::{ALL, Change, Setting, When, or_unset, refused, safe};
use crate::branch::semi_esc;
use crate::data::{WriteError, every_global, readonly, tmux_write_said};
use crate::store::{Held, hold, shown};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    schema: u32,
    set: Values,
}

/// The option that says what the last load set.
pub(super) const MARK: &str = "@cockpit_saved";
const FILE_MAX: u64 = 64 * 1024;
/// The bytes after which a tmux call takes no more values: it refuses one of about 16 KB.
const CALL_MAX: usize = 4000;
/// So that the mark, which holds each value twice, fits in one call.
const VALUE_MAX: usize = 1000;

/// What a load set for one option, and the value before it: tmux.conf's, or None when it was unset.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub(super) struct Was {
    set: String,
    before: Option<String>,
}
pub(super) type Marks = BTreeMap<String, Was>;
type Values = BTreeMap<String, String>;

fn path() -> Option<PathBuf> {
    let var = |n| std::env::var(n).ok();
    let config = crate::store::xdg_dir(var("XDG_CONFIG_HOME").as_deref(), var("HOME").as_deref(), ".config")?;
    Some(config.join("tmux-cockpit/settings.json"))
}

/// The file's values, none when there is no file. Err says why nothing in it counts: a value there can be
/// a command cockpit runs, so only a file that this user alone can write is read.
fn read(path: &Path) -> Result<Values, String> {
    let (f, m) = match crate::store::open_unfollowed(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Err("it is a link".into()),
        opened => opened.map_err(|e| e.to_string())?,
    };
    if !m.is_file() || m.len() > FILE_MAX {
        return Err("it is not a small regular file".into());
    }
    if m.uid() != crate::store::euid() {
        return Err("another user owns it".into());
    }
    if m.mode() & 0o022 != 0 {
        return Err("other users can write it: chmod 600".into());
    }
    let mut body = String::new();
    f.take(FILE_MAX).read_to_string(&mut body).map_err(|e| e.to_string())?;
    let json: serde_json::Value = serde_json::from_str(&body).map_err(|e| format!("it is no JSON, line {}", e.line()))?;
    if json["schema"].as_u64().is_some_and(|s| s > 1) {
        return Err("a newer cockpit wrote it".into());
    }
    match serde_json::from_value::<Saved>(json) {
        Ok(saved) if saved.schema == 1 => Ok(saved.set),
        _ => Err("it does not hold schema 1 and a set of texts".into()),
    }
}

/// Why the load leaves `v` out, or None when it counts.
fn left_out(option: &str, v: &str) -> Option<String> {
    let Some(s) = ALL.iter().find(|s| s.option == option) else {
        return Some("is no setting of cockpit".into());
    };
    if s.change == Change::Never {
        return Some("is only for tmux.conf".into());
    }
    if crate::pick::clean(v) != v {
        return Some("holds a control character".into());
    }
    if v.len() > VALUE_MAX {
        return Some(format!("is longer than {VALUE_MAX} bytes"));
    }
    // unset, a colour gets its default from the load, and empty it would stay empty
    if v.is_empty() && !s.default.is_empty() {
        return Some(format!("is empty, use {}", s.allowed));
    }
    refused(s, v).map(|_| format!("is {:?}, use {}", safe(v), s.allowed))
}

/// What to set, None to unset, and the marks after it. An option that still has the value the last load
/// set keeps the value before it. Any other value came later, from tmux.conf at a reload, and is the
/// newer one before. An option that is no longer saved gets its value from before back.
fn plan(saved: &Values, live: &Values, was: &Marks) -> (Vec<(String, Option<String>)>, Marks) {
    let (mut set, mut marks) = (Vec::new(), Marks::new());
    let ours = |o: &String| was.get(o).filter(|w| live.get(o) == Some(&w.set));
    for (o, v) in saved {
        let before = ours(o).map_or_else(|| live.get(o).cloned(), |w| w.before.clone());
        marks.insert(o.clone(), Was { set: v.clone(), before });
        if live.get(o) != Some(v) {
            set.push((o.clone(), Some(v.clone())));
        }
    }
    for o in was.keys().filter(|o| !saved.contains_key(*o)) {
        if let Some(w) = ours(o) {
            set.push((o.clone(), w.before.clone()));
        }
    }
    (set, marks)
}

/// The file's place, its folder held against another cockpit command for as long as `held` lives.
struct Place {
    path: PathBuf,
    /// The path as a line shows it.
    name: String,
    held: Result<Option<Held>, String>,
}

/// A folder that is not there has no file either, so there is nothing to hold.
fn place(wait: Duration) -> Result<Place, String> {
    let path = path().ok_or("HOME and XDG_CONFIG_HOME name no folder")?;
    let dir = path.parent().unwrap_or(&path);
    let held = match File::open(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        f => f.and_then(|f| hold(f, libc::LOCK_EX, wait)).map(Some),
    };
    let held = held.map_err(|e| match e.kind() {
        std::io::ErrorKind::WouldBlock => format!("another cockpit command held {} for {} s", shown(dir), wait.as_secs()),
        _ => format!("cannot lock {}: {e}", shown(dir)),
    });
    let name = shown(&path);
    Ok(Place { path, name, held })
}

/// Every global option now, and the mark of the last load.
fn live() -> Result<(Values, Marks), String> {
    // a newline in a value is read as \x1f
    let live: Values = every_global()?.into_iter().map(|(n, v)| (n, v.replace('\u{1f}', "\n"))).collect();
    let was = live.get(MARK).map_or_else(Marks::new, |m| marks(m));
    Ok((live, was))
}

pub(super) fn marks(mark: &str) -> Marks {
    serde_json::from_str(mark).unwrap_or_default()
}

/// The load. Its text is the hint for the user, empty when every saved value counts.
pub fn load() -> Result<String, String> {
    let at = place(Duration::from_secs(1))?;
    let left = match read(&at.path) {
        Ok(saved) => apply(saved, &at.name)?,
        // it changes nothing, not even what an earlier load set
        Err(why) => return Ok(format!("no value in {} counts: {why}\n", at.name)),
    };
    let left = (!left.is_empty()).then(|| format!("left out of {}: {}", at.name, left.join(" · ")));
    // the values were whole all the same, as a write renames a new file over the old one
    let xdg = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|x| !x.is_empty() && !x.starts_with('/'));
    let xdg = xdg.map(|x| format!("XDG_CONFIG_HOME is no full path, {:?}, so cockpit uses ~/.config", safe(&x)));
    let hint: Vec<String> = left.into_iter().chain(at.held.err()).chain(xdg).collect();
    Ok(if hint.is_empty() { String::new() } else { hint.join(" · ") + "\n" })
}

/// Gives tmux the values of the file `name`, and says what it left out.
fn apply(mut saved: Values, name: &str) -> Result<Vec<String>, String> {
    let (live, was) = live()?;
    let mut out = Vec::new();
    saved.retain(|o, v| {
        let why = left_out(o, v);
        out.extend(why.iter().map(|why| format!("{} {why}", crate::pick::clean(o))));
        why.is_none()
    });
    let (mut set, marks) = plan(&saved, &live, &was);
    if marks != was {
        // first: an option set with no mark would pass for tmux.conf's own value
        let mark = serde_json::to_string(&marks).map_err(|e| e.to_string())?;
        set.insert(0, (MARK.into(), (!marks.is_empty()).then_some(mark)));
    }
    let send = |args: &[String]| {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        tmux_write_said(&args).map_err(|e| format!("not every value of {name} was set: {e}"))
    };
    let mut args: Vec<String> = Vec::new();
    for (option, value) in set {
        if args.iter().map(String::len).sum::<usize>() > CALL_MAX {
            send(&args)?;
            args.clear();
        }
        // twice: a name that tmux cuts under load ends only that one (docs/troubleshooting.md)
        for _ in 0..2 {
            if !args.is_empty() {
                args.push(";".into());
            }
            match &value {
                Some(v) => args.extend(["set-option", "-gq", "--", &option, &semi_esc(v.clone())].map(String::from)),
                None => args.extend(["set-option", "-gqu", &option].map(String::from)),
            }
        }
    }
    if !args.is_empty() {
        send(&args)?;
    }
    Ok(out)
}

/// The file's place and its values, for a change of it.
fn open() -> Result<(Place, Values), String> {
    if readonly() {
        return Err("nothing changed: COCKPIT_READONLY is set".into());
    }
    let at = place(Duration::from_secs(2))?;
    if let Err(why) = &at.held {
        return Err(format!("nothing changed: {why}, try again"));
    }
    let saved = read(&at.path).map_err(|why| format!("nothing changed: no value in {} counts: {why}", at.name))?;
    Ok((at, saved))
}

/// The file first, so that a value tmux did not take now counts from the next load on.
fn write(at: Place, saved: Values) -> Result<(), String> {
    let dir = at.path.parent().unwrap_or(&at.path);
    let mut text = serde_json::to_string_pretty(&Saved {
        schema: 1,
        set: saved.clone(),
    })
    .map_err(|e| e.to_string())?;
    text.push('\n');
    if text.len() as u64 > FILE_MAX {
        return Err(format!("nothing changed: {} would be too large", at.name));
    }
    crate::store::replace_file(dir, &dir.join(".settings.json.tmp"), &at.path, text.as_bytes())
        .map_err(|(p, e)| format!("nothing changed: {}: {e}", shown(&p)))?;
    apply(saved, &at.name).map_err(|e| format!("saved, and it counts from the next reload on: {e}"))?;
    Ok(())
}

/// The plugin's own load, by the server, whose environment has its folder, and when it counts then. It
/// takes the lock, so the caller has let go of it.
fn reload() -> Result<&'static str, String> {
    match tmux_write_said(&["run-shell", "exec \"${TMUX_COCKPIT_DIR:?}/cockpit.tmux\""]) {
        Ok(_) => Ok("now"),
        // the server runs it on
        Err(WriteError::Late(_)) => Ok("when the reload ends, which still runs"),
        Err(e) => Err(format!("saved, and it counts from the next reload on: {e}")),
    }
}

/// When a change that this command made counts: the command makes the reload itself.
pub(super) fn counts(when: When, loaded: &str) -> String {
    match when {
        When::Now | When::Reload => loaded.into(),
        later => later.to_string(),
    }
}

/// Why a change was not made.
pub enum No {
    /// The user has to see the whole command first.
    ShowFirst(String),
    Because(String),
}

impl From<String> for No {
    fn from(why: String) -> No {
        No::Because(why)
    }
}

/// `settings set`: one line that says what counts now. `seen` is the caller's word that the user saw the
/// whole value.
pub fn set(option: &str, v: &str, seen: bool) -> Result<String, No> {
    let no = |why: String| No::Because(format!("nothing changed: {} {why}", crate::pick::clean(option)));
    if let Some(why) = left_out(option, v) {
        return Err(no(why));
    }
    let Some(s) = ALL.iter().find(|s| s.option == option) else {
        return Err(no("is no setting of cockpit".into()));
    };
    if s.change == Change::AfterShowing && !seen {
        let why = format!(
            "nothing changed: cockpit runs {} as a command, so show it whole first: {v}",
            s.option
        );
        return Err(No::ShowFirst(why));
    }
    let (at, mut saved) = open()?;
    if matches!(s.allowed, super::Allowed::Key) {
        // what the check would say that it does not say now
        let (mut live, _) = live()?;
        let said = |live: &Values| {
            let set: Vec<_> = live.clone().into_iter().collect();
            let found = super::wrong(&set);
            found.into_iter().map(|f| format!("{} {}", f.option, f.wrong)).collect::<Vec<_>>()
        };
        let before = said(&live);
        live.insert(option.into(), v.into());
        if let Some(why) = said(&live).into_iter().find(|w| !before.contains(w)) {
            return Err(No::Because(format!("nothing changed: {why}")));
        }
    }
    let dir = at.path.parent().unwrap_or(&at.path);
    crate::store::own_leaf(dir, crate::store::euid()).map_err(|e| format!("nothing changed: {e}"))?;
    saved.insert(option.into(), v.into());
    write(at, saved)?;
    let loaded = if s.when == When::Reload { reload()? } else { "now" };
    let v = s.shown(v);
    Ok(format!("{}: {v}. It counts {}.\n", s.name, counts(s.when, loaded)))
}

/// The value `option` has without its saved one, and where that comes from.
pub(super) fn back(option: &str, now: &str, was: &Marks) -> (String, &'static str) {
    let v = match was.get(option) {
        Some(w) if now == w.set => w.before.as_deref(),
        _ => Some(now),
    };
    let s = ALL.iter().find(|s| s.option == option);
    let default = s.map_or("", |s| s.default);
    let v = v.filter(|v| !v.is_empty()).unwrap_or(default);
    (
        s.map_or_else(|| or_unset(v), |s| s.shown(v)),
        if v == default { "default" } else { "tmux.conf" },
    )
}

/// Gives the value `v` of the misspelt option `name` to the setting `option` that it means.
pub(super) fn meant(name: &str, option: &str, v: &str) -> Result<String, No> {
    let said = set(option, v, false)?;
    // the plugin reads it nowhere, so without it only the name in tmux.conf is left
    tmux_write_said(&["set-option", "-gu", name])
        .map_err(|e| No::Because(format!("{said}{} is still set: {e}", crate::pick::clean(name))))?;
    Ok(format!(
        "{said}Take {} out of tmux.conf too, as cockpit never writes that file.\n",
        crate::pick::clean(name)
    ))
}

/// One saved value, and what a reset gives in its place.
pub(super) struct Undo {
    pub option: String,
    pub saved: String,
    pub then: String,
    /// `default` or `tmux.conf`.
    pub from: &'static str,
}

/// What a reset of all would change.
pub(super) fn undo() -> Result<Vec<Undo>, String> {
    let at = place(Duration::ZERO)?;
    let saved = read(&at.path).map_err(|why| format!("no value in {} counts: {why}", at.name))?;
    let (live, was) = live()?;
    let one = |(o, v): (&String, &String)| {
        let (then, from) = back(o, live.get(o).map_or("", String::as_str), &was);
        Undo {
            option: o.clone(),
            saved: ALL.iter().find(|s| s.option == o).map_or_else(|| safe(v), |s| s.shown(v)),
            then,
            from,
        }
    };
    Ok(saved.iter().map(one).collect())
}

/// `settings reset` with no option: [`undo`], a line each, by tabs.
pub fn changed() -> Result<String, String> {
    let line = |u: Undo| format!("{}\t{}\t{}\t{}\n", crate::pick::clean(&u.option), u.saved, u.then, u.from);
    Ok(undo()?.into_iter().map(line).collect())
}

/// `settings reset` of the options named, all or none of them.
pub fn reset(options: &[String]) -> Result<String, String> {
    let (at, mut saved) = open()?;
    if let Some(o) = options.iter().find(|o| !saved.contains_key(*o)) {
        return Err(format!("nothing changed: {} has no saved value", crate::pick::clean(o)));
    }
    let (live, was) = live()?;
    saved.retain(|o, _| !options.contains(o));
    write(at, saved)?;
    // the load gives an unset colour its default, and what else counts by a load
    let loaded = reload()?;
    let one = |o: &String| {
        let (then, from) = back(o, live.get(o).map_or("", String::as_str), &was);
        let s = ALL.iter().find(|s| s.option == o);
        let when = s.map_or(loaded.into(), |s| counts(s.when, loaded));
        let name = s.map_or_else(|| crate::pick::clean(o), |s| s.name.into());
        let whose = if from == "default" {
            "the default"
        } else {
            "the value of tmux.conf"
        };
        format!("{name}: back to {whose}, {then}. It counts {when}.")
    };
    Ok(match options {
        [o] => one(o) + "\n",
        _ => format!("{} settings are back to the value of tmux.conf or the default.\n", options.len()),
    })
}

/// Where a value comes from. Its texts are [`safe`].
pub(super) enum Source {
    Default,
    Conf,
    /// The settings file, and what tmux.conf says when that is another value.
    Screen(Option<String>),
    /// tmux.conf or a later command, and what the settings file says.
    Later(String),
}

impl Source {
    /// For a column of a list.
    pub(super) fn short(&self) -> &'static str {
        match self {
            Source::Default => "default",
            Source::Conf | Source::Later(_) => "tmux.conf",
            Source::Screen(_) => "this screen",
        }
    }

    /// In full, and empty for a default.
    pub(super) fn said(&self) -> String {
        match self {
            Source::Default => String::new(),
            Source::Conf => "from tmux.conf".into(),
            Source::Screen(None) => "from the screen".into(),
            Source::Screen(Some(conf)) => format!("from the screen, tmux.conf says {conf}"),
            Source::Later(saved) => format!("from tmux.conf after the load, the screen says {saved}"),
        }
    }
}

pub(super) fn source(s: &Setting, now: &str, was: &Marks) -> Source {
    match was.get(s.option) {
        Some(w) if w.set == now => Source::Screen(match &w.before {
            Some(b) if !b.is_empty() && b != s.default && b != now => Some(s.shown(b)),
            _ => None,
        }),
        Some(w) => Source::Later(s.shown(&w.set)),
        None if !now.is_empty() && now != s.default => Source::Conf,
        None => Source::Default,
    }
}
