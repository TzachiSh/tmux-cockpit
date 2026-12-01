//! `cockpit-tui layout save|list|pinned|plan|restore` (#1691): the tmux layout as one JSON file per
//! save, under `$XDG_STATE_HOME/tmux-cockpit/layouts`. A save keeps each session's windows and
//! their layout, and each pane's folder, name and what it runs when that is Claude Code (its
//! session id, account, start folder and the flags to pass again) or ssh (its argv); `plan`
//! previews a restore of one, and `restore` makes what is missing (module `restore`).
//! docs/tui.md, "Layout saves".
use crate::data::{LayoutPane, Runs};
use crate::store::{Held, create_file, euid, hold, own_dir, present_dir, shown, xdg_dir};
use serde_json::{Value, json};
use std::fs::{DirBuilder, File};
use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod restore;

const USAGE: &str = "usage: cockpit-tui layout save
       cockpit-tui layout list
       cockpit-tui layout pinned
       cockpit-tui layout plan <save>|latest
       cockpit-tui layout restore <save>|latest";
const SCHEMA: u64 = 4;
/// The saves kept when `@cockpit_layout_keep` is unset.
const KEEP: usize = 50;
/// The largest save read back. 100 windows come to under 100 KB.
const SAVE_MAX: u64 = 4 << 20;
/// What made a save, in its name and its `trigger`: `cockpit-tui layout save` run by hand. The
/// saves on events and on a timer come with #1691's task 6.
const TRIGGER: &str = "manual";
/// How long a save or the list waits while another save holds the folder.
const LOCK_WAIT: Duration = Duration::from_secs(2);
/// The server's start and the kept count, in one display-message.
const SERVER_FMT: &str = "#{start_time}\u{1f}#{@cockpit_layout_keep}";

/// What a command reads from outside. [`main`] hands it the real ones, a test its own.
trait World {
    fn var(&self, name: &str) -> Option<String>;
    /// A tmux read ([`crate::data::tmux_said`]): its output, or tmux's words.
    fn tmux(&self, args: &[&str]) -> Result<String, String>;
    /// Every pane off one list-panes, and how many rows it left out; `Err` names the read
    /// that failed.
    fn panes(&self) -> Result<(Vec<LayoutPane>, usize), String>;
    fn now(&self) -> SystemTime;
    /// The pane that runs Claude Code session `id` now ([`crate::resume::running`]).
    fn running(&self, id: &str) -> Result<Option<String>, String>;
    /// `Ok` when a tmux server answers; `Err` says no server runs, or what tmux said.
    fn server_up(&self) -> Result<(), String>;
    /// A tmux write ([`crate::data::tmux_write_said`]): its output, or tmux's words.
    fn write(&self, args: &[&str]) -> Result<String, String>;
    /// `COCKPIT_READONLY` ([`crate::data::readonly`]).
    fn readonly(&self) -> bool;
    /// The program that runs Claude Code: `COCKPIT_CLAUDE` when set
    /// ([`crate::panel::request::claude_path`]).
    fn claude(&self) -> String;
    /// Pane `pane`'s `@cockpit_session`, which Claude Code's SessionStart hook sets
    /// (`scripts/lib/hook.sh` `save_session`); `None` when the pane is not there ([`pane_answer`]),
    /// `Err` tmux's words when it answered nothing.
    fn pane_session(&self, pane: &str) -> Result<Option<String>, String>;
    fn sleep(&self, d: Duration);
    /// One progress line, on stderr: stdout is the report.
    fn progress(&self, line: &str);
}

struct Os;

impl World for Os {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn tmux(&self, args: &[&str]) -> Result<String, String> {
        crate::data::tmux_said(args)
    }

    fn panes(&self) -> Result<(Vec<LayoutPane>, usize), String> {
        crate::data::layout_panes().map_err(String::from)
    }

    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn running(&self, id: &str) -> Result<Option<String>, String> {
        crate::resume::running(id).map_err(String::from)
    }

    fn server_up(&self) -> Result<(), String> {
        up(crate::data::tmux_said(&["list-sessions", "-F", "#{session_id}"]))
    }

    fn write(&self, args: &[&str]) -> Result<String, String> {
        crate::data::tmux_write_said(args)
    }

    fn readonly(&self) -> bool {
        crate::data::readonly()
    }

    fn claude(&self) -> String {
        crate::panel::request::claude_path()
    }

    fn pane_session(&self, pane: &str) -> Result<Option<String>, String> {
        let said = crate::data::tmux_said(&["display-message", "-p", "-t", pane, "#{pane_id}\u{1f}#{@cockpit_session}"])?;
        Ok(pane_answer(pane, &said))
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }

    fn progress(&self, line: &str) {
        eprintln!("{line}");
    }
}

/// The `@cockpit_session` in `said`, `display-message`'s `#{pane_id}\037#{@cockpit_session}` for
/// pane `pane`, or `None` when another pane or none answered: tmux takes `-t` quietly there, so
/// a pane that closed answers an empty line and exit 0, not an error (`basket.rs`, the same
/// check).
fn pane_answer(pane: &str, said: &str) -> Option<String> {
    let (id, session) = said.trim_end_matches('\n').split_once('\u{1f}')?;
    (id == pane).then(|| session.to_string())
}

/// What [`World::server_up`] says when no tmux server runs.
const NO_SERVER: &str = "no tmux server running";

/// What a `list-sessions` that answered `said` tells of the server: up, none, or what tmux said.
fn up(said: Result<String, String>) -> Result<(), String> {
    use crate::data::UNREACHABLE;
    match said {
        Ok(_) => Ok(()),
        Err(said) if crate::data::no_server(&said) => Err(NO_SERVER.into()),
        Err(said) if said.starts_with(UNREACHABLE) => Err(said),
        Err(said) => Err(format!("{UNREACHABLE}: {said}")),
    }
}

/// A tmux server with nothing on it, for the picker's plan when no server runs (#1691 task 5): no
/// pane, and no conversation running. A restore then makes every pane, as it does once `tm`
/// has started the server. The rest is the world it wraps.
struct Serverless<'a>(&'a dyn World);

impl World for Serverless<'_> {
    fn var(&self, name: &str) -> Option<String> {
        self.0.var(name)
    }
    fn tmux(&self, args: &[&str]) -> Result<String, String> {
        self.0.tmux(args)
    }
    fn panes(&self) -> Result<(Vec<LayoutPane>, usize), String> {
        Ok((Vec::new(), 0))
    }
    fn now(&self) -> SystemTime {
        self.0.now()
    }
    fn running(&self, _id: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn server_up(&self) -> Result<(), String> {
        Ok(())
    }
    fn write(&self, args: &[&str]) -> Result<String, String> {
        self.0.write(args)
    }
    fn readonly(&self) -> bool {
        self.0.readonly()
    }
    fn claude(&self) -> String {
        self.0.claude()
    }
    fn pane_session(&self, _pane: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn sleep(&self, d: Duration) {
        self.0.sleep(d);
    }
    fn progress(&self, line: &str) {
        self.0.progress(line);
    }
}

/// One save as `layout list` and the picker list it (#1691 task 5).
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub name: String,
    pub trigger: String,
    /// When it was made, in ms since the epoch.
    pub ms: u64,
    /// Its sessions, windows, panes, Claude panes and ssh panes; `Err` says why it cannot be
    /// read.
    pub counts: Result<[usize; 5], String>,
}

pub use restore::Report;

/// The saves, newest first, and the time now in ms: what the picker lists.
pub fn listed() -> Result<(Vec<Listed>, u64), String> {
    listed_in(&Os)
}

/// What the picker's preview shows for save `name`: `layout plan`'s lines for it on the live
/// server, or with no server running, against none.
pub fn plan_text(name: &str) -> Result<String, String> {
    plan_text_in(&Os, name)
}

/// The picker's `s`: `layout save`'s line, `saved …` or `same as …`.
pub fn save_now() -> Result<String, String> {
    save(&Os)
}

/// The last restore's report, `None` when no restore kept one.
pub fn last_report() -> Result<Option<Report>, String> {
    last_report_in(&Os)
}

