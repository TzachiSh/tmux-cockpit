//! `cockpit-tui layout save|list|last|pinned|plan|restore` (#1691): the tmux layout as one JSON
//! file per save, under `$XDG_STATE_HOME/tmux-cockpit/layouts`. A save keeps each session's
//! windows and their layout, and each pane's folder, name and what it runs when that is Claude
//! Code (its session id, account, start folder and the flags to pass again) or ssh (its argv),
//! and records what came of it on the server, which `last` prints; `plan` previews a restore of
//! one, and `restore` makes what is missing (module `restore`). docs/layouts.md, "Layout saves".
use crate::data::{LayoutPane, Parsed, READ_END, Reread, Runs, TmuxError, Unlisted, Wrapper, WriteError, cut_words, pane_answer};
use crate::store::{Held, create_file, euid, hold, own_leaf, present_dir, shown, xdg_dir};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) mod restore;

const USAGE: &str = "usage: cockpit-tui layout save [--auto event|--auto timer|--auto exit]
       cockpit-tui layout list
       cockpit-tui layout last
       cockpit-tui layout every <@cockpit_layout_interval>
       cockpit-tui layout pinned
       cockpit-tui layout plan <save>|latest
       cockpit-tui layout restore <save>|latest";
const SCHEMA: u64 = 4;
/// The newest saves kept when `@cockpit_layout_keep` is unset.
const KEEP: usize = 50;
/// An hour and a day in ms: the clock hours and the days a prune keeps one save of.
const HOUR_MS: u64 = 3_600_000;
const DAY_MS: u64 = 86_400_000;
/// The largest save read back. 100 windows come to under 100 KB.
const SAVE_MAX: u64 = 4 << 20;
/// What made a save, in its name, its `trigger` and its record ([`LAST`]) (#1691 task 6).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Trigger {
    /// `cockpit-tui layout save`, by hand or the saves picker's `s`
    Manual,
    /// `layout save --auto event`: the debounced bump that cockpit.tmux's `window-linked` and
    /// `after-split-window` hooks, a new Claude session (`cockpit-tui hook session` and
    /// `sub-reconcile`) and a launch of claude under the id the pane holds (`hook session`, #2077)
    /// run
    Event,
    /// `layout save --auto timer`: the default poller, every `@cockpit_layout_interval`
    /// minutes
    Timer,
    /// `layout save --auto exit`: the same bump as [`Trigger::Event`]'s, from cockpit.tmux's
    /// hooks on a pane or window that went away. A burst's save takes the trigger of its last
    /// change, and [`pinned`] passes over an exit save that lost panes.
    Exit,
}

impl Trigger {
    const ALL: [Trigger; 4] = [Trigger::Manual, Trigger::Event, Trigger::Timer, Trigger::Exit];

    fn word(self) -> &'static str {
        match self {
            Trigger::Manual => "manual",
            Trigger::Event => "event",
            Trigger::Timer => "timer",
            Trigger::Exit => "exit",
        }
    }

    /// The trigger `word` names, or `None`.
    fn named(word: &str) -> Option<Trigger> {
        Trigger::ALL.into_iter().find(|t| t.word() == word)
    }
}

/// How long a save or the list waits while another save holds the folder. The shell's bound for a
/// board call that takes this lock, TUI_LOCK_BOUND in scripts/lib/tui.sh, rests on it: this wait
/// plus TUI_BOUND's 2 s, so a held lock's answer comes before the bound ends the call (#2666).
const LOCK_WAIT: Duration = Duration::from_secs(2);
/// The server's start, whether the restore is decided (cockpit.tmux and tm set
/// `@cockpit_restore_decided`, docs/layouts.md, "The restore decision") and the kept count, in one
/// display-message. tmux's own `#{?...}` reads the option, as the load hint's one-shot does.
const SERVER_FMT: &str = "#{start_time}\u{1f}#{?@cockpit_restore_decided,1,0}\u{1f}#{@cockpit_layout_keep}";
/// The server option that holds the last save's record (#1691 task 6): its time in seconds, its
/// trigger and what came of it, split by tabs.
const LAST: &str = "@cockpit_layout_last";

/// What a command reads from outside. [`main`] hands it the real ones, a test its own.
trait World {
    fn var(&self, name: &str) -> Option<String>;
    /// A tmux read ([`crate::data::tmux_said`]): its output, or how it failed, by its kind (#2374).
    fn tmux(&self, args: &[&str]) -> Result<String, TmuxError>;
    /// Every pane off one list-panes, and how many rows it left out; `Err` says tmux cut the
    /// listing at each read, or names the read that failed.
    fn panes(&self) -> Result<(Vec<LayoutPane>, usize), Unlisted>;
    fn now(&self) -> SystemTime;
    /// The pane that runs Claude Code session `id` now ([`crate::resume::running`]).
    fn running(&self, id: &str) -> Result<Option<String>, String>;
    /// Whether the tmux server that answers has a session: `exit-empty off` keeps one up with
    /// none. `Err` says no server runs, or what tmux said.
    fn server_up(&self) -> Result<bool, String>;
    /// A tmux write ([`crate::data::tmux_write_said`]): its output, or why it failed, which for
    /// a write tmux did not answer is that it may still land (#2695).
    fn write(&self, args: &[&str]) -> Result<String, WriteError>;
    /// `COCKPIT_READONLY` ([`crate::data::readonly`]).
    fn readonly(&self) -> bool;
    /// The program that runs Claude Code: `COCKPIT_CLAUDE` when set
    /// ([`crate::panel::request::claude_path`]).
    fn claude(&self) -> String;
    /// The folder of Claude Code's managed settings ([`crate::data::accounts::managed_root`], #2606).
    fn managed(&self) -> PathBuf;
    /// Pane `pane`'s `@cockpit_session`, which Claude Code's SessionStart hook sets
    /// (`cockpit-tui hook session`); `None` when the pane is not there ([`pane_answer`]),
    /// `Err` tmux's words when it answered nothing, or the cut when tmux cut each read ([`pane_read`]).
    fn pane_session(&self, pane: &str) -> Result<Option<String>, String>;
    /// Pane `pane`'s command as tmux names it, `#{pane_current_command}` (#1796); `None` when
    /// the pane is not there ([`pane_answer`]), `Err` tmux's words when it answered nothing, or
    /// the cut when tmux cut each read ([`pane_read`]).
    fn pane_command(&self, pane: &str) -> Result<Option<String>, String>;
    fn sleep(&self, d: Duration);
    /// One line on stderr, a restore's progress or a save's record that was not kept: stdout is
    /// the report.
    fn progress(&self, line: &str);
}

struct Os;

impl World for Os {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn tmux(&self, args: &[&str]) -> Result<String, TmuxError> {
        crate::data::tmux_said(args)
    }

    fn panes(&self) -> Result<(Vec<LayoutPane>, usize), Unlisted> {
        crate::data::layout_panes()
    }

    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn running(&self, id: &str) -> Result<Option<String>, String> {
        crate::resume::running(id)
    }

    fn server_up(&self) -> Result<bool, String> {
        up(crate::data::tmux_said(&["list-sessions", "-F", "#{session_id}"]))
    }

    fn write(&self, args: &[&str]) -> Result<String, WriteError> {
        crate::data::tmux_write_said(args)
    }

    fn readonly(&self) -> bool {
        crate::data::readonly()
    }

    fn claude(&self) -> String {
        crate::panel::request::claude_path()
    }

    fn managed(&self) -> PathBuf {
        crate::data::accounts::managed_root()
    }

    fn pane_session(&self, pane: &str) -> Result<Option<String>, String> {
        pane_read("restore read", pane, "#{@cockpit_session}")
    }

    fn pane_command(&self, pane: &str) -> Result<Option<String>, String> {
        pane_read("restore read", pane, "#{pane_current_command}")
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }

    fn progress(&self, line: &str) {
        crate::out::err_line(format_args!("{line}"));
    }
}

/// One `display-message` of `fmt` and [`READ_END`], of pane `pane` when given (#2701, #2747):
/// the answer without its end, the line's newline kept ([`crate::data::read_whole`]). An answer
/// with no end was cut by tmux's format time limit, which a read on a busy machine trips, so it is
/// read again ([`crate::data::reread_by`]), each cut answer a line in the log with `label` and the
/// pane (#2699); a third cut is [`Reread::Cut`] with [`cut_words`] of `what`.
fn ended_read(w: &dyn World, label: &str, pane: Option<&str>, fmt: &str, what: &str) -> Result<String, Reread> {
    let fmt = format!("{fmt}{READ_END}");
    let mut args = vec!["display-message", "-p"];
    if let Some(pane) = pane {
        args.extend(["-t", pane]);
    }
    args.push(&fmt);
    let parse = |out: &str| crate::data::read_whole(out).ok_or_else(|| Parsed::Cut(cut_words(what)));
    crate::data::reread_by(|a| w.tmux(a), &args, label, pane, parse).map(|(read, _)| read)
}

/// Pane `pane`'s `field`, one [`ended_read`] of the pane's own id and the field (#2701): `None`
/// when the pane is not there ([`pane_answer`]). A third cut is the error `tmux cut the read of
/// pane <pane> three times`, and a failed call is tmux's words. `label` names the read in the log's
/// line for each cut answer: a restore's is `restore read`, and the bill accounts switch reads back
/// is `bill read` (#2774).
pub(crate) fn pane_read(label: &str, pane: &str, field: &str) -> Result<Option<String>, String> {
    // tmux 3.8, display-message on a pane that is gone: exit 0, empty fields, end mark present. So a gone
    // pane's answer is whole with an empty id, and reads as gone at once, never as a cut.
    let (fmt, what) = (format!("#{{pane_id}}\u{1f}{field}"), format!("read of pane {pane}"));
    let body = ended_read(&Os, label, Some(pane), &fmt, &what).map_err(|e| match e {
        Reread::Tmux(e) => String::from(e),
        Reread::Cut(why) | Reread::Bad(why) => why,
    })?;
    Ok(pane_answer(pane, &body))
}

/// What [`World::server_up`] says when no tmux server runs.
const NO_SERVER: &str = "no tmux server running";

/// What a `list-sessions` that answered `said` tells of the server: up with a session or with
/// none, no server, or what tmux said.
fn up(said: Result<String, TmuxError>) -> Result<bool, String> {
    said.map(|ids| !ids.is_empty()).map_err(down)
}

/// What a tmux read that failed with `e` tells of the server, by its kind (#2374): no tmux ran,
/// none runs, or what tmux said, [`restore::escaped`], so it stays on the refusal's line.
fn down(e: TmuxError) -> String {
    use crate::data::UNREACHABLE;
    match e {
        TmuxError::Unreachable => UNREACHABLE.into(),
        TmuxError::Failed(said) if crate::data::no_server(&said) => NO_SERVER.into(),
        e => format!("{UNREACHABLE}: {}", restore::escaped(&e.to_string())),
    }
}

/// A tmux server with nothing on it, for the picker's plan when no server runs (#1691 task 5),
/// and for a plan on a server with no session (#1893): no pane, and no conversation running. A
/// restore then makes every pane, as it does once `tm` has started the server. The rest is the
/// world it wraps.
struct Serverless<'a>(&'a dyn World);

impl World for Serverless<'_> {
    fn var(&self, name: &str) -> Option<String> {
        self.0.var(name)
    }
    fn tmux(&self, args: &[&str]) -> Result<String, TmuxError> {
        self.0.tmux(args)
    }
    fn panes(&self) -> Result<(Vec<LayoutPane>, usize), Unlisted> {
        Ok((Vec::new(), 0))
    }
    fn now(&self) -> SystemTime {
        self.0.now()
    }
    fn running(&self, _id: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn server_up(&self) -> Result<bool, String> {
        Ok(false)
    }
    fn write(&self, args: &[&str]) -> Result<String, WriteError> {
        self.0.write(args)
    }
    fn readonly(&self) -> bool {
        self.0.readonly()
    }
    fn claude(&self) -> String {
        self.0.claude()
    }
    fn managed(&self) -> PathBuf {
        self.0.managed()
    }
    fn pane_session(&self, _pane: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn pane_command(&self, _pane: &str) -> Result<Option<String>, String> {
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
/// server, or against none when it has no session or no server runs.
pub fn plan_text(name: &str) -> Result<String, String> {
    plan_text_in(&Os, name)
}

/// The picker's `s`: `layout save`, its record too, and its line, `saved …` or `same as …`.
pub fn save_now() -> Result<String, String> {
    save_recorded(&Os, Trigger::Manual)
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
    Save(Trigger),
    List,
    Last,
    Pinned,
    Every(String),
    Plan(String),
    Restore(String),
}

/// `cockpit-tui layout ...`: exit 0 done, 1 refused with one line on stderr, 2 usage; a restore
/// 3 when some panes failed and 4 when every pane to restore did.
pub fn main(args: &[String]) -> i32 {
    match run(args, &Os, &mut io::stdout().lock()) {
        Ok(code) => code,
        Err(Fail::Usage) => {
            crate::out::err_line(USAGE);
            2
        }
        Err(Fail::Refused(why)) => {
            crate::out::err_line(format_args!("cockpit-tui: layout: {why}"));
            1
        }
    }
}

fn parse(args: &[String]) -> Result<Cmd, Fail> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a[..] {
        ["save"] => Ok(Cmd::Save(Trigger::Manual)),
        ["save", "--auto", word] => match Trigger::named(word) {
            Some(Trigger::Manual) | None => Err(Fail::Usage),
            Some(auto) => Ok(Cmd::Save(auto)),
        },
        ["list"] => Ok(Cmd::List),
        ["last"] => Ok(Cmd::Last),
        ["pinned"] => Ok(Cmd::Pinned),
        ["every", v] => Ok(Cmd::Every(v.to_string())),
        ["plan", save] => Ok(Cmd::Plan(save.to_string())),
        ["restore", save] => Ok(Cmd::Restore(save.to_string())),
        _ => Err(Fail::Usage),
    }
}

/// The exit code: 0, or a restore's 3 (some panes failed) or 4 (every pane to restore did).
fn run(args: &[String], w: &dyn World, out: &mut dyn Write) -> Result<i32, Fail> {
    let (line, code) = match parse(args)? {
        Cmd::Save(Trigger::Manual) => (save_recorded(w, Trigger::Manual)?, 0),
        // run-shell -b shows a client what this prints and any exit but 0: only the record tells
        Cmd::Save(auto) => {
            let _ = save_recorded(w, auto);
            return Ok(0);
        }
        Cmd::List => (list(w)?, 0),
        Cmd::Last => (last(w)?, 0),
        Cmd::Pinned => (pinned_line(w)?, 0),
        Cmd::Every(v) => (every(&v)?.map_or_else(|| "off\n".into(), |s| format!("{s}\n")), 0),
        Cmd::Plan(save) => (restore::plan_lines(&restore::plan(w, &save)?), 0),
        Cmd::Restore(save) => restore::restore(w, &save)?,
    };
    out.write_all(line.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|e| format!("cannot print: {e}"))?;
    Ok(code)
}

/// The seconds in a minute, the unit of @cockpit_layout_interval ([`every`]).
const MINUTE: u64 = 60;

/// The outcome a save records when tmux cut its pane listing at each read ([`Unlisted::Cut`]).
pub(crate) const CUT: &str = "cut: ";

/// The seconds after a [`CUT`] record that the poller's timer tries the save again, whatever the
/// interval: the cut came from a stall, not from the layout (#2718).
pub(crate) const CUT_RETRY: u64 = MINUTE;

const _: () = assert!(CUT_RETRY <= MINUTE, "a cut save's retry is never later than the shortest interval");

/// @cockpit_layout_interval's rule (#1691 task 6): the seconds between the poller's timed saves for
/// the value `v`, or None for off. Minutes, 15 when unset, from 1 to 999999, leading zeros
/// allowed. Any other value is Err with the words that say so: the poller then runs no timed save,
/// and install.sh's layout-save row warns with them, through `layout every`.
pub(crate) fn every(v: &str) -> Result<Option<u64>, String> {
    match v {
        "off" => return Ok(None),
        "" => return Ok(Some(15 * MINUTE)),
        _ => {}
    }
    match v.trim_start_matches('0').parse::<u64>() {
        Ok(m) if v.bytes().all(|b| b.is_ascii_digit()) && (1..=999_999).contains(&m) => Ok(Some(m * MINUTE)),
        _ => Err(format!("@cockpit_layout_interval is '{v}': minutes from 1 to 999999, or off")),
    }
}

/// `$XDG_STATE_HOME/tmux-cockpit/layouts`, else under `$HOME/.local/state`, by [`xdg_dir`].
fn dir(w: &dyn World) -> Result<PathBuf, String> {
    let base = xdg_dir(w.var("XDG_STATE_HOME").as_deref(), w.var("HOME").as_deref(), ".local/state");
    Ok(base
        .ok_or("no absolute XDG_STATE_HOME or HOME to keep saves under")?
        .join("tmux-cockpit/layouts"))
}

/// How a save, a plan or `resume` names the `n` live rows the read left out.
pub(crate) fn left_out_rows(n: usize) -> String {
    match n {
        1 => "left out 1 pane whose row did not parse".into(),
        n => format!("left out {n} panes whose rows did not parse"),
    }
}

/// The server's start in seconds, whether the restore is decided, and the count of saves to
/// keep, off one [`ended_read`] (#2747): a cut keep field would read as unset, and a prune keep
/// 50. A third cut is the error `tmux cut the server read three times`, so a save writes and
/// prunes nothing and records it as `failed:`.
fn server(w: &dyn World) -> Result<(u64, bool, usize), String> {
    let out = ended_read(w, "server read", None, SERVER_FMT, "server read").map_err(|e| match e {
        Reread::Tmux(_) => crate::data::UNREACHABLE.to_string(),
        Reread::Cut(why) | Reread::Bad(why) => why,
    })?;
    let fields: Vec<&str> = out.trim_end_matches('\n').splitn(3, '\u{1f}').collect();
    let [start, decided, keep] = fields[..] else {
        return Err(format!("tmux answered {} of 3 fields", fields.len()));
    };
    let start = start
        .parse()
        .map_err(|_| format!("tmux answered '{}' for the server start", restore::escaped(start)))?;
    let decided = match decided {
        "1" => true,
        "0" => false,
        d => return Err(format!("tmux answered '{}' for the restore decision", restore::escaped(d))),
    };
    let keep = match keep {
        "" => KEEP,
        k => match k.parse::<usize>() {
            Ok(n) if n > 0 => n,
            _ => {
                let k = restore::escaped(k);
                return Err(format!("@cockpit_layout_keep is '{k}': a whole number of saves, 1 or more"));
            }
        },
    };
    Ok((start, decided, keep))
}

/// A save's file name: its time in ms since the epoch, 13 digits so names sort by time, and
/// its trigger. `None` for any other name in the folder.
fn save_name(name: &str) -> Option<(u64, &str)> {
    let (ms, rest) = name.split_once('-')?;
    let trigger = rest.strip_suffix(".json")?;
    if ms.len() != 13 || !ms.bytes().all(|b| b.is_ascii_digit()) || Trigger::named(trigger).is_none() {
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
/// argv, `null` for a shell. The id is the session the pane's claude runs, `null` when it runs
/// none ([`LayoutPane::claude_session`]). So an id that is no session id is not kept: it would
/// end up in a command line. The account is its config dir, `""` for Claude Code's default and
/// `null` when the hooks recorded none ([`LayoutPane::cfg`]). With them the folder the session
/// started in, `null` when none was recorded, and either `args`, the flags to pass again, or
/// `args_fault`, why a restore cannot pass them ([`flags_to_save`]). The other one is `null`.
/// `left_out` notes what `args` leave out, the wrapper a resume goes without
/// ([`with_wrapper`]) and the variables its shell did not give the claude ([`with_shell_env`]),
/// and is empty with a fault.
fn run_of(p: &LayoutPane) -> Value {
    match &p.runs {
        Runs::Claude(argv) => {
            let (args, fault, left_out) = match kept_flags(p, argv.as_deref()) {
                Ok(pass) => (Some(pass.args), None, pass.left_out),
                Err(why) => (None, Some(why), Vec::new()),
            };
            json!({ "claude": {
                "session": p.claude_session,
                "config": p.cfg,
                "dir": p.resume_dir,
                "args": args,
                "args_fault": fault,
                "left_out": left_out,
            } })
        }
        Runs::Ssh(argv) => json!({ "ssh": { "argv": argv } }),
        Runs::Other => Value::Null,
    }
}

/// #2671: what a resume of `p`'s claude, whose `argv` this is, would pass again and leave out:
/// the flags a save keeps ([`flags_to_save`]), with the notes on the wrapper ([`with_wrapper`])
/// and the shell's variables ([`with_shell_env`]) it goes without. A save's ([`run_of`]) and
/// `cockpit-tui resume restart`'s ([`resume_flags`]).
fn kept_flags<'a>(p: &'a LayoutPane, argv: Option<&'a [String]>) -> Result<PassAgain<'a>, String> {
    flags_to_save(argv)
        .and_then(|pass| with_wrapper(pass, p.wrapper.as_ref(), p.cfg.is_some()))
        .and_then(|pass| with_shell_env(pass, p.shell_env.as_ref(), p.cfg.is_some()))
}

/// #2671: what `cockpit-tui resume restart` passes again to a pane's claude, and what it leaves out
/// ([`resume_flags`]).
pub(crate) struct Resumed {
    /// the flags passed again
    pub(crate) args: Vec<String>,
    /// the notes on all the resume leaves out ([`kept_flags`]), for the line that says it
    pub(crate) left_out: Vec<String>,
    /// those of them that change the session: the flags a save leaves out and bypassPermissions
    /// ([`flags_to_save`]), then one [`env_note`] on the variables that
    /// [`changes_session`](crate::data::accounts::changes_session) names, of the wrapper's and the
    /// shell's
    pub(crate) changes: Vec<String>,
}

/// #2671: [`Resumed`] of `p`'s claude. `Err` for a pane that runs no claude, and as [`kept_flags`]
/// refuses.
pub(crate) fn resume_flags(p: &LayoutPane) -> Result<Resumed, String> {
    let Runs::Claude(argv) = &p.runs else {
        return Err("it runs no claude a save can read".into());
    };
    let pass = kept_flags(p, argv.as_deref())?;
    let mut changes = flags_to_save(argv.as_deref())?.left_out;
    let mut names: Vec<String> = p
        .wrapper
        .iter()
        .flat_map(|w| w.as_ref().ok())
        .flat_map(|w| w.env.iter())
        .chain(p.shell_env.iter().flat_map(|e| e.as_ref().ok()).flatten())
        .filter(|n| crate::data::accounts::changes_session(n))
        .cloned()
        .collect();
    names.sort();
    names.dedup();
    changes.extend(env_note(&names, p.cfg.is_some()));
    Ok(Resumed {
        args: pass.args.iter().map(|a| a.to_string()).collect(),
        left_out: pass.left_out,
        changes,
    })
}

/// #2169: `pass` with the notes on the wrapper the claude ran under, which a resume does not run
/// again: its name, and the [`env_note`] on the variables it set ([`Wrapper`]).
/// A wrapper that could not be read is the pane's fault, as a restore cannot say what it drops.
fn with_wrapper<'a>(
    mut pass: PassAgain<'a>,
    wrapper: Option<&Result<Wrapper, String>>,
    config_saved: bool,
) -> Result<PassAgain<'a>, String> {
    match wrapper {
        None => {}
        Some(Err(why)) => return Err(format!("its wrapper could not be read: {why}")),
        Some(Ok(w)) => {
            pass.left_out.push(format!("its wrapper {}", w.name));
            pass.left_out.extend(env_note(&w.env, config_saved));
        }
    }
    Ok(pass)
}

/// #2512: `pass` with the [`env_note`] on the variables the claude got that its pane's shell was
/// not started with, as an alias, a shell function or `env VAR=x claude` gives them, which a
/// restore does not run again. A shell that could not be read is the pane's fault, as a restore
/// cannot say what it drops.
fn with_shell_env<'a>(
    mut pass: PassAgain<'a>,
    names: Option<&Result<Vec<String>, String>>,
    config_saved: bool,
) -> Result<PassAgain<'a>, String> {
    match names {
        None => {}
        Some(Err(why)) => return Err(format!("its shell could not be read: {why}")),
        Some(Ok(names)) => pass.left_out.extend(env_note(names, config_saved)),
    }
    Ok(pass)
}

