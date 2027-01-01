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
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    schema: u32,
    set: Values,
}

/// The option that says what the last load set.
pub(crate) const MARK: &str = "@cockpit_saved";
pub(super) const FILE_MAX: u64 = 64 * 1024;
/// The bytes after which a tmux call takes no more values: it refuses one of about 16 KB.
const CALL_MAX: usize = 4000;
/// So that the mark, which holds each value twice, fits in one call.
const VALUE_MAX: usize = 1000;

/// What a load set for one option, and the value before it: tmux.conf's, or None when it was unset.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub(super) struct Was {
    pub(super) set: String,
    before: Option<String>,
}
pub(super) type Marks = BTreeMap<String, Was>;
pub(super) type Values = BTreeMap<String, String>;

/// The variables that say where the file is.
const PLACES: [&str; 2] = ["XDG_CONFIG_HOME", "HOME"];

fn path(vars: &[String]) -> Result<PathBuf, String> {
    let var = |i: usize| vars.get(i).map(String::as_str);
    let config = crate::store::xdg_dir(var(0), var(1), ".config").ok_or("HOME and XDG_CONFIG_HOME name no folder")?;
    Ok(config.join("tmux-cockpit/settings.json"))
}

/// The file that the server's load reads: a command's own shell can have another folder.
fn servers() -> Result<PathBuf, String> {
    path(&crate::data::passed_on(&PLACES)?)
}

/// Why nothing in a file or folder counts that another user can change, or None.
fn others(m: &std::fs::Metadata) -> Option<&'static str> {
    if m.uid() != crate::store::euid() {
        Some("another user owns")
    } else if m.mode() & 0o022 != 0 {
        Some("other users can write")
    } else {
        None
    }
}

/// The file's values, none when there is no file. Err says why nothing in it counts: a value there can be
/// a command cockpit runs, so only a file that this user alone can write is read.
fn read(at: &Place) -> Result<Values, String> {
    if let Some(why) = at.open {
        return Err(format!("{why} its folder: chmod go-w"));
    }
    let (f, m) = match crate::store::open_unfollowed(&at.path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Err("it is a link".into()),
        opened => opened.map_err(|e| e.to_string())?,
    };
    if !m.is_file() || m.len() > FILE_MAX {
        return Err("it is not a small regular file".into());
    }
    if let Some(why) = others(&m) {
        return Err(format!("{why} it: chmod 600"));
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
pub(super) fn left_out(option: &str, v: &str) -> Option<String> {
    if option == super::RETIRED.0 {
        return Some(format!("does nothing any more: {}", super::retired()));
    }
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
/// newer one before. An option that is no longer saved gets its value from before back, and a colour that had
/// none its default: the bar draws an unset one in the terminal's own until a load is done.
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
            let colour = || ALL.iter().find(|s| s.option == o && o.starts_with("@thm_"));
            let then = w.before.clone().or_else(|| colour().map(|s| s.default.into()));
            set.push((o.clone(), then));
        }
    }
    (set, marks)
}

/// The file's place, its folder held against another cockpit command for as long as `held` lives.
pub(crate) struct Place {
    path: PathBuf,
    /// The path as a line shows it.
    name: String,
    held: Result<Option<Held>, String>,
    /// Why the folder is open to another user, by [`others`].
    open: Option<&'static str>,
}

/// A folder that is not there has no file either, so there is nothing to hold.
fn place(path: PathBuf, wait: Duration) -> Result<Place, String> {
    let dir = path.parent().unwrap_or(&path);
    let mut open = None;
    let held = match File::open(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        f => f
            .and_then(|f| {
                open = others(&f.metadata()?);
                hold(f, libc::LOCK_EX, wait)
            })
            .map(Some),
    };
    let held = held.map_err(|e| match e.kind() {
        std::io::ErrorKind::WouldBlock => format!("another cockpit command held {} for {} s", shown(dir), wait.as_secs()),
        _ => format!("cannot lock {}: {e}", shown(dir)),
    });
    let name = shown(&path);
    Ok(Place { path, name, held, open })
}