/// A save's counts as `layout list` says them.
pub fn summary_of(n: &[usize; 5]) -> String {
    let [s, w, p, c, h] = n;
    format!("{s} sessions, {w} windows, {p} panes ({c} claude, {h} ssh)")
}

/// Every save, newest first, and the time now in ms. Under the folder's shared lock, as a save
/// writes and prunes under its own.
fn listed_in(w: &dyn World) -> Result<(Vec<Listed>, u64), String> {
    let dir = dir(w)?;
    if !present_dir(&dir, euid())? {
        return Ok((Vec::new(), now_ms(w)?));
    }
    let _held = lock(&dir, libc::LOCK_SH)?;
    let now = now_ms(w)?;
    let mut out = Vec::new();
    for name in saves(&dir)?.iter().rev() {
        let Some((ms, trigger)) = save_name(name) else { continue };
        let counts = read_save(&dir.join(name)).map(|v| counts(&v["sessions"]));
        out.push(Listed {
            name: name.clone(),
            trigger: trigger.to_string(),
            ms,
            counts,
        });
    }
    Ok((out, now))
}

fn plan_text_in(w: &dyn World, name: &str) -> Result<String, String> {
    let plan = match w.server_up() {
        Err(why) if why == NO_SERVER => restore::plan(&Serverless(w), name)?,
        _ => restore::plan(w, name)?,
    };
    Ok(restore::plan_lines(&plan))
}

fn last_report_in(w: &dyn World) -> Result<Option<Report>, String> {
    let dir = dir(w)?;
    if !present_dir(&dir, euid())? {
        return Ok(None);
    }
    restore::report(&dir)
}

#[derive(Debug, PartialEq)]
enum Fail {
    Usage,
    Refused(String),
}

impl From<String> for Fail {
    fn from(why: String) -> Fail {
        Fail::Refused(why)
    }
}

#[derive(Debug, PartialEq)]
enum Cmd {
    Save,
    List,
    Pinned,
    Plan(String),
    Restore(String),
}

/// `cockpit-tui layout ...`: exit 0 done, 1 refused with one line on stderr, 2 usage; a restore
/// 3 when some panes failed and 4 when every pane to restore did.
pub fn main(args: &[String]) -> i32 {
    match run(args, &Os, &mut io::stdout().lock()) {
        Ok(code) => code,
        Err(Fail::Usage) => {
            eprintln!("{USAGE}");
            2
        }
        Err(Fail::Refused(why)) => {
            eprintln!("cockpit-tui: layout: {why}");
            1
        }
    }
}

fn parse(args: &[String]) -> Result<Cmd, Fail> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a[..] {
        ["save"] => Ok(Cmd::Save),
        ["list"] => Ok(Cmd::List),
        ["pinned"] => Ok(Cmd::Pinned),
        ["plan", save] => Ok(Cmd::Plan(save.to_string())),
        ["restore", save] => Ok(Cmd::Restore(save.to_string())),
        _ => Err(Fail::Usage),
    }
}

/// The exit code: 0, or a restore's 3 (some panes failed) or 4 (every pane to restore did).
fn run(args: &[String], w: &dyn World, out: &mut dyn Write) -> Result<i32, Fail> {
    let (line, code) = match parse(args)? {
        Cmd::Save => (save(w)?, 0),
        Cmd::List => (list(w)?, 0),
        Cmd::Pinned => (pinned_line(w)?, 0),
        Cmd::Plan(save) => (restore::plan_lines(&restore::plan(w, &save)?), 0),
        Cmd::Restore(save) => restore::restore(w, &save)?,
    };
    out.write_all(line.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|e| format!("cannot print: {e}"))?;
    Ok(code)
}

/// `$XDG_STATE_HOME/tmux-cockpit/layouts`, else under `$HOME/.local/state`, by [`xdg_dir`].
fn dir(w: &dyn World) -> Result<PathBuf, String> {
    let base = xdg_dir(w.var("XDG_STATE_HOME").as_deref(), w.var("HOME").as_deref(), ".local/state");
    Ok(base
        .ok_or("no absolute XDG_STATE_HOME or HOME to keep saves under")?
        .join("tmux-cockpit/layouts"))
}

/// How a save or a plan names the `n` live rows the read left out.
fn left_out_rows(n: usize) -> String {
    match n {
        1 => "left out 1 pane whose row did not parse".into(),
        n => format!("left out {n} panes whose rows did not parse"),
    }
}

/// The server's start in seconds and the count of saves to keep.
fn server(w: &dyn World) -> Result<(u64, usize), String> {
    let out = w
        .tmux(&["display-message", "-p", SERVER_FMT])
        .map_err(|_| "tmux is not reachable")?;
    let (start, keep) = out
        .trim_end_matches('\n')
        .split_once('\u{1f}')
        .ok_or("tmux answered no server start")?;
    let start = start.parse().map_err(|_| format!("tmux answered '{start}' for the server start"))?;
    let keep = match keep {
        "" => KEEP,
        k => match k.parse::<usize>() {
            Ok(n) if n > 0 => n,
            _ => return Err(format!("@cockpit_layout_keep is '{k}': a whole number of saves, 1 or more")),
        },
    };
    Ok((start, keep))
}

/// A save's file name: its time in ms since the epoch, 13 digits so names sort by time, and
/// its trigger. `None` for any other name in the folder.
fn save_name(name: &str) -> Option<(u64, &str)> {
    let (ms, rest) = name.split_once('-')?;
    let trigger = rest.strip_suffix(".json")?;
    if ms.len() != 13 || !ms.bytes().all(|b| b.is_ascii_digit()) || trigger != TRIGGER {
        return None;
    }
    Some((ms.parse().ok()?, trigger))
}

/// The saves in `dir`, oldest first.
fn saves(dir: &Path) -> Result<Vec<String>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", shown(dir)))?;
    let mut names: Vec<String> = rd
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| save_name(n).is_some())
        .collect();
    names.sort();
    Ok(names)
}

fn read_save(path: &Path) -> Result<Value, String> {
    let body = crate::board::read_small(path, SAVE_MAX)?;
    let v: Value = serde_json::from_str(&body).map_err(|e| format!("not JSON: {e}"))?;
    match v["schema_version"].as_u64() {
        Some(SCHEMA) => Ok(v),
        other => Err(format!(
            "schema_version {} is not {SCHEMA}",
            other.map_or("none".into(), |n| n.to_string())
        )),
    }
}

/// The panes in tmux's order, grouped by session and window.
fn sessions(panes: &[LayoutPane]) -> Value {
    let mut out: Vec<Value> = Vec::new();
    for p in panes {
        let new_session = out.last().is_none_or(|s| s["name"] != p.session.as_str());
        if new_session {
            out.push(json!({ "name": p.session, "windows": [] }));
        }
        let Some(windows) = out.last_mut().and_then(|s| s["windows"].as_array_mut()) else {
            continue;
        };
        if windows.last().is_none_or(|w| w["index"] != p.window) {
            windows.push(json!({
                "index": p.window, "name": p.window_name, "auto_name": p.auto_name, "layout": p.layout, "panes": []
            }));
        }
        if let Some(panes) = windows.last_mut().and_then(|w| w["panes"].as_array_mut()) {
            panes.push(json!({ "index": p.pane, "cwd": p.cwd, "role": p.role, "run": run_of(p) }));
        }
    }
    Value::Array(out)
}

/// What a restore starts in the pane: Claude Code by its session id and account, ssh by its
/// argv, `null` for a shell. An id that is no session id is kept as `null`: it would end up in
/// a command line ([`crate::board::is_session_id`]). The account is its config dir, `""` for
/// Claude Code's default and `null` when the hooks recorded none ([`LayoutPane::cfg`]). With
/// them the folder the session started in, `null` when none was recorded, and the flags to pass
/// again ([`pass_again`]), `null` when the argv could not be read, and the notes on what they
/// leave out.
fn run_of(p: &LayoutPane) -> Value {
    match &p.runs {
        Runs::Claude(argv) => {
            let id = crate::board::is_session_id(&p.session_id).then_some(p.session_id.as_str());
            let (args, left_out) = argv.as_deref().map(pass_again).unzip();
            json!({ "claude": {
                "session": id,
                "config": p.cfg,
                "dir": p.resume_dir,
                "args": args,
                "left_out": left_out.unwrap_or_default(),
            } })
        }
        Runs::Ssh(argv) => json!({ "ssh": { "argv": argv } }),
        Runs::Other => Value::Null,
    }
}