/// #2169, #2512: the one note on the variables a resume goes without, by their `names`, never
/// their values, but `CLAUDE_CONFIG_DIR` when `config_saved`, as a restore sets it again from
/// the saved `config`. `None` when no name is left.
fn env_note(names: &[String], config_saved: bool) -> Option<String> {
    let lost: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|n| !(config_saved && *n == "CLAUDE_CONFIG_DIR"))
        .collect();
    (!lost.is_empty()).then(|| format!("the env {}", lost.join(", ")))
}

/// The note for a launch that bypassed permissions, which a resume does not restore.
const BYPASS: &str = "bypassPermissions";

/// What the values of a flag to pass again are.
#[derive(Clone, Copy)]
enum Values {
    Paths,
    Tools,
    Models,
}

/// How many values a flag takes. A `--flag=value` gives it one, and takes no other word.
#[derive(PartialEq)]
enum Takes {
    /// None, so its `--flag=value` counts as a flag that is not listed.
    Nothing,
    /// One or none. Only a `--flag=value` is read as it, and a word after the flag is left as an
    /// ordinary one, which is dropped.
    Maybe,
    /// One, and a word after it is left as an ordinary one.
    One,
    /// Each word up to the next flag ([`is_flag`]), as Claude Code 2.1.334 reads it: its parser
    /// takes the first word as a value whatever it is, then ends the list at a word longer than one
    /// character that starts with `-`, `--` too. A `--flag=value` takes no other word. So Claude
    /// Code reads a `-` alone as one of them, and the board refuses it: it is no absolute path and
    /// no tool rule (#1797). The board also refuses a first value that starts with `-`
    /// ([`pass_again`]). Claude Code declares each flag of this kind, `--tools` too, as a variadic
    /// option with no parse function, so a repeated one adds to the values before it (#1973,
    /// #1980). A save writes the flag again before each value after the first, so a restore, which
    /// has no prompt, is not stopped by a later value that Claude Code reads as a prompt
    /// ([`pass_again`]). This was read in Claude Code's code, not tested.
    Many,
}

/// What a restore does with a flag.
enum Rule<'a> {
    /// Passes it again, with its values.
    Pass(Values),
    /// Drops it and its value, with this note or none.
    Drop(Option<&'a str>),
}

/// How many values `flag` takes, and what a restore does with it. `None` for every flag that is
/// not listed here, a new one too: its pane fails. Claude Code's docs do not say which flags are
/// safe to leave out, so only these are dropped (#1691). Each flag is in one group:
/// - Passed again: the flags Claude Code lists as not restored by a resume ("Flags to pass
///   again when you resume", <https://code.claude.com/docs/en/sessions.md>), two of them in both
///   spellings of <https://code.claude.com/docs/en/cli-reference.md>. Those docs show the value
///   of `--tools` as one word, its names joined by commas, and do not say it takes no more. It
///   takes each word up to the next flag, as the other tool flags do, and as Claude Code reads
///   it (#1973). A relative path in a tool rule, such as `Edit(./x/**)`, is passed as written,
///   and Claude Code may read it from another folder than the live session did (#1797).
/// - Dropped with no note: the model and the permission mode, which Claude Code restores, so a
///   launch value would undo a `/model` or Shift+Tab change, and the flags that choose or name
///   a session or print an answer. Nobody has verified that the value of `--from-pr` is optional.
///   Of the cases where a resume does not restore the mode (sessions.md, "Permission mode on
///   resume"), two could give the session more access: Manual when the user's settings set a
///   `defaultMode`, and plan mode when a deny rule removes `ExitPlanMode` or
///   `permissions.denyInsteadOfPrompting` is on. Neither was tested with real Claude Code (#1797).
/// - Dropped with a note, the flag's own name: `--effort`, `--autocompact`, and the display,
///   debug and IDE flags.
/// - Dropped with a note: the bypass flags. A `=value` does not fail their pane.
///   [`pass_again`] notes `--permission-mode bypassPermissions` too.
fn flag_rule(flag: &str) -> Option<(Takes, Rule<'_>)> {
    Some(match flag {
        "--mcp-config" | "--add-dir" => (Takes::Many, Rule::Pass(Values::Paths)),
        "--plugin-dir" | "--settings" => (Takes::One, Rule::Pass(Values::Paths)),
        "--tools" | "--allowedTools" | "--allowed-tools" | "--disallowedTools" | "--disallowed-tools" => {
            (Takes::Many, Rule::Pass(Values::Tools))
        }
        "--fallback-model" => (Takes::One, Rule::Pass(Values::Models)),
        "--model" | "--permission-mode" | "--session-id" | "--name" | "-n" => (Takes::One, Rule::Drop(None)),
        "--resume" | "-r" | "--from-pr" => (Takes::Maybe, Rule::Drop(None)),
        "--print" | "-p" | "--continue" | "-c" | "--fork-session" | "--teleport" => (Takes::Nothing, Rule::Drop(None)),
        "--effort" | "--autocompact" | "--debug-file" | "--teammate-mode" => (Takes::One, Rule::Drop(Some(flag))),
        "--debug" => (Takes::Maybe, Rule::Drop(Some(flag))),
        "--verbose" | "--ide" | "--ax-screen-reader" => (Takes::Nothing, Rule::Drop(Some(flag))),
        "--dangerously-skip-permissions" => (Takes::Maybe, Rule::Drop(Some(BYPASS))),
        "--allow-dangerously-skip-permissions" => (Takes::Maybe, Rule::Drop(Some(flag))),
        _ => return None,
    })
}

/// Why `word`, a flag that [`flag_rule`] does not list, fails its pane. The word can be a prompt,
/// so the reason shows its flag, without a `=value`, only when that is one or two dashes, then
/// an ASCII letter, then only ASCII letters, digits and dashes.
fn unlisted(word: &str) -> String {
    let flag = word.split_once('=').map_or(word, |(flag, _)| flag);
    let name = flag.strip_prefix("--").or(flag.strip_prefix('-')).unwrap_or_default();
    let letter = name.starts_with(|c: char| c.is_ascii_alphabetic());
    if letter && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        format!("a restore cannot pass {flag} again")
    } else {
        "a restore does not know one of its flags".into()
    }
}

/// Whether `word` is a flag: it starts with `-` and is longer than one character. A `-` alone is
/// no flag: after a value of a flag that takes many words it is one more value (#1797), and
/// anywhere else an ordinary word.
fn is_flag(word: &str) -> bool {
    word.len() > 1 && word.starts_with('-')
}

/// What a restore passes again of a Claude pane's flags ([`pass_again`]).
#[derive(Debug, Default, PartialEq)]
struct PassAgain<'a> {
    /// The words to pass, as they were typed, but with a flag written again before each value
    /// after its first, so a restore, which has no prompt, is not stopped by a later value that
    /// Claude Code reads as a prompt ([`pass_again`], #1980).
    args: Vec<&'a str>,
    /// A note for each thing left out that changed the session.
    left_out: Vec<String>,
    /// Each path in `args`.
    paths: Vec<FlagPath<'a>>,
    /// Each JSON value of `--settings` in `args`, which a restore tests as it tests a settings
    /// file (`restore::check_flags`, #2008).
    settings_json: Vec<&'a str>,
    /// The value of `--resume`, as `--resume=<id>` or the word after `--resume` when that is no
    /// flag, which a restore reads as the conversation a claude runs ([`unmarked`], #2859).
    /// None when the words also hold `--fork-session`: that claude runs a new conversation.
    resumes: Option<&'a str>,
}

/// A path that a flag was given.
#[derive(Debug, PartialEq)]
struct FlagPath<'a> {
    flag: &'a str,
    path: &'a str,
    /// Whether it comes after the flag's first value, so it can be a prompt.
    later: bool,
}

impl FlagPath<'_> {
    /// What is missing at the path now: a folder for `--add-dir`, anything for `--plugin-dir`
    /// (Claude Code takes a folder or a `.zip`), and a file for `--mcp-config` and
    /// `--settings`. `None` when it is there. A link counts as what it leads to.
    fn missing(&self) -> Option<&'static str> {
        let path = Path::new(self.path);
        match self.flag {
            "--add-dir" => (!path.is_dir()).then_some("no folder there"),
            "--plugin-dir" => (!path.exists()).then_some("nothing there"),
            _ => (!path.is_file()).then_some("no file there"),
        }
    }
}

/// What a save keeps of a Claude pane's `argv`, whose first word is the program: what
/// [`pass_again`] passes, or the reason a restore fails the pane. A later path is kept only when
/// it is there now. A prompt typed after a flag's values is one of them, and `/review` looks like
/// a path, so the reason never holds that value.
fn flags_to_save(argv: Option<&[String]>) -> Result<PassAgain<'_>, String> {
    let (_, flags) = argv.and_then(<[String]>::split_first).ok_or("its flags could not be read")?;
    let pass = pass_again(flags)?;
    for p in pass.paths.iter().filter(|p| p.later) {
        if let Some(none) = p.missing() {
            return Err(format!("a later value of {}: {none}", p.flag));
        }
    }
    Ok(pass)
}

/// What a restore passes again of `flags`, the words after the program, up to a bare `--`. The
/// save reads a live argv with it, and the restore its saved `args`. A word is a flag by
/// [`is_flag`], and [`flag_rule`] says what happens to it. The flags passed again are kept in
/// order, each with all its values. A `--flag=value` is one word. Each other word that is no
/// flag's value is dropped with no note, as a live argv can hold a whole prompt.
///
/// A flag in its own word is written again before each value after its first, in the spelling
/// typed: `--allowed-tools Edit Bash` is passed as `--allowed-tools Edit --allowed-tools Bash`
/// (#1980). A save drops the prompt, so a restore has none, and Claude Code 2.1.334 stops a
/// launch with no prompt when a later value of `--tools`, `--allowedTools` or `--allowed-tools`
/// reads as a prompt. Each flag that takes many values is a variadic option there, with no parse
/// function, so a repeated one adds to the values before it, and Claude Code gets the list the
/// live session had. This was read in Claude Code's code, not tested.
///
/// JSON typed as a value of `--mcp-config` or `--settings` ([`inline_json`]) is kept as typed, in
/// its place, as any other value is, so a restore passes the configs the live session had, in the
/// same order (#2008). It is no path ([`FlagPath`]), so nothing is looked up for it. Each JSON
/// value of `--settings` is also kept apart, for the restore's test of the mode it sets. It can
/// hold a token, so no line shows it.
///
/// A note names each dropped flag that has one, once.
///
/// `Err` is the first reason why none of the flags can be passed, and no word after it is read: a
/// flag that is not listed ([`unlisted`]), or a value that is missing, starts with `-` or is
/// refused ([`refused_value`]). So the value of a flag that is not listed is never read as a
/// listed one.
fn pass_again(flags: &[String]) -> Result<PassAgain<'_>, String> {
    let mut pass = PassAgain::default();
    let mut forks = false;
    let mut it = flags.iter().map(String::as_str).peekable();
    while let Some(tok) = it.next() {
        if tok == "--" {
            break;
        }
        if !is_flag(tok) {
            continue;
        }
        let (flag, inline) = match tok.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v)),
            _ => (tok, None),
        };
        let (takes, rule) = flag_rule(flag)
            .filter(|(takes, _)| inline.is_none() || *takes != Takes::Nothing)
            .ok_or_else(|| unlisted(tok))?;
        let most = match takes {
            Takes::Nothing | Takes::Maybe => 0,
            Takes::One => 1,
            Takes::Many => usize::MAX,
        };
        let values: Vec<&str> = match inline {
            Some(v) => vec![v],
            None => std::iter::from_fn(|| it.next_if(|v| !is_flag(v))).take(most).collect(),
        };
        if most > 0 && values.first().is_none_or(|v| v.starts_with('-')) {
            return Err(format!("{flag} has no value, or one that starts with -"));
        }
        let kind = match rule {
            Rule::Pass(kind) => kind,
            Rule::Drop(note) => {
                if flag == "--resume" {
                    pass.resumes = inline.or_else(|| it.peek().copied().filter(|v| !is_flag(v)));
                }
                forks |= flag == "--fork-session";
                let bypass = flag == "--permission-mode" && values == [BYPASS];
                let note = if bypass { Some(BYPASS) } else { note };
                if let Some(note) = note.filter(|note| !pass.left_out.iter().any(|n| n == note)) {
                    pass.left_out.push(note.to_string());
                }
                continue;
            }
        };
        let mut kept = Vec::new();
        for (i, v) in values.into_iter().enumerate() {
            if matches!(flag, "--mcp-config" | "--settings") && inline_json(v) {
                if flag == "--settings" {
                    pass.settings_json.push(v);
                }
                kept.push(v);
                continue;
            }
            let later = i > 0;
            if let Some(why) = refused_value(flag, kind, v, later) {
                return Err(why);
            }
            if matches!(kind, Values::Paths) {
                pass.paths.push(FlagPath { flag, path: v, later });
            }
            kept.push(v);
        }
        if inline.is_some() {
            pass.args.push(tok);
        } else {
            pass.args.extend(kept.into_iter().flat_map(|v| [flag, v]));
        }
    }
    pass.resumes = pass.resumes.filter(|_| !forks);
    Ok(pass)
}

/// #2859: the conversation live pane `p` runs: its session id ([`LayoutPane::claude_session`]), else
/// the one its argv resumes ([`unmarked`]). A restore's match and `resume::running`'s (#2860).
pub(crate) fn conversation(p: &LayoutPane) -> Option<&str> {
    p.claude_session.as_deref().or_else(|| unmarked(p))
}

/// #2859: the conversation the claude of live pane `p` resumes by its argv, `--resume <id>` or
/// `--resume=<id>` ([`pass_again`]), while the pane holds no session id: a claude a restore
/// started, whose SessionStart hook has not marked its pane yet, so a second restore, or the
/// board's `o` (#2860), does not resume its conversation again. Once the pane holds a session id
/// the argv is not read: after a `/clear` it still names the conversation before. The limit: a
/// claude whose hooks are off and that was moved to another conversation still counts as the one
/// its argv names. A pane still in `sh` or `env` before the exec runs no claude yet, so the argv
/// rule does not cover it.
fn unmarked(p: &LayoutPane) -> Option<&str> {
    let (Runs::Claude(Some(argv)), None) = (&p.runs, &p.claude_session) else {
        return None;
    };
    pass_again(argv.split_first()?.1).ok()?.resumes
}

/// Whether `v` is JSON typed as a value, and no path.
fn inline_json(v: &str) -> bool {
    v.trim_start().starts_with('{')
}

/// Why value `v` of `flag` keeps the pane's flags out of a save, or `None`. The reason names
/// the path of a first value only. A `later` value and a tool flag's can be a prompt, so it never
/// holds those. JSON typed as a value never comes here ([`pass_again`]). Nobody has verified the
/// folder Claude Code takes a relative path from.
fn refused_value(flag: &str, kind: Values, v: &str, later: bool) -> Option<String> {
    let absolute = Path::new(v).is_absolute();
    match kind {
        Values::Tools => (!tool_value(flag, v)).then(|| format!("a value of {flag} is no tool name or rule")),
        Values::Paths if later => (!absolute).then(|| format!("a later value of {flag}: not an absolute path")),
        Values::Paths | Values::Models if v.is_empty() => Some(format!("{flag} has an empty value")),
        Values::Paths => (!absolute).then(|| format!("{flag} {v}: not an absolute path")),
        Values::Models => None,
    }
}