/// The options that [`every_global`] gave, which reads a newline in a value as \x1f.
fn values(read: Vec<(String, String)>) -> Values {
    read.into_iter().map(|(n, v)| (n, v.replace('\u{1f}', "\n"))).collect()
}

/// What a screen showed: every option as it was read, the marks among them, and the saved values.
pub struct Saw {
    pub(super) live: Values,
    pub(super) was: Marks,
    /// Or why no value of the file counts.
    pub(super) saved: Result<Values, String>,
}

/// What a screen shows that read the options `set`.
pub(super) fn saw(set: Vec<(String, String)>) -> Saw {
    let saved = servers().and_then(|path| place(path, Duration::ZERO)).and_then(|at| read(&at));
    let live = values(set);
    Saw {
        was: marks_in(&live),
        saved,
        live,
    }
}

/// Why nothing is written: one of `options` is not what the user [`Saw`], as another client changed it. For a
/// `reset` that is the value it goes back to as well.
fn moved<'a>(
    saw: Option<&Saw>,
    now: (&Values, &Marks, &Values),
    mut options: impl Iterator<Item = &'a str>,
    reset: bool,
) -> Option<String> {
    let saw = saw?;
    let (live, was, saved) = now;
    let to = |o: &str, live: &Values, was: &Marks| back(o, live.get(o).map_or("", String::as_str), was).0;
    let (o, how) = options.find_map(|o| {
        let how = if saw.live.get(o) != live.get(o) {
            "has another value".into()
        } else if saw.saved.as_ref().map_or(None, |s| s.get(o)) != saved.get(o) {
            let v = saved.get(o).map_or_else(|| "nothing".into(), |v| format!("{:?}", safe(v)));
            format!("has {v} saved in the settings file")
        } else if reset && to(o, &saw.live, &saw.was) != to(o, live, was) {
            format!("goes back to {}", to(o, live, was))
        } else {
            return None;
        };
        Some((o, how))
    })?;
    let setting = ALL.iter().find(|s| s.option == o);
    let name = setting.map_or_else(|| crate::pick::clean(o), |s| s.name.into());
    Some(format!("nothing changed: {name} {how} by now, so look at it first"))
}

/// Every global option now, and the mark of the last load.
pub(super) fn live() -> Result<(Values, Marks), String> {
    let live = values(every_global()?);
    let was = marks_in(&live);
    Ok((live, was))
}

fn marks_in(live: &Values) -> Marks {
    live.get(MARK).map_or_else(Marks::new, |m| marks(m))
}

pub(super) fn marks(mark: &str) -> Marks {
    serde_json::from_str(mark).unwrap_or_default()
}