/// The flags that take each following token up to one that starts with `-`.
const PASS_MANY: [&str; 7] = [
    "--mcp-config",
    "--add-dir",
    "--tools",
    "--allowedTools",
    "--allowed-tools",
    "--disallowedTools",
    "--disallowed-tools",
];
/// The flags that take exactly one value.
const PASS_ONE: [&str; 3] = ["--plugin-dir", "--settings", "--fallback-model"];
/// The note for a launch that bypassed permissions, which a resume does not restore.
const BYPASS: &str = "bypassPermissions";

/// The tokens of a Claude pane's `argv` that a restore passes again, and notes on what it left
/// out that would have changed the session. Only the flags Claude Code's sessions doc says
/// `--resume` does not restore ("Flags to pass again when you resume",
/// <https://code.claude.com/docs/en/sessions.md>): its `PASS_MANY` with their values up to the
/// next `-` token, its `PASS_ONE` with one value, a `--flag=value` as its one token. An inline
/// JSON value of `--settings` or `--mcp-config` is left out with a note, and a flag left with
/// no value is dropped. Never the model or the permission mode, which Claude restores itself,
/// so a launch value would undo a `/model` or Shift+Tab change, and never a bypass of the
/// permissions, only its one note. No prompt, `-p`, `-c`, `--resume`, `--session-id` or
/// `--fork-session`: a live argv can hold a whole prompt. `argv[0]` is the program, and a bare
/// `--` ends the flags (#1691).
fn pass_again(argv: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut kept, mut notes, mut bypassed) = (Vec::new(), Vec::new(), false);
    let mut it = argv.iter().skip(1).peekable();
    while let Some(tok) = it.next() {
        if tok == "--" {
            break;
        }
        let (flag, inline) = match tok.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v)),
            _ => (tok.as_str(), None),
        };
        let bypass = match flag {
            "--dangerously-skip-permissions" => true,
            "--permission-mode" => inline.or(it.peek().map(|v| v.as_str())) == Some(BYPASS),
            _ => false,
        };
        if bypass && !bypassed {
            bypassed = true;
            notes.push(BYPASS.to_string());
        }
        if !PASS_ONE.contains(&flag) && !PASS_MANY.contains(&flag) {
            continue;
        }
        let values: Vec<&str> = match inline {
            Some(v) => vec![v],
            None if PASS_ONE.contains(&flag) => it.next_if(|v| *v != "--").map(|v| v.as_str()).into_iter().collect(),
            None => std::iter::from_fn(|| it.next_if(|v| !v.starts_with('-')))
                .map(|v| v.as_str())
                .collect(),
        };
        let mut pass = Vec::new();
        for v in values {
            if matches!(flag, "--settings" | "--mcp-config") && v.trim_start().starts_with('{') {
                notes.push(format!("{flag}: inline JSON"));
            } else {
                pass.push(v.to_string());
            }
        }
        if pass.is_empty() {
            continue;
        }
        if inline.is_some() {
            kept.push(tok.clone());
        } else {
            kept.push(flag.to_string());
            kept.extend(pass);
        }
    }
    (kept, notes)
}

/// Sessions, windows, panes, Claude panes and ssh panes in a save's `sessions`.
fn counts(sessions: &Value) -> [usize; 5] {
    let mut n = [0; 5];
    for s in sessions.as_array().into_iter().flatten() {
        n[0] += 1;
        for w in s["windows"].as_array().into_iter().flatten() {
            n[1] += 1;
            for p in w["panes"].as_array().into_iter().flatten() {
                n[2] += 1;
                n[3] += usize::from(p["run"].get("claude").is_some());
                n[4] += usize::from(p["run"].get("ssh").is_some());
            }
        }
    }
    n
}

fn summary(sessions: &Value) -> String {
    summary_of(&counts(sessions))
}

fn now_ms(w: &dyn World) -> Result<u64, String> {
    let since = w.now().duration_since(UNIX_EPOCH).map_err(|_| "the clock is before 1970")?;
    Ok(since.as_millis() as u64)
}

/// The saves folder's `flock`, by the store's bounded [`hold`]: `LOCK_EX` for a save, which reads
/// tmux and the newest save, writes and prunes under it, so of two saves at once (an event's and
/// the timer's) the later one reads the newer layout, and for a restore, from its plan to its
/// last step; `LOCK_SH` for the list and a plan.
fn lock(dir: &Path, how: libc::c_int) -> Result<Held, String> {
    let f = File::open(dir).map_err(|e| format!("cannot open {}: {e}", shown(dir)))?;
    hold(f, how, LOCK_WAIT).map_err(|e| match e.kind() {
        io::ErrorKind::WouldBlock => format!("another layout command held {} for {} s", shown(dir), LOCK_WAIT.as_secs()),
        _ => format!("cannot lock {}: {e}", shown(dir)),
    })
}

/// One save of the live layout, unless it is the newest save's. Prints one line.
fn save(w: &dyn World) -> Result<String, String> {
    let dir = dir(w)?;
    if let Some(parent) = dir.parent() {
        let made = DirBuilder::new().recursive(true).mode(0o700).create(parent);
        made.map_err(|e| format!("cannot make {}: {e}", shown(parent)))?;
    }
    own_dir(&dir, euid())?;
    let _held = lock(&dir, libc::LOCK_EX)?;
    let (panes, left_out) = w.panes()?;
    // never left out quietly: each outcome names them
    let left = match left_out {
        0 => String::new(),
        n => format!("; {}", left_out_rows(n)),
    };
    if panes.is_empty() {
        return Err(format!("tmux has no pane to save{left}"));
    }
    let (start, keep) = server(w)?;
    let sessions = sessions(&panes);
    let mut note = String::new();
    if let Some(newest) = saves(&dir)?.last() {
        match read_save(&dir.join(newest)) {
            Ok(v) if v["sessions"] == sessions => return Ok(format!("same as {newest}{left}\n")),
            Ok(_) => {}
            // never a reason to skip: the new save is the one that can be read
            Err(why) => note = format!(" (the newest save, {newest}, cannot be read: {why})"),
        }
    }
    let ms = now_ms(w)?;
    let name = format!("{ms:013}-{TRIGGER}.json");
    let doc = json!({
        "schema_version": SCHEMA,
        "saved_at_ms": ms,
        "trigger": TRIGGER,
        "server_start": start,
        "sessions": sessions,
    });
    let tmp = dir.join(format!(".{name}.{}.new", std::process::id()));
    match create_file(&dir, &tmp, &dir.join(&name), format!("{doc}\n").as_bytes()) {
        Ok(true) => {}
        Ok(false) => return Err(format!("a save named {name} is there already")),
        Err((p, e)) => return Err(format!("cannot write {}: {e}", shown(&p))),
    }
    let pruned = prune(&dir, keep, start).map_err(|why| format!("saved {name}, but {why}"))?;
    let pruned = if pruned > 0 {
        format!("; {pruned} older removed")
    } else {
        String::new()
    };
    Ok(format!("saved {name}: {}{pruned}{left}{note}\n", summary(&doc["sessions"])))
}

/// Removes the oldest saves past the newest `keep`, but never the newest save made before the
/// server started at `start` (seconds): after a crash, the saves of a half-restored server must
/// not push out the last save of the one that crashed. How many it removed.
fn prune(dir: &Path, keep: usize, start: u64) -> Result<usize, String> {
    let names = saves(dir)?;
    let pinned = pinned(&names, start).map(|(name, ..)| name);
    let old = names.len().saturating_sub(keep);
    let mut removed = 0;
    for name in names[..old].iter().filter(|n| Some(n.as_str()) != pinned) {
        let path = dir.join(name);
        std::fs::remove_file(&path).map_err(|e| format!("cannot remove {}: {e}", shown(&path)))?;
        removed += 1;
    }
    Ok(removed)
}