/// Whether `v` reads as a value of tool flag `flag`: tool names or rules joined by commas, such
/// as `Edit` or `Bash(git log *)`, with no control character. For `--tools` also `default` and the
/// empty value, which turns all its tools off. The text in parentheses can hold a comma, and
/// its own parentheses must balance. A prompt can read as a name too, such as `Continue` or
/// `fix_it`, and is then kept. The forms are those of
/// <https://code.claude.com/docs/en/permissions.md> and
/// <https://code.claude.com/docs/en/tools-reference.md>, and the two values of `--tools` those of
/// <https://code.claude.com/docs/en/cli-reference.md>.
fn tool_value(flag: &str, v: &str) -> bool {
    if flag == "--tools" && ["", "default"].contains(&v) {
        return true;
    }
    let (mut items, mut start, mut depth) = (Vec::new(), 0, 0usize);
    for (i, c) in v.char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return false,
            ')' => {
                depth -= 1;
                // the one that closes the first ends the item
                if depth == 0 && !v[i + 1..].is_empty() && !v[i + 1..].starts_with(',') {
                    return false;
                }
            }
            ',' if depth == 0 => {
                items.push(&v[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    items.push(&v[start..]);
    depth == 0 && !v.chars().any(char::is_control) && items.into_iter().all(tool_item)
}

/// `NAME` or `NAME(text)`, with its parentheses balanced. `NAME` starts with a capital letter,
/// as the built-in tools but `propose_skills` do, holds a `_`, as that one and every MCP tool
/// (`mcp__…`) do, or is `*`, every tool.
fn tool_item(item: &str) -> bool {
    let (name, rule) = match item.split_once('(') {
        Some((name, rest)) => (name, rest != ")"),
        None => (item, true),
    };
    let named = name == "*" || name.contains('_') || name.starts_with(|c: char| c.is_ascii_uppercase());
    let plain = name.chars().all(|c| c.is_ascii_alphanumeric() || "_-*".contains(c));
    rule && named && plain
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

/// Why [`save`] wrote no save: tmux cut its pane listing at each read, which [`record`] keeps as
/// [`CUT`], or any other refusal, kept as `failed:`.
enum Refused {
    Cut,
    Failed(String),
}

impl From<String> for Refused {
    fn from(why: String) -> Refused {
        Refused::Failed(why)
    }
}

/// What a save says when tmux cut its pane listing at each read.
fn no_save() -> String {
    format!("{}; no save written", cut_words("pane listing"))
}

/// Why [`lock`] did not take the folder.
#[derive(Debug)]
enum Unlocked {
    /// another layout command held it past [`LOCK_WAIT`]
    Waited(String),
    Failed(String),
}

impl From<Unlocked> for String {
    fn from(u: Unlocked) -> String {
        match u {
            Unlocked::Waited(why) | Unlocked::Failed(why) => why,
        }
    }
}

/// The saves folder's `flock`, by the store's bounded [`hold`]: `LOCK_EX` for a save, which reads
/// tmux and the newest save, writes and prunes under it, and records what came of it, so of two
/// saves at once (an event's and one by hand) the later one reads the newer layout, and for a
/// restore, from its plan to its last step; `LOCK_SH` for the list and a plan.
fn lock(dir: &Path, how: libc::c_int) -> Result<Held, Unlocked> {
    let f = File::open(dir).map_err(|e| Unlocked::Failed(format!("cannot open {}: {e}", shown(dir))))?;
    hold(f, how, LOCK_WAIT).map_err(|e| match e.kind() {
        io::ErrorKind::WouldBlock => Unlocked::Waited(format!("another layout command held {} for {} s", shown(dir), LOCK_WAIT.as_secs())),
        _ => Unlocked::Failed(format!("cannot lock {}: {e}", shown(dir))),
    })
}

/// `layout save`, `layout save --auto` and the picker's `s`: one save ([`save`]), then its record
/// in [`LAST`], whatever came of it, with the time [`World::now`] gives. The record goes out while
/// the save still holds the folder, so of two saves at once the later record is the later save's.
/// The save's line, or why it was refused. When tmux does not take the record, those stay as they
/// are, and a save by hand says so in one line on stderr. An automatic save that was refused,
/// which prints nothing, says so in one line in the log: tmux's cut pane listing (#2718), or a
/// failure in its own words (#2747). Only the timer's saves have a log: the event saves run from
/// `run-shell -b` with no `COCKPIT_LOG`, so [`crate::data::log`] writes nothing for them.
fn save_recorded(w: &dyn World, trigger: Trigger) -> Result<String, String> {
    let mut held = None;
    let said = save(w, trigger, &mut held);
    let outcome = match &said {
        Ok((outcome, _)) => outcome.clone(),
        Err(Refused::Cut) => format!("{CUT}{}", no_save()),
        Err(Refused::Failed(why)) => format!("failed: {why}"),
    };
    if trigger != Trigger::Manual
        && let Err(r) = &said
    {
        let why = match r {
            Refused::Cut => no_save(),
            Refused::Failed(_) => outcome.clone(),
        };
        crate::data::log(&format!("layout save --auto {}: {why}", trigger.word()));
    }
    let kept = record(w, trigger, &outcome);
    drop(held);
    if let Err(e) = kept
        && trigger == Trigger::Manual
    {
        let line = e.refused_as(|why| format!("the record of this save was not kept in {LAST}: {why}"));
        w.progress(&format!("cockpit-tui: layout: {}", restore::escaped(&line)));
    }
    said.map(|(_, line)| line).map_err(|r| match r {
        Refused::Cut => no_save(),
        Refused::Failed(why) => why,
    })
}

/// A save's record in [`LAST`]: the time [`World::now`] gives in seconds, `trigger` and
/// `outcome`, split by tabs. Err holds tmux's words when it did not take it, and says it may still
/// land when tmux did not answer (#2695).
fn record(w: &dyn World, trigger: Trigger, outcome: &str) -> Result<String, WriteError> {
    let ms = now_ms(w).map_err(WriteError::Refused)?;
    w.write(&["set-option", "-g", LAST, &format!("{}\t{}\t{outcome}", ms / 1000, trigger.word())])
}

/// The record of a timed save the poller could not run (#2422): `failed: cannot run the timed
/// layout save: <why>`, so the doctor's row and `layout last` show it, and the next timed save
/// is a whole interval later. It holds the saves folder's lock ([`lock`]) for the record, as a
/// save does, so of a save's record and this one the later stays. When the folder cannot be made
/// or its lock not taken, as another layout command held it past [`LOCK_WAIT`], the record is
/// still written, by the one writer [`record`] as [`save_recorded`] writes a save's then, and
/// names that fault after `; ` (#2455). Err is the record's write that tmux refused or did not
/// answer in 2 s, which may still land (#2695).
pub fn timer_failed(why: &str) -> Result<(), WriteError> {
    let held = saves_dir(&Os).and_then(|dir| lock(&dir, libc::LOCK_EX).map_err(String::from));
    let outcome = match &held {
        Ok(_) => format!("failed: cannot run the timed layout save: {why}"),
        Err(fault) => format!("failed: cannot run the timed layout save: {why}; {fault}"),
    };
    record(&Os, Trigger::Timer, &outcome).map(drop)
}

/// The saves folder, made a private folder if it is not there, as a save and a record write it.
fn saves_dir(w: &dyn World) -> Result<PathBuf, String> {
    let dir = dir(w)?;
    own_leaf(&dir, euid())?;
    Ok(dir)
}

/// One save of the live layout, unless it is the newest save's: what came of it, which its record
/// keeps, `saved <name>` or `same as <name>`, and its line. An automatic save skips before the
/// restore is decided, as a save of a server still empty must not become the newest one, and
/// when another layout command held the folder past the wait, as a restore does from its plan to
/// its last step: `skipped: <why>`. The folder's lock is left in `held`, for the record.
fn save(w: &dyn World, trigger: Trigger, held: &mut Option<Held>) -> Result<(String, String), Refused> {
    let dir = saves_dir(w)?;
    *held = match lock(&dir, libc::LOCK_EX) {
        Ok(h) => Some(h),
        Err(Unlocked::Waited(why)) if trigger != Trigger::Manual => {
            let skipped = format!("skipped: {why}");
            return Ok((skipped.clone(), skipped));
        }
        Err(u) => return Err(String::from(u).into()),
    };
    let (start, decided, keep) = server(w)?;
    if trigger != Trigger::Manual && !decided {
        let skipped = String::from("skipped: the restore is not decided yet");
        return Ok((skipped.clone(), skipped));
    }
    let (panes, left_out) = match w.panes() {
        Ok(p) => p,
        Err(Unlisted::Cut) => return Err(Refused::Cut),
        Err(Unlisted::Failed(why)) => return Err(why.into()),
    };
    // never left out quietly: each outcome names them
    let left = match left_out {
        0 => String::new(),
        n => format!("; {}", left_out_rows(n)),
    };
    if panes.is_empty() {
        return Err(format!("tmux has no pane to save{left}").into());
    }
    let sessions = sessions(&panes);
    let mut note = String::new();
    if let Some(newest) = saves(&dir)?.last() {
        match read_save(&dir.join(newest)) {
            Ok(v) if v["sessions"] == sessions => {
                return Ok((format!("same as {newest}"), format!("same as {newest}{left}\n")));
            }
            Ok(_) => {}
            // never a reason to skip: the new save is the one that can be read
            Err(why) => note = format!(" (the newest save, {newest}, cannot be read: {why})"),
        }
    }
    let ms = now_ms(w)?;
    let name = format!("{ms:013}-{}.json", trigger.word());
    let doc = json!({
        "schema_version": SCHEMA,
        "saved_at_ms": ms,
        "trigger": trigger.word(),
        "server_start": start,
        "sessions": sessions,
    });
    let tmp = dir.join(format!(".{name}.{}.new", std::process::id()));
    match create_file(&dir, &tmp, &dir.join(&name), format!("{doc}\n").as_bytes()) {
        Ok(true) => {}
        Ok(false) => return Err(format!("a save named {name} is there already").into()),
        Err((p, e)) => return Err(format!("cannot write {}: {e}", shown(&p)).into()),
    }
    let (pruned, unsure) = prune(&dir, keep, start).map_err(|why| format!("saved {name}, but {why}"))?;
    let pruned = if pruned > 0 {
        format!("; {pruned} older removed")
    } else {
        String::new()
    };
    // never kept quietly: the line and the record say why
    let kept = unsure
        .map(|why| format!("; the saves from before the start are kept: {why}"))
        .unwrap_or_default();
    let line = format!("saved {name}: {}{pruned}{kept}{left}{note}\n", summary(&doc["sessions"]));
    Ok((format!("saved {name}{kept}"), line))
}

/// Removes the saves [`thinned_out`] names, never the save [`pinned`] names for the server started
/// at `start` (seconds), nor the save just before it: after a crash, the saves of a half-restored
/// server must not push out the last save of the one that crashed. When `pinned` cannot tell
/// which save that is, every save from before the start stays, and only the saves since are
/// thinned. How many it removed, and why the saves from before the start all stayed. With none
/// past `keep`, it reads no save.
fn prune(dir: &Path, keep: usize, start: u64) -> Result<(usize, Option<String>), String> {
    let names = saves(dir)?;
    let old = names.len().saturating_sub(keep);
    if old == 0 {
        return Ok((0, None));
    }
    let (pinned, unsure) = match pinned(dir, &names, start) {
        Ok(pinned) => (pinned.map(|(name, ..)| name), None),
        Err(why) => (None, Some(why)),
    };
    let gone: Vec<&str> = thinned_out(&names, keep, pinned)
        .into_iter()
        .filter(|n| unsure.is_none() || save_name(n).is_some_and(|(ms, _)| !before(ms, start)))
        .collect();
    for name in &gone {
        let path = dir.join(name);
        std::fs::remove_file(&path).map_err(|e| format!("cannot remove {}: {e}", shown(&path)))?;
    }
    Ok((gone.len(), unsure))
}

/// The saves of `names` (oldest first) a prune removes. It keeps the newest `keep`, the newest in
/// each UTC clock hour less than 24 h older than the newest save, the newest in each UTC day less
/// than 7 days older, `pinned`, and the save just before `pinned`, which [`pinned`] weighs an exit
/// save against. The rules add up, as borg's and restic's keep rules do. Ages count from the
/// newest save in the folder, so the names alone decide (#1691).
fn thinned_out<'a>(names: &'a [String], keep: usize, pinned: Option<&str>) -> Vec<&'a str> {
    let saves: Vec<(&str, u64)> = names.iter().filter_map(|n| Some((n.as_str(), save_name(n)?.0))).collect();
    let Some(&(_, newest)) = saves.last() else {
        return Vec::new();
    };
    let old = saves.len().saturating_sub(keep);
    saves
        .iter()
        .zip(&saves[1..])
        .take(old)
        .filter(|&(&(name, ms), &(next_name, next))| {
            // the newest in its hour or day when the next save is in another
            let hourly = newest - ms < DAY_MS && ms / HOUR_MS != next / HOUR_MS;
            let daily = newest - ms < 7 * DAY_MS && ms / DAY_MS != next / DAY_MS;
            Some(name) != pinned && Some(next_name) != pinned && !hourly && !daily
        })
        .map(|(&(name, _), _)| name)
        .collect()
}

/// The save a prune never removes, and the one tm and the first-start line offer: the newest
/// of `names`, the saves in `dir` oldest first, made before the server started at `start`
/// (seconds), with its time (ms) and trigger. After a crash, it is the last save of the server
/// that crashed. As a server or a session goes down, its panes exit one by one, and each exit
/// save holds fewer (#1691 task 6): an `exit` save with fewer panes than the save just before
/// it is passed over, and so is a run of them, back to the full one. Only those exit saves and
/// the save before each are read; one that cannot be read refuses, by name.
fn pinned<'a>(dir: &Path, names: &'a [String], start: u64) -> Result<Option<(&'a str, u64, &'a str)>, String> {
    for (i, name) in names.iter().enumerate().rev() {
        let Some((ms, trigger)) = save_name(name) else { continue };
        if !before(ms, start) {
            continue;
        }
        if trigger == Trigger::Exit.word() && i > 0 {
            let panes = |n: &str| {
                let read = read_save(&dir.join(n)).map(|v| counts(&v["sessions"])[2]);
                read.map_err(|why| format!("cannot tell whether exit save {name} lost panes: {n} cannot be read: {why}"))
            };
            if panes(name)? < panes(&names[i - 1])? {
                continue;
            }
        }
        return Ok(Some((name, ms, trigger)));
    }
    Ok(None)
}

/// Whether a save made at `ms` is from before the server started at `start` (seconds): one made
/// in the server's own second is not.
fn before(ms: u64, start: u64) -> bool {
    ms / 1000 < start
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
/// first-start line names, and tm's offer with no session running. With no server, or a server
/// with no session, every save counts as from before the start: tm is about to start the server
/// or its session, and a server `exit-empty off` keeps up once its last session closed holds the
/// layout that closed in its own saves. A load from the config file comes before the first
/// session, on a server that has made no save of its own, so its answer is the same. Nothing
/// when there is none. Refused when it cannot be read, as a restore of it would be: 0.8.0 wrote
/// schema 1 under the same names.
fn pinned_line(w: &dyn World) -> Result<String, String> {
    let dir = dir(w)?;
    if !present_dir(&dir, euid())? {
        return Ok(String::new());
    }
    let start = match w.server_up() {
        Ok(false) => u64::MAX,
        Err(why) if why == NO_SERVER => u64::MAX,
        _ => server(w)?.0,
    };
    let _held = lock(&dir, libc::LOCK_SH)?;
    let now = now_ms(w)?;
    let names = saves(&dir)?;
    let Some((name, ms, trigger)) = pinned(&dir, &names, start)? else {
        return Ok(String::new());
    };
    match read_save(&dir.join(name)) {
        Ok(save) => Ok(list_line(name, ms, trigger, &summary(&save["sessions"]), now)),
        Err(why) => Err(format!("the save to restore, {name}, cannot be read: {why}")),
    }
}

/// `layout last`: the last save's record ([`LAST`]) as one line, `<age> ago (<trigger>):
/// <outcome>`. Nothing while no save on this server recorded one. The option can be set by hand,
/// so the trigger and the outcome are [`restore::escaped`]. A value of another shape is refused by
/// its words, never read in part. It is one [`ended_read`] (#2747): a cut read would be empty, as
/// if no save recorded one, and a third cut is the error `tmux cut the read of
/// @cockpit_layout_last three times`.
fn last(w: &dyn World) -> Result<String, String> {
    let said = ended_read(w, "last read", None, &format!("#{{{LAST}}}"), &format!("read of {LAST}")).map_err(|e| match e {
        Reread::Tmux(e) => down(e),
        Reread::Cut(why) | Reread::Bad(why) => why,
    })?;
    let value = said.strip_suffix('\n').unwrap_or(&said);
    if value.is_empty() {
        return Ok(String::new());
    }
    let mut fields = value.splitn(3, '\t');
    let (Some(secs), Some(trigger), Some(outcome)) = (fields.next(), fields.next(), fields.next()) else {
        return Err(not_a_record(value));
    };
    let secs: u64 = match secs.parse() {
        Ok(n) if secs.bytes().all(|b| b.is_ascii_digit()) => n,
        _ => return Err(not_a_record(value)),
    };
    let age = age((now_ms(w)? / 1000).saturating_sub(secs));
    let (trigger, outcome) = (restore::escaped(trigger), restore::escaped(outcome));
    Ok(format!("{age} ago ({trigger}): {outcome}\n"))
}

/// Why `layout last` refuses `value`.
fn not_a_record(value: &str) -> String {
    format!("{LAST} is {value:?}: not a time in seconds, a trigger and an outcome, split by tabs")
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

    /// What [`World::pane_session`] or [`World::pane_command`] answers for a pane.
    type SessionRead = Result<Option<String>, String>;

    pub(super) struct Fake {
        pub(super) home: PathBuf,
        /// no HOME and no XDG_STATE_HOME to read
        homeless: std::cell::Cell<bool>,
        /// how many times the panes were read
        reads: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        pub(super) panes: RefCell<Option<Vec<LayoutPane>>>,
        /// in order, a write whose words start so, and the panes each read after it gives: what
        /// another client made during a restore (#2431)
        pub(super) panes_after: RefCell<Vec<(String, Vec<LayoutPane>)>>,
        /// the rows the read left out
        pub(super) left_out: std::cell::Cell<usize>,
        server: RefCell<Option<String>>,
        now: RefCell<SystemTime>,
        /// the sessions [`World::running`] finds, and the pane each runs in; any other it finds in
        /// [`Fake::panes`] by `resume::running_in`, as `resume::running` reads the live panes (#2860)
        pub(super) running: RefCell<Vec<(String, String)>>,
        /// what [`World::running`] says in place of an answer, when set
        pub(super) running_err: RefCell<Option<String>>,
        pub(super) up: RefCell<Result<bool, String>>,
        /// every write, in order
        pub(super) writes: RefCell<Vec<Vec<String>>>,
        /// a write whose words start so fails with these words of tmux's
        pub(super) fail_on: RefCell<Vec<(String, String)>>,
        /// the windows the writes made, each with its panes: what a restore's listing of every
        /// pane finds (#2746)
        windows: RefCell<Vec<Made>>,
        /// a write whose words start so makes two windows or panes, as when another client made
        /// one at the same time
        pub(super) twin_on: RefCell<Vec<String>>,
        /// the listings of every pane, counted from 0 in the order they are read, that tmux's
        /// format time limit cuts: each comes back as one empty row, with no end mark (#2746)
        pub(super) cut_lists: RefCell<Vec<usize>>,
        /// the listings of every pane, counted as [`Fake::cut_lists`] are, that tmux refuses, as
        /// it refuses one of a session it does not have
        pub(super) refused_lists: RefCell<Vec<usize>>,
        /// how many listings of every pane were read
        lists: std::cell::Cell<usize>,
        /// a write whose words start so makes a pane the listings never find, as one that closed
        /// at once; each is taken by the first write it matches
        pub(super) vanish_on: RefCell<Vec<String>>,
        /// a write whose words start so is followed by a window of one pane in that session at
        /// that index, as another client made at the same time; each is taken by the first write
        /// it matches
        pub(super) foreign_on: RefCell<Vec<(String, String, String)>>,
        /// a write whose words start so gets no answer in time, and is not made (#2695)
        pub(super) late_on: RefCell<Vec<String>>,
        /// a write whose words start so is made, then gets no answer in time (#2695)
        pub(super) made_late_on: RefCell<Vec<String>>,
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
        /// a pane's `#{pane_current_command}` answers, in place of ssh; `None` for a pane that
        /// is not there
        pub(super) command_read: RefCell<Vec<(String, SessionRead)>>,
        /// each pane made, and its command
        made: RefCell<Vec<(String, String)>>,
        /// `$COCKPIT_ACTION`, where a restore names the session to attach to
        pub(super) action: RefCell<Option<String>>,
        /// tmux's words when it refuses `list-sessions`, as when no server runs
        pub(super) sessions_unread: RefCell<Option<String>>,
        /// how many of the next `list-sessions` answers tmux's format time limit cuts: each row
        /// comes back empty, with no end mark, as tmux 3.8 gives it (#2746)
        pub(super) sessions_cut: std::cell::Cell<usize>,
        /// each session a `new-session` made, by its `-s`
        sessions_made: RefCell<Vec<String>>,
        /// the server's `@cockpit_layout_last`, `""` while unset
        pub(super) last: RefCell<String>,
        /// in order, the answers the server's read and `@cockpit_layout_last`'s give in place of
        /// their own, one each (#2747)
        pub(super) said: RefCell<std::collections::VecDeque<Said>>,
        /// how many reads of the server and of `@cockpit_layout_last` were made
        pub(super) displays: std::cell::Cell<usize>,
        /// for each record written, whether a save held the folder as it went out
        records_held: RefCell<Vec<bool>>,
        /// the first write says it has come on the first sender, then waits for the second
        /// to say go on: a restore held at its first step
        pub(super) stall: RefCell<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
    }

    impl Fake {
        pub(super) fn new(home: &Path) -> Fake {
            Fake {
                home: home.to_path_buf(),
                homeless: std::cell::Cell::new(false),
                reads: Default::default(),
                panes: RefCell::new(Some(vec![shell("s", 0, 0, "/a"), claude("s", 1, 0, "/b"), ssh("t", 0, 0, "/c")])),
                panes_after: RefCell::new(Vec::new()),
                left_out: std::cell::Cell::new(0),
                server: RefCell::new(Some("1795900000\u{1f}1\u{1f}\n".into())),
                now: RefCell::new(UNIX_EPOCH + Duration::from_secs(1_795_951_160)),
                running: RefCell::new(Vec::new()),
                running_err: RefCell::new(None),
                up: RefCell::new(Ok(true)),
                writes: RefCell::new(Vec::new()),
                fail_on: RefCell::new(Vec::new()),
                windows: RefCell::new(Vec::new()),
                twin_on: RefCell::new(Vec::new()),
                cut_lists: RefCell::new(Vec::new()),
                refused_lists: RefCell::new(Vec::new()),
                lists: std::cell::Cell::new(0),
                vanish_on: RefCell::new(Vec::new()),
                foreign_on: RefCell::new(Vec::new()),
                late_on: RefCell::new(Vec::new()),
                made_late_on: RefCell::new(Vec::new()),
                claude: RefCell::new("claude".into()),
                readonly: std::cell::Cell::new(false),
                base_index: std::cell::Cell::new(0),
                ids: std::cell::Cell::new(0),
                progress: RefCell::new(Vec::new()),
                session_of: RefCell::new(Vec::new()),
                polls: RefCell::new(Vec::new()),
                command_read: RefCell::new(Vec::new()),
                made: RefCell::new(Vec::new()),
                action: RefCell::new(None),
                sessions_unread: RefCell::new(None),
                sessions_cut: std::cell::Cell::new(0),
                sessions_made: RefCell::new(Vec::new()),
                last: RefCell::new(String::new()),
                said: RefCell::new(std::collections::VecDeque::new()),
                displays: std::cell::Cell::new(0),
                records_held: RefCell::new(Vec::new()),
                stall: RefCell::new(None),
            }
        }

        pub(super) fn dir(&self) -> PathBuf {
            self.home.join(".local/state/tmux-cockpit/layouts")
        }

        fn tick(&self, secs: u64) {
            let t = *self.now.borrow() + Duration::from_secs(secs);
            *self.now.borrow_mut() = t;
        }

        /// The sessions the server has: the live panes', then each one a `new-session` made that
        /// still has a window, as tmux closes a session with its last window.
        fn sessions(&self) -> Vec<String> {
            let windows = self.windows.borrow();
            let made = self.sessions_made.borrow();
            let live = self.panes.borrow().clone().unwrap_or_default();
            let kept = made.iter().filter(|s| windows.iter().any(|w| &w.session == *s)).cloned();
            let mut names: Vec<String> = Vec::new();
            for s in live.into_iter().map(|p| p.session).chain(kept) {
                if !names.contains(&s) {
                    names.push(s);
                }
            }
            names
        }
    }

    /// A window a write made in the fake: its session, id, index and panes.
    pub(super) struct Made {
        session: String,
        id: String,
        index: String,
        panes: Vec<String>,
    }

    /// An answer [`Fake::said`] holds: one read whole, which gets the end mark as tmux's does, or
    /// one tmux's format time limit cut, which tmux gives back without it.
    pub(super) enum Said {
        Whole(String),
        Cut(String),
    }

    impl World for Fake {
        fn var(&self, name: &str) -> Option<String> {
            match name {
                "HOME" => (!self.homeless.get()).then(|| self.home.display().to_string()),
                "COCKPIT_ACTION" => self.action.borrow().clone(),
                _ => None,
            }
        }
        /// The server's start, its `@cockpit_layout_last`, its sessions: the live panes'
        /// first, then each one a `new-session` made, numbered `$0` on, or the panes the writes
        /// made in the session a listing names. A read whose format
        /// ends in [`READ_END`] is answered as tmux answers it, with `\x1f` and a pid before the
        /// newline; the first of [`Fake::said`] stands in for the server's read or the record's.
        fn tmux(&self, args: &[&str]) -> Result<String, TmuxError> {
            let mut args = args.to_vec();
            let fmt = args.last().copied().and_then(|a| a.strip_suffix(READ_END));
            if let Some(fmt) = fmt {
                *args.last_mut().unwrap() = fmt;
            }
            let ended = |s: String| match (fmt, s.strip_suffix('\n')) {
                (None, _) => s,
                (Some(_), Some(line)) => format!("{line}\u{1f}4242\n"),
                (Some(_), None) => format!("{s}\u{1f}4242"),
            };
            let display = args == ["display-message", "-p", "#{@cockpit_layout_last}"] || args == ["display-message", "-p", SERVER_FMT];
            if display {
                self.displays.set(self.displays.get() + 1);
                match self.said.borrow_mut().pop_front() {
                    Some(Said::Whole(s)) => return Ok(ended(s)),
                    Some(Said::Cut(s)) => return Ok(s),
                    None => {}
                }
            }
            if args == ["display-message", "-p", "#{@cockpit_layout_last}"] {
                let up = self.server.borrow().is_some();
                return up
                    .then(|| ended(format!("{}\n", self.last.borrow())))
                    .ok_or_else(|| TmuxError::Failed("no server running on /tmp/fake".into()));
            }
            if args.first() == Some(&"list-sessions") {
                assert_eq!(args, ["list-sessions", "-F", "#{session_id}\u{1f}#{session_name}"]);
                if let Some(said) = &*self.sessions_unread.borrow() {
                    return Err(TmuxError::Failed(said.clone()));
                }
                let names = self.sessions();
                let cut = self.sessions_cut.get();
                self.sessions_cut.set(cut.saturating_sub(1));
                let row = |(i, n): (usize, &String)| match (cut, fmt) {
                    (1.., _) => "\n".to_string(),
                    (0, Some(_)) => format!("${i}\u{1f}{n}\u{1f}4242\n"),
                    (0, None) => format!("${i}\u{1f}{n}\n"),
                };
                return Ok(names.iter().enumerate().map(row).collect());
            }
            if args.first() == Some(&"list-panes") {
                let fields = format!(
                    "{}\u{1f}#{{window_id}}\u{1f}#{{window_index}}\u{1f}#{{pane_id}}",
                    crate::data::NOT_POPUP
                );
                let session = args
                    .get(3)
                    .and_then(|t| t.strip_prefix('=')?.strip_suffix(':'))
                    .expect("=<session>:");
                assert_eq!(args, ["list-panes", "-s", "-t", args[3], "-F", fields.as_str()], "ended: {fmt:?}");
                let k = self.lists.get();
                self.lists.set(k + 1);
                if self.refused_lists.borrow().contains(&k) || !self.sessions().iter().any(|s| s == session) {
                    return Err(TmuxError::Failed(format!("the fake lists no session {session}")));
                }
                if self.cut_lists.borrow().contains(&k) {
                    return Ok("\n".into());
                }
                let end = if fmt.is_some() { "\u{1f}4242" } else { "" };
                let windows = self.windows.borrow();
                let rows = windows.iter().filter(|w| w.session == session).flat_map(|w| {
                    w.panes
                        .iter()
                        .map(move |p| format!("1\u{1f}{}\u{1f}{}\u{1f}{p}{end}\n", w.id, w.index))
                });
                return Ok(rows.collect());
            }
            assert_eq!(args, ["display-message", "-p", SERVER_FMT]);
            self.server
                .borrow()
                .clone()
                .map(ended)
                .ok_or_else(|| TmuxError::Failed("no server running on /tmp/fake".into()))
        }
        fn panes(&self) -> Result<(Vec<LayoutPane>, usize), Unlisted> {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let panes = self
                .panes
                .borrow()
                .clone()
                .ok_or_else(|| Unlisted::Failed("tmux is not reachable".into()))?;
            Ok((panes, self.left_out.get()))
        }
        fn now(&self) -> SystemTime {
            *self.now.borrow()
        }
        fn running(&self, id: &str) -> Result<Option<String>, String> {
            if let Some(why) = self.running_err.borrow().clone() {
                return Err(why);
            }
            let listed = self.running.borrow().iter().find(|(s, _)| s == id).map(|(_, p)| p.clone());
            let panes = self.panes.borrow();
            Ok(listed.or_else(|| crate::resume::running_in(panes.as_deref().unwrap_or_default(), id).map(String::from)))
        }
        fn server_up(&self) -> Result<bool, String> {
            self.up.borrow().clone()
        }
        /// New windows and panes get ids `@n` and `%n`, n counting the writes.
        fn write(&self, args: &[&str]) -> Result<String, WriteError> {
            if let Some((at, go_on)) = self.stall.borrow_mut().take() {
                let _ = at.send(());
                let _ = go_on.recv();
            }
            if args.starts_with(&["set-option", "-g", LAST]) {
                let held = File::open(self.dir()).is_ok_and(|f| hold(f, libc::LOCK_EX, Duration::ZERO).is_err());
                self.records_held.borrow_mut().push(held);
            }
            self.writes.borrow_mut().push(args.iter().map(|a| a.to_string()).collect());
            let line = args.join(" ");
            let mut after = self.panes_after.borrow_mut();
            if after.first().is_some_and(|(p, _)| line.starts_with(p.as_str())) {
                *self.panes.borrow_mut() = Some(after.remove(0).1);
            }
            drop(after);
            if let Some((_, said)) = self.fail_on.borrow().iter().find(|(p, _)| line.starts_with(p.as_str())) {
                return Err(WriteError::Refused(said.clone()));
            }
            if self.late_on.borrow().iter().any(|p| line.starts_with(p.as_str())) {
                return Err(WriteError::Late(args[0].to_string()));
            }
            if let ["set-option", "-g", "@cockpit_layout_last", value] = args {
                *self.last.borrow_mut() = value.to_string();
                return Ok(String::new());
            }
            if args[0] == "new-session"
                && let Some(i) = args.iter().position(|a| *a == "-s")
                && let Some(name) = args.get(i + 1)
            {
                self.sessions_made.borrow_mut().push(unfesc(name));
            }
            let n = self.ids.get() + 1;
            self.ids.set(n);
            if ["new-session", "new-window", "split-window"].contains(&args[0]) {
                let command = args.last().map_or(String::new(), |c| c.to_string());
                self.made.borrow_mut().push((format!("%{n}"), command));
                let at = |flag: &str| {
                    args.iter()
                        .position(|a| *a == flag)
                        .and_then(|i| args.get(i + 1))
                        .copied()
                        .unwrap_or("")
                };
                let vanish = {
                    let mut on = self.vanish_on.borrow_mut();
                    let at = on.iter().position(|p| line.starts_with(p.as_str()));
                    at.map(|i| on.remove(i)).is_some()
                };
                let mut ns = if vanish { Vec::new() } else { vec![n] };
                if self.twin_on.borrow().iter().any(|p| line.starts_with(p.as_str())) {
                    self.ids.set(n + 1);
                    ns.push(n + 1);
                }
                let mut windows = self.windows.borrow_mut();
                // a new-session tmux takes makes a session of that name afresh
                if args[0] == "new-session" {
                    windows.retain(|w| w.session != unfesc(at("-s")));
                }
                for n in ns {
                    let (session, index) = match args[0] {
                        "split-window" => {
                            let into = windows.iter_mut().find(|w| w.panes.iter().any(|p| p == at("-t")));
                            into.expect("a split of a pane made").panes.push(format!("%{n}"));
                            continue;
                        }
                        "new-session" => (unfesc(at("-s")), self.base_index.get().to_string()),
                        _ => {
                            let (s, i) = at("-t")
                                .strip_prefix('=')
                                .and_then(|t| t.rsplit_once(':'))
                                .expect("=<session>:<index>");
                            (s.to_string(), i.to_string())
                        }
                    };
                    windows.push(Made {
                        session,
                        id: format!("@{n}"),
                        index,
                        panes: vec![format!("%{n}")],
                    });
                }
                let mut foreign = self.foreign_on.borrow_mut();
                if let Some(i) = foreign.iter().position(|(p, _, _)| line.starts_with(p.as_str())) {
                    let (_, session, index) = foreign.remove(i);
                    let m = self.ids.get() + 1;
                    self.ids.set(m);
                    windows.push(Made {
                        session,
                        id: format!("@{m}"),
                        index,
                        panes: vec![format!("%{m}")],
                    });
                }
            }
            if self.made_late_on.borrow().iter().any(|p| line.starts_with(p.as_str())) {
                return Err(WriteError::Late(args[0].to_string()));
            }
            // no -P: tmux says nothing of what it made
            Ok(String::new())
        }
        fn readonly(&self) -> bool {
            self.readonly.get()
        }
        fn claude(&self) -> String {
            self.claude.borrow().clone()
        }
        /// `managed` under the fake's home, empty unless a test makes it
        fn managed(&self) -> PathBuf {
            self.home.join("managed")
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
        /// The scripted answer, else ssh, which tmux names a restored ssh pane by once it runs.
        fn pane_command(&self, pane: &str) -> Result<Option<String>, String> {
            if let Some((_, said)) = self.command_read.borrow().iter().find(|(p, _)| p == pane) {
                return said.clone();
            }
            Ok(Some("ssh".into()))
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
            id: format!("%{}", u64::from(window) * 10 + u64::from(pane)),
            layout: format!("lay{window}"),
            auto_name: true,
            pane,
            cwd: Some(cwd.into()),
            runs,
            wrapper: None,
            shell_env: None,
            claude_session: None,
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
            claude_session: Some(ID.into()),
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

    #[test]
    fn a_server_is_up_none_or_what_tmux_said() {
        assert_eq!(up(Ok("$0\n".into())), Ok(true));
        // `exit-empty off` keeps a server up with no session: list-sessions answers nothing
        assert_eq!(up(Ok(String::new())), Ok(false));
        let failed = |s: &str| Err(TmuxError::Failed(s.into()));
        assert_eq!(
            up(failed("no server running on /tmp/t/default")),
            Err("no tmux server running".into())
        );
        assert_eq!(up(Err(TmuxError::Unreachable)), Err("tmux is not reachable".into()));
        assert_eq!(up(failed("tmux exited 1")), Err("tmux is not reachable: tmux exited 1".into()));
        // #2374: tmux's words that start as ours are still tmux's
        let same = up(failed("tmux is not reachable here"));
        assert_eq!(same, Err("tmux is not reachable: tmux is not reachable here".into()));
        assert_eq!(
            up(Err(TmuxError::NoAnswer)),
            Err("tmux is not reachable: tmux did not answer in 2 s".into())
        );
        // #1849: the refusal stays one line
        assert_eq!(up(failed("bad\nserver")), Err(r"tmux is not reachable: bad\nserver".into()));
    }

    #[test]
    fn parse_takes_save_list_last_pinned_plan_and_restore_and_nothing_else() {
        let p = |a: &[&str]| parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(p(&["plan", "latest"]), Ok(Cmd::Plan("latest".into())));
        assert_eq!(p(&["plan"]), Err(Fail::Usage));
        assert_eq!(p(&["plan", "a", "b"]), Err(Fail::Usage));
        assert_eq!(p(&["restore", "latest"]), Ok(Cmd::Restore("latest".into())));
        assert_eq!(p(&["restore"]), Err(Fail::Usage));
        assert_eq!(p(&["save"]), Ok(Cmd::Save(Trigger::Manual)));
        assert_eq!(p(&["save", "--auto", "event"]), Ok(Cmd::Save(Trigger::Event)));
        assert_eq!(p(&["save", "--auto", "timer"]), Ok(Cmd::Save(Trigger::Timer)));
        assert_eq!(p(&["save", "--auto", "exit"]), Ok(Cmd::Save(Trigger::Exit)));
        assert_eq!(p(&["save", "--trigger", "timer"]), Err(Fail::Usage));
        assert_eq!(p(&["list"]), Ok(Cmd::List));
        assert_eq!(p(&["list", "x"]), Err(Fail::Usage));
        assert_eq!(p(&["last"]), Ok(Cmd::Last));
        assert_eq!(p(&["last", "x"]), Err(Fail::Usage));
        assert_eq!(p(&["every", ""]), Ok(Cmd::Every(String::new())));
        assert_eq!(p(&["every"]), Err(Fail::Usage));
        assert_eq!(p(&["pinned"]), Ok(Cmd::Pinned));
        assert_eq!(p(&["pinned", "x"]), Err(Fail::Usage));
        assert_eq!(p(&[]), Err(Fail::Usage));
    }

    #[test]
    fn the_interval_is_minutes_from_1_to_999999_or_off() {
        assert_eq!(every(""), Ok(Some(900)));
        assert_eq!(every("off"), Ok(None));
        assert_eq!(every("002"), Ok(Some(120)));
        assert_eq!(every("1"), Ok(Some(60)));
        assert_eq!(every("999999"), Ok(Some(59_999_940)));
        for bad in ["x", "0", "00", "1000000", "-5", "1.5", " 2", "+2", "Off"] {
            let why = format!("@cockpit_layout_interval is '{bad}': minutes from 1 to 999999, or off");
            assert_eq!(every(bad), Err(why), "{bad}");
        }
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
                                               "args": ["--add-dir", "/d"], "args_fault": null, "left_out": [] } } } ] } ] },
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

    /// #1691 task 6: each save leaves its time in seconds, its trigger and its outcome in the
    /// server's `@cockpit_layout_last`, after it saved, found the newest save the same, or
    /// failed. A failure keeps the whole reason, which is one line (#1849), and `layout last`
    /// prints it.
    #[test]
    fn each_save_records_its_time_trigger_and_outcome() {
        let t = Tmp::new("record");
        let w = Fake::new(&t.0);
        let recorded = || {
            let writes = w.writes.borrow();
            let last = writes.last().cloned().unwrap_or_default();
            (writes.len(), last)
        };
        let record = |n: usize, value: &str| (n, ["set-option", "-g", "@cockpit_layout_last", value].map(String::from).to_vec());
        go(&w, &["save"]).unwrap();
        assert_eq!(recorded(), record(1, "1795951160\tmanual\tsaved 1795951160000-manual.json"));
        w.tick(60);
        w.left_out.set(1);
        go(&w, &["save"]).unwrap();
        let same = "1795951220\tmanual\tsame as 1795951160000-manual.json";
        assert_eq!(recorded(), record(2, same));
        *w.panes.borrow_mut() = Some(vec![]);
        w.tick(60);
        assert!(go(&w, &["save"]).is_err());
        let failed = "1795951280\tmanual\tfailed: tmux has no pane to save; left out 1 pane whose row did not parse";
        assert_eq!(recorded(), record(3, failed));
        w.left_out.set(0);
        *w.panes.borrow_mut() = Some(vec![shell("s", 0, 0, "/moved")]);
        *w.server.borrow_mut() = Some("1795900000\u{1f}1\u{1f}x\ny\n".into());
        w.tick(1);
        let why = r"@cockpit_layout_keep is 'x\ny': a whole number of saves, 1 or more";
        assert_eq!(go(&w, &["save"]), Err(Fail::Refused(why.into())));
        assert_eq!(recorded(), record(4, &format!("1795951281\tmanual\tfailed: {why}")));
        assert_eq!(go(&w, &["last"]), Ok(format!("0s ago (manual): failed: {why}\n")));
        assert!(w.progress.borrow().is_empty(), "{:?}", w.progress.borrow());
    }

    /// A record tmux does not take leaves the save as it was, its line and exit code or its
    /// refusal, and says so on one line of stderr, with tmux's words (#1849).
    #[test]
    fn a_record_tmux_does_not_take_leaves_the_save_as_it_was() {
        let t = Tmp::new("unkept");
        let w = Fake::new(&t.0);
        w.fail_on
            .borrow_mut()
            .push(("set-option -g @cockpit_layout_last".into(), "bad\nrecord".into()));
        let mut out = Vec::new();
        assert_eq!(run(&["save".to_string()], &w, &mut out), Ok(0));
        let line = "saved 1795951160000-manual.json: 2 sessions, 3 windows, 3 panes (1 claude, 1 ssh)\n";
        assert_eq!(String::from_utf8(out).unwrap(), line);
        let note = r"cockpit-tui: layout: the record of this save was not kept in @cockpit_layout_last: bad\nrecord".to_string();
        assert_eq!(*w.progress.borrow(), [note.clone()]);
        *w.panes.borrow_mut() = Some(vec![]);
        assert_eq!(go(&w, &["save"]), Err(Fail::Refused("tmux has no pane to save".into())));
        assert_eq!(*w.progress.borrow(), [note.clone(), note]);
        assert_eq!(*w.last.borrow(), "");
    }

    /// #2695: a record tmux does not answer may still be kept: the line says that, not that it was
    /// not kept.
    #[test]
    fn a_record_tmux_does_not_answer_says_it_may_still_be_kept() {
        let t = Tmp::new("latekept");
        let w = Fake::new(&t.0);
        w.late_on.borrow_mut().push("set-option -g @cockpit_layout_last".into());
        let mut out = Vec::new();
        assert_eq!(run(&["save".to_string()], &w, &mut out), Ok(0));
        let note = "cockpit-tui: layout: tmux did not answer set-option in 2 s; it may still do it";
        assert_eq!(*w.progress.borrow(), [note.to_string()]);
    }

    /// #1691 task 6: `layout last` is the record as one line, `<age> ago (<trigger>): <outcome>`,
    /// a failure too; nothing while no save recorded one. A value of another shape is refused by
    /// its words, and so is a server tmux cannot read.
    #[test]
    fn last_is_the_records_age_trigger_and_outcome() {
        let t = Tmp::new("last");
        let w = Fake::new(&t.0);
        assert_eq!(go(&w, &["last"]).unwrap(), "");
        go(&w, &["save"]).unwrap();
        w.tick(300);
        assert_eq!(go(&w, &["last"]).unwrap(), "5m ago (manual): saved 1795951160000-manual.json\n");
        *w.panes.borrow_mut() = Some(vec![]);
        assert!(go(&w, &["save"]).is_err());
        w.tick(7200);
        assert_eq!(go(&w, &["last"]).unwrap(), "2h ago (manual): failed: tmux has no pane to save\n");
        *w.last.borrow_mut() = "1795958660\tevent\tsaved a\tb".into();
        assert_eq!(go(&w, &["last"]).unwrap(), "0s ago (event): saved a\\tb\n");
        for bad in [
            "soon\tmanual\tsaved a",
            "+5\tmanual\tsaved a",
            "\tmanual\tsaved a",
            "1795951160\tmanual",
            "1795951160",
        ] {
            *w.last.borrow_mut() = bad.into();
            let why = format!("@cockpit_layout_last is {bad:?}: not a time in seconds, a trigger and an outcome, split by tabs");
            assert_eq!(go(&w, &["last"]), Err(Fail::Refused(why)), "{bad:?}");
        }
        *w.server.borrow_mut() = None;
        assert_eq!(go(&w, &["last"]), Err(Fail::Refused("no tmux server running".into())));
    }

    /// #2747: a read of the record tmux cut, here to an empty line, is read again, and the whole
    /// second answer is the record: never nothing, as if no save had recorded one.
    #[test]
    fn a_cut_read_of_the_record_is_read_again() {
        let t = Tmp::new("lastcut");
        let w = Fake::new(&t.0);
        let record = "1795951160\tmanual\tsaved 1795951160000-manual.json";
        let answers = [Said::Cut("\n".into()), Said::Whole(format!("{record}\n"))];
        w.said.borrow_mut().extend(answers);
        let line = "0s ago (manual): saved 1795951160000-manual.json\n";
        assert_eq!((go(&w, &["last"]), w.displays.get()), (Ok(line.into()), 2));
    }

    /// #2747: a read of the record tmux cut at each of three reads is refused by the cut. Each cut
    /// writes its line in the log, with the read's label (#2699).
    #[test]
    fn a_read_of_the_record_cut_three_times_is_refused() {
        let t = Tmp::new("lastcut3");
        let w = Fake::new(&t.0);
        w.said.borrow_mut().extend([
            Said::Cut("\n".into()),
            Said::Cut("1795951160\tman\n".into()),
            Said::Cut("\n".into()),
        ]);
        let why = "tmux cut the read of @cockpit_layout_last three times";
        assert_eq!((go(&w, &["last"]), w.displays.get()), (Err(Fail::Refused(why.into())), 3));
        let want = [
            "tmux cut last read -, try 1 of 3",
            "tmux cut last read -, try 2 of 3",
            "tmux cut the last read - three times",
        ];
        assert_eq!(child_log("layout::tests::log_child", "last"), want);
    }

    /// #1859: a record set by hand stays on one line with no control character: its trigger and
    /// its outcome are each escaped.
    #[test]
    fn last_escapes_a_records_trigger_and_outcome() {
        let t = Tmp::new("lastraw");
        let w = Fake::new(&t.0);
        let rows = [
            (
                "1795951160\tevent\tsaved a\n\u{1b}[31m\u{202e}\u{2028}b",
                r"0s ago (event): saved a\n\u{1b}[31m\u{202e}\u{2028}b",
            ),
            ("1795951160\te\n\u{1b}v\tsaved a", r"0s ago (e\n\u{1b}v): saved a"),
        ];
        for (record, line) in rows {
            *w.last.borrow_mut() = record.into();
            assert_eq!(go(&w, &["last"]).unwrap(), format!("{line}\n"));
        }
    }

    /// The account a restore needs: the dir, `""` for the default dir, and `null`, never the
    /// default, when the hooks recorded none. A pane whose claude runs no session saves it as
    /// `null` too (#2048).
    #[test]
    fn a_claude_pane_keeps_its_config_dir_the_default_or_null_when_none_was_recorded() {
        let t = Tmp::new("noid");
        let w = Fake::new(&t.0);
        let run = |id: Option<&str>, cfg: Option<&str>| {
            {
                let mut ps = w.panes.borrow_mut();
                let p = &mut ps.as_mut().unwrap()[1];
                (p.claude_session, p.cfg) = (id.map(String::from), cfg.map(String::from));
            }
            w.tick(1);
            go(&w, &["save"]).unwrap();
            let v = read_save(&w.dir().join(names(&w).last().unwrap())).unwrap();
            v["sessions"][0]["windows"][1]["panes"][0]["run"].clone()
        };
        let rest = |session: Value, config: Value| {
            json!({ "claude": {
                "session": session, "config": config, "dir": "/b0",
                "args": ["--add-dir", "/d"], "args_fault": null, "left_out": []
            } })
        };
        assert_eq!(run(None, None), rest(Value::Null, Value::Null));
        assert_eq!(run(Some(ID), Some("")), rest(json!(ID), json!("")));
        assert_eq!(run(Some(ID), Some("/h/.c2")), rest(json!(ID), json!("/h/.c2")));
    }

    /// #2169: a claude found behind a wrapper keeps its flags, with notes on the wrapper and the
    /// variables it set, and a wrapper that could not be read is the pane's fault, with no note.
    #[test]
    fn a_wrapped_claude_notes_its_wrapper_and_an_unread_one_is_its_fault() {
        let mut p = claude("s", 0, 0, "/a");
        let notes = |p: &LayoutPane| {
            let c = run_of(p)["claude"].clone();
            ["args", "args_fault", "left_out"].map(|k| c[k].clone())
        };
        let args = json!(["--add-dir", "/d"]);
        p.wrapper = Some(Ok(Wrapper {
            name: "wrap-env".into(),
            env: vec!["A".into(), "B".into()],
        }));
        let want = json!(["its wrapper wrap-env", "the env A, B"]);
        assert_eq!(notes(&p), [args.clone(), Value::Null, want]);
        p.wrapper = Some(Ok(Wrapper {
            name: "wrap-sh".into(),
            env: vec![],
        }));
        assert_eq!(notes(&p), [args, Value::Null, json!(["its wrapper wrap-sh"])]);
        // a restore sets CLAUDE_CONFIG_DIR again from a saved config, so only then is it no loss
        p.wrapper = Some(Ok(Wrapper {
            name: "wrap-cfg".into(),
            env: vec!["A".into(), "CLAUDE_CONFIG_DIR".into()],
        }));
        let saved = json!(["its wrapper wrap-cfg", "the env A"]);
        assert_eq!(notes(&p)[2], saved);
        p.cfg = None;
        let unsaved = json!(["its wrapper wrap-cfg", "the env A, CLAUDE_CONFIG_DIR"]);
        assert_eq!(notes(&p)[2], unsaved);
        p.wrapper = Some(Err("no foreground job".into()));
        let fault = json!("its wrapper could not be read: no foreground job");
        assert_eq!(notes(&p), [Value::Null, fault, json!([])]);
    }

    /// #2512: a claude its shell started notes the variables the shell was not started with, in
    /// the wrapper's wording, without CLAUDE_CONFIG_DIR when the config is saved, and a shell that
    /// could not be read is the pane's fault, with no note.
    #[test]
    fn a_shell_claude_notes_the_env_its_shell_lacks_and_an_unread_shell_is_its_fault() {
        let mut p = claude("s", 0, 0, "/a");
        let notes = |p: &LayoutPane| {
            let c = run_of(p)["claude"].clone();
            ["args", "args_fault", "left_out"].map(|k| c[k].clone())
        };
        let args = json!(["--add-dir", "/d"]);
        p.shell_env = Some(Ok(vec![]));
        assert_eq!(notes(&p), [args.clone(), Value::Null, json!([])]);
        p.shell_env = Some(Ok(vec!["A".into(), "CLAUDE_CONFIG_DIR".into()]));
        assert_eq!(notes(&p), [args, Value::Null, json!(["the env A"])]);
        p.cfg = None;
        assert_eq!(notes(&p)[2], json!(["the env A, CLAUDE_CONFIG_DIR"]));
        p.shell_env = Some(Err("no foreground job".into()));
        let fault = json!("its shell could not be read: no foreground job");
        assert_eq!(notes(&p), [Value::Null, fault, json!([])]);
    }

    /// #1691: a Claude pane keeps the folder its session started in, `null` when none was
    /// recorded. It keeps the flags to pass again with the notes on what they leave out, or the
    /// reason there are none, and then no note. An argv that could not be read, or an empty one,
    /// is such a reason and never `[]`.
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
            ["dir", "args", "args_fault", "left_out"].map(|k| c[k].clone())
        };
        let argv = |flags: &str| Runs::Claude(Some(words(&format!("claude|{flags}"))));
        // JSON typed as a value is kept as typed (#2008)
        let args = json!(["--add-dir", "/d", "--mcp-config", "{}"]);
        assert_eq!(
            run(argv("--add-dir|/d|--mcp-config|{}|--dangerously-skip-permissions"), Some("/s0")),
            [json!("/s0"), args, Value::Null, json!(["bypassPermissions"])]
        );
        let none = |why: &str| [Value::Null, Value::Null, json!(why), json!([])];
        assert_eq!(
            run(argv("--dangerously-skip-permissions|--add-dir|/d|--settings|s"), None),
            none("--settings s: not an absolute path")
        );
        let unread = none("its flags could not be read");
        assert_eq!(run(Runs::Claude(None), None), unread);
        assert_eq!(run(Runs::Claude(Some(Vec::new())), None), unread);
    }

    /// The words of `s`, split at each `|`, so one can be empty or hold a space; none for `""`.
    fn words(s: &str) -> Vec<String> {
        s.split('|').filter(|_| !s.is_empty()).map(String::from).collect()
    }

    const PATH_FLAGS: [&str; 4] = ["--mcp-config", "--add-dir", "--plugin-dir", "--settings"];
    const TOOL_FLAGS: [&str; 5] = [
        "--tools",
        "--allowedTools",
        "--allowed-tools",
        "--disallowedTools",
        "--disallowed-tools",
    ];

    /// #1691: one row per rule of the flags a restore passes again, Claude Code's "Flags to pass
    /// again when you resume": the flags, the words kept, the notes. A restore reads what is kept
    /// the same, with nothing to leave out.
    #[test]
    fn pass_again_keeps_only_the_flags_a_resume_does_not_restore() {
        let row = |flags: &str, args: &str, notes: &[&str]| {
            let (flags, args) = (words(flags), words(args));
            let pass = pass_again(&flags).unwrap();
            assert_eq!(pass.args, args, "{flags:?}");
            assert_eq!(pass.left_out, notes, "{flags:?}");
            let again = pass_again(&args).unwrap();
            assert_eq!(again.args, args, "{flags:?}");
            assert!(again.left_out.is_empty(), "{flags:?}");
        };
        // the docs' list: a many-value flag takes each word up to the next flag, and is written
        // again before each value after the first, as typed (#1980), and a one-value flag takes
        // exactly one
        for flag in ["--mcp-config", "--add-dir"] {
            row(&format!("{flag}|/a|/b|-c|/c"), &format!("{flag}|/a|{flag}|/b"), &[]);
        }
        for flag in TOOL_FLAGS {
            row(&format!("{flag}|Edit|Read|-c|Bash"), &format!("{flag}|Edit|{flag}|Read"), &[]);
        }
        for flag in ["--plugin-dir", "--settings", "--fallback-model"] {
            row(&format!("{flag}|/a|/b"), &format!("{flag}|/a"), &[]);
        }
        // --tools as Claude Code reads it (#1973): each word up to the next flag, one that reads as
        // a name too, while a --tools=value takes no other word and a -- ends the flags. The save
        // writes --tools again before each value after the first, after a prompt typed first too,
        // and keeps one value as it is (#1980)
        row("--tools|Edit|Bash", "--tools|Edit|--tools|Bash", &[]);
        row("--tools|Edit,Read|Bash|-c", "--tools|Edit,Read|--tools|Bash", &[]);
        row(
            "--tools|Edit,Bash|Read|--add-dir|/a",
            "--tools|Edit,Bash|--tools|Read|--add-dir|/a",
            &[],
        );
        row("--tools|Edit|Continue", "--tools|Edit|--tools|Continue", &[]);
        row("--tools||Continue", "--tools||--tools|Continue", &[]);
        row(
            "do it|--tools|Edit|Foo-bar|Baz-qux",
            "--tools|Edit|--tools|Foo-bar|--tools|Baz-qux",
            &[],
        );
        row("--tools|Edit,Bash", "--tools|Edit,Bash", &[]);
        row("--tools=Edit,Bash", "--tools=Edit,Bash", &[]);
        row("--tools=Edit|Bash", "--tools=Edit", &[]);
        row("--tools|Edit|--|Bash", "--tools|Edit", &[]);
        row("", "", &[]);
        row("--add-dir=/a|/b|--settings=/s.json", "--add-dir=/a|--settings=/s.json", &[]);
        row("--add-dir|/a|--|--add-dir|/b|--strict-mcp-config", "--add-dir|/a", &[]);
        row("--add-dir|/a|--|--restricted|--verbose|- fix the login bug", "--add-dir|/a", &[]);
        // one dash alone is no flag, and after the value of a one-value flag an ordinary word
        row("-|x|--add-dir|/a|--settings|/s|-|/b", "--add-dir|/a|--settings|/s", &[]);
        let twice = "--add-dir|/b|--add-dir|/a|--settings|/2|--settings|/1|--mcp-config|/m|--mcp-config=/n";
        row(twice, twice, &[]);
        let empty = "--fallback-model=a,b|--tools||--allowedTools|Bash|Read";
        row(empty, "--fallback-model=a,b|--tools||--allowedTools|Bash|--allowedTools|Read", &[]);
        // #2008: JSON typed as a value of --mcp-config or --settings is kept as typed, in its place
        // among the files, before and after them, in one use or several, and a flag word goes before
        // it as before any value after the first (#1980)
        row("--mcp-config|{}|/m.json", "--mcp-config|{}|--mcp-config|/m.json", &[]);
        row(
            "--mcp-config|/m.json|{}|/n.json",
            "--mcp-config|/m.json|--mcp-config|{}|--mcp-config|/n.json",
            &[],
        );
        row(
            "--mcp-config|{}|{}|--add-dir|/a|--mcp-config|/m.json",
            "--mcp-config|{}|--mcp-config|{}|--add-dir|/a|--mcp-config|/m.json",
            &[],
        );
        for flags in [
            "--mcp-config|/m.json|--mcp-config| \t{\"x\":1}",
            "--mcp-config={}|--add-dir|/a|--mcp-config={}",
            "--settings|{\"a\":1}|--settings|/s.json",
            "--settings= \t{\"a\":1}|--settings={}",
        ] {
            row(flags, flags, &[]);
        }
        const B: &str = "bypassPermissions";
        row("--dangerously-skip-permissions", "", &[B]);
        row("--permission-mode|bypassPermissions", "", &[B]);
        row("--permission-mode=bypassPermissions", "", &[B]);
        row(
            "--dangerously-skip-permissions|--permission-mode|bypassPermissions|--permission-mode=bypassPermissions",
            "",
            &[B],
        );
        const A: &str = "--allow-dangerously-skip-permissions";
        row(&format!("{A}|{A}|--dangerously-skip-permissions"), "", &[A, B]);
        row(&format!("{A}=x|--dangerously-skip-permissions=x|fix"), "", &[A, B]);
        row(
            "--model|opus|--permission-mode|plan|-p|-c|--resume|x|--session-id|x|--fork-session|fix",
            "",
            &[],
        );
    }

    /// #2859: the conversation `--resume` names, as its next word or its `=value`. A flag after
    /// it is no id, and neither is the end of the words.
    #[test]
    fn pass_again_reads_the_conversation_a_resume_names() {
        for (flags, resumes) in [
            ("--resume|x", Some("x")),
            ("--resume=x|--verbose", Some("x")),
            ("--resume|--verbose", None),
            ("--resume|--verbose|x", None),
            ("--verbose|--resume", None),
        ] {
            assert_eq!(pass_again(&words(flags)).unwrap().resumes, resumes, "{flags:?}");
        }
    }

    /// #2859: with `--fork-session` anywhere in the words, `--resume` names no conversation that
    /// claude runs: it runs a new one.
    #[test]
    fn pass_again_reads_no_conversation_a_forked_resume_names() {
        for flags in [
            "--resume|x|--fork-session",
            "--fork-session|--resume=x",
            "--fork-session|--resume|x",
        ] {
            assert_eq!(pass_again(&words(flags)).unwrap().resumes, None, "{flags:?}");
        }
    }

    /// #1691: one row per fault, for which none of the flags are kept: the flags, and the reason.
    /// It names the flag, and the path as typed when that is the flag's first value. It never
    /// holds a later value, which can be a prompt, or JSON typed as a value, which is kept
    /// (#2008).
    #[test]
    fn a_fault_in_one_flag_keeps_none_of_them() {
        let row = |flags: &str, why: &str| assert_eq!(pass_again(&words(flags)), Err(why.into()), "{flags:?}");
        for flag in ["--strict-mcp-config", "--setting-sources"] {
            for given in [format!("--add-dir|/a|{flag}"), format!("{flag}|user"), format!("{flag}=user")] {
                row(&given, &format!("a restore cannot pass {flag} again"));
            }
        }
        for flag in PATH_FLAGS {
            for path in ["d", "./d", "../d e", "~/d"] {
                let why = format!("{flag} {path}: not an absolute path");
                row(&format!("{flag}|{path}"), &why);
                row(&format!("{flag}={path}"), &why);
            }
        }
        for flag in ["--mcp-config", "--add-dir"] {
            for later in ["../d", ""] {
                let why = format!("a later value of {flag}: not an absolute path");
                row(&format!("{flag}|/a|{later}"), &why);
            }
        }
        // JSON is the first value, so the next one is a later one
        row("--mcp-config|{}|m.json", "a later value of --mcp-config: not an absolute path");
        // a dash alone after a value is one more value, as Claude Code reads it, so a deny rule
        // after it is never lost (#1797)
        for (flag, first) in [("--add-dir", "/a"), ("--mcp-config", "/m.json")] {
            let why = format!("a later value of {flag}: not an absolute path");
            for rest in ["-|/b", "-", "-|--verbose"] {
                row(&format!("{flag}|{first}|{rest}"), &why);
            }
        }
        for flag in TOOL_FLAGS {
            let why = format!("a value of {flag} is no tool name or rule");
            for rest in ["-|Bash", "-", "-|--verbose"] {
                row(&format!("{flag}|Edit|{rest}"), &why);
            }
        }
        // a later word of --tools that reads as no tool name or rule, such as a prompt, is refused
        // as a first one is (#1973)
        for given in ["--tools|Edit|fix the login bug", "--tools|default|-"] {
            row(given, "a value of --tools is no tool name or rule");
        }
        for flag in PATH_FLAGS.iter().chain(&TOOL_FLAGS).chain(&["--fallback-model"]) {
            for given in [
                flag.to_string(),
                format!("{flag}|--|/a"),
                format!("{flag}|-x"),
                format!("{flag}=-x"),
            ] {
                row(&given, &format!("{flag} has no value, or one that starts with -"));
            }
        }
        for flag in PATH_FLAGS.iter().chain(&["--fallback-model"]) {
            for given in [format!("{flag}|"), format!("{flag}=")] {
                row(&given, &format!("{flag} has an empty value"));
            }
        }
        // #2008: a JSON value is kept and read past, so a fault after it is the reason. A value of
        // --add-dir or --plugin-dir that starts with { is a relative path
        row(
            "--settings|{\"a\":1}|--mcp-config|m.json",
            "--mcp-config m.json: not an absolute path",
        );
        row(
            "--mcp-config|/m.json|{}|m.json",
            "a later value of --mcp-config: not an absolute path",
        );
        for flag in ["--add-dir", "--plugin-dir"] {
            row(&format!("{flag}|{{}}"), &format!("{flag} {{}}: not an absolute path"));
        }
    }

    /// The flags that are dropped, but for the bypass flags, and whether a note names each: the
    /// ones with one value, with an optional one and with none.
    const DROP_ONE: [(&str, bool); 9] = [
        ("--model", false),
        ("--permission-mode", false),
        ("--session-id", false),
        ("--name", false),
        ("-n", false),
        ("--effort", true),
        ("--autocompact", true),
        ("--debug-file", true),
        ("--teammate-mode", true),
    ];
    const DROP_MAYBE: [(&str, bool); 4] = [("--resume", false), ("-r", false), ("--from-pr", false), ("--debug", true)];
    const DROP_NONE: [(&str, bool); 9] = [
        ("--print", false),
        ("-p", false),
        ("--continue", false),
        ("-c", false),
        ("--fork-session", false),
        ("--teleport", false),
        ("--verbose", true),
        ("--ide", true),
        ("--ax-screen-reader", true),
    ];

    /// #1691: each dropped flag goes with its value, in each way to give it one, and with its one
    /// note or none. Given twice around a flag that is passed again, it leaves that one as it is.
    #[test]
    fn each_dropped_flag_goes_with_its_value_and_its_note_or_none() {
        let row = |given: String, flag: &str, noted: bool| {
            let flags = words(&format!("{given}|--add-dir|/a|{given}"));
            let pass = pass_again(&flags).map(|pass| (pass.args.join("|"), pass.left_out));
            let notes: Vec<String> = noted.then(|| flag.to_string()).into_iter().collect();
            assert_eq!(pass, Ok(("--add-dir|/a".to_string(), notes)), "{given}");
        };
        for (flag, noted) in DROP_ONE {
            for value in ["x", "", "fix the login bug"] {
                row(format!("{flag}|{value}"), flag, noted);
                if flag.starts_with("--") {
                    row(format!("{flag}={value}"), flag, noted);
                }
            }
        }
        for (flag, noted) in DROP_MAYBE {
            row(flag.to_string(), flag, noted);
            row(format!("{flag}|x"), flag, noted);
            if flag.starts_with("--") {
                row(format!("{flag}=x"), flag, noted);
            }
        }
        for (flag, noted) in DROP_NONE {
            row(flag.to_string(), flag, noted);
            row(format!("{flag}|x"), flag, noted);
        }
    }

    /// #1691: a dropped flag with one value takes the word after it. So that word is never read as
    /// a flag, a listed one or not: one that starts with `-` is a fault, and so is none.
    #[test]
    fn a_dropped_flags_value_is_never_read_as_a_flag() {
        for (flag, _) in DROP_ONE {
            let mut given = ["", "|--", "|--add-dir|/a", "|--verbose", "|--restricted", "|-"]
                .map(|rest| format!("{flag}{rest}"))
                .to_vec();
            if flag.starts_with("--") {
                given.push(format!("{flag}=-x"));
            }
            for given in given {
                let why = format!("{flag} has no value, or one that starts with -");
                assert_eq!(pass_again(&words(&given)), Err(why), "{given}");
            }
        }
    }

    /// #1691: a flag that is not listed is a fault, as it can limit or change the session, and
    /// nothing after it is read. So are short flags joined to each other or to a value, and a
    /// `=value` on a flag that takes none. The reason names the flag without its value.
    #[test]
    fn a_flag_that_is_not_listed_is_a_fault_that_names_it() {
        let row = |given: String, flag: &str| {
            let why = format!("a restore cannot pass {flag} again");
            assert_eq!(pass_again(&words(&given)), Err(why), "{given}");
        };
        for flag in [
            "--restricted",
            "--safe-mode",
            "--bare",
            "--disable-slash-commands",
            "--no-chrome",
            "--chrome",
            "--agent",
            "--agents",
            "--system-prompt",
            "--system-prompt-file",
            "--append-system-prompt",
            "--append-system-prompt-file",
            "--system-prompt-snapshot",
            "--worktree",
            "-w",
            "--plugin-url",
            "--strict-mcp-config",
            "--setting-sources",
            "--new-in-2027",
            "-x",
            "-pc",
            "-nfix",
        ] {
            row(flag.to_string(), flag);
            row(format!("--add-dir|/a|--verbose|{flag}|fix it"), flag);
            row(format!("{flag}|--settings|{{}}|- fix it"), flag);
            row(format!("{flag}=fix it, please"), flag);
        }
        for (flag, _) in DROP_NONE {
            row(format!("{flag}=x"), flag);
        }
        for flag in ["-n", "-r"] {
            row(format!("{flag}=x"), flag);
        }
    }

    /// #1691: a word that starts with `-` can be a prompt. The reason shows none of it when it does
    /// not read as a flag's name: one or two dashes, an ASCII letter, then only ASCII letters,
    /// digits and dashes.
    #[test]
    fn a_word_that_reads_as_no_flags_name_is_a_fault_that_holds_none_of_it() {
        for word in [
            "- fix the login bug",
            "-fix the login bug",
            "--fix the login bug=now",
            "--fix_it",
            "--fix\nit",
            "---fix",
            "--=fix",
            "-=fix",
            "-1",
            "--1st",
            "--é",
            "--fixé",
        ] {
            let why = Err("a restore does not know one of its flags".to_string());
            assert_eq!(pass_again(&words(word)), why, "{word:?}");
            assert_eq!(pass_again(&words(&format!("--add-dir|/a|{word}"))), why, "{word:?}");
        }
    }

    /// #1691: of a word that can be a prompt, of a dropped value and of what comes after a flag
    /// that is not listed, nothing is in the save, but for a word that reads as that flag's name.
    #[test]
    fn neither_a_dropped_value_nor_an_unlisted_flags_is_in_the_save() {
        let t = Tmp::new("unlisted");
        let w = Fake::new(&t.0);
        const UNKNOWN: &str = "a restore does not know one of its flags";
        const SYSTEM: &str = "a restore cannot pass --append-system-prompt again";
        // the flags, the text to look for, and the reason or none
        for (flags, text, why) in [
            ("- fix the login bug", "fix", Some(UNKNOWN)),
            ("--add-dir|/a|- fix the login bug", "fix", Some(UNKNOWN)),
            ("--append-system-prompt|--add-dir=some text", "some text", Some(SYSTEM)),
            ("--append-system-prompt|--|--strict-mcp-config", "strict", Some(SYSTEM)),
            ("--append-system-prompt=--add-dir=/some", "some", Some(SYSTEM)),
            (
                "--name|some text|--debug=some text|--from-pr|some text|some text",
                "some text",
                None,
            ),
            ("--verbose|some text|--|--restricted some text", "some text", None),
        ] {
            w.panes.borrow_mut().as_mut().unwrap()[1].runs = Runs::Claude(Some(words(&format!("claude|{flags}"))));
            w.tick(1);
            go(&w, &["save"]).unwrap();
            let save = w.dir().join(names(&w).last().unwrap());
            let saved = std::fs::read_to_string(&save).unwrap();
            assert!(!saved.contains(text), "{flags}: {saved}");
            let v = read_save(&save).unwrap();
            let c = &v["sessions"][0]["windows"][1]["panes"][0]["run"]["claude"];
            let args = if why.is_some() { Value::Null } else { json!([]) };
            assert_eq!((&c["args"], &c["args_fault"]), (&args, &json!(why)), "{flags}");
        }
    }

    /// #1691: a tool flag's value is kept when it reads as tool names or rules, as Claude Code's
    /// docs write them: a name starts with a capital letter, holds a `_` or is `*`. `--tools` takes
    /// `default` and the empty value too. Any other value is a fault that never holds it.
    #[test]
    fn a_tool_flag_keeps_names_and_rules_and_no_other_value() {
        // both ways to give a flag its value
        let read = |flag: &str, v: &str| {
            [vec![flag.to_string(), v.to_string()], vec![format!("{flag}={v}")]]
                .map(|given| pass_again(&given).map(|pass| assert_eq!(pass.args, given, "{v:?}")))
        };
        let kept = [
            "Edit",
            "Bash(git log *)",
            "Bash,Edit,Read",
            "Agent(a, b),Read",
            "Edit(./Finance (2024)/**)",
            "mcp__a__*",
            "mcp__my-server",
            "*",
            "propose_skills",
            // a prompt that reads as a name cannot be told apart
            "Continue",
        ];
        let refused = [
            "continue",
            "Fix the bug",
            "/review",
            "Edit, Read",
            "Edit,",
            ",Edit",
            "Edit,default",
            "Bash()",
            "(ls)",
            "Bash(ls",
            "Bash)ls(",
            "Bash(ls))",
            "Bash(a)(b)",
            "Bash(ls) now",
            "B*?",
            "Édit",
            "Bash(a\nb)",
            "Bash(a\u{7f}b)",
        ];
        for flag in TOOL_FLAGS {
            let fault: Result<(), String> = Err(format!("a value of {flag} is no tool name or rule"));
            for v in kept {
                assert_eq!(read(flag, v), [Ok(()), Ok(())], "{flag} {v:?}");
            }
            for v in refused {
                assert_eq!(read(flag, v), [fault.clone(), fault.clone()], "{flag} {v:?}");
            }
            for v in ["", "default"] {
                let want = if flag == "--tools" { Ok(()) } else { fault.clone() };
                assert_eq!(read(flag, v), [want.clone(), want], "{flag} {v:?}");
            }
        }
    }

    /// #1691: a prompt typed after a flag's values reads as one more of them. Its pane keeps no
    /// flags, and the prompt is nowhere in the save, not even one that looks like a path.
    #[test]
    fn a_prompt_after_a_flags_values_is_nowhere_in_the_save() {
        let t = Tmp::new("prompt");
        let w = Fake::new(&t.0);
        let gone = t.0.join("gone").display().to_string();
        let mut given = vec![("--add-dir", "/d"), ("--mcp-config", "/m.json"), ("--mcp-config", "{}")];
        given.extend(TOOL_FLAGS.map(|flag| (flag, "Edit")));
        for (flag, first) in given {
            for prompt in ["fix the login bug", "continue", "/review", gone.as_str()] {
                let argv = ["claude", flag, first, prompt].map(String::from).to_vec();
                w.panes.borrow_mut().as_mut().unwrap()[1].runs = Runs::Claude(Some(argv));
                w.tick(1);
                go(&w, &["save"]).unwrap();
                let save = w.dir().join(names(&w).last().unwrap());
                let text = std::fs::read_to_string(&save).unwrap();
                assert!(!text.contains(prompt), "{flag} {first}: {text}");
                let v = read_save(&save).unwrap();
                let c = &v["sessions"][0]["windows"][1]["panes"][0]["run"]["claude"];
                assert_eq!((&c["args"], &c["left_out"]), (&Value::Null, &json!([])), "{flag} {first} {prompt}");
                assert!(c["args_fault"].as_str().unwrap().contains(flag), "{c}");
            }
        }
    }

    /// #1691: a later value of `--add-dir` or `--mcp-config` is kept only when it is there as the
    /// save is made, a folder for the one and a file for the other. A first value is not looked
    /// up: a restore does that. A kept later value has the flag again before it (#1980). JSON
    /// typed as a value is no path: it is kept, first or later, and never looked up (#2008).
    #[test]
    fn a_later_path_is_kept_only_when_it_is_there() {
        let t = Tmp::new("later");
        let (dir, file) = (t.0.display().to_string(), t.0.join("m.json").display().to_string());
        std::fs::write(&file, "{}").unwrap();
        let read = |flag: &str, first: &str, later: &str| {
            let argv = ["claude", flag, first, later].map(String::from);
            flags_to_save(Some(&argv)).map(|pass| pass.args.join("|"))
        };
        let no_folder: Result<String, String> = Err("a later value of --add-dir: no folder there".into());
        let no_file: Result<String, String> = Err("a later value of --mcp-config: no file there".into());
        assert_eq!(read("--add-dir", "/gone", &dir), Ok(format!("--add-dir|/gone|--add-dir|{dir}")));
        assert_eq!(read("--add-dir", "/gone", &file), no_folder);
        assert_eq!(
            read("--mcp-config", "/gone", &file),
            Ok(format!("--mcp-config|/gone|--mcp-config|{file}"))
        );
        assert_eq!(read("--mcp-config", "/gone", &dir), no_file);
        let kept = |first: &str, later: &str| -> Result<String, String> { Ok(format!("--mcp-config|{first}|--mcp-config|{later}")) };
        assert_eq!(read("--mcp-config", "{}", &file), kept("{}", &file));
        assert_eq!(read("--mcp-config", "{}", &dir), no_file);
        assert_eq!(read("--mcp-config", &file, "{}"), kept(&file, "{}"));
    }

    /// #2008: JSON typed as a value of `--mcp-config` or `--settings` is no path, first or later:
    /// only the files are looked up.
    #[test]
    fn a_json_value_is_no_path() {
        let flags = words("--mcp-config|{}|/m.json|{\"x\":1}|--settings={}|--settings|/s.json");
        let path = |flag, path, later| FlagPath { flag, path, later };
        assert_eq!(
            pass_again(&flags).unwrap().paths,
            [path("--mcp-config", "/m.json", true), path("--settings", "/s.json", false)]
        );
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
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}3\n".into());
        std::fs::create_dir_all(w.dir()).unwrap();
        std::fs::set_permissions(w.dir(), std::fs::Permissions::from_mode(0o700)).unwrap();
        // two saves from before the server started at 1795951000, three after: the oldest after
        // falls past the kept three, so a count off by one would keep it. The older one from
        // before stays as the save just before the pinned one.
        for ms in ["1795950000000", "1795950900000", "1795951050000", "1795951100000", "1795951120000"] {
            std::fs::write(
                w.dir().join(format!("{ms}-manual.json")),
                format!("{{\"schema_version\":{SCHEMA},\"sessions\":[]}}"),
            )
            .unwrap();
        }
        let line = go(&w, &["save"]).unwrap();
        assert!(line.ends_with("; 1 older removed\n"), "{line}");
        assert_eq!(
            names(&w),
            [
                "1795950000000-manual.json",
                "1795950900000-manual.json",
                "1795951100000-manual.json",
                "1795951120000-manual.json",
                "1795951160000-manual.json"
            ]
        );
    }

    /// #2747: `n` saves by hand, one a second before the Fake's clock, in a private folder: all
    /// in one clock hour and after the server's start, so only the kept count saves them.
    fn saves_before(w: &Fake, n: u64) {
        private(w);
        for k in 1..=n {
            let doc = format!("{{\"schema_version\":{SCHEMA},\"sessions\":[]}}");
            std::fs::write(w.dir().join(at(NOW - k * 1000)), doc).unwrap();
        }
    }

    /// #2747: a server read tmux cut before the kept count, which would read as unset, is read
    /// again, and the whole answer's 200 is the count kept. Red if the cut read is taken, which
    /// keeps 50.
    #[test]
    fn a_cut_server_read_is_read_again_and_its_kept_count_stands() {
        let t = Tmp::new("keepcut");
        let w = Fake::new(&t.0);
        saves_before(&w, 250);
        w.said.borrow_mut().extend([
            Said::Cut("1795900000\u{1f}1\u{1f}\n".into()),
            Said::Whole("1795900000\u{1f}1\u{1f}200\n".into()),
        ]);
        let line = go(&w, &["save"]).unwrap();
        assert!(line.contains("; 51 older removed"), "{line}");
        assert_eq!((names(&w).len(), w.displays.get()), (200, 2));
    }

    /// #2747: a server read tmux cut at each of three reads fails the save, which writes and
    /// removes nothing and records the failure. An automatic one prints nothing: only the record
    /// tells. Red if a cut read is taken, which saves and prunes to 50.
    #[test]
    fn a_server_read_cut_three_times_fails_the_save_and_removes_nothing() {
        let t = Tmp::new("keepcut3");
        let w = Fake::new(&t.0);
        saves_before(&w, 60);
        let cut = || Said::Cut("1795900000\u{1f}1\u{1f}\n".into());
        w.said.borrow_mut().extend([cut(), cut(), cut()]);
        let why = "tmux cut the server read three times";
        assert_eq!(go(&w, &["save"]), Err(Fail::Refused(why.into())));
        assert_eq!((names(&w).len(), w.displays.get()), (60, 3));
        assert_eq!(*w.last.borrow(), format!("1795951160\tmanual\tfailed: {why}"));
        w.said.borrow_mut().extend([cut(), cut(), cut()]);
        assert_eq!(go(&w, &["save", "--auto", "timer"]), Ok(String::new()));
        assert_eq!((names(&w).len(), w.displays.get()), (60, 6));
        assert_eq!(*w.last.borrow(), format!("1795951160\ttimer\tfailed: {why}"));
    }

    /// #2747: a child half of [`child_log`]. With `LAYOUT_LOG_CHILD` `save`, an automatic save
    /// whose server read tmux cut three times; with `last`, a `layout last` whose read of the
    /// record tmux cut three times (#2699); unset, it returns. COCKPIT_LOG is process-wide, so the
    /// command logs in a process of its own.
    #[test]
    fn log_child() {
        let Ok(which) = std::env::var("LAYOUT_LOG_CHILD") else { return };
        let t = Tmp::new("logchild");
        let w = Fake::new(&t.0);
        if which == "last" {
            w.said
                .borrow_mut()
                .extend([Said::Cut("\n".into()), Said::Cut("\n".into()), Said::Cut("\n".into())]);
            assert!(go(&w, &["last"]).is_err());
            return;
        }
        let cut = || Said::Cut("1795900000\u{1f}1\u{1f}\n".into());
        w.said.borrow_mut().extend([cut(), cut(), cut()]);
        assert_eq!(go(&w, &["save", "--auto", "timer"]), Ok(String::new()));
    }

    /// The child row `child`, [`log_child`] or another module's, run with `LAYOUT_LOG_CHILD`
    /// `which` in a process of its own: the lines it wrote to its log, each without its stamp.
    pub(super) fn child_log(child: &str, which: &str) -> Vec<String> {
        let d = std::env::temp_dir().join(format!("cockpit-layout-log-{which}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let o = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", child, "--test-threads=1"])
            .env("LAYOUT_LOG_CHILD", which)
            .env("COCKPIT_LOG", d.join("log"))
            .env_remove("TMUX")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
        let log = std::fs::read_to_string(d.join("log")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&d);
        log.lines().map(|l| l.split_once(' ').map_or(l, |(_, s)| s).to_string()).collect()
    }

    /// #2747: an automatic save that fails prints nothing, so it says why in the log as well as
    /// in the record: one line, after the server read's three cut lines (#2699). Red if the failed
    /// refusal logs nothing.
    #[test]
    fn an_automatic_save_that_fails_says_why_in_the_log() {
        let want = [
            "tmux cut server read -, try 1 of 3",
            "tmux cut server read -, try 2 of 3",
            "tmux cut the server read - three times",
            "layout save --auto timer: failed: tmux cut the server read three times",
        ];
        assert_eq!(child_log("layout::tests::log_child", "save"), want);
    }

    /// #2747: a whole answer with the kept count empty is the option unset: 50 kept, after one
    /// read.
    #[test]
    fn a_whole_server_read_with_no_kept_count_keeps_fifty() {
        let t = Tmp::new("keepnone");
        let w = Fake::new(&t.0);
        saves_before(&w, 60);
        w.said.borrow_mut().push_back(Said::Whole("1795900000\u{1f}1\u{1f}\n".into()));
        let line = go(&w, &["save"]).unwrap();
        assert!(line.contains("; 11 older removed"), "{line}");
        assert_eq!((names(&w).len(), w.displays.get()), (50, 1));
    }

    /// The Fake's clock, 11:19:20 UTC, its day's midnight, and a minute, an hour and a day in
    /// ms. The thinning's tests count in these, never in the constants they test.
    const NOW: u64 = 1_795_951_160_000;
    const TODAY: u64 = 1_795_910_400_000;
    const MIN: u64 = 60_000;
    const H: u64 = 3_600_000;
    const D: u64 = 86_400_000;

    /// The name of a save by hand at `ms`.
    fn at(ms: u64) -> String {
        format!("{ms:013}-manual.json")
    }

    /// The saves at `ms` (oldest first) that a prune keeping the newest `keep` removes.
    fn thinned(ms: &[u64], keep: usize, pinned: Option<u64>) -> Vec<String> {
        let names: Vec<String> = ms.iter().map(|&m| at(m)).collect();
        let pinned = pinned.map(at);
        thinned_out(&names, keep, pinned.as_deref()).into_iter().map(String::from).collect()
    }

    /// #1691: past the kept count, a save less than 24 h older than the newest stays when it is
    /// the newest in its UTC clock hour, and the older ones in that hour go. Red if the hour is
    /// 2 h (08:30 and 09:50 share one) or a minute (09:05 and 09:50 split), or if the oldest in
    /// an hour stays in place of the newest.
    #[test]
    fn within_a_day_the_newest_save_in_each_clock_hour_stays() {
        assert_eq!(TODAY % D, 0);
        let (h0830, h0905, h0950) = (TODAY + 8 * H + 30 * MIN, TODAY + 9 * H + 5 * MIN, TODAY + 9 * H + 50 * MIN);
        assert_eq!(thinned(&[h0830, h0905, h0950, NOW], 1, None), [at(h0905)]);
    }

    /// #1691: the hourly rule holds for a save less than 24 h older than the newest. Yesterday at
    /// 15:00 is its day's newest, so the daily rule keeps nothing before it there: a save 1 ms
    /// under 24 h stays by its hour, and one at 24 h goes. Alone in its day, a save at 24 h stays
    /// by the daily rule. Red if the hourly window takes `<=` 24 h.
    #[test]
    fn a_save_under_24_hours_old_stays_by_its_hour_and_one_at_24_hours_by_its_day() {
        let y15 = TODAY - D + 15 * H;
        assert_eq!(thinned(&[NOW - D + 1, y15, NOW], 1, None), Vec::<String>::new());
        assert_eq!(thinned(&[NOW - D, y15, NOW], 1, None), [at(NOW - D)]);
        assert_eq!(thinned(&[NOW - D, NOW], 1, None), Vec::<String>::new());
    }

    /// #1691: a save 24 h or more older than the newest stays when it is the newest in its UTC
    /// day and less than 7 days older, and the older ones in that day go. A save at 7 days goes.
    /// Red if the daily window is 8 days or takes `<=` 7 days, or if the oldest in a day stays.
    #[test]
    fn under_7_days_the_newest_save_in_each_day_stays_and_at_7_days_it_goes() {
        let (d3_08, d3_20) = (TODAY - 3 * D + 8 * H, TODAY - 3 * D + 20 * H);
        assert_eq!(thinned(&[NOW - 7 * D + 1, d3_08, d3_20, NOW], 1, None), [at(d3_08)]);
        assert_eq!(thinned(&[NOW - 7 * D, d3_20, NOW], 1, None), [at(NOW - 7 * D)]);
    }

    /// #1691: a day starts at midnight UTC and is 24 h wide. Each save here is past the kept count
    /// and 24 h to 7 days older than the newest, so the daily rule alone decides. Saves at 23:59 and
    /// 00:01 across the UTC midnight 2 days back both stay, each the newest in its own day. Of 4 and
    /// 3 days back, each day's 20:00 stays and its 08:00 goes. Red if the day starts more than a
    /// minute off midnight UTC (the 23:59 goes) or is 2 days wide (a 20:00 or the 23:59 goes).
    #[test]
    fn a_day_starts_at_midnight_utc_and_is_24_hours_wide() {
        let (d3_2359, d2_0001) = (TODAY - 2 * D - MIN, TODAY - 2 * D + MIN);
        assert_eq!(thinned(&[d3_2359, d2_0001, NOW], 1, None), Vec::<String>::new());
        let (d4_08, d4_20) = (TODAY - 4 * D + 8 * H, TODAY - 4 * D + 20 * H);
        let (d3_08, d3_20) = (TODAY - 3 * D + 8 * H, TODAY - 3 * D + 20 * H);
        assert_eq!(thinned(&[d4_08, d4_20, d3_08, d3_20, NOW], 1, None), [at(d4_08), at(d3_08)]);
    }

    /// #1691: the save from before the server started stays at any age. Red if the thinning
    /// removes the pinned save.
    #[test]
    fn the_pinned_save_stays_at_30_days() {
        let old = NOW - 30 * D;
        assert_eq!(thinned(&[old, NOW], 1, Some(old)), Vec::<String>::new());
        assert_eq!(thinned(&[old, NOW], 1, None), [at(old)]);
    }

    /// #1691: the rules add up, as borg's and restic's keep rules do: an hour or a day whose
    /// newest save is one of the newest `keep` keeps no other. Red if the hourly and daily rules
    /// pick among the saves past the kept count alone.
    #[test]
    fn an_hour_or_a_day_whose_newest_save_is_kept_by_count_keeps_no_other() {
        let (h1005, h1020) = (TODAY + 10 * H + 5 * MIN, TODAY + 10 * H + 20 * MIN);
        assert_eq!(thinned(&[h1005, h1020, NOW], 2, None), [at(h1005)]);
        let (d3_08, d3_20) = (TODAY - 3 * D + 8 * H, TODAY - 3 * D + 20 * H);
        assert_eq!(thinned(&[d3_08, d3_20, NOW], 2, None), [at(d3_08)]);
    }

    /// #1691: a save's line counts the saves the thinning removed, and the folder holds the rest:
    /// the pinned save from 30 days back, a day's newest, an hour's newest and the newest 2. Red
    /// if the prune removes or counts by the kept count alone (6 older removed).
    #[test]
    fn a_save_thins_the_older_saves_and_its_line_counts_them() {
        let t = Tmp::new("thin");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795000000\u{1f}1\u{1f}2\n".into());
        private(&w);
        let doc = format!("{{\"schema_version\":{SCHEMA},\"sessions\":[]}}");
        let pinned = NOW - 30 * D;
        let (d3_08, d3_20) = (TODAY - 3 * D + 8 * H, TODAY - 3 * D + 20 * H);
        let (h0905, h0950) = (TODAY + 9 * H + 5 * MIN, TODAY + 9 * H + 50 * MIN);
        let (h1101, h1105) = (TODAY + 11 * H + MIN, TODAY + 11 * H + 5 * MIN);
        for ms in [pinned, NOW - 8 * D, d3_08, d3_20, h0905, h0950, h1101, h1105] {
            std::fs::write(w.dir().join(at(ms)), &doc).unwrap();
        }
        let line = go(&w, &["save"]).unwrap();
        assert!(line.ends_with("; 4 older removed\n"), "{line}");
        assert_eq!(names(&w), [pinned, d3_20, h0950, h1105, NOW].map(at));
    }

    /// #1691: a prune keeps the save just before the pinned one, as `pinned` weighs an exit save
    /// against it. With 1 kept, the crashed server saved S at 10:00 with 6 panes, P at 11:00 with
    /// 5 and the exit save E at 11:15 with 5, and the new server started at 11:16. E lost no panes
    /// against P, so E is pinned. Thinning alone removes P, the older of 2 in its hour. The next
    /// prune then weighs E against S, passes over it, pins S and removes E, the last save of the
    /// crashed server. Red if a prune removes the save just before the pinned one.
    #[test]
    fn a_prune_keeps_the_save_before_the_pinned_one_so_an_exit_save_stays_pinned() {
        let t = Tmp::new("pinprev");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}1\n".into());
        private(&w);
        let name = |ms: u64, trigger: &str| format!("{ms:013}-{trigger}.json");
        let (s, p) = (name(TODAY + 10 * H, "timer"), name(TODAY + 11 * H, "timer"));
        let e = name(TODAY + 11 * H + 15 * MIN, "exit");
        put_panes(&w, &s, &[&[3, 3]]);
        put_panes(&w, &p, &[&[3, 2]]);
        put_panes(&w, &e, &[&[2, 3]]);
        assert_eq!(go(&w, &["pinned"]).unwrap(), list_line_of(&w, &e));
        go(&w, &["save"]).unwrap();
        // the new server's next save holds other panes, in E's hour
        *w.panes.borrow_mut() = Some(vec![shell("s", 0, 0, "/a")]);
        w.tick(60);
        go(&w, &["save"]).unwrap();
        let pinned = go(&w, &["pinned"]).unwrap();
        let pinned = pinned.split('\t').next().unwrap_or_default();
        assert_eq!((pinned, names(&w)), (e.as_str(), vec![s, p, e.clone(), at(NOW + MIN)]));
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
            *w.server.borrow_mut() = Some(format!("1795900000\u{1f}1\u{1f}{bad}\n"));
            let why = format!("@cockpit_layout_keep is '{bad}': a whole number of saves, 1 or more");
            assert_eq!(go(&w, &["save"]), Err(Fail::Refused(why)));
        }
        let server_rows = [
            (None, "tmux is not reachable"),
            (Some("1795900000\n"), "tmux answered 1 of 3 fields"),
            (Some("soon\u{1f}1\u{1f}\n"), "tmux answered 'soon' for the server start"),
            (Some("so\non\u{1f}1\u{1f}\n"), r"tmux answered 'so\non' for the server start"),
            (Some("1795900000\u{1f}\n"), "tmux answered 2 of 3 fields"),
            (Some("1795900000\u{1f}\u{1f}\n"), "tmux answered '' for the restore decision"),
            (
                Some("1795900000\u{1f}1\n0\u{1f}\n"),
                r"tmux answered '1\n0' for the restore decision",
            ),
        ];
        for (answer, why) in server_rows {
            *w.server.borrow_mut() = answer.map(String::from);
            assert_eq!(go(&w, &["save"]), Err(Fail::Refused(why.into())), "{answer:?}");
        }
        *w.server.borrow_mut() = Some("1795900000\u{1f}1\u{1f}\n".into());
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
        *w.server.borrow_mut() = Some("1795900000\u{1f}1\u{1f}1\n".into());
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
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}\n".into());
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
            "the save to restore, 1795950950000-manual.json, cannot be read: {}",
            read_save(&old).unwrap_err()
        );
        assert_eq!(go(&w, &["pinned"]), Err(Fail::Refused(why)));
        *w.server.borrow_mut() = None;
        assert_eq!(go(&w, &["pinned"]), Err(Fail::Refused("tmux is not reachable".into())));
    }

    /// On a server with no session, `layout pinned` counts the server's own saves too (#1891),
    /// so the save it refuses may be one of them: the refusal names it as the save to restore,
    /// never as one from before the start. Red when it says when the save was made.
    #[test]
    fn with_no_session_an_own_save_that_cannot_be_read_is_refused_as_the_save_to_restore() {
        let t = Tmp::new("pinnedown");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}\n".into());
        private(&w);
        // the server's own: made after its start at 1795951000
        let own = w.dir().join("1795951100000-manual.json");
        std::fs::write(&own, "{\"schema_version\":1,\"sessions\":[]}").unwrap();
        assert_eq!(go(&w, &["pinned"]).unwrap(), "");
        *w.up.borrow_mut() = Ok(false);
        let why = format!(
            "the save to restore, 1795951100000-manual.json, cannot be read: {}",
            read_save(&own).unwrap_err()
        );
        assert_eq!(go(&w, &["pinned"]), Err(Fail::Refused(why)));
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
        // #1849: why there is none stays one line
        assert_eq!(plan_text_in(&w, "x\ny"), Err(r#"no save "x\ny""#.into()));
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

    /// A server `exit-empty off` keeps up with no session has no pane and runs nothing (#1893):
    /// `layout plan`, which `tm -r --dry-run` runs, and the picker's preview plan against none,
    /// though tmux refuses the live read there. Red when the plan reads the live panes.
    #[test]
    fn with_no_session_the_plan_and_the_preview_are_against_none() {
        let t = Tmp::new("nosession");
        let w = Fake::new(&t.0);
        go(&w, &["save"]).unwrap();
        *w.panes.borrow_mut() = Some(Vec::new());
        let empty = plan_text_in(&w, "latest").unwrap();
        // list-panes -a answers "no current target" there, and a running read is not believed
        *w.up.borrow_mut() = Ok(false);
        *w.panes.borrow_mut() = None;
        *w.running.borrow_mut() = vec![(ID.into(), "%9".into())];
        assert_eq!(plan_text_in(&w, "latest"), Ok(empty.clone()));
        assert_eq!(go(&w, &["plan", "latest"]), Ok(empty));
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
        let why = format!("{} is not a private folder: it has mode 755: chmod 700 it", w.dir().display());
        assert_eq!(go(&w, &["save"]), Err(Fail::Refused(why.clone())));
        assert_eq!(go(&w, &["list"]), Err(Fail::Refused(why)));
    }

    /// #1850: a refusal drops U+2028 and U+2029 from the folder it names, so it stays one line.
    #[test]
    fn a_refusal_names_a_folder_without_its_line_and_paragraph_separators() {
        let t = Tmp::new("separators");
        let w = Fake::new(&t.0.join("a\u{2028}b\u{2029}c"));
        std::fs::create_dir_all(w.dir()).unwrap();
        std::fs::set_permissions(w.dir(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let named = t.0.join("abc/.local/state/tmux-cockpit/layouts");
        let why = format!("{} is not a private folder: it has mode 755: chmod 700 it", named.display());
        assert_eq!(go(&w, &["save"]), Err(Fail::Refused(why)));
    }

    /// #1691 task 6: an automatic save waits for the restore decision. Before it, it writes no
    /// save, reads no pane, and records that it skipped. A save by hand does not wait.
    #[test]
    fn an_automatic_save_before_the_restore_is_decided_writes_none_and_records_the_skip() {
        let t = Tmp::new("undecided");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795900000\u{1f}0\u{1f}\n".into());
        assert_eq!(go(&w, &["save", "--auto", "event"]), Ok(String::new()));
        assert_eq!(*w.last.borrow(), "1795951160\tevent\tskipped: the restore is not decided yet");
        assert_eq!(names(&w), Vec::<String>::new());
        assert_eq!(w.reads.load(std::sync::atomic::Ordering::SeqCst), 0, "the panes were read");
        assert!(go(&w, &["save"]).unwrap().starts_with("saved 1795951160000-manual.json: "));
    }

    /// The kept count is read with the decision, so a bad `@cockpit_layout_keep` fails an
    /// automatic save even before the restore is decided: the record says why, as the doctor's
    /// row warns on a failed save, and no pane is read.
    #[test]
    fn an_automatic_save_with_a_bad_keep_fails_even_before_the_restore_is_decided() {
        let t = Tmp::new("undecidedkeep");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795900000\u{1f}0\u{1f}0\n".into());
        assert_eq!(go(&w, &["save", "--auto", "event"]), Ok(String::new()));
        let why = "@cockpit_layout_keep is '0': a whole number of saves, 1 or more";
        assert_eq!(*w.last.borrow(), format!("1795951160\tevent\tfailed: {why}"));
        assert_eq!(names(&w), Vec::<String>::new());
        assert_eq!(w.reads.load(std::sync::atomic::Ordering::SeqCst), 0, "the panes were read");
    }

    /// An automatic save that cannot take the folder within the wait writes no save and records
    /// that it skipped, and why.
    #[test]
    fn an_automatic_save_on_a_folder_held_past_the_wait_records_the_skip() {
        let t = Tmp::new("autoheld");
        let w = Fake::new(&t.0);
        private(&w);
        let _held = lock(&w.dir(), libc::LOCK_EX).unwrap();
        assert_eq!(go(&w, &["save", "--auto", "event"]), Ok(String::new()));
        let why = format!("another layout command held {} for 2 s", w.dir().display());
        assert_eq!(*w.last.borrow(), format!("1795951160\tevent\tskipped: {why}"));
        assert_eq!(names(&w), Vec::<String>::new());
    }

    /// `--auto` runs from run-shell -b, which shows a client what it prints and any exit but 0:
    /// whatever came of the save, it prints nothing and returns 0. Only the record tells.
    #[test]
    fn an_automatic_save_prints_nothing_and_returns_0_on_every_path() {
        let t = Tmp::new("quiet");
        let w = Fake::new(&t.0);
        let auto = |w: &Fake| {
            let mut out = Vec::new();
            let code = run(&["save", "--auto", "event"].map(String::from), w, &mut out);
            let outcome = w.last.borrow().splitn(3, '\t').nth(2).unwrap_or_default().to_string();
            (code, String::from_utf8(out).unwrap(), outcome)
        };
        let quiet = |(code, out, outcome): (Result<i32, Fail>, String, String), starts: &str| {
            assert_eq!((code, out.as_str()), (Ok(0), ""), "{outcome}");
            assert!(outcome.starts_with(starts), "{outcome}");
        };
        quiet(auto(&w), "saved ");
        quiet(auto(&w), "same as ");
        *w.panes.borrow_mut() = Some(vec![]);
        quiet(auto(&w), "failed: tmux has no pane to save");
        *w.server.borrow_mut() = Some("1795900000\u{1f}0\u{1f}\n".into());
        quiet(auto(&w), "skipped: ");
        w.fail_on
            .borrow_mut()
            .push(("set-option -g @cockpit_layout_last".into(), "no server running on /tmp/fake".into()));
        *w.last.borrow_mut() = "unchanged".into();
        quiet(auto(&w), "");
        assert_eq!(*w.last.borrow(), "unchanged");
        w.homeless.set(true);
        quiet(auto(&w), "");
        assert!(w.progress.borrow().is_empty(), "{:?}", w.progress.borrow());
    }

    /// Each record goes out while its save still holds the folder: of two saves at once, the
    /// later record is the later save's (#1838's review).
    #[test]
    fn each_record_goes_out_while_its_save_holds_the_folder() {
        let t = Tmp::new("heldrecord");
        let w = Fake::new(&t.0);
        go(&w, &["save"]).unwrap();
        w.tick(1);
        go(&w, &["save"]).unwrap();
        *w.panes.borrow_mut() = Some(vec![]);
        go(&w, &["save"]).unwrap_err();
        assert_eq!(*w.records_held.borrow(), [true, true, true], "saved, same as, failed");
        *w.panes.borrow_mut() = Some(vec![shell("s", 0, 0, "/a")]);
        go(&w, &["save", "--auto", "event"]).unwrap();
        assert_eq!(w.records_held.borrow().len(), 4);
        assert!(w.records_held.borrow()[3], "an automatic save's record");
    }

    /// #1691 task 6: `--auto` takes `event`, the trigger of the window and pane hooks' saves,
    /// `timer`, the poller's, and `exit`, the hooks' on a pane or window that went away, each of
    /// which names its save and its record. Any other word, `manual` too, is a usage error. Red
    /// without `Trigger::Exit`: `--auto exit` is then a usage error.
    #[test]
    fn auto_takes_event_timer_and_exit_and_nothing_else() {
        let t = Tmp::new("triggers");
        let w = Fake::new(&t.0);
        go(&w, &["save", "--auto", "event"]).unwrap();
        assert_eq!(names(&w), ["1795951160000-event.json"]);
        assert_eq!(read_save(&w.dir().join("1795951160000-event.json")).unwrap()["trigger"], "event");
        assert_eq!(*w.last.borrow(), "1795951160\tevent\tsaved 1795951160000-event.json");
        w.tick(1);
        *w.panes.borrow_mut() = Some(vec![shell("s", 0, 0, "/a")]);
        go(&w, &["save", "--auto", "timer"]).unwrap();
        assert_eq!(names(&w), ["1795951160000-event.json", "1795951161000-timer.json"]);
        assert_eq!(read_save(&w.dir().join("1795951161000-timer.json")).unwrap()["trigger"], "timer");
        assert_eq!(*w.last.borrow(), "1795951161\ttimer\tsaved 1795951161000-timer.json");
        w.tick(1);
        *w.panes.borrow_mut() = Some(vec![shell("s", 0, 0, "/b")]);
        go(&w, &["save", "--auto", "exit"]).unwrap();
        assert_eq!(names(&w)[2], "1795951162000-exit.json");
        assert_eq!(read_save(&w.dir().join("1795951162000-exit.json")).unwrap()["trigger"], "exit");
        assert_eq!(*w.last.borrow(), "1795951162\texit\tsaved 1795951162000-exit.json");
        let list = go(&w, &["list"]).unwrap();
        assert!(list.starts_with("1795951162000-exit.json\texit\t"), "{list}");
        let usage: [&[&str]; 7] = [
            &["save", "--auto", "manual"],
            &["save", "--auto", "Timer"],
            &["save", "--auto", "Event"],
            &["save", "--auto", "Exit"],
            &["save", "--auto"],
            &["save", "event"],
            &["save", "--auto", "event", "x"],
        ];
        for args in usage {
            assert_eq!(go(&w, args), Err(Fail::Usage), "{args:?}");
        }
    }

    /// A save an event made is one like a save by hand: listed with its trigger, named by
    /// `layout pinned` when it is the newest from before the server started, and kept past the
    /// count then, with the save just before it.
    #[test]
    fn an_event_save_is_listed_and_pinned_like_a_manual_one() {
        let t = Tmp::new("eventsave");
        let w = Fake::new(&t.0);
        private(&w);
        let doc = format!("{{\"schema_version\":{SCHEMA},\"sessions\":[]}}");
        for name in ["1795950000000-manual.json", "1795950900000-event.json", "1795951100000-manual.json"] {
            std::fs::write(w.dir().join(name), &doc).unwrap();
        }
        let list = go(&w, &["list"]).unwrap();
        let triggers: Vec<&str> = list.lines().map(|l| l.split('\t').nth(1).unwrap_or_default()).collect();
        assert_eq!(triggers, ["manual", "event", "manual"], "{list}");
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}1\n".into());
        let line = list.lines().find(|l| l.starts_with("1795950900000-event.json\t")).unwrap();
        assert_eq!(go(&w, &["pinned"]).unwrap(), format!("{line}\n"));
        go(&w, &["save", "--auto", "event"]).unwrap();
        assert_eq!(
            names(&w),
            ["1795950000000-manual.json", "1795950900000-event.json", "1795951160000-event.json"]
        );
    }

    /// A save the poller's timer made is one like the others: listed with its trigger, named by
    /// `layout pinned` when it is the newest from before the server started, and kept past the
    /// count then, with the save just before it.
    #[test]
    fn a_timer_save_is_listed_and_pinned_like_the_others() {
        let t = Tmp::new("timersave");
        let w = Fake::new(&t.0);
        private(&w);
        let doc = format!("{{\"schema_version\":{SCHEMA},\"sessions\":[]}}");
        for name in ["1795950000000-event.json", "1795950900000-timer.json", "1795951100000-manual.json"] {
            std::fs::write(w.dir().join(name), &doc).unwrap();
        }
        let list = go(&w, &["list"]).unwrap();
        let triggers: Vec<&str> = list.lines().map(|l| l.split('\t').nth(1).unwrap_or_default()).collect();
        assert_eq!(triggers, ["manual", "timer", "event"], "{list}");
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}1\n".into());
        let line = list.lines().find(|l| l.starts_with("1795950900000-timer.json\t")).unwrap();
        assert_eq!(go(&w, &["pinned"]).unwrap(), format!("{line}\n"));
        go(&w, &["save", "--auto", "timer"]).unwrap();
        assert_eq!(
            names(&w),
            ["1795950000000-event.json", "1795950900000-timer.json", "1795951160000-timer.json"]
        );
    }

    /// A save named `name` in `w`'s folder whose sessions hold windows of these pane counts:
    /// `&[&[2, 1], &[1]]` is two sessions, the first with a window of 2 panes and one of 1.
    fn put_panes(w: &Fake, name: &str, sessions: &[&[usize]]) {
        let sessions: Vec<Value> = sessions
            .iter()
            .enumerate()
            .map(|(s, windows)| {
                let windows: Vec<Value> = windows
                    .iter()
                    .enumerate()
                    .map(|(i, &n)| {
                        let panes: Vec<Value> = (0..n)
                            .map(|p| json!({ "index": p, "cwd": "/a", "role": "", "run": null }))
                            .collect();
                        json!({ "index": i, "name": "w", "auto_name": true, "layout": "l", "panes": panes })
                    })
                    .collect();
                json!({ "name": format!("s{s}"), "windows": windows })
            })
            .collect();
        let doc = json!({ "schema_version": SCHEMA, "sessions": sessions });
        std::fs::write(w.dir().join(name), doc.to_string()).unwrap();
    }

    /// `layout list`'s line for save `name`.
    fn list_line_of(w: &Fake, name: &str) -> String {
        let list = go(w, &["list"]).unwrap();
        let line = list.lines().find(|l| l.starts_with(&format!("{name}\t"))).unwrap();
        format!("{line}\n")
    }

    /// As a server or a session goes down, its panes exit one by one, and the hooks' exit save
    /// holds fewer than the save before it (#1691 task 6). `layout pinned` passes over such an
    /// exit save to the full one, which a prune then keeps; the list still names both, the exit
    /// one by its trigger. Here a session closed: 4 panes in 2 sessions, then 3 in 1. Red when
    /// `pinned` no longer skips an exit save.
    #[test]
    fn an_exit_save_with_fewer_panes_than_the_save_before_it_is_passed_over() {
        let t = Tmp::new("exitfewer");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}1\n".into());
        private(&w);
        put_panes(&w, "1795950000000-manual.json", &[&[2, 1], &[1]]);
        put_panes(&w, "1795950900000-exit.json", &[&[2, 1]]);
        let list = go(&w, &["list"]).unwrap();
        let triggers: Vec<&str> = list.lines().map(|l| l.split('\t').nth(1).unwrap_or_default()).collect();
        assert_eq!(triggers, ["exit", "manual"], "{list}");
        let full = list_line_of(&w, "1795950000000-manual.json");
        assert_eq!(go(&w, &["pinned"]).unwrap(), full);
        // past the kept one, the exit save goes and the full one stays
        go(&w, &["save"]).unwrap();
        assert_eq!(names(&w), ["1795950000000-manual.json", "1795951160000-manual.json"]);
    }

    /// An exit save that holds as many panes as the save before it lost none: it is kept. Red
    /// when the skip compares with `<=`.
    #[test]
    fn an_exit_save_with_as_many_panes_as_the_save_before_it_is_kept() {
        let t = Tmp::new("exitsame");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}\n".into());
        private(&w);
        put_panes(&w, "1795950000000-manual.json", &[&[2, 1]]);
        put_panes(&w, "1795950900000-exit.json", &[&[1, 2]]);
        let exit = list_line_of(&w, "1795950900000-exit.json");
        assert_eq!(go(&w, &["pinned"]).unwrap(), exit);
        // and one with more panes is kept too
        put_panes(&w, "1795950950000-exit.json", &[&[1, 2], &[1]]);
        let more = list_line_of(&w, "1795950950000-exit.json");
        assert_eq!(go(&w, &["pinned"]).unwrap(), more);
    }

    /// A run of exit saves that each lost panes, as a session's panes exit one by one, is passed
    /// over as a whole, back to the full save. Red when the walk stops after one skip.
    #[test]
    fn a_run_of_shrinking_exit_saves_is_passed_over_back_to_the_full_save() {
        let t = Tmp::new("exitrun");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}\n".into());
        private(&w);
        put_panes(&w, "1795950000000-event.json", &[&[2, 2]]);
        put_panes(&w, "1795950800000-exit.json", &[&[2, 1]]);
        put_panes(&w, "1795950900000-exit.json", &[&[2]]);
        let full = list_line_of(&w, "1795950000000-event.json");
        assert_eq!(go(&w, &["pinned"]).unwrap(), full);
    }

    /// An exit save with no save before it, the oldest in the folder, is weighed against none and
    /// kept: `pinned` names it, and a prune past the kept count keeps it. A prune that keeps an
    /// exit save pinned leaves it the oldest once the saves before it are thinned out. Red, a
    /// panic, when the walk weighs it against a save before it all the same.
    #[test]
    fn an_exit_save_with_no_save_before_it_is_kept() {
        let t = Tmp::new("exitfirst");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}1\n".into());
        private(&w);
        put_panes(&w, "1795950000000-exit.json", &[&[2]]);
        let exit = list_line_of(&w, "1795950000000-exit.json");
        assert_eq!(go(&w, &["pinned"]).unwrap(), exit);
        go(&w, &["save"]).unwrap();
        assert_eq!(names(&w), ["1795950000000-exit.json", "1795951160000-manual.json"]);
    }

    /// Only an exit save is passed over: a save by hand, an event's or the timer's with fewer
    /// panes is the layout someone left, and kept. Red when the skip ignores the trigger.
    #[test]
    fn a_save_that_is_not_an_exit_save_is_kept_with_fewer_panes() {
        let t = Tmp::new("notexit");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}\n".into());
        private(&w);
        put_panes(&w, "1795950000000-manual.json", &[&[2, 2]]);
        for (name, panes) in [
            ("1795950700000-event.json", &[3usize][..]),
            ("1795950800000-timer.json", &[2][..]),
            ("1795950900000-manual.json", &[1][..]),
        ] {
            put_panes(&w, name, &[panes]);
            assert_eq!(go(&w, &["pinned"]).unwrap(), list_line_of(&w, name), "{name}");
        }
    }

    /// The skip works on the saves from before the server started alone: an exit save is weighed
    /// against the save just before it, and the saves from the start on are none of `pinned`'s.
    /// With no server running, as tm's offer asks, every save is from before the start, the one
    /// tm is about to make. A server with no session, as `exit-empty off` keeps once its last
    /// session closed, counts every save too: its own saves hold the layout that closed. Red when
    /// `pinned` skips nothing, with no server refuses, or with no session counts from the start.
    #[test]
    fn the_skip_works_inside_the_saves_from_before_the_start_and_with_no_server_on_them_all() {
        let t = Tmp::new("exitstart");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}\n".into());
        private(&w);
        put_panes(&w, "1795950000000-manual.json", &[&[2, 2]]);
        put_panes(&w, "1795950900000-exit.json", &[&[2, 1]]);
        put_panes(&w, "1795951100000-timer.json", &[&[3, 3]]);
        put_panes(&w, "1795951120000-exit.json", &[&[3]]);
        let before = list_line_of(&w, "1795950000000-manual.json");
        assert_eq!(go(&w, &["pinned"]).unwrap(), before);
        let newest_full = list_line_of(&w, "1795951100000-timer.json");
        *w.up.borrow_mut() = Ok(false);
        assert_eq!(go(&w, &["pinned"]).unwrap(), newest_full);
        *w.up.borrow_mut() = Err(NO_SERVER.into());
        *w.server.borrow_mut() = None;
        assert_eq!(go(&w, &["pinned"]).unwrap(), newest_full);
        // a tmux that answers with something else is no server's absence
        *w.up.borrow_mut() = Err("tmux is not reachable: tmux exited 1".into());
        assert_eq!(go(&w, &["pinned"]), Err(Fail::Refused("tmux is not reachable".into())));
    }

    /// An exit save, or the save before it, that cannot be read refuses `pinned` by its name and
    /// why: which save to offer is not known. A save that is neither is never read. Red when a
    /// save that cannot be read is taken as a count, or the walk reads more.
    #[test]
    fn an_exit_save_or_the_one_before_it_that_cannot_be_read_refuses_by_name() {
        let t = Tmp::new("exitbad");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}\n".into());
        private(&w);
        // never read: before the save before the exit save
        std::fs::write(w.dir().join("1795949000000-manual.json"), "{").unwrap();
        put_panes(&w, "1795950000000-manual.json", &[&[2, 2]]);
        put_panes(&w, "1795950900000-exit.json", &[&[2]]);
        let full = list_line_of(&w, "1795950000000-manual.json");
        assert_eq!(go(&w, &["pinned"]).unwrap(), full);
        std::fs::write(w.dir().join("1795950950000-exit.json"), "{").unwrap();
        let Err(Fail::Refused(why)) = go(&w, &["pinned"]) else {
            panic!("an exit save that cannot be read was weighed")
        };
        let said = "cannot tell whether exit save 1795950950000-exit.json lost panes: \
                    1795950950000-exit.json cannot be read: not JSON: ";
        assert!(why.starts_with(said), "{why}");
        // the save before an exit save: 0.8.0 wrote schema 1 under the same names
        std::fs::remove_file(w.dir().join("1795950950000-exit.json")).unwrap();
        std::fs::write(w.dir().join("1795950000000-manual.json"), "{\"schema_version\":1,\"sessions\":[]}").unwrap();
        let why = format!(
            "cannot tell whether exit save 1795950900000-exit.json lost panes: \
             1795950000000-manual.json cannot be read: schema_version 1 is not {SCHEMA}"
        );
        assert_eq!(go(&w, &["pinned"]), Err(Fail::Refused(why)));
    }

    /// A prune whose [`pinned`] cannot tell which save from before the start to keep, as an exit
    /// save there cannot be read, keeps every save from before the start: the crashed server's
    /// last is one of them. It thins the saves made since the start as ever, and the save's line
    /// and its record say why the others stay (#1691 task 6). With none past the kept count it
    /// reads no save. Red when the prune refuses or removes nothing, as before, or removes a save
    /// from before the start.
    #[test]
    fn a_prune_that_cannot_tell_which_save_to_pin_keeps_every_save_from_before_the_start() {
        let t = Tmp::new("exitbadprune");
        let w = Fake::new(&t.0);
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}\n".into());
        private(&w);
        let before = ["1795949000000-manual.json", "1795950000000-manual.json", "1795950900000-exit.json"];
        put_panes(&w, before[0], &[&[2]]);
        put_panes(&w, before[1], &[&[2, 2]]);
        std::fs::write(w.dir().join(before[2]), "{").unwrap();
        // made since the start, all in the clock hour of the saves below
        for (n, name) in ["1795951010000-timer.json", "1795951020000-timer.json", "1795951030000-timer.json"]
            .iter()
            .enumerate()
        {
            put_panes(&w, name, &[&[n + 1]]);
        }
        let line = go(&w, &["save"]).unwrap();
        assert!(
            line.starts_with("saved 1795951160000-manual.json: ") && !line.contains(';'),
            "{line}"
        );
        *w.server.borrow_mut() = Some("1795951000\u{1f}1\u{1f}2\n".into());
        *w.panes.borrow_mut() = Some(vec![shell("s", 0, 0, "/a")]);
        w.tick(1);
        let line = go(&w, &["save"]).unwrap();
        let why = "cannot tell whether exit save 1795950900000-exit.json lost panes: \
                   1795950900000-exit.json cannot be read: not JSON: ";
        let kept = format!("the saves from before the start are kept: {why}");
        assert!(line.starts_with("saved 1795951161000-manual.json: "), "{line}");
        assert!(line.contains(&format!("; 3 older removed; {kept}")), "{line}");
        let record = format!("1795951161\tmanual\tsaved 1795951161000-manual.json; {kept}");
        assert!(w.last.borrow().starts_with(&record), "{}", w.last.borrow());
        let mut left = before.map(String::from).to_vec();
        left.extend(["1795951160000-manual.json".into(), "1795951161000-manual.json".into()]);
        assert_eq!(names(&w), left);
    }

    #[test]
    fn save_names_are_13_digit_ms_and_the_trigger() {
        assert_eq!(save_name("1795951160000-manual.json"), Some((1_795_951_160_000, "manual")));
        assert_eq!(save_name("1795951160000-event.json"), Some((1_795_951_160_000, "event")));
        assert_eq!(save_name("1795951160000-timer.json"), Some((1_795_951_160_000, "timer")));
        assert_eq!(save_name("1795951160000-exit.json"), Some((1_795_951_160_000, "exit")));
        assert_eq!(save_name("1795951160000-hourly.json"), None);
        assert_eq!(save_name("1795951160000-.json"), None);
        assert_eq!(save_name("179595116000-manual.json"), None);
        assert_eq!(save_name(".1795951160000-manual.json.42.new"), None);
        assert_eq!(age(59), "59s");
        assert_eq!(age(3599), "59m");
        assert_eq!(age(86399), "23h");
        assert_eq!(age(90000), "1d");
    }

    // the tests' write of a fake to exec (#2698)
    mod exec {
        include!("../tests/fake/exec.rs");
    }

    /// #2701: the child half of the start-read rows. With `LAYOUT_READ_CHILD` set to `session` or
    /// `command`, [`Os`]'s read of pane %1, written to `LAYOUT_READ_OUT`; unset, it returns.
    /// COCKPIT_TMUX is process-wide, so each row reads in a process of its own.
    #[test]
    fn read_child() {
        let Ok(which) = std::env::var("LAYOUT_READ_CHILD") else { return };
        let read = if which == "session" {
            Os.pane_session("%1")
        } else {
            Os.pane_command("%1")
        };
        std::fs::write(std::env::var("LAYOUT_READ_OUT").unwrap(), format!("{read:?}")).unwrap();
    }

    /// #2701: [`read_child`]'s read (`which`) of pane %1, its tmux a stand-in that answers its
    /// n-th call with the n-th of `answers`, the last for any later one: what it read, how many
    /// calls it made, and whether each call's words ended in [`READ_END`].
    fn read_on(name: &str, which: &str, answers: &[&str]) -> (String, usize, bool) {
        let (read, calls, ended, _) = read_on_logged(name, which, answers);
        (read, calls, ended)
    }

    /// [`read_on`], with the lines the read wrote to its log, `COCKPIT_LOG`, each without its
    /// stamp (#2699).
    fn read_on_logged(name: &str, which: &str, answers: &[&str]) -> (String, usize, bool, Vec<String>) {
        let d = std::env::temp_dir().join(format!("cockpit-layout-read-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (i, a) in answers.iter().enumerate() {
            std::fs::write(d.join(format!("a{}", i + 1)), a).unwrap();
        }
        // not named tmux: the test guard refuses a program named tmux with no -L or -S
        let stub = d.join("stand-in");
        let body = format!(
            "#!/bin/sh\ncd '{}' || exit 9\nprintf '%s\\n' \"$*\" >> calls\nn=$(($(wc -l < calls)))\n[ -e a$n ] || n={}\ncat a$n\n",
            d.display(),
            answers.len()
        );
        exec::write_exec(&stub, &body);
        let o = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "layout::tests::read_child", "--test-threads=1"])
            .env("LAYOUT_READ_CHILD", which)
            .env("LAYOUT_READ_OUT", d.join("read"))
            .env("COCKPIT_TMUX", &stub)
            .env("COCKPIT_LOG", d.join("log"))
            .env_remove("TMUX")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
        let read = std::fs::read_to_string(d.join("read")).unwrap();
        let calls = std::fs::read_to_string(d.join("calls")).unwrap_or_default();
        let log = std::fs::read_to_string(d.join("log")).unwrap_or_default();
        let log = log.lines().map(|l| l.split_once(' ').map_or(l, |(_, t)| t).to_string()).collect();
        let _ = std::fs::remove_dir_all(&d);
        (read, calls.lines().count(), calls.lines().all(|c| c.ends_with(READ_END)), log)
    }

    /// The session a restored Claude's pane is marked with, in [`read_on`]'s rows.
    const MARK: &str = "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";

    /// #2701: a pane's session read that tmux's format time limit cut, here to an empty line, is
    /// read again, and the whole second answer is the session: a live pane, not a gone one.
    #[test]
    fn a_cut_session_read_is_read_again() {
        let whole = format!("%1\u{1f}{MARK}\u{1f}4242\n");
        let (read, calls, ended) = read_on("session", "session", &["\n", &whole]);
        assert_eq!((read, calls, ended), (format!("Ok(Some({MARK:?}))"), 2, true));
    }

    /// #2701: the same for an ssh pane's command, cut after the pane's id.
    #[test]
    fn a_cut_command_read_is_read_again() {
        let (read, calls, ended) = read_on("command", "command", &["%1\u{1f}\n", "%1\u{1f}ssh\u{1f}4242\n"]);
        assert_eq!((read.as_str(), calls, ended), ("Ok(Some(\"ssh\"))", 2, true));
    }

    /// #2701: a read tmux cut each of three times is an error that says so, not a gone pane. Each
    /// cut writes its line in the log, with the read's label and its pane (#2699).
    #[test]
    fn a_read_cut_three_times_is_an_error() {
        let (read, calls, _, log) = read_on_logged("thrice", "session", &["%1\u{1f}\u{1f}\n"]);
        let cut = "Err(\"tmux cut the read of pane %1 three times\")";
        assert_eq!((read.as_str(), calls), (cut, 3));
        let want = [
            "tmux cut restore read %1, try 1 of 3",
            "tmux cut restore read %1, try 2 of 3",
            "tmux cut the restore read %1 three times",
        ];
        assert_eq!(log, want);
    }

    /// #2701: a gone pane, which tmux 3.8 answers with exit 0, its fields empty and the end there,
    /// reads as gone after one call: no cut, so no read again.
    #[test]
    fn a_gone_panes_whole_answer_is_gone_at_once() {
        let (read, calls, _) = read_on("gone", "session", &["\u{1f}\u{1f}4242\n"]);
        assert_eq!((read.as_str(), calls), ("Ok(None)", 1));
    }
}