/// The load. Its text is the hint for the user, empty when every saved value counts.
pub fn load() -> Result<String, String> {
    // it runs as a job of the server, so its own environment is the server's
    let at = place(path(&PLACES.map(|n| std::env::var(n).unwrap_or_default()))?, Duration::from_secs(1))?;
    let left = match read(&at) {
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

/// Takes the values that do not count out of `saved`, and says why, a text each.
fn leave_out(saved: &mut Values) -> Vec<String> {
    let mut out = Vec::new();
    saved.retain(|o, v| {
        let why = left_out(o, v);
        out.extend(why.iter().map(|why| format!("{} {why}", crate::pick::clean(o))));
        why.is_none()
    });
    out
}

/// The two settings on one key that tmux would have with `saved` in the file and does not have now. A key
/// that comes back may be another's by now.
fn clash(saved: &Values, live: &Values, was: &Marks) -> Option<super::Clash> {
    let mut saved = saved.clone();
    leave_out(&mut saved);
    let said = |all: &Values| super::clashes(&|o| all.get(o).map_or("", String::as_str));
    let mut then = live.clone();
    for (o, v) in plan(&saved, live, was).0 {
        match v {
            Some(v) => then.insert(o, v),
            None => then.remove(&o),
        };
    }
    let before = said(live);
    said(&then).into_iter().find(|(this, other, k)| {
        let same = |(a, b, held): &super::Clash| held == k && ((a, b) == (this, other) || (b, a) == (this, other));
        !before.iter().any(same)
    })
}

/// The line that refuses a change for its [`clash`].
fn no_clash(saved: &Values, live: &Values, was: &Marks) -> Result<(), String> {
    clash(saved, live, was).map_or(Ok(()), |(option, other, k)| {
        Err(format!("nothing changed: {option} {}", super::on_one_key(other, &k)))
    })
}

/// The two settings on one key that `new` would bring to what [`Saw`] holds, its saved values `saved`.
pub(super) fn clash_with(saw: &Saw, saved: &Values, new: &Values) -> Option<super::Clash> {
    let mut saved = saved.clone();
    saved.extend(new.clone());
    clash(&saved, &saw.live, &saw.was)
}

/// Gives tmux the values of the file `name`, and says what it left out.
fn apply(mut saved: Values, name: &str) -> Result<Vec<String>, String> {
    let (live, was) = live()?;
    let out = leave_out(&mut saved);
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
    let recoloured = set.iter().any(|(option, _)| option.starts_with("@thm_"));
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
    if recoloured {
        // tmux keeps the colours it worked out for its theme slots until one of them is written (#3188). Adding
        // an empty text to one is such a write, and it keeps the text, also a user's own.
        for _ in 0..2 {
            args.extend([";", "set-option", "-saq", "dark-theme-black", ""].map(String::from));
        }
    }
    if !args.is_empty() {
        send(&args)?;
    }
    Ok(out)
}

/// The file's place and its values, for a change of it. `make` makes its folder first, so that there is one
/// to hold.
fn open(make: bool) -> Result<(Place, Values), String> {
    if readonly() {
        return Err("nothing changed: COCKPIT_READONLY is set".into());
    }
    let path = servers().map_err(|why| format!("nothing changed: {why}"))?;
    if make && let Some(dir) = path.parent() {
        let made = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir);
        made.map_err(|e| format!("nothing changed: cannot make {}: {e}", shown(dir)))?;
    }
    let at = place(path, Duration::from_secs(2))?;
    if let Err(why) = &at.held {
        return Err(format!("nothing changed: {why}, try again"));
    }
    let saved = read(&at).map_err(|why| format!("nothing changed: no value in {} counts: {why}", at.name))?;
    Ok((at, saved))
}

const POOL: &str = "@cockpit_pool";

/// The settings file, held against a change, once its values are known to count. None when nothing is saved.
pub(crate) fn held() -> Result<(Place, Option<PathBuf>), String> {
    let (at, _) = open(false)?;
    let file = at.path.is_file().then(|| at.path.clone());
    Ok((at, file))
}

/// The settings file's `text` with the account `to` in place of `from` in its pool, and no other byte changed.
pub(crate) fn moved_pool(text: &str, from: &str, to: &str) -> Option<String> {
    let mut want: Saved = serde_json::from_str(text).ok()?;
    let pool = want.set.get_mut(POOL)?;
    *pool = crate::data::accounts::rename::moved_name(pool, from, to)?;
    let value = text.find(&format!("\"{POOL}\""))? + POOL.len() + 2;
    let open = value + text[value..].find('"')? + 1;
    let close = open + text[open..].find('"')?;
    let names = crate::data::accounts::rename::moved_name(&text[open..close], from, to);
    let now = names.map(|n| format!("{}{n}{}", &text[..open], &text[close..]));
    // a file that is not written as cockpit writes it is written again
    let same = |t: &String| serde_json::from_str::<Saved>(t).is_ok_and(|s| s.set == want.set);
    now.filter(same).or_else(|| self::text(want.set).ok())
}

/// [`MARK`]'s value `mark` after the same change.
pub(crate) fn moved_mark(mark: &str, from: &str, to: &str) -> Option<String> {
    let mut all = marks(mark);
    let pool = all.get_mut(POOL)?;
    pool.set = crate::data::accounts::rename::moved_name(&pool.set, from, to)?;
    serde_json::to_string(&all).ok()
}

/// The text of a file with `set`.
pub(super) fn text(set: Values) -> Result<String, String> {
    let text = serde_json::to_string_pretty(&Saved { schema: 1, set });
    text.map(|t| t + "\n").map_err(|e| e.to_string())
}

/// The file first, so that a value tmux did not take now counts from the next load on. Gives what to add to
/// the answer, mostly nothing.
fn write(at: Place, saved: Values) -> Result<String, String> {
    let dir = at.path.parent().unwrap_or(&at.path);
    let text = text(saved.clone())?;
    if text.len() as u64 > FILE_MAX {
        return Err(format!("nothing changed: {} would be too large", at.name));
    }
    let note = match crate::store::replace_file(dir, &dir.join(".settings.json.tmp"), &at.path, text.as_bytes()) {
        Ok(()) => String::new(),
        // the folder's own sync comes last, with the new file in place
        Err((p, e)) if p == dir => format!(" The disk did not confirm the write, so a crash can undo it: {e}."),
        Err((p, e)) => return Err(format!("nothing changed: {}: {e}", shown(&p))),
    };
    apply(saved, &at.name).map_err(|e| format!("saved, and it counts from the next reload on: {e}.{note}"))?;
    Ok(note)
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

pub(super) const POLL: &str = "@cockpit_bg_poll";

/// Whether `s` counts only after a load: a load alone reads it, or the background check, which was `poll`, ended.
fn needs_load(s: &Setting, poll: &str) -> bool {
    s.when == When::Reload || s.option == POLL && poll == "off"
}

/// Has the poller read its options now, whatever wait it is in. The server runs it, as its environment has the
/// poller's folder.
fn wake() -> bool {
    tmux_write_said(&["run-shell", "#{@cockpit_tui_cmd} poke >/dev/null 2>&1"]).is_ok()
}

/// When a change of `s` counts, `loaded` by the reload or the poke that comes with it, if any. The background check is `poll`
/// before it.
pub(super) fn counts(s: &Setting, loaded: Option<&str>, poll: &str) -> String {
    match (s.when, loaded) {
        (When::Now, loaded) => loaded.unwrap_or("now").into(),
        // the poller makes the timed saves, and off ended it
        _ if s.option == "@cockpit_layout_interval" && poll == "off" => "once the background check is on".into(),
        (_, Some(loaded)) if s.when == super::CHECK || needs_load(s, poll) => loaded.into(),
        (later, _) => later.to_string(),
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

/// The line that says why `v` is no value to save for `option`, or None.
pub(super) fn not_taken(option: &str, v: &str) -> Option<String> {
    left_out(option, v).map(|why| format!("nothing changed: {} {why}", crate::pick::clean(option)))
}

/// `settings set`: one line that says what counts now. `seen` is the caller's word that the user saw the
/// whole value. `saw` is what the screen showed: see [`moved`].
pub fn set(option: &str, v: &str, seen: bool, saw: Option<&Saw>) -> Result<String, No> {
    give(option, v, seen, saw, None)
}

/// [`set`], for the value of the misspelt option `from` when there is one.
fn give(option: &str, v: &str, seen: bool, saw: Option<&Saw>, from: Option<&str>) -> Result<String, No> {
    if let Some(why) = not_taken(option, v) {
        return Err(No::Because(why));
    }
    let Some(s) = ALL.iter().find(|s| s.option == option) else {
        return Err(No::Because(format!(
            "nothing changed: {} is no setting of cockpit",
            crate::pick::clean(option)
        )));
    };
    if s.change == Change::AfterShowing && !seen {
        let why = format!(
            "nothing changed: cockpit runs {} as a command, so show it whole first: {v}",
            s.option
        );
        return Err(No::ShowFirst(why));
    }
    let (at, mut saved) = open(true)?;
    let (live, was) = live()?;
    if let Some(why) = moved(saw, (&live, &was, &saved), from.into_iter().chain([option]), false) {
        return Err(No::Because(why));
    }
    saved.insert(option.into(), v.into());
    no_clash(&saved, &live, &was)?;
    Ok(change(at, saved, &live, &[(s, v)])?)
}

/// Writes `saved`, in which `new` are the changes, and makes them count: a line for each.
fn change(at: Place, saved: Values, live: &Values, new: &[(&Setting, &str)]) -> Result<String, String> {
    let note = write(at, saved)?;
    let poll = live.get(POLL).map_or("", String::as_str);
    let any = |is: &dyn Fn(&Setting) -> bool| new.iter().any(|(s, _)| is(s));
    let loaded = if any(&|s| needs_load(s, poll)) { Some(reload()?) } else { None };
    let woke = any(&|s| s.when == super::CHECK) && wake();
    let after = new.iter().find(|(s, _)| s.option == POLL).map_or(poll, |(_, v)| *v);
    let line = |(s, v): &(&Setting, &str)| {
        let loaded = if s.when == super::CHECK && woke {
            loaded.or(Some("now"))
        } else {
            loaded
        };
        // the timed save goes by the background check after the change, the check itself by the one before it
        let poll = if s.option == POLL { poll } else { after };
        format!("{}: {}. It counts {}.", s.name, s.shown(v), counts(s, loaded, poll))
    };
    Ok(new.iter().map(line).collect::<Vec<_>>().join("\n") + &note + "\n")
}

/// The changes of an import, all or none. `saw` is what the list was made from.
pub(super) fn take(new: &[(&'static Setting, String)], saw: &Saw) -> Result<String, String> {
    let (at, mut saved) = open(true)?;
    let (live, was) = live()?;
    // the value itself too: a key or an account can be gone since the list was made
    let why = moved(Some(saw), (&live, &was, &saved), new.iter().map(|(s, _)| s.option), false);
    if let Some(why) = why.or_else(|| new.iter().find_map(|(s, v)| not_taken(s.option, v))) {
        return Err(why);
    }
    saved.extend(new.iter().map(|(s, v)| (s.option.into(), v.clone())));
    no_clash(&saved, &live, &was)?;
    let new: Vec<_> = new.iter().map(|(s, v)| (*s, v.as_str())).collect();
    change(at, saved, &live, &new)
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

/// Gives the value `v` of the misspelt option `name` to the setting `option` that it means. The user saw it whole.
pub(super) fn meant(name: &str, option: &str, v: &str, saw: &Saw) -> Result<String, No> {
    let said = give(option, v, true, Some(saw), Some(name))?;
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
    let at = place(servers()?, Duration::ZERO)?;
    let saved = read(&at).map_err(|why| format!("no value in {} counts: {why}", at.name))?;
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

/// `settings reset` of the options named, all or none of them. `saw` is as for [`set`].
pub fn reset(options: &[String], saw: Option<&Saw>) -> Result<String, String> {
    let (at, mut saved) = open(false)?;
    if let Some(o) = options.iter().find(|o| !saved.contains_key(*o)) {
        return Err(format!("nothing changed: {} has no saved value", crate::pick::clean(o)));
    }
    let (live, was) = live()?;
    if let Some(why) = moved(saw, (&live, &was, &saved), options.iter().map(String::as_str), true) {
        return Err(why);
    }
    saved.retain(|o, _| !options.contains(o));
    no_clash(&saved, &live, &was)?;
    let poll = live.get(POLL).map_or("", String::as_str);
    let note = write(at, saved)?;
    // what counts by a load only
    let loaded = reload()?;
    let polled = |o: &String| ALL.iter().any(|s| s.option == o && s.when == super::CHECK);
    let woke = !options.iter().any(polled) || wake();
    let one = |o: &String| {
        let (then, from) = back(o, live.get(o).map_or("", String::as_str), &was);
        let s = ALL.iter().find(|s| s.option == o);
        let when = s.map_or(loaded.into(), |s| counts(s, woke.then_some(loaded), poll));
        let name = s.map_or_else(|| crate::pick::clean(o), |s| s.name.into());
        let whose = if from == "default" {
            "the default"
        } else {
            "the value of tmux.conf"
        };
        format!("{name}: back to {whose}, {then}. It counts {when}.")
    };
    Ok(match options {
        [o] => format!("{}{note}\n", one(o)),
        _ => format!(
            "{} settings are back to the value of tmux.conf or the default.{note}\n",
            options.len()
        ),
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
    /// Empty for a default.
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