/// The save a prune never removes: the newest made before the server started at `start`
/// (seconds), with its time (ms) and trigger. After a crash, it is the last save of the server
/// that crashed.
fn pinned(names: &[String], start: u64) -> Option<(&str, u64, &str)> {
    names.iter().rev().find_map(|n| {
        let (ms, trigger) = save_name(n)?;
        (ms / 1000 < start).then_some((n.as_str(), ms, trigger))
    })
}

/// One line per save, newest first: its name, trigger, age and what it holds. Nothing when
/// there is no save yet.
fn list(w: &dyn World) -> Result<String, String> {
    let (saves, now) = listed_in(w)?;
    Ok(saves
        .iter()
        .map(|l| {
            let what = match &l.counts {
                Ok(n) => summary_of(n),
                Err(why) => format!("cannot be read: {why}"),
            };
            list_line(&l.name, l.ms, &l.trigger, &what, now)
        })
        .collect())
}

/// `layout pinned`: list's line for the save a prune keeps ([`pinned`]), which tmux-cockpit's
/// first-start line names. Nothing when there is none. Refused when it cannot be read, as a
/// restore of it would be: 0.8.0 wrote schema 1 under the same names.
fn pinned_line(w: &dyn World) -> Result<String, String> {
    let dir = dir(w)?;
    if !present_dir(&dir, euid())? {
        return Ok(String::new());
    }
    let (start, _) = server(w)?;
    let _held = lock(&dir, libc::LOCK_SH)?;
    let now = now_ms(w)?;
    let names = saves(&dir)?;
    let Some((name, ms, trigger)) = pinned(&names, start) else {
        return Ok(String::new());
    };
    match read_save(&dir.join(name)) {
        Ok(save) => Ok(list_line(name, ms, trigger, &summary(&save["sessions"]), now)),
        Err(why) => Err(format!("the save from before this server started, {name}, cannot be read: {why}")),
    }
}

/// The line `list` prints for save `name`, made at `ms` by `trigger` and holding `what`, at
/// `now` (ms).
fn list_line(name: &str, ms: u64, trigger: &str, what: &str, now: u64) -> String {
    format!("{name}\t{trigger}\t{}\t{what}\n", age(now.saturating_sub(ms) / 1000))
}

