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