/// `42s`, `5m`, `3h`, `2d`: the largest unit. A save's age, in `layout list` and the picker.
pub fn age(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    /// What [`World::pane_session`] answers for a pane.
    type SessionRead = Result<Option<String>, String>;

    pub(super) struct Fake {
        pub(super) home: PathBuf,
        /// no HOME and no XDG_STATE_HOME to read
        homeless: std::cell::Cell<bool>,
        /// how many times the panes were read
        reads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        pub(super) panes: RefCell<Option<Vec<LayoutPane>>>,
        /// the rows the read left out
        pub(super) left_out: std::cell::Cell<usize>,
        server: RefCell<Option<String>>,
        now: RefCell<SystemTime>,
        /// the sessions [`World::running`] finds, and the pane each runs in
        pub(super) running: RefCell<Vec<(String, String)>>,
        pub(super) up: RefCell<Result<(), String>>,
        /// every write, in order
        pub(super) writes: RefCell<Vec<Vec<String>>>,
        /// a write whose words start so fails with these words of tmux's
        pub(super) fail_on: RefCell<Vec<(String, String)>>,
        /// a write whose words start so answers these words in place of the ids
        pub(super) say_on: RefCell<Vec<(String, String)>>,
        /// the program [`World::claude`] names
        pub(super) claude: RefCell<String>,
        pub(super) readonly: std::cell::Cell<bool>,
        /// the index `new-session` gives the first window
        pub(super) base_index: std::cell::Cell<u32>,
        ids: std::cell::Cell<u32>,
        /// the lines [`World::progress`] printed
        pub(super) progress: RefCell<Vec<String>>,
        /// a pane's `@cockpit_session` answers, in place of the id its command resumes; `None`
        /// for a pane that is not there
        pub(super) session_of: RefCell<Vec<(String, SessionRead)>>,
        /// each read of a pane's session: the pane, and how many writes came before it
        pub(super) polls: RefCell<Vec<(String, usize)>>,
        /// each pane made, and its command
        made: RefCell<Vec<(String, String)>>,
        /// `$COCKPIT_ACTION`, where a restore names the session to attach to
        pub(super) action: RefCell<Option<String>>,
        /// `list-sessions` answers tmux's words, as when no server runs
        pub(super) sessions_unread: std::cell::Cell<bool>,
        /// each session a `new-session` made, by its `-s`
        sessions_made: RefCell<Vec<String>>,
    }

    impl Fake {
        pub(super) fn new(home: &Path) -> Fake {
            Fake {
                home: home.to_path_buf(),
                homeless: std::cell::Cell::new(false),
                reads: Default::default(),
                panes: RefCell::new(Some(vec![shell("s", 0, 0, "/a"), claude("s", 1, 0, "/b"), ssh("t", 0, 0, "/c")])),
                left_out: std::cell::Cell::new(0),
                server: RefCell::new(Some("1795900000\u{1f}\n".into())),
                now: RefCell::new(UNIX_EPOCH + Duration::from_secs(1_795_951_160)),
                running: RefCell::new(Vec::new()),
                up: RefCell::new(Ok(())),
                writes: RefCell::new(Vec::new()),
                fail_on: RefCell::new(Vec::new()),
                say_on: RefCell::new(Vec::new()),
                claude: RefCell::new("claude".into()),
                readonly: std::cell::Cell::new(false),
                base_index: std::cell::Cell::new(0),
                ids: std::cell::Cell::new(0),
                progress: RefCell::new(Vec::new()),
                session_of: RefCell::new(Vec::new()),
                polls: RefCell::new(Vec::new()),
                made: RefCell::new(Vec::new()),
                action: RefCell::new(None),
                sessions_unread: std::cell::Cell::new(false),
                sessions_made: RefCell::new(Vec::new()),
            }
        }

        pub(super) fn dir(&self) -> PathBuf {
            self.home.join(".local/state/tmux-cockpit/layouts")
        }

        fn tick(&self, secs: u64) {
            let t = *self.now.borrow() + Duration::from_secs(secs);
            *self.now.borrow_mut() = t;
        }
    }

    impl World for Fake {
        fn var(&self, name: &str) -> Option<String> {
            match name {
                "HOME" => (!self.homeless.get()).then(|| self.home.display().to_string()),
                "COCKPIT_ACTION" => self.action.borrow().clone(),
                _ => None,
            }
        }
        /// The server's start, or its sessions: the live panes' first, then each one a
        /// `new-session` made, numbered `$0` on.
        fn tmux(&self, args: &[&str]) -> Result<String, String> {
            if args.first() == Some(&"list-sessions") {
                assert_eq!(args, ["list-sessions", "-F", "#{session_id}\u{1f}#{session_name}"]);
                if self.sessions_unread.get() {
                    return Err("no server running on /tmp/fake".into());
                }
                let mut names: Vec<String> = Vec::new();
                let live = self.panes.borrow().clone().unwrap_or_default();
                for s in live
                    .into_iter()
                    .map(|p| p.session)
                    .chain(self.sessions_made.borrow().iter().cloned())
                {
                    if !names.contains(&s) {
                        names.push(s);
                    }
                }
                return Ok(names.iter().enumerate().map(|(i, n)| format!("${i}\u{1f}{n}\n")).collect());
            }
            assert_eq!(args, ["display-message", "-p", SERVER_FMT]);
            self.server
                .borrow()
                .clone()
                .ok_or_else(|| "no server running on /tmp/fake".to_string())
        }
        fn panes(&self) -> Result<(Vec<LayoutPane>, usize), String> {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let panes = self.panes.borrow().clone().ok_or("tmux is not reachable")?;
            Ok((panes, self.left_out.get()))
        }
        fn now(&self) -> SystemTime {
            *self.now.borrow()
        }
        fn running(&self, id: &str) -> Result<Option<String>, String> {
            Ok(self.running.borrow().iter().find(|(s, _)| s == id).map(|(_, p)| p.clone()))
        }
        fn server_up(&self) -> Result<(), String> {
            self.up.borrow().clone()
        }
        /// New windows and panes get ids `@n` and `%n`, n counting the writes.
        fn write(&self, args: &[&str]) -> Result<String, String> {
            self.writes.borrow_mut().push(args.iter().map(|a| a.to_string()).collect());
            let line = args.join(" ");
            if let Some((_, said)) = self.fail_on.borrow().iter().find(|(p, _)| line.starts_with(p.as_str())) {
                return Err(said.clone());
            }
            if args[0] == "new-session"
                && let Some(i) = args.iter().position(|a| *a == "-s")
                && let Some(name) = args.get(i + 1)
            {
                self.sessions_made.borrow_mut().push(unfesc(name));
            }
            if let Some((_, said)) = self.say_on.borrow().iter().find(|(p, _)| line.starts_with(p.as_str())) {
                return Ok(said.clone());
            }
            let n = self.ids.get() + 1;
            self.ids.set(n);
            if ["new-session", "new-window", "split-window"].contains(&args[0]) {
                let command = args.last().map_or(String::new(), |c| c.to_string());
                self.made.borrow_mut().push((format!("%{n}"), command));
            }
            Ok(match args[0] {
                "new-session" => format!("@{n} %{n} {}\n", self.base_index.get()),
                "new-window" => format!("@{n} %{n}\n"),
                "split-window" => format!("%{n}\n"),
                _ => String::new(),
            })
        }
        fn readonly(&self) -> bool {
            self.readonly.get()
        }
        fn claude(&self) -> String {
            self.claude.borrow().clone()
        }
        /// The scripted answer, else the id the pane's command resumes, as its SessionStart
        /// hook would set it.
        fn pane_session(&self, pane: &str) -> Result<Option<String>, String> {
            self.polls.borrow_mut().push((pane.to_string(), self.writes.borrow().len()));
            if let Some((_, said)) = self.session_of.borrow().iter().find(|(p, _)| p == pane) {
                return said.clone();
            }
            let made = self.made.borrow();
            let command = made.iter().find(|(p, _)| p == pane).map_or("", |(_, c)| c.as_str());
            let id = command.split("--resume '").nth(1).and_then(|r| r.split('\'').next());
            Ok(Some(id.unwrap_or("").to_string()))
        }
        fn sleep(&self, d: Duration) {
            let t = *self.now.borrow() + d;
            *self.now.borrow_mut() = t;
        }
        fn progress(&self, line: &str) {
            self.progress.borrow_mut().push(line.to_string());
        }
    }

    /// The name tmux reads from a `-s` that [`crate::branch::fesc`] wrote: `##` is `#`, and a
    /// run of `#` before `[` stays as it is.
    fn unfesc(s: &str) -> String {
        let (mut out, mut run) = (String::new(), 0usize);
        for c in s.chars() {
            if c == '#' {
                run += 1;
                continue;
            }
            let n = if c == '[' { run } else { run.div_ceil(2) };
            out.extend(std::iter::repeat_n('#', n));
            run = 0;
            out.push(c);
        }
        out.extend(std::iter::repeat_n('#', run.div_ceil(2)));
        out
    }

    pub(super) fn pane(session: &str, window: u32, pane: u32, cwd: &str, runs: Runs) -> LayoutPane {
        LayoutPane {
            session: session.into(),
            window,
            window_name: format!("w{window}"),
            layout: format!("lay{window}"),
            auto_name: true,
            pane,
            cwd: Some(cwd.into()),
            runs,
            session_id: String::new(),
            cfg: None,
            role: String::new(),
            resume_dir: None,
        }
    }
    pub(super) fn shell(s: &str, w: u32, p: u32, cwd: &str) -> LayoutPane {
        pane(s, w, p, cwd, Runs::Other)
    }
    pub(super) const ID: &str = "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";
    fn claude(s: &str, w: u32, p: u32, cwd: &str) -> LayoutPane {
        let argv = ["claude", "--add-dir", "/d"].map(String::from).to_vec();
        LayoutPane {
            session_id: ID.into(),
            cfg: Some("/h/.claude-work".into()),
            role: "api".into(),
            // its window was named by hand
            auto_name: false,
            resume_dir: Some("/b0".into()),
            ..pane(s, w, p, cwd, Runs::Claude(Some(argv)))
        }
    }
    fn ssh(s: &str, w: u32, p: u32, cwd: &str) -> LayoutPane {
        pane(
            s,
            w,
            p,
            cwd,
            Runs::Ssh(Some(vec!["ssh".into(), "-p".into(), "2222".into(), "u@h".into()])),
        )
    }

    // A unit test cannot reach tests/fake's Scratch; each src module's tests hold one of these.
    pub(super) struct Tmp(pub(super) PathBuf);
    impl Tmp {
        pub(super) fn new(name: &str) -> Tmp {
            let p = std::env::temp_dir().join(format!("cockpit-layout-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub(super) fn go(w: &Fake, args: &[&str]) -> Result<String, Fail> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut out = Vec::new();
        run(&args, w, &mut out).map(|_| String::from_utf8(out).unwrap())
    }

    fn names(w: &Fake) -> Vec<String> {
        saves(&w.dir()).unwrap()
    }

    /// tmux answers `display-message -t` for a pane that is not there with an empty line and
    /// exit 0 (its `-t` may fail quietly), so the pane's own id says whether it answered.
    #[test]
    fn a_pane_answers_for_itself_or_not_at_all() {
        assert_eq!(pane_answer("%1", "%1\u{1f}0b5e7c1a\n"), Some("0b5e7c1a".into()));
        assert_eq!(pane_answer("%1", "%1\u{1f}\n"), Some(String::new()), "there, not marked yet");
        assert_eq!(pane_answer("%1", "\u{1f}\n"), None, "closed, or never there");
        assert_eq!(pane_answer("%1", "%10\u{1f}x\n"), None, "another pane answered");
    }

    #[test]
    fn a_server_is_up_none_or_what_tmux_said() {
        assert_eq!(up(Ok("$0\n".into())), Ok(()));
        assert_eq!(
            up(Err("no server running on /tmp/t/default".into())),
            Err("no tmux server running".into())
        );
        assert_eq!(up(Err("tmux is not reachable".into())), Err("tmux is not reachable".into()));
        assert_eq!(up(Err("tmux exited 1".into())), Err("tmux is not reachable: tmux exited 1".into()));
    }

    #[test]
    fn parse_takes_save_list_pinned_plan_and_restore_and_nothing_else() {
        let p = |a: &[&str]| parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(p(&["plan", "latest"]), Ok(Cmd::Plan("latest".into())));
        assert_eq!(p(&["plan"]), Err(Fail::Usage));
        assert_eq!(p(&["plan", "a", "b"]), Err(Fail::Usage));
        assert_eq!(p(&["restore", "latest"]), Ok(Cmd::Restore("latest".into())));
        assert_eq!(p(&["restore"]), Err(Fail::Usage));
        assert_eq!(p(&["save"]), Ok(Cmd::Save));
        assert_eq!(p(&["save", "--trigger", "timer"]), Err(Fail::Usage));
        assert_eq!(p(&["list"]), Ok(Cmd::List));
        assert_eq!(p(&["list", "x"]), Err(Fail::Usage));
        assert_eq!(p(&["pinned"]), Ok(Cmd::Pinned));
        assert_eq!(p(&["pinned", "x"]), Err(Fail::Usage));
        assert_eq!(p(&[]), Err(Fail::Usage));
    }

    #[test]
    fn a_save_is_one_private_file_with_each_pane_and_what_it_runs() {
        let t = Tmp::new("one");
        let w = Fake::new(&t.0);
        let line = go(&w, &["save"]).unwrap();
        assert_eq!(
            line,
            "saved 1795951160000-manual.json: 2 sessions, 3 windows, 3 panes (1 claude, 1 ssh)\n"
        );
        let path = w.dir().join("1795951160000-manual.json");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(w.dir()).unwrap().permissions().mode() & 0o777, 0o700);
        let v = read_save(&path).unwrap();
        assert_eq!(
            v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap(),
            ["schema_version", "saved_at_ms", "trigger", "server_start", "sessions"]
        );
        assert_eq!(v["server_start"], 1_795_900_000);
        assert_eq!(v["schema_version"], 4);
        assert_eq!(
            v["sessions"],
            json!([
                { "name": "s", "windows": [
                    { "index": 0, "name": "w0", "auto_name": true, "layout": "lay0", "panes": [
                        { "index": 0, "cwd": "/a", "role": "", "run": null } ] },
                    { "index": 1, "name": "w1", "auto_name": false, "layout": "lay1", "panes": [
                        { "index": 0, "cwd": "/b", "role": "api",
                          "run": { "claude": { "session": ID, "config": "/h/.claude-work", "dir": "/b0",
                                               "args": ["--add-dir", "/d"], "left_out": [] } } } ] } ] },
                { "name": "t", "windows": [
                    { "index": 0, "name": "w0", "auto_name": true, "layout": "lay0", "panes": [
                        { "index": 0, "cwd": "/c", "role": "", "run": { "ssh": { "argv": ["ssh", "-p", "2222", "u@h"] } } } ] } ] }
            ])
        );
    }

    #[test]
    fn the_same_layout_again_writes_nothing_and_a_change_writes_a_new_save() {
        let t = Tmp::new("same");
        let w = Fake::new(&t.0);
        go(&w, &["save"]).unwrap();
        w.tick(60);
        assert_eq!(go(&w, &["save"]).unwrap(), "same as 1795951160000-manual.json\n");
        assert_eq!(names(&w), ["1795951160000-manual.json"]);
        w.panes.borrow_mut().as_mut().unwrap()[0].cwd = Some("/moved".into());
        assert!(go(&w, &["save"]).unwrap().starts_with("saved 1795951220000-manual.json"));
        assert_eq!(names(&w), ["1795951160000-manual.json", "1795951220000-manual.json"]);
    }

    /// A pane whose row did not parse is named in each outcome: the save, a twin, no pane.
    #[test]
    fn each_outcome_of_a_save_names_the_panes_whose_rows_did_not_parse() {
        let t = Tmp::new("left");
        let w = Fake::new(&t.0);
        w.left_out.set(2);
        let line = go(&w, &["save"]).unwrap();
        assert!(line.ends_with(" ssh); left out 2 panes whose rows did not parse\n"), "{line}");
        w.left_out.set(1);
        let line = go(&w, &["save"]).unwrap();
        assert!(line.ends_with(".json; left out 1 pane whose row did not parse\n"), "{line}");
        assert!(line.starts_with("same as "), "{line}");
        *w.panes.borrow_mut() = Some(vec![]);
        let why = "tmux has no pane to save; left out 1 pane whose row did not parse";
        assert_eq!(go(&w, &["save"]), Err(Fail::Refused(why.into())));
        assert_eq!(names(&w).len(), 1);
    }

    /// The account a restore needs: the dir, `""` for the default dir, and `null`, never the
    /// default, when the hooks recorded none; an id that is no session id is `null` too.
    #[test]
    fn a_claude_pane_keeps_its_config_dir_the_default_or_null_when_none_was_recorded() {
        let t = Tmp::new("noid");
        let w = Fake::new(&t.0);
        let run = |id: &str, cfg: Option<&str>| {
            {
                let mut ps = w.panes.borrow_mut();
                let p = &mut ps.as_mut().unwrap()[1];
                (p.session_id, p.cfg) = (id.into(), cfg.map(String::from));
            }
            w.tick(1);
            go(&w, &["save"]).unwrap();
            let v = read_save(&w.dir().join(names(&w).last().unwrap())).unwrap();
            v["sessions"][0]["windows"][1]["panes"][0]["run"].clone()
        };
        let rest = |session: Value, config: Value| {
            json!({ "claude": {
                "session": session, "config": config, "dir": "/b0", "args": ["--add-dir", "/d"], "left_out": []
            } })
        };
        assert_eq!(run("not-a-uuid", None), rest(Value::Null, Value::Null));
        assert_eq!(run(ID, Some("")), rest(json!(ID), json!("")));
        assert_eq!(run(ID, Some("/h/.c2")), rest(json!(ID), json!("/h/.c2")));
    }

    /// #1691: a Claude pane keeps the folder its session started in, and the flags to pass again
    /// with the notes on what they leave out; `null` for a start folder never recorded, and
    /// `null` args, never `[]`, for an argv that could not be read.
    #[test]
    fn a_claude_pane_keeps_its_start_folder_and_the_flags_to_pass_again() {
        let t = Tmp::new("args");
        let w = Fake::new(&t.0);
        let run = |runs: Runs, dir: Option<&str>| {
            {
                let mut ps = w.panes.borrow_mut();
                let p = &mut ps.as_mut().unwrap()[1];
                (p.runs, p.resume_dir) = (runs, dir.map(String::from));
            }
            w.tick(1);
            go(&w, &["save"]).unwrap();
            let v = read_save(&w.dir().join(names(&w).last().unwrap())).unwrap();
            let c = &v["sessions"][0]["windows"][1]["panes"][0]["run"]["claude"];
            (c["dir"].clone(), c["args"].clone(), c["left_out"].clone())
        };
        let argv = ["claude", "--add-dir", "/d", "--settings", "{}", "--dangerously-skip-permissions"];
        let notes = json!(["--settings: inline JSON", "bypassPermissions"]);
        assert_eq!(
            run(Runs::Claude(Some(argv.map(String::from).to_vec())), Some("/s0")),
            (json!("/s0"), json!(["--add-dir", "/d"]), notes)
        );
        assert_eq!(run(Runs::Claude(None), None), (Value::Null, Value::Null, json!([])));
    }

    /// #1691: one row per rule of the flags a restore passes again, Claude Code's "Flags to pass
    /// again when you resume": the argv, the tokens kept, the notes. Tokens split on spaces.
    #[test]
    fn pass_again_keeps_only_the_flags_a_resume_does_not_restore() {
        let toks = |s: &str| s.split(' ').filter(|t| !t.is_empty()).map(String::from).collect::<Vec<_>>();
        let pass = |argv: String| pass_again(&toks(&argv));
        // the docs' list: each list flag takes each token up to one that starts with -, each
        // one-value flag exactly one
        let many = [
            "--mcp-config",
            "--add-dir",
            "--tools",
            "--allowedTools",
            "--allowed-tools",
            "--disallowedTools",
            "--disallowed-tools",
        ];
        for flag in many {
            assert_eq!(
                pass(format!("claude {flag} a b -x c")),
                (toks(&format!("{flag} a b")), vec![]),
                "{flag}"
            );
        }
        for flag in ["--plugin-dir", "--settings", "--fallback-model"] {
            assert_eq!(pass(format!("claude {flag} a b")), (toks(&format!("{flag} a")), vec![]), "{flag}");
        }
        const S: &str = "--settings: inline JSON";
        const M: &str = "--mcp-config: inline JSON";
        const B: &str = "bypassPermissions";
        let rows: [(&str, &str, &[&str]); 11] = [
            ("--add-dir /a", "", &[]),
            ("claude --add-dir=/a /b --settings=s.json", "--add-dir=/a --settings=s.json", &[]),
            ("claude --add-dir /a -- --add-dir /b", "--add-dir /a", &[]),
            ("claude --add-dir --fallback-model", "", &[]),
            ("claude --settings \t{} --settings={}", "", &[S, S]),
            ("claude --mcp-config {} m.json {\"x\":1}", "--mcp-config m.json", &[M, M]),
            ("claude --dangerously-skip-permissions", "", &[B]),
            ("claude --permission-mode bypassPermissions", "", &[B]),
            ("claude --permission-mode=bypassPermissions", "", &[B]),
            (
                "claude --dangerously-skip-permissions --permission-mode bypassPermissions --permission-mode=bypassPermissions",
                "",
                &[B],
            ),
            (
                "claude --model opus --permission-mode plan -p -c --resume x --session-id x --fork-session fix",
                "",
                &[],
            ),
        ];
        for (argv, kept, notes) in rows {
            let notes: Vec<String> = notes.iter().map(|n| n.to_string()).collect();
            assert_eq!(pass(argv.into()), (toks(kept), notes), "{argv}");
        }
    }

    /// A folder the read could not carry whole is `null`, never the spaced copy.
    #[test]
    fn a_folder_the_read_could_not_carry_whole_is_null() {
        let t = Tmp::new("lossy");
        let w = Fake::new(&t.0);
        w.panes.borrow_mut().as_mut().unwrap()[0].cwd = None;
        go(&w, &["save"]).unwrap();
        let v = read_save(&w.dir().join(&names(&w)[0])).unwrap();
        assert_eq!(v["sessions"][0]["windows"][0]["panes"][0]["cwd"], Value::Null);
    }

    #[test]
    fn an_ssh_pane_whose_argv_cannot_be_read_keeps_a_null_argv() {
        let t = Tmp::new("noargv");
        let w = Fake::new(&t.0);
        w.panes.borrow_mut().as_mut().unwrap()[2].runs = Runs::Ssh(None);
        go(&w, &["save"]).unwrap();
        let v = read_save(&w.dir().join(&names(&w)[0])).unwrap();
        assert_eq!(
            v["sessions"][1]["windows"][0]["panes"][0]["run"],
            json!({ "ssh": { "argv": null } })
        );
    }

    #[test]
    fn past_the_kept_count_the_oldest_go_but_the_last_save_before_the_server_started_stays() {
        let t = Tmp::new("keep");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795951000\u{1f}3\n".into());
        std::fs::create_dir_all(w.dir()).unwrap();
        std::fs::set_permissions(w.dir(), std::fs::Permissions::from_mode(0o700)).unwrap();
        // two saves from before the server started at 1795951000, three after: the oldest after
        // falls past the kept three, so a count off by one would keep it
        for ms in ["1795950000000", "1795950900000", "1795951050000", "1795951100000", "1795951120000"] {
            std::fs::write(
                w.dir().join(format!("{ms}-manual.json")),
                format!("{{\"schema_version\":{SCHEMA},\"sessions\":[]}}"),
            )
            .unwrap();
        }
        let line = go(&w, &["save"]).unwrap();
        assert!(line.ends_with("; 2 older removed\n"), "{line}");
        assert_eq!(
            names(&w),
            [
                "1795950900000-manual.json",
                "1795951100000-manual.json",
                "1795951120000-manual.json",
                "1795951160000-manual.json"
            ]
        );
    }

    #[test]
    fn a_newest_save_that_cannot_be_read_is_named_and_a_new_one_written() {
        let t = Tmp::new("bad");
        let w = Fake::new(&t.0);
        std::fs::create_dir_all(w.dir()).unwrap();
        std::fs::set_permissions(w.dir(), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(w.dir().join("1795951100000-manual.json"), "{\"schema_version\": 3}").unwrap();
        let line = go(&w, &["save"]).unwrap();
        assert!(
            line.ends_with(&format!(
                "(the newest save, 1795951100000-manual.json, cannot be read: schema_version 3 is not {SCHEMA})\n"
            )),
            "{line}"
        );
        assert_eq!(names(&w).len(), 2);
    }

    #[test]
    fn refusals_name_their_cause_and_write_no_save() {
        let t = Tmp::new("refuse");
        let w = Fake::new(&t.0);
        w.homeless.set(true);
        let why = "no absolute XDG_STATE_HOME or HOME to keep saves under";
        assert_eq!(go(&w, &["save"]), Err(Fail::Refused(why.into())));
        assert_eq!(go(&w, &["list"]), Err(Fail::Refused(why.into())));
        assert!(!w.dir().exists());
        // the folder is made and held before tmux is read, and stays empty
        w.homeless.set(false);
        *w.panes.borrow_mut() = None;
        assert_eq!(go(&w, &["save"]), Err(Fail::Refused("tmux is not reachable".into())));
        *w.panes.borrow_mut() = Some(vec![]);
        assert_eq!(go(&w, &["save"]), Err(Fail::Refused("tmux has no pane to save".into())));
        *w.panes.borrow_mut() = Some(vec![shell("s", 0, 0, "/a")]);
        for bad in ["0", "x", "-1"] {
            *w.server.borrow_mut() = Some(format!("1795900000\u{1f}{bad}\n"));
            let why = format!("@cockpit_layout_keep is '{bad}': a whole number of saves, 1 or more");
            assert_eq!(go(&w, &["save"]), Err(Fail::Refused(why)));
        }
        let server_rows = [
            (None, "tmux is not reachable"),
            (Some("1795900000\n"), "tmux answered no server start"),
            (Some("soon\u{1f}\n"), "tmux answered 'soon' for the server start"),
        ];
        for (answer, why) in server_rows {
            *w.server.borrow_mut() = answer.map(String::from);
            assert_eq!(go(&w, &["save"]), Err(Fail::Refused(why.into())), "{answer:?}");
        }
        *w.server.borrow_mut() = Some("1795900000\u{1f}\n".into());
        *w.now.borrow_mut() = UNIX_EPOCH - Duration::from_secs(1);
        assert_eq!(go(&w, &["save"]), Err(Fail::Refused("the clock is before 1970".into())));
        assert_eq!(names(&w), Vec::<String>::new());
    }

    pub(super) fn private(w: &Fake) {
        std::fs::create_dir_all(w.dir()).unwrap();
        std::fs::set_permissions(w.dir(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn a_save_whose_name_is_taken_is_refused_and_the_other_file_kept() {
        let t = Tmp::new("taken");
        let w = Fake::new(&t.0);
        private(&w);
        let other = format!("{{\"schema_version\":{SCHEMA},\"sessions\":[]}}");
        std::fs::write(w.dir().join("1795951160000-manual.json"), &other).unwrap();
        let why = "a save named 1795951160000-manual.json is there already";
        assert_eq!(go(&w, &["save"]), Err(Fail::Refused(why.into())));
        assert_eq!(std::fs::read_to_string(w.dir().join("1795951160000-manual.json")).unwrap(), other);
    }

    #[test]
    fn a_save_past_the_count_that_cannot_be_removed_is_named() {
        let t = Tmp::new("stuck");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795900000\u{1f}1\n".into());
        private(&w);
        let stuck = w.dir().join("1795951000000-manual.json");
        std::fs::create_dir(&stuck).unwrap();
        let Err(Fail::Refused(why)) = go(&w, &["save"]) else {
            panic!("a folder was removed as a save")
        };
        let said = format!("saved 1795951160000-manual.json, but cannot remove {}: ", stuck.display());
        assert!(why.starts_with(&said), "{why}");
    }

    /// `layout pinned` is list's line for the save a prune keeps: the newest made before the
    /// server started. Nothing with no folder, or when every save is from its start on.
    #[test]
    fn pinned_is_lists_line_for_the_newest_save_from_before_the_server_started() {
        let t = Tmp::new("pinned");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795951000\u{1f}\n".into());
        assert_eq!(go(&w, &["pinned"]).unwrap(), "");
        private(&w);
        let put = |ms: &str| {
            let doc = format!("{{\"schema_version\":{SCHEMA},\"sessions\":[]}}");
            std::fs::write(w.dir().join(format!("{ms}-manual.json")), doc).unwrap();
        };
        // the server's own second is not before it
        put("1795951000000");
        put("1795951100000");
        assert_eq!(go(&w, &["pinned"]).unwrap(), "");
        put("1795950000000");
        put("1795950900000");
        let list = go(&w, &["list"]).unwrap();
        let line = list.lines().find(|l| l.starts_with("1795950900000-manual.json\t")).unwrap();
        assert_eq!(go(&w, &["pinned"]).unwrap(), format!("{line}\n"));
        // 0.8.0 wrote schema 1 under the same names: a pinned save no restore can read is
        // refused by name, never offered
        let old = w.dir().join("1795950950000-manual.json");
        std::fs::write(&old, "{\"schema_version\":1,\"sessions\":[]}").unwrap();
        let why = format!(
            "the save from before this server started, 1795950950000-manual.json, cannot be read: {}",
            read_save(&old).unwrap_err()
        );
        assert_eq!(go(&w, &["pinned"]), Err(Fail::Refused(why)));
        *w.server.borrow_mut() = None;
        assert_eq!(go(&w, &["pinned"]), Err(Fail::Refused("tmux is not reachable".into())));
    }

    /// The picker's list (#1691 task 5) is the read `layout list` prints: newest first, each
    /// save's counts, or why it cannot be read.
    #[test]
    fn listed_is_each_save_newest_first_with_its_counts_or_why_not() {
        let t = Tmp::new("listed");
        let w = Fake::new(&t.0);
        assert_eq!(listed_in(&w).unwrap().0, Vec::<Listed>::new());
        go(&w, &["save"]).unwrap();
        w.tick(300);
        std::fs::write(w.dir().join("1795951400000-manual.json"), "{").unwrap();
        let (saves, now) = listed_in(&w).unwrap();
        assert_eq!(now, 1_795_951_460_000);
        assert_eq!(saves.len(), 2);
        assert_eq!(saves[0].name, "1795951400000-manual.json");
        assert!(saves[0].counts.as_ref().unwrap_err().starts_with("not JSON: "), "{saves:?}");
        let first = Listed {
            name: "1795951160000-manual.json".into(),
            trigger: "manual".into(),
            ms: 1_795_951_160_000,
            counts: Ok([2, 3, 3, 1, 1]),
        };
        assert_eq!(saves[1], first);
        assert_eq!(summary_of(&[2, 3, 3, 1, 1]), "2 sessions, 3 windows, 3 panes (1 claude, 1 ssh)");
    }

    /// The preview is `layout plan`'s lines. With no server running it plans against none, the
    /// same as an empty server; a tmux that cannot be reached is refused, as the plan is.
    #[test]
    fn the_preview_is_the_plan_and_with_no_server_the_plan_against_none() {
        let t = Tmp::new("serverless");
        let w = Fake::new(&t.0);
        go(&w, &["save"]).unwrap();
        assert_eq!(plan_text_in(&w, "latest").unwrap(), go(&w, &["plan", "latest"]).unwrap());
        *w.panes.borrow_mut() = Some(Vec::new());
        let empty = plan_text_in(&w, "latest").unwrap();
        assert!(empty.contains(", 0 already there or running, "), "{empty}");
        // with no server nothing runs: a running read that answered would not be believed
        *w.up.borrow_mut() = Err(NO_SERVER.into());
        *w.panes.borrow_mut() = None;
        *w.running.borrow_mut() = vec![(ID.into(), "%9".into())];
        assert_eq!(plan_text_in(&w, "latest"), Ok(empty));
        let far = format!("{}: no route", crate::data::UNREACHABLE);
        *w.up.borrow_mut() = Err(far.clone());
        assert_eq!(plan_text_in(&w, "latest"), Err(far));
    }

    /// The last restore's report, as the restore keeps it: the save it was of, and its lines.
    #[test]
    fn the_last_report_names_its_save_and_its_lines() {
        let t = Tmp::new("report");
        let w = Fake::new(&t.0);
        assert_eq!(last_report_in(&w), Ok(None));
        private(&w);
        assert_eq!(last_report_in(&w), Ok(None));
        let lines = "s:0.0  restored: shell in /a\nrestored 1 of 1 panes, 0 already there or running, 0 failed\n";
        restore::keep(&w.dir(), "1795951160000-manual.json", lines).unwrap();
        let r = last_report_in(&w).unwrap().unwrap();
        assert_eq!((r.save.as_str(), r.body.as_str()), ("1795951160000-manual.json", lines));
        assert!(r.ms > 0);
        // a time that cannot be told is refused, not taken for 1970
        let f = std::fs::File::options()
            .append(true)
            .open(w.dir().join("last-restore.txt"))
            .unwrap();
        f.set_modified(UNIX_EPOCH - Duration::from_secs(10)).unwrap();
        let why = last_report_in(&w).unwrap_err();
        assert!(why.ends_with("last-restore.txt: its time is before 1970"), "{why}");
        std::fs::write(w.dir().join("last-restore.txt"), "a stray line\n").unwrap();
        let why = last_report_in(&w).unwrap_err();
        assert!(why.ends_with("does not start with \"restore of \""), "{why}");
    }

    #[test]
    fn list_names_a_save_it_cannot_read() {
        let t = Tmp::new("listbad");
        let w = Fake::new(&t.0);
        private(&w);
        std::fs::write(w.dir().join("1795951100000-manual.json"), "{").unwrap();
        let out = go(&w, &["list"]).unwrap();
        assert!(
            out.starts_with("1795951100000-manual.json\tmanual\t1m\tcannot be read: not JSON: "),
            "{out}"
        );
    }

    /// Two saves at once run one after the other: a save, and the list, wait while a save
    /// holds the folder, and the waiting save reads tmux only once it holds it.
    #[test]
    fn a_save_and_the_list_wait_for_the_folder_while_a_save_holds_it() {
        let t = Tmp::new("lock");
        let w = Fake::new(&t.0);
        private(&w);
        let held = lock(&w.dir(), libc::LOCK_EX).unwrap();
        let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let start = |cmd: &'static str| {
            let (home, reads) = (t.0.clone(), reads.clone());
            std::thread::spawn(move || go(&Fake { reads, ..Fake::new(&home) }, &[cmd]))
        };
        let (save, list) = (start("save"), start("list"));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!save.is_finished(), "the save went on while the folder was held");
        assert!(!list.is_finished(), "the list went on while the folder was held");
        let read = reads.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(read, 0, "tmux was read before the folder was held");
        assert_eq!(names(&w), Vec::<String>::new());
        drop(held);
        assert!(save.join().unwrap().is_ok());
        assert!(list.join().unwrap().is_ok());
        assert_eq!(names(&w), ["1795951160000-manual.json"]);
    }

    #[test]
    fn list_prints_each_save_newest_first_and_nothing_with_no_folder() {
        let t = Tmp::new("list");
        let w = Fake::new(&t.0);
        assert_eq!(go(&w, &["list"]).unwrap(), "");
        go(&w, &["save"]).unwrap();
        w.panes.borrow_mut().as_mut().unwrap().pop();
        w.tick(300);
        go(&w, &["save"]).unwrap();
        w.tick(7200);
        assert_eq!(
            go(&w, &["list"]).unwrap(),
            "1795951460000-manual.json\tmanual\t2h\t1 sessions, 2 windows, 2 panes (1 claude, 0 ssh)\n\
             1795951160000-manual.json\tmanual\t2h\t2 sessions, 3 windows, 3 panes (1 claude, 1 ssh)\n"
        );
    }

    /// A save held longer than the wait does not hang the next one: it gives up and says so.
    #[test]
    fn a_save_gives_up_on_a_folder_held_past_the_wait() {
        let t = Tmp::new("held");
        let w = Fake::new(&t.0);
        private(&w);
        let _held = lock(&w.dir(), libc::LOCK_EX).unwrap();
        let why = format!("another layout command held {} for 2 s", w.dir().display());
        assert_eq!(go(&w, &["save"]), Err(Fail::Refused(why)));
        assert_eq!(names(&w), Vec::<String>::new());
    }

    #[test]
    fn a_folder_others_can_enter_is_refused() {
        let t = Tmp::new("wide");
        let w = Fake::new(&t.0);
        std::fs::create_dir_all(w.dir()).unwrap();
        std::fs::set_permissions(w.dir(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let why = format!("{} is not a private folder: it has mode 755", w.dir().display());
        assert_eq!(go(&w, &["save"]), Err(Fail::Refused(why.clone())));
        assert_eq!(go(&w, &["list"]), Err(Fail::Refused(why)));
    }

    #[test]
    fn save_names_are_13_digit_ms_and_the_trigger() {
        assert_eq!(save_name("1795951160000-manual.json"), Some((1_795_951_160_000, "manual")));
        assert_eq!(save_name("1795951160000-timer.json"), None);
        assert_eq!(save_name("179595116000-manual.json"), None);
        assert_eq!(save_name(".1795951160000-manual.json.42.new"), None);
        assert_eq!(age(59), "59s");
        assert_eq!(age(3599), "59m");
        assert_eq!(age(86399), "23h");
        assert_eq!(age(90000), "1d");
    }
}
