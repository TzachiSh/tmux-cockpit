//! The agent-view poller (#174, #448, #2255) and its read of the background jobs.
//!
//! A tick ([`tick`]) reads `claude agents --json --all` through the board's runner
//! ([`crate::data::agents::claude_agents`]) under its own deadline, and [`jobs`] tells what each
//! pane whose screen shows a job marker binds. The bind rule: the marker names one background job
//! by its sessionId, and nothing else binds.

mod tick;

use crate::branch::{fesc, semi_esc};
use crate::data::agents::all_digits;
use crate::data::{global_option, listing_why, pane_listing, tmux_said, tmux_set, tmux_write_said};
use crate::msg::sh_quote;
use crate::out;
use crate::panestate::{CFG_BAD, CFG_BAD_MARK, Config, Own, SCRUB_MARK, SCRUB_MSG};
use serde_json::Value;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

/// How long claude has to answer. It takes about 0.3 s, and one that hangs must not hold the
/// poller's tick (#746).
const DEADLINE: Duration = Duration::from_secs(5);

/// The chars of a job's name a bind keeps.
const NAME_MAX: usize = 120;

/// What [`jobs`] reads: the worst state of every background job, the name of the first blocked
/// one, and the binds.
struct Jobs {
    worst: &'static str,
    wname: String,
    binds: Vec<Bind>,
}

/// A pane bound to its job: the job's id, its state as claude says it, its sessionId and its name.
struct Bind {
    pane: String,
    id: String,
    state: String,
    sid: String,
    name: String,
}

/// One background job as a bind names it.
struct Job {
    id: String,
    state: String,
    name: String,
    sid: String,
}

/// jq's `a // b`: `a` unless it is null or false.
fn alt(v: &Value) -> Option<&Value> {
    match v {
        Value::Null | Value::Bool(false) => None,
        v => Some(v),
    }
}

/// A string as it is, any other value as its JSON text.
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

/// `s` with each control character (0x00 to 0x1f, 0x7f) a space: a field holds no tab and a
/// line no newline.
fn scrub(s: &str) -> String {
    s.chars().map(|c| if c < ' ' || c == '\x7f' { ' ' } else { c }).collect()
}

/// [`text`], scrubbed.
fn clean(v: &Value) -> String {
    scrub(&text(v))
}

/// [`clean`] with each run of white space one space, and none at either end.
fn norm(v: &Value) -> String {
    clean(v).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What `claude agents --json --all`'s answer `json` says to `panes`, a line of `<pane> TAB
/// <marker's session id>` each: the worst state of every background job (blocked, failed,
/// working, done, else idle) and, when blocked, the first blocked job's name, else its id, else
/// "session". Then a bind for each pane whose marker's session id is exactly one job's. A job
/// with no id or no name binds nothing. `None` when `json` is not an array, or holds an entry
/// that is neither an object nor null.
fn jobs(json: &[u8], panes: &str) -> Option<Jobs> {
    let v: Value = serde_json::from_slice(json).ok()?;
    let mut bg = Vec::new();
    for r in v.as_array()? {
        match r {
            Value::Object(_) if r["kind"] == "background" => bg.push(r),
            Value::Object(_) | Value::Null => {}
            _ => return None,
        }
    }
    let any = |s: &str| bg.iter().any(|r| r["state"] == s);
    let blocked = bg.iter().find(|r| r["state"] == "blocked");
    let worst = match blocked {
        Some(_) => "blocked",
        None if any("failed") => "failed",
        None if any("working") => "working",
        None if any("done") => "done",
        None => "idle",
    };
    let wname = blocked.map_or(String::new(), |r| alt(&r["name"]).or(alt(&r["id"])).map_or("session".into(), clean));
    let none = Value::String("none".into());
    let empty = Value::String(String::new());
    let jobs: Vec<Job> = bg
        .iter()
        .filter_map(|r| {
            let id = r["id"].as_str().filter(|s| !s.is_empty())?;
            let name = norm(alt(&r["name"]).unwrap_or(&empty));
            (!name.is_empty()).then(|| Job {
                id: scrub(id),
                state: clean(alt(&r["state"]).unwrap_or(&none)),
                name,
                sid: text(alt(&r["sessionId"]).unwrap_or(&empty)),
            })
        })
        .collect();
    let mut binds = Vec::new();
    for l in panes.split('\n').filter(|l| !l.is_empty()) {
        let mut f = l.split('\t');
        let (Some(pane), Some(sid)) = (f.next(), f.next()) else {
            continue;
        };
        if let [j] = jobs.iter().filter(|j| j.sid == sid).collect::<Vec<_>>()[..] {
            binds.push(Bind {
                pane: pane.to_string(),
                id: j.id.clone(),
                state: j.state.clone(),
                sid: j.sid.clone(),
                name: j.name.chars().take(NAME_MAX).collect(),
            });
        }
    }
    Some(Jobs { worst, wname, binds })
}

// The poller (#174, #448, #2255): one per tmux server and Claude config dir (#194), its pid in
// the global @cockpit_poll_pid, or @cockpit_poll_pid_<key> for a dir's (COCKPIT_POLL_KEY, the
// dir's cksum). [`ensure`] starts it after the load's and the window events' sweeps
// (`cockpit-tui state sweep`), and the hook's dispatcher after a relayed agent notification
// ([`ensure_one`], #2112). It stays for the life of the server, unless a start replaces it as
// its board was replaced ([`current`], #2844): nothing a background job does may touch tmux
// (#174), so no hook could start it when a job appears. A tick whose list-panes gets no answer
// in `TMUX_WAIT` (data.rs), or comes back cut at all three reads (#2700), keeps it, and one
// where tmux answers with no pane ends it (E_PANES), as the server is going (#2372). It ticks every
// @cockpit_bg_poll seconds ("off" ends it), and 250 ms after a poke on its wake FIFO, which
// tmux's hooks send (push::poke). Each tick ([`tick`]) reads and writes the panes and keeps what
// the next tick needs. The slot, the messages of its start and end and the timed layout save are
// the poller's own too.

/// The name the poller runs under, the `/proc/<pid>/comm` that prctl(2)'s PR_SET_NAME sets: every
/// board is a cockpit-tui too, so a pid in the slot is a live poller only under this name.
/// [`alive`] is the one liveness check, and [`current`] adds the replaced board's for the claim and
/// the start ([`ensure`]): a reader of the slot calls them rather than write a copy (AGENTS.md's pid
/// rule).
const NAME: &std::ffi::CStr = c"cockpit-poll";

/// The slot, and a dir poller's `<SLOT>_<key>` beside `<DIR_OPT>_<key>`, the dir it is for. The
/// start reads and writes them here too ([`ensure`], [`start`]), so no script names them.
const SLOT: &str = "@cockpit_poll_pid";
const DIR_OPT: &str = "@cockpit_poll_dir";

/// Why the poller did not start, or what it left, in @cockpit_poll_err (docs/reference/states.md).
const E_WAKE: &str = "no wake FIFO for the poller in the state folder";
/// The start's job found no lib/xdg.sh to read in TMUX_COCKPIT_DIR, the plugin's folder that
/// cockpit.tmux sets in the server's environment, so it has no rule for the poller's log and runs
/// no poller ([`start_cmd`], #2544).
const E_LIB: &str = "the poller cannot read scripts/lib/xdg.sh in TMUX_COCKPIT_DIR";
/// The start's job found no state folder for the poller's log, as lib/xdg.sh's tui_log says
/// NO_STATE_HOME, and runs no poller ([`start_cmd`], #2544).
const E_LOG: &str = "no state folder for the poller to log in";
/// The wake's read of the tmux server's pid failed (#2364): tmux said why, or gave no answer in
/// `TMUX_WAIT` (data.rs).
const E_PID: &str = "tmux gave the poller no server pid";
const E_CLAIM: &str = "cockpit-tui could not claim the slot for the poller";
/// The start's read of @cockpit_poll_err failed (#2356): a poller that does not know what the
/// option holds cannot take its message on, so it does not start.
const E_HELD: &str = "tmux did not give the poller @cockpit_poll_err";
/// A tick's list-panes failed ([`TmuxError::Failed`](crate::data::TmuxError::Failed)), found no tmux
/// ([`TmuxError::Unreachable`](crate::data::TmuxError::Unreachable)) or listed no pane (#2356), and
/// the poller ends ([`tick`]).
const E_PANES: &str = "tmux gave the poller no panes";
/// The texts that outlive their poller, which the next one takes back once its slot and wake are
/// made ([`Poller::run`]). The start's job writes E_LIB and E_LOG, and no poller runs then.
const OWN_ERRS: [&str; 7] = [E_WAKE, E_PID, E_CLAIM, E_HELD, E_PANES, E_LIB, E_LOG];
/// The read errors a tick takes on and takes back ([`tick`]).
const E_CLAUDE: &str = "no claude on PATH";
const E_FAIL: &str = "claude agents failed";
const E_JSON: &str = "claude agents gave unreadable json";
const E_CAP: &str = "tmux could not read the claude panes' screens";
/// A tick's list-panes gave no answer in `TMUX_WAIT` (data.rs, #2372), or came back cut by tmux's
/// format time limit at each of its reads (#2700): that tick ends, and the poller stays and lists
/// again at its next tick or poke.
const E_LATE: &str = "tmux was slow to answer the poller";
/// The read of a pane's ask before its write failed (#2112): that ask is not written, and the
/// state is.
const E_ASK: &str = "tmux did not give the poller a pane's ask";
/// The [`INTERVAL`] read failed or gave no answer in `TMUX_WAIT` at the start, or gave no answer
/// in a tick (#2377): the poller does not start, or its tick ends and the read is tried again
/// after [`IVAL_RETRY`]. No guessed interval takes the user's place. A tick's read that tmux
/// refuses ends the poller, as when its server goes, and the next start says it.
const E_IVAL: &str = "tmux did not give the poller its interval";
const READ_ERRS: [&str; 7] = [E_CLAUDE, E_FAIL, E_JSON, E_CAP, E_LATE, E_ASK, E_IVAL];
/// The words before each one in its message.
const E_SAY: &str = "tmux-cockpit: the agent view cannot poll:";
/// A dir refused a poller, as its key's slot holds another dir (#194): `<KEY_CLASH> <key>`.
const KEY_CLASH: &str = "config dirs share a poller key:";
/// 1 while @cockpit_poll_err holds nothing, so a write under it
/// replaces no other writer's message.
pub(crate) const EMPTY: &str = "#{?#{@cockpit_poll_err},0,1}";
/// @cockpit_poll_err's take-back, under a test that says whose. With -q, as [`err_write`] says why.
pub(crate) const ERR_UNSET: &str = "set-option -gqu @cockpit_poll_err";

/// The interval read, one as the poller starts and one a tick: tmux's clock in seconds, @cockpit_bg_poll,
/// @cockpit_layout_interval and @cockpit_layout_last, each ended by a US. The record is last: its
/// outcome may hold anything, newlines too (#1875).
const INTERVAL: &str = "%s\x1f#{@cockpit_bg_poll}\x1f#{@cockpit_layout_interval}\x1f#{@cockpit_layout_last}\x1f";

/// After a poke, how long the poller waits for the rest of a burst before its one tick.
const BURST: Duration = Duration::from_millis(250);

/// After a tick whose [`INTERVAL`] read failed ([`E_IVAL`]), how long the poller waits before it
/// reads the interval again: a retry delay, not an interval. A poke still ends the wait.
const IVAL_RETRY: Duration = Duration::from_secs(1);

/// HUP, INT and TERM end the poller once it has let go of its slot (#2219).
const SIGNALS: [libc::c_int; 3] = [libc::SIGHUP, libc::SIGINT, libc::SIGTERM];

/// The signal that is to end the poller, 0 while none came.
static STOP: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_signal(sig: libc::c_int) {
    STOP.store(sig, Ordering::SeqCst);
}

fn stopped() -> bool {
    STOP.load(Ordering::SeqCst) != 0
}

/// Says why the poller stops on stderr, which run-shell -b drops (no -E): job.c sends it to
/// /dev/null.
fn said(why: impl std::fmt::Display) {
    out::err_line(format_args!("cockpit-tui poll: {why}"));
}

/// `cockpit-tui poll [--once]`: the poller. --once runs one tick and its timed save, with no
/// claim, no wake and no release, for the tests. 0 when it ends by itself, a fault too, 2 for an
/// argument. One ended by a signal dies by it, after release.
///
/// A fault exits 0 on purpose. [`start`] starts the poller with
/// `tmux run-shell -b`, and tmux shows a -b job that exits non-zero as `'<cmd>' returned N` on a
/// pane, which it puts in view mode (tmux 3.8 cmd-run-shell.c:278-288, #493). Each fault says why
/// on stderr and, from the read of @cockpit_poll_err, the claim, the wake or a tick, in
/// @cockpit_poll_err and a message instead.
pub fn poll_main(args: &[String]) -> i32 {
    let once = match args {
        [] => false,
        [o] if o == "--once" => true,
        _ => {
            out::err_line("usage: cockpit-tui poll [--once]");
            return 2;
        }
    };
    let key = std::env::var("COCKPIT_POLL_KEY").unwrap_or_default();
    if !key.is_empty() && !all_digits(&key) {
        said(format_args!("COCKPIT_POLL_KEY is not a number: [{key}]"));
        return 0;
    }
    // SAFETY: PR_SET_NAME reads a NUL-terminated name, cut at 16 bytes with the NUL.
    unsafe { libc::prctl(libc::PR_SET_NAME, NAME.as_ptr() as libc::c_ulong, 0, 0, 0) };
    // @cockpit_bg_poll off starts no poller, after this one read: no slot and no tick. Each tick
    // reads it again first, for its wait and the timed save. A read that fails is E_IVAL below,
    // and the poller does not start (#2377).
    let first = interval_read();
    if let Ok(r) = &first
        && read_interval(r, false).0.is_none()
    {
        return 0;
    }
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let slot = slot_of(&key);
    // A message the option holds may be one a poller before this one said: this one takes it on, so
    // it does not say it again, and takes it back once it no longer holds. Its own (OWN_ERRS) go
    // once its slot and wake are made (run). A read error (READ_ERRS) goes to the tick, which
    // takes it back at a good read. Another writer's message, with its own take-back, it leaves
    // (#1978), and so does a text only an older poller wrote. A read that fails is a fault, --once
    // too: a poller that does not know what the option holds cannot keep that rule, and would say a
    // message again (#2356). It says why and E_HELD, and does not start. A failed interval read is
    // said first, so a start whose two reads both fail says both (#2377).
    if let Err(e) = &first {
        said(format_args!("cannot read the interval: {e}"));
    }
    let held = match global_option("@cockpit_poll_err") {
        Ok(h) => h,
        Err(e) => {
            said(e);
            err(E_HELD, "");
            return 0;
        }
    };
    if first.is_err() {
        err(E_IVAL, if held == E_IVAL { E_IVAL } else { "" });
        return 0;
    }
    let takeon = if READ_ERRS.contains(&held.as_str()) {
        held.clone()
    } else {
        String::new()
    };
    let mut p = Poller {
        tick: tick::Tick::new(&slot, dir.clone(), !key.is_empty(), takeon),
        me: std::process::id().to_string(),
        slot,
        dir: (!key.is_empty()).then(|| (dir_opt_of(&key), dir, format!("{KEY_CLASH} {key}"))),
        key,
        wake: None,
    };
    if once {
        if let Some((_, due)) = p.tick.run("once") {
            p.timed_save(due);
        }
        return 0;
    }
    // Before the claim: a signal just after it publishes the pid must still end in release.
    // on_signal only stores an atomic. ppoll(2) is never restarted after a handler anyway
    // (signal(7)).
    crate::panics::catch_signals(&SIGNALS, on_signal);
    p.run(&held);
    p.release();
    let sig = STOP.load(Ordering::SeqCst);
    if sig == 0 {
        return 0;
    }
    // SAFETY: the default action for the signal that came, then that signal, so the exit status
    // is that signal's (#2219).
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
    128 + sig
}

/// What an [`INTERVAL`] read gives: the seconds to the next tick, None for off (@cockpit_bg_poll:
/// 10 when unset, 0, no number or one past u64), and whether the timed
/// layout save is due by [`due`], which only `timer` runs.
fn read_interval(read: &str, timer: bool) -> (Option<u64>, bool) {
    let read = read.strip_suffix('\n').unwrap_or(read);
    let mut f = read.splitn(4, '\x1f');
    let (now, poll, ival) = (f.next().unwrap_or(""), f.next().unwrap_or(""), f.next().unwrap_or(""));
    let rec = f.next().unwrap_or("");
    let every = match poll {
        "off" => None,
        p => Some(p.parse::<u64>().ok().filter(|&s| s > 0 && all_digits(p)).unwrap_or(10)),
    };
    (every, timer && due(now, ival, rec.strip_suffix('\x1f').unwrap_or(rec)))
}

/// Whether the timed layout save is due: @cockpit_layout_interval `ival`, by
/// [`crate::layout::every`], is not off, and the record `rec` is none or its time is at least
/// that many seconds before `now`. A record `layout last` refuses (not a time in seconds, a
/// trigger and an outcome split by tabs) is no save: the doctor warns about it, and it stays until
/// a save by hand or an event writes a good one. Leading zeros are no octal, and a time of 19
/// digits or more is in the future, so never due: `layout last` refuses one past 2^64 - 1 and
/// reads the rest as in the future too (#1875). A save tmux's cut pane listing refused, its record
/// [`crate::layout::CUT`], is due again [`crate::layout::CUT_RETRY`] seconds after it, not a
/// whole interval (#2718).
fn due(now: &str, ival: &str, rec: &str) -> bool {
    let (Ok(Some(secs)), true) = (crate::layout::every(ival), all_digits(now)) else {
        return false;
    };
    if rec.is_empty() {
        return true;
    }
    let mut f = rec.split('\t');
    let (Some(t), Some(_), Some(outcome)) = (f.next(), f.next(), f.next()) else {
        return false;
    };
    let wait = if outcome.starts_with(crate::layout::CUT) {
        crate::layout::CUT_RETRY
    } else {
        secs
    };
    if !all_digits(t) {
        return false;
    }
    match (now.parse::<i128>(), t.parse::<i128>()) {
        (Ok(now), Ok(t)) => now - t >= i128::from(wait),
        _ => false,
    }
}

/// The [`INTERVAL`] read, or why it failed, for the caller to say: no value stands in for it.
fn interval_read() -> Result<String, crate::data::TmuxError> {
    tmux_said(&["display-message", "-p", INTERVAL])
}

/// tmux's equality format: 1 while the option `option` holds `value`. The claim builds it here, as its compare-and-set needs the
/// value this process has just read, and so do the take-backs, the poller's, the start's of a dead
/// dir slot ([`ensure_dirs`]) and the pane's own part's for the scrub's note
/// (crate::panestate::own_part).
pub(crate) fn equals(option: &str, value: &str) -> String {
    format!("#{{==:#{{{option}}},{value}}}")
}

/// The set-option that writes `why`, one of ours with no ' in it, to @cockpit_poll_err. With -q
/// (#2774): tmux expands the option name as a format, and a cut name failed a plain set. In the
/// hook's own part (crate::panestate::own_part) that exited its whole call 1, so the hook read its
/// state write as refused. A cut now loses this write alone, and the next hook of a pane tests and
/// writes the scrub's note again. In the poller's own calls ([`err`], [`take_back`]) each write is
/// a call of its own, so a cut loses it with or without -q.
pub(crate) fn err_write(why: &str) -> String {
    format!("set-option -gq @cockpit_poll_err '{why}'")
}

/// Says `why` once in a message, after E_SAY.
fn err_say(why: &str) {
    tmux_set(&["display-message", "-l", &crate::pick::shown_text(&format!("{E_SAY} {why}"))]);
}

/// @cockpit_poll_err's one rule for the poller's own texts: `why`, or "" for none, where `held` is
/// the text of this poller's it holds, the one it took on at its start or wrote last. Why the
/// poller does not start (E_CLAIM, E_WAKE, E_PID, E_HELD): a poller with no slot or no wake would
/// leave the dir with no poller, or read only on its tick. Why a tick ended it (E_PANES). A tick's
/// read error ([`tick`]). The message outlives its poller: the next one takes it on, and takes it
/// back once it no longer holds. The same text as `held` goes back only into an empty option,
/// unsaid: the poller before this one said it, and another's take-back of the same text would
/// otherwise leave it said nowhere (#1997). Another text is written and said, and "" takes `held`
/// back ([`take_back`]).
fn err(why: &str, held: &str) {
    if why == held {
        if !why.is_empty() {
            tmux_set(&["if-shell", "-F", EMPTY, &err_write(why)]);
        }
    } else if why.is_empty() {
        take_back(held, None);
    } else {
        tmux_set(&["set-option", "-g", "@cockpit_poll_err", why]);
        err_say(why);
    }
}

/// @cockpit_poll_err's take-back: unset only while it holds `msg`,
/// and while the format `guard` reads 1 too. The server compares, so a message written since the
/// poller looked stays (#1978). `msg` is one of ours, with no , # or }, which a format would
/// read.
fn take_back(msg: &str, guard: Option<&str>) {
    let is = equals("@cockpit_poll_err", msg);
    let test = guard.map_or_else(|| is.clone(), |g| format!("#{{?{g},{is},0}}"));
    tmux_set(&["if-shell", "-F", &test, ERR_UNSET]);
}

/// Whether `pid` is a live poller: its /proc comm is [`NAME`]. A pid published in a tmux option
/// outlives its process and the kernel hands the number on (AGENTS.md).
fn alive(pid: &str) -> bool {
    let comm = format!("/proc/{pid}/comm");
    all_digits(pid) && fs::read(comm).is_ok_and(|c| c.trim_ascii_end() == NAME.to_bytes())
}

/// Whether `pid` is a live poller a start leaves alone: [`alive`], and not one that runs a board
/// an install replaced since it started ([`replaced`], #2844). A start replaces such a poller with
/// no signal: the new one's claim takes the slot, and the old one sees another pid there at its
/// next tick and leaves. With COCKPIT_TUI_BIN unset or empty there is no board to compare, so a
/// live poller is current.
fn current(pid: &str) -> bool {
    let exe = Path::new("/proc").join(pid).join("exe");
    alive(pid) && !board().is_ok_and(|b| replaced(&exe, Path::new(&b), Path::new("/proc/self/exe")))
}

/// Whether a poller whose `/proc/<pid>/exe` is `exe` runs a board an install replaced: its file has
/// no name left, as install unlinks the old file or renames the new one over it, and the file at
/// `board` (COCKPIT_TUI_BIN) is `me`, the file this process runs. A file with no name is never the
/// one at `board`, so no compare of the two is needed. No name left keeps two checkouts' boards,
/// both on disk, from taking the slot in turn. The second clause stands in for a run of the board's
/// --version: a file at `board` still being written, or any other, is not the file this start runs,
/// so it replaces nothing, and no run of an unknown file needs a time bound. A stat that fails, as
/// of a path that names no file, replaces nothing.
fn replaced(exe: &Path, board: &Path, me: &Path) -> bool {
    let Ok(e) = fs::metadata(exe) else { return false };
    let Ok(b) = fs::metadata(board) else { return false };
    let Ok(m) = fs::metadata(me) else { return false };
    e.nlink() == 0 && (b.dev(), b.ino()) == (m.dev(), m.ino())
}

/// The claim: whether `slot` is `pid`'s, or why a tmux read failed. A compare-and-set inside
/// the tmux server, which runs one command at a time: taken only if it still holds what was read,
/// nothing, a dead poller's pid or a replaced board's ([`current`]), so two pollers racing for it
/// cannot both win. Each tick rechecks it (the scan's tick), so a wrong answer from [`current`]
/// costs one tick. A dir poller's slot is its dir's alone: while `dir option` names another dir,
/// the claim writes `clash message` to @cockpit_poll_err and is refused (#194).
fn claim(pid: &str, slot: &str, dir: Option<(&str, &str, &str)>) -> Result<bool, String> {
    if let Some((opt, mine, clash)) = dir
        && global_option(opt)? != mine
    {
        tmux_set(&["set-option", "-g", "@cockpit_poll_err", clash]);
        return Ok(false);
    }
    let mut cur = global_option(slot)?;
    if !cur.is_empty() && cur != pid && current(&cur) {
        return Ok(false);
    }
    // Not a pid: clear it, then compete for the empty slot like everyone else.
    if !cur.is_empty() && !all_digits(&cur) {
        tmux_set(&["set-option", "-gu", slot]);
        cur.clear();
    }
    tmux_set(&["if-shell", "-F", &equals(slot, &cur), &format!("set-option -g {slot} {pid}")]);
    Ok(global_option(slot)? == pid)
}

/// The slot of the poller for `key`, the default poller's for "".
fn slot_of(key: &str) -> String {
    if key.is_empty() {
        SLOT.to_string()
    } else {
        format!("{SLOT}_{key}")
    }
}

/// The dir option beside a dir poller's slot for `key`, naming the dir that slot is for.
fn dir_opt_of(key: &str) -> String {
    format!("{DIR_OPT}_{key}")
}

/// A dir poller's key: the POSIX cksum of its dir's bytes (#194). The dir as claude got it, never
/// normalised: two spellings of one dir are two pollers, which is harmless.
fn key_of(dir: &str) -> String {
    crate::data::info::cksum(dir.as_bytes()).to_string()
}

/// COCKPIT_NO_AUTOSTART, set and not empty in the caller's environment: no start runs (#1111), so a
/// test or a probe starts its pollers itself (docs/contributing/testing.md).
pub(crate) fn no_autostart() -> bool {
    std::env::var_os("COCKPIT_NO_AUTOSTART").is_some_and(|v| !v.is_empty())
}

/// The guard of [`ensure`]'s take-back: 1 while no pane holds `mark` in @cockpit_cfg_unseen. It
/// reads every pane in the server (tmux(1) FORMATS, `S:`, `W:` and `P:`), so a hook that marks
/// a pane meanwhile keeps its message.
fn unmarked(mark: &str) -> String {
    format!("#{{==:#{{S:#{{W:#{{P:#{{?#{{==:#{{@cockpit_cfg_unseen}},{mark}}},x,}}}}}}}},}}")
}

/// One poller runs on this server for each config dir in use (#448, #194), for `cockpit-tui state
/// sweep` after a walk: the load and every window or pane change. It binds a pane that shows a
/// background job to that job, and a background job's hooks never touch tmux (#174), so nothing
/// from a job can start it later. One tmux read and, with the poller alive, the /proc reads of
/// [`current`]. A server where a hook has seen a config dir (@cockpit_cfg_any) pays a list-panes
/// for the dirs ([`ensure_dirs`]).
///
/// The same read gives @cockpit_poll_err. A hook's message for a pane whose dir is not known, the
/// control character's ([`CFG_BAD`]) or the scrub's ([`SCRUB_MSG`]), is taken back once no pane
/// holds its cause's mark (#1996). The pane that caused it has gone, and a sweep runs when a pane
/// or window goes (#1978). That costs one more call, only while one is set. A read that fails is
/// said on stderr, and nothing starts.
pub fn ensure() {
    if no_autostart() {
        return;
    }
    let read = format!("#{{{SLOT}}}|#{{@cockpit_bg_poll}}|#{{@cockpit_cfg_any}}|#{{@cockpit_poll_err}}");
    let info = match tmux_said(&["display-message", "-p", &read]) {
        Ok(i) => i,
        Err(e) => {
            said(format_args!("cannot read the slot for the start: {e}"));
            return;
        }
    };
    let mut f = info.trim_end_matches('\n').splitn(4, '|');
    let mut next = || f.next().unwrap_or("");
    let (pid, every, any, held) = (next(), next(), next(), next());
    if let Some((msg, mark)) = [(CFG_BAD, CFG_BAD_MARK), (SCRUB_MSG, SCRUB_MARK)]
        .into_iter()
        .find(|(m, _)| *m == held)
    {
        take_back(msg, Some(&unmarked(mark)));
    }
    if every == "off" {
        return;
    }
    if !current(pid)
        && let Err(e) = start(None)
    {
        said(e);
    }
    if !any.is_empty() {
        ensure_dirs();
    }
}

/// A poller for each config dir a pane's hook recorded ([`ensure_one`]). Then the slot and the
/// dir option of a key no pane holds are taken back once its poller is gone: a compare-and-set on
/// the pid read, never a signal, as the number may name another process by now (AGENTS.md). A
/// read tmux fails is said on stderr, and the pass stops there. The dirs come off
/// [`pane_listing`], which reads a list tmux's format time limit cut again (#2718): a row cut
/// mid-dir read alone would start a poller for a dir no pane holds. A list cut at each read stops
/// the pass too, so it starts nothing and takes nothing back, and a poller that runs goes on. The
/// dir is raw: its one writer records no dir with a control character (`panestate::Own::from_env`).
fn ensure_dirs() {
    let listed = match pane_listing("poll dirs", "#{@cockpit_cfg}", '\u{1f}').map_err(listing_why) {
        Ok(l) => l,
        Err(why) => {
            said(format_args!("cannot list the panes' config dirs: {why}"));
            return;
        }
    };
    let dirs: std::collections::BTreeSet<&str> = listed.iter().map(String::as_str).filter(|d| !d.is_empty()).collect();
    let keys: std::collections::BTreeSet<String> = dirs.iter().map(|d| key_of(d)).collect();
    for d in dirs {
        if let Err(e) = ensure_one(Some(d)) {
            said(e);
        }
    }
    let all = match tmux_said(&["show-options", "-g"]) {
        Ok(a) => a,
        Err(e) => {
            said(format_args!("cannot read the dir slots: {e}"));
            return;
        }
    };
    let prefix = format!("{SLOT}_");
    for line in all.split('\n') {
        let Some((k, pid)) = line.strip_prefix(prefix.as_str()).and_then(|r| r.split_once(' ')) else {
            continue;
        };
        if keys.contains(k) || alive(pid) {
            continue;
        }
        let slot = slot_of(k);
        let drop = format!("set-option -gu {slot} ; set-option -gu {}", dir_opt_of(k));
        tmux_set(&["if-shell", "-F", &equals(&slot, pid), &drop]);
    }
}

/// The poller of `dir`, the default dir's for None, started unless its slot holds a live one that
/// runs no replaced board ([`current`]): for each dir a sweep finds ([`ensure_dirs`]), and for
/// the hook's dispatcher after the agent view's relay (#174, #2112). A slot tmux does not give, or
/// a start that cannot run ([`start`]: no board, or a failed read), is Err with why, and nothing
/// starts: the sweep says it on stderr and goes on, and the hook fails its verb with it.
pub(crate) fn ensure_one(dir: Option<&str>) -> Result<(), String> {
    if no_autostart() {
        return Ok(());
    }
    let slot = slot_of(&dir.map(key_of).unwrap_or_default());
    match global_option(&slot) {
        Ok(pid) if current(&pid) => Ok(()),
        Ok(_) => start(dir),
        Err(e) => Err(format!("cannot read {slot}: {e}")),
    }
}

/// Starts a poller, detached (`run-shell -b`), so the caller never waits for it. Two starts at
/// once are fine: the slot is a compare-and-set in the server ([`claim`]) and the loser exits.
/// A dir with a control character is not polled, by the class [`Own::from_env`] reads (#685). A
/// key whose dir option names another dir writes [`KEY_CLASH`] and starts nothing (#194). An empty
/// one is published with this dir, a trailing `;` kept (#1908). The start writes no pid: the
/// claim does, and the release takes it back. A run-shell that does not run, as tmux refused it
/// or COCKPIT_READONLY is set, is Err with why, tmux's words for a refusal, and one tmux does not
/// answer is Err that says it may still run ([`WriteError`](crate::data::WriteError)). After a
/// refusal the dir option this start published goes back, while the slot holds no pid: a poller
/// that claimed it meanwhile keeps it (#2421). After no answer it stays, as the run-shell may still
/// start the poller, whose claim reads it (#2695).
///
/// The board it runs is COCKPIT_TUI_BIN, the path lib/tui.sh resolves and agent-state passes to
/// cockpit-tui, never this process's own file: a make tui moves a new board over the old one, and
/// a board started before it reads /proc/self/exe as `<path> (deleted)` (std::env::current_exe's
/// docs). The poller gets it too, for its timed save (#2422). One unset, empty or not UTF-8 is
/// Err with why, and so is a read of the dir option that tmux fails, the one read the start
/// makes: nothing starts. The callers say each Err, the sweep on stderr and the hook as its
/// verb's error ([`ensure_one`], #2112).
fn start(dir: Option<&str>) -> Result<(), String> {
    let exe = board().map_err(|e| format!("cannot start a poller: {e}"))?;
    let exe = exe.as_str();
    // the key whose dir option this start published, which a refused run-shell takes back
    let mut published = None;
    let cmd = match dir {
        None => start_cmd(exe, None),
        Some(d) => {
            if Own::from_env(Some(std::ffi::OsStr::new(d)), None).config == Config::Bad {
                return Ok(());
            }
            let key = key_of(d);
            let opt = dir_opt_of(&key);
            let have = global_option(&opt).map_err(|e| format!("cannot read {opt}: {e}"))?;
            if !have.is_empty() && have != d {
                tmux_set(&["set-option", "-g", "@cockpit_poll_err", &format!("{KEY_CLASH} {key}")]);
                return Ok(());
            }
            if have.is_empty() {
                tmux_set(&["set-option", "-g", &opt, &semi_esc(d.to_string())]);
                published = Some(key.clone());
            }
            start_cmd(exe, Some((d, &key)))
        }
    };
    if let Err(e) = tmux_write_said(&["run-shell", "-b", &cmd]) {
        // #2695: a run-shell tmux did not answer may still start the poller, whose claim needs the
        // option, so only a refused one takes it back
        if let (Some(key), crate::data::WriteError::Refused(_)) = (published, &e) {
            let drop = format!("set-option -gu {}", dir_opt_of(&key));
            tmux_set(&["if-shell", "-F", &equals(&slot_of(&key), ""), &drop]);
        }
        return Err(e.refused_as(|e| format!("cannot start a poller: its run-shell did not run: {e}")));
    }
    Ok(())
}

/// The board the start and the timed save run: COCKPIT_TUI_BIN, the path lib/tui.sh resolves, which
/// agent-state passes to cockpit-tui and [`start_cmd`] to the poller. Unset, empty or not UTF-8 is
/// Err with why.
fn board() -> Result<String, String> {
    std::env::var("COCKPIT_TUI_BIN")
        .ok()
        .filter(|b| !b.is_empty())
        .ok_or_else(|| "COCKPIT_TUI_BIN names no board".to_string())
}

/// The command [`start`] hands to `run-shell -b`, for a dir and its key or for none. /bin/sh sets
/// the variables, then execs `exe poll` by the board's path. COCKPIT_TUI_BIN is exported as `exe`,
/// the board the timed save runs ([`Poller::timed_save`], #2422): the server's environment may
/// hold none, or another board's. With a dir, the poller runs with
/// CLAUDE_CONFIG_DIR set to it and COCKPIT_POLL_KEY to its key. With none, CLAUDE_CONFIG_DIR is
/// unset, so the server's own value does not choose the dir for panes whose claude used the
/// default. No env: env reads a word that holds = before its command as a setting, and the install
/// path may hold one (#1762). The export is written out, as POSIX leaves it unspecified whether an
/// assignment before exec is exported. run-shell expands formats, so a # in the path or the dir is
/// doubled ([`fesc`]).
///
/// COCKPIT_LOG is exported as the log lib/xdg.sh's tui_log names, the one rule for its path, read
/// from TMUX_COCKPIT_DIR, which cockpit.tmux sets in the server's environment (#2544). The job runs
/// with that environment, so a COCKPIT_LOG already there is the log by tui_log's own first arm.
/// With no lib to read the job writes [`E_LIB`] to @cockpit_poll_err, and with no state folder
/// [`E_LOG`], and runs no poller. It exits 0 then, as the poller does at a fault (#493). The lib
/// is tested before it is sourced: a `.` that cannot open its file ends sh with 2.
fn start_cmd(exe: &str, dir: Option<(&str, &str)>) -> String {
    let bin = format!("COCKPIT_TUI_BIN={}", sh_quote(exe));
    let poll = format!("{} poll", sh_quote(exe));
    let refuse = |why: &str| format!("{{ tmux set-option -g @cockpit_poll_err {}; exit 0; }}", sh_quote(why));
    let log = format!(
        "lib=\"$TMUX_COCKPIT_DIR/scripts/lib/xdg.sh\"; [ -r \"$lib\" ] && . \"$lib\" || {}; tui_log || {}; \
         export COCKPIT_LOG=\"$REPLY\"",
        refuse(E_LIB),
        refuse(E_LOG)
    );
    let cmd = match dir {
        None => format!("unset CLAUDE_CONFIG_DIR; export {bin}; {log}; exec {poll}"),
        Some((d, key)) => format!(
            "export {bin} CLAUDE_CONFIG_DIR={} COCKPIT_POLL_KEY={}; {log}; exec {poll}",
            sh_quote(d),
            sh_quote(key)
        ),
    };
    fesc(&cmd)
}

/// The poller's wake FIFO ([`crate::push::wake_make`]) for this server and `key`, open read and
/// write, so neither the open nor a poke waits for the other end. Made after the claim: a FIFO of
/// this name is then a dead poller's. When a step fails, Err holds the text for
/// @cockpit_poll_err and the line to say: [`E_PID`] with tmux's words when the read of the
/// server's pid fails, [`E_WAKE`] when a step in the state folder does.
fn wake_open(key: &str) -> Result<(PathBuf, File), (&'static str, String)> {
    let state = std::env::var("XDG_STATE_HOME").ok();
    let home = std::env::var("HOME").ok();
    let no_fifo = |e: String| (E_WAKE, format!("no wake FIFO: {e}"));
    let root = crate::msg::state_root(state.as_deref(), home.as_deref()).map_err(no_fifo)?;
    let no_pid = |e: String| (E_PID, format!("no tmux server pid: {e}"));
    let server = tmux_said(&["display-message", "-p", "#{pid}"]).map_err(|e| no_pid(e.to_string()))?;
    let server = server.trim_end_matches('\n');
    if !all_digits(server) {
        return Err(no_pid(format!("[{server}]")));
    }
    let f = crate::push::wake_make(&root.join("wake"), server, key).map_err(no_fifo)?;
    match OpenOptions::new().read(true).write(true).open(&f) {
        Ok(file) => Ok((f, file)),
        Err(e) => {
            let _ = fs::remove_file(&f);
            Err(no_fifo(format!("cannot open {}: {e}", f.display())))
        }
    }
}

/// How a wait ended.
#[derive(Debug, PartialEq)]
enum Woke {
    Ready,
    Timeout,
    Signal,
    Failed,
}

/// Waits up to `dur` for `fd` to be readable, or only for the time with none. std's sleep cannot
/// be cut short: it calls nanosleep again with the time left when a signal ends it, and ppoll(2)
/// returns EINTR. The three signals are blocked from the STOP check until ppoll, which lets them
/// in only while it waits, so one that comes in between still ends the wait.
fn pause(fd: Option<&File>, dur: Duration) -> Woke {
    // SAFETY: sigset and pollfd are plain C structs, set before each call reads them.
    unsafe {
        let mut block: libc::sigset_t = std::mem::zeroed();
        let mut old: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut block);
        for s in SIGNALS {
            libc::sigaddset(&mut block, s);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &block, &mut old);
        let woke = if stopped() {
            Woke::Signal
        } else {
            let mut p = libc::pollfd {
                fd: fd.map_or(-1, |f| f.as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            };
            let ts = libc::timespec {
                tv_sec: dur.as_secs().min(libc::time_t::MAX as u64) as libc::time_t,
                tv_nsec: dur.subsec_nanos() as _,
            };
            match libc::ppoll(&mut p, libc::nfds_t::from(fd.is_some()), &ts, &old) {
                0 => Woke::Timeout,
                n if n > 0 => Woke::Ready,
                _ if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) => Woke::Signal,
                _ => Woke::Failed,
            }
        };
        libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
        woke
    }
}

struct Poller {
    tick: tick::Tick,
    me: String,
    key: String,
    /// This poller's slot, and a dir poller's dir option, its dir and its clash message.
    slot: String,
    dir: Option<(String, String, String)>,
    /// The wake FIFO and its fd, once made.
    wake: Option<(PathBuf, File)>,
}

impl Poller {
    /// Claim, wake, then a tick and a wait until a tick says stop, @cockpit_bg_poll says off or a
    /// signal came. A claim or a wake that failed says so on stderr and in @cockpit_poll_err
    /// ([`err`]). `held` is what @cockpit_poll_err held at the start.
    fn run(&mut self, held: &str) {
        if stopped() {
            return;
        }
        let own = if OWN_ERRS.contains(&held) { held } else { "" };
        let dir = self.dir.as_ref().map(|(o, d, c)| (o.as_str(), d.as_str(), c.as_str()));
        match claim(&self.me, &self.slot, dir) {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                said(format_args!("cannot claim {}: {e}", self.slot));
                err(E_CLAIM, own);
                return;
            }
        }
        if stopped() {
            return;
        }
        match wake_open(&self.key) {
            Ok(w) => self.wake = Some(w),
            Err((why, e)) => {
                said(e);
                err(why, own);
                return;
            }
        }
        // The slot and the wake are made: an E_CLAIM, E_WAKE, E_PID, E_HELD, E_PANES, E_LIB or
        // E_LOG taken on goes, before the first tick's binds. The tick keeps none of them.
        err("", own);
        let me = self.me.clone();
        while !stopped() {
            // off ends it, as does a tick that says stop
            let Some((every, due)) = self.tick.run(&me) else {
                return;
            };
            self.timed_save(due);
            if !self.wait(every) {
                return;
            }
        }
    }

    /// The timed layout save (#1691 task 6), when the tick's [`INTERVAL`] read found it `due`. The
    /// board that saves records what came of it, a skip or a failure too, so the next one is a
    /// whole interval later. It runs by COCKPIT_TUI_BIN ([`board`]), which [`start_cmd`]
    /// exports, never by this process's own file: a make tui moves a new board over that file, and
    /// a poller started before it reads /proc/self/exe as `<path> (deleted)` (#2422). No board, or
    /// one that cannot be started, is said, and recorded here as a failed timed save
    /// ([`crate::layout::timer_failed`]): run-shell -b drops the stderr, and the doctor's row and
    /// `layout last` read the record. A record tmux did not answer in 2 s is said as such, as it
    /// may still land (#2695).
    fn timed_save(&self, due: bool) {
        if !due {
            return;
        }
        let run = board().and_then(|exe| {
            Command::new(&exe)
                .args(["layout", "save", "--auto", "timer"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|e| format!("{exe}: {e}"))
        });
        if let Err(why) = run {
            said(format_args!("cannot run the timed layout save: {why}"));
            // #2695: a record tmux did not answer may still land, so it says that, as a save's does
            if let Err(e) = crate::layout::timer_failed(&why) {
                said(e.refused_as(|why| format!("the record of the timed save that did not run was not kept: {why}")));
            }
        }
    }

    /// Until a poke or the tick. After a poke, BURST for the rest of a burst, then what came in
    /// meanwhile is read: one tick for all of it. false, said, when the wait failed.
    fn wait(&self, every: Duration) -> bool {
        let Some((_, f)) = &self.wake else { return false };
        let woke = match pause(Some(f), every) {
            Woke::Ready => pause(None, BURST),
            w => w,
        };
        if woke == Woke::Failed {
            said(format_args!("the wait failed: {}", std::io::Error::last_os_error()));
            return false;
        }
        let mut buf = [0u8; 4096];
        while pause(Some(f), Duration::ZERO) == Woke::Ready && (&*f).read(&mut buf).is_ok_and(|n| n > 0) {}
        true
    }

    /// Lets go: takes back this poller's messages and drops its slot, each only while the slot
    /// still holds this pid (a later poller's stays), then the wake FIFO while the name is still
    /// this one's: a poller that took the slot over makes its own under the same name. A dir
    /// refused for sharing this key (the claim, [`start`]) may take the slot now, so that
    /// message goes, but a poller refused at its claim keeps the one it wrote (#1978). The last
    /// tick's read error (READ_ERRS) goes while the option still holds that text, the slot its own
    /// or not (#2009): a poller a start replaced finds the slot another's at a tick that may have
    /// written one, and the new poller never wrote it (#2844). Another poller that fails the same
    /// way puts it back at its next failing tick (#1997). Its E_PANES stays for the next
    /// poller to take back, as a start's fault does (#2356). Both first, as the drop empties the
    /// slot. A drop tmux refused leaves our pid in the slot, which [`alive`] reads as no poller
    /// once we are gone. HUP, INT and TERM are ignored from here, so a signal cannot cut it short
    /// (#1411). Harmless before a claim.
    fn release(&mut self) {
        for s in SIGNALS {
            // SAFETY: SIG_IGN, no handler.
            unsafe { libc::signal(s, libc::SIG_IGN) };
        }
        let mine = equals(&self.slot, &self.me);
        if let Some((_, _, clash)) = &self.dir {
            take_back(clash, Some(&mine));
        }
        // A poller that failed before any tick keeps the message it took on.
        if self.tick.ticked && READ_ERRS.contains(&self.tick.lasterr.as_str()) {
            take_back(&self.tick.lasterr, None);
        }
        let drop = match &self.dir {
            Some((opt, _, _)) => format!("set-option -gu {} ; set-option -gu {opt}", self.slot),
            None => format!("set-option -gu {}", self.slot),
        };
        tmux_set(&["if-shell", "-F", &mine, &drop]);
        if let Some((path, f)) = self.wake.take()
            && let (Ok(a), Ok(b)) = (fs::metadata(&path), f.metadata())
            && (a.dev(), a.ino()) == (b.dev(), b.ino())
        {
            let _ = fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{File, STOP, Woke, alive, equals, jobs, key_of, pause, read_interval, replaced, slot_of, start_cmd, unmarked};
    use std::io::{BufRead, BufReader, Write};
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::process::Stdio;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    /// [`jobs`]'s answer as lines: `W <worst> <name>`, then `M <pane> <id> <state> .<sessionId>
    /// <name>` a bind, the "." keeping an empty sessionId a field.
    fn run(json: &str, panes: &str) -> Option<Vec<String>> {
        let j = jobs(json.as_bytes(), panes)?;
        let mut l = vec![format!("W\t{}\t{}", j.worst, j.wname)];
        l.extend(
            j.binds
                .iter()
                .map(|b| format!("M\t{}\t{}\t{}\t.{}\t{}", b.pane, b.id, b.state, b.sid, b.name)),
        );
        Some(l)
    }

    fn job(id: &str, state: &str, name: &str, sid: &str) -> String {
        format!(r#"{{"kind":"background","id":"{id}","state":"{state}","name":"{name}","sessionId":"{sid}"}}"#)
    }

    #[test]
    fn the_worst_state_goes_blocked_failed_working_done_then_idle() {
        let rows = [
            (["blocked", "failed", "working", "done"], "blocked"),
            (["done", "failed", "working", "x"], "failed"),
            (["done", "working", "x", "x"], "working"),
            (["x", "done", "x", "x"], "done"),
            (["x", "x", "x", "x"], "idle"),
        ];
        for (states, want) in rows {
            let all: Vec<String> = states.iter().enumerate().map(|(i, s)| job(&format!("j{i}"), s, "n", "s")).collect();
            let got = run(&format!("[{}]", all.join(",")), "").unwrap();
            assert_eq!(got[0].split('\t').nth(1), Some(want), "{states:?}");
        }
        assert_eq!(run("[]", "").unwrap(), vec!["W\tidle\t".to_string()]);
    }

    #[test]
    fn a_blocked_job_is_named_by_its_name_else_its_id_else_session() {
        let w = |r: &str| run(&format!("[{r}]"), "").unwrap()[0].clone();
        assert_eq!(w(&job("j1", "blocked", "fix\\tit", "s")), "W\tblocked\tfix it");
        assert_eq!(w(r#"{"kind":"background","id":"j1","state":"blocked"}"#), "W\tblocked\tj1");
        assert_eq!(w(r#"{"kind":"background","state":"blocked","name":null}"#), "W\tblocked\tsession");
    }

    #[test]
    fn only_background_jobs_count() {
        let fg = r#"{"kind":"interactive","id":"j1","state":"blocked","name":"n","sessionId":"s"}"#;
        assert_eq!(run(&format!("[{fg}]"), "%1\ts").unwrap(), vec!["W\tidle\t".to_string()]);
    }

    #[test]
    fn a_pane_binds_the_one_job_its_marker_names() {
        let all = format!("[{},{}]", job("j1", "working", "a  b", "s1"), job("j2", "done", "c", "s2"));
        let got = run(&all, "%1\ts2\n%2\ts1\n%3\ts9\n%4\n").unwrap();
        assert_eq!(got[1..], ["M\t%1\tj2\tdone\t.s2\tc", "M\t%2\tj1\tworking\t.s1\ta b"]);
    }

    #[test]
    fn two_jobs_on_one_session_id_bind_none() {
        let all = format!("[{},{}]", job("j1", "working", "a", "s"), job("j2", "done", "b", "s"));
        assert_eq!(run(&all, "%1\ts").unwrap().len(), 1);
    }

    #[test]
    fn a_job_with_no_id_or_no_name_binds_nothing() {
        let rows = [
            r#"{"kind":"background","id":"","state":"done","name":"n","sessionId":"s"}"#,
            r#"{"kind":"background","id":7,"state":"done","name":"n","sessionId":"s"}"#,
            r#"{"kind":"background","id":"j","state":"done","name":" \t ","sessionId":"s"}"#,
            r#"{"kind":"background","id":"j","state":"done","sessionId":"s"}"#,
        ];
        for r in rows {
            assert_eq!(run(&format!("[{r}]"), "%1\ts").unwrap().len(), 1, "{r}");
        }
    }

    #[test]
    fn a_name_is_cut_to_120_chars_and_control_chars_are_spaces() {
        let long = "é".repeat(130);
        let all = format!("[{}]", job("j\\b", "wor\\nking", &long, "s"));
        let got = run(&all, "%1\ts").unwrap();
        assert_eq!(got[1], format!("M\t%1\tj \twor king\t.s\t{}", "é".repeat(120)));
    }

    #[test]
    fn a_missing_state_is_none_and_a_missing_session_id_matches_no_marker() {
        let r = r#"{"kind":"background","id":"j","name":"n","sessionId":"s"}"#;
        assert_eq!(run(&format!("[{r}]"), "%1\ts").unwrap()[1], "M\t%1\tj\tnone\t.s\tn");
        let r = r#"{"kind":"background","id":"j","state":"done","name":"n"}"#;
        assert_eq!(run(&format!("[{r}]"), "%1\ts").unwrap().len(), 1);
    }

    #[test]
    fn an_answer_that_is_no_array_of_objects_is_none() {
        for bad in ["", "{}", "\"x\"", "[1]", "[\"x\"]", "[[]]", "not json"] {
            assert_eq!(run(bad, ""), None, "{bad}");
        }
        assert!(run("[null]", "").is_some());
    }

    /// The key is cksum(1)'s, as the shell's start took it, so the slots keep their names: POSIX
    /// cksum's own check values, the empty text and 123456789.
    #[test]
    fn a_dir_pollers_key_is_the_posix_cksum_of_its_dir() {
        assert_eq!(key_of(""), "4294967295");
        assert_eq!(key_of("123456789"), "930766865");
        assert_eq!(slot_of(""), "@cockpit_poll_pid");
        assert_eq!(slot_of("7"), "@cockpit_poll_pid_7");
    }

    /// The path and the dir are one sh word each, a quote reopened, and each # is doubled for
    /// run-shell's format pass. An = in the path stays, as no env reads it. COCKPIT_TUI_BIN is
    /// exported as the path, with a dir or none (#2422). COCKPIT_LOG is exported as lib/xdg.sh's
    /// tui_log names it, and a lib or a state folder that is not there writes its text and exits
    /// 0 (#2544).
    #[test]
    fn the_start_quotes_the_path_and_the_dir_for_sh_and_doubles_each_hash() {
        let log = "lib=\"$TMUX_COCKPIT_DIR/scripts/lib/xdg.sh\"; [ -r \"$lib\" ] && . \"$lib\" || \
                   { tmux set-option -g @cockpit_poll_err 'the poller cannot read scripts/lib/xdg.sh in TMUX_COCKPIT_DIR'; exit 0; }; \
                   tui_log || { tmux set-option -g @cockpit_poll_err 'no state folder for the poller to log in'; exit 0; }; \
                   export COCKPIT_LOG=\"$REPLY\"";
        assert_eq!(
            start_cmd("/a'b/#c=d/cockpit-tui", None),
            format!(
                "unset CLAUDE_CONFIG_DIR; export COCKPIT_TUI_BIN='/a'\\''b/##c=d/cockpit-tui'; {log}; \
                 exec '/a'\\''b/##c=d/cockpit-tui' poll"
            )
        );
        assert_eq!(
            start_cmd("/b", Some(("/c #1;", "7"))),
            format!("export COCKPIT_TUI_BIN='/b' CLAUDE_CONFIG_DIR='/c ##1;' COCKPIT_POLL_KEY='7'; {log}; exec '/b' poll")
        );
    }

    #[test]
    fn the_take_backs_guard_reads_every_panes_mark() {
        assert_eq!(unmarked("bad"), "#{==:#{S:#{W:#{P:#{?#{==:#{@cockpit_cfg_unseen},bad},x,}}}},}");
    }

    #[test]
    fn the_claims_guard_is_tmuxs_equality_format() {
        assert_eq!(equals("@o", "42"), "#{==:#{@o},42}");
        assert_eq!(equals("@o", ""), "#{==:#{@o},}");
    }

    #[test]
    fn a_live_poller_is_a_pid_whose_comm_is_cockpit_poll() {
        assert!(!alive(""));
        assert!(!alive("1x"));
        assert!(!alive("../self"));
        // This test's own process runs, under the test binary's name.
        assert!(!alive(&std::process::id().to_string()));
        // The kernel names a process after the file it ran: a sh run through a link named
        // cockpit-poll is a live poller by its comm, as the poller is by its PR_SET_NAME. spawn()
        // can return before the exec has set the comm (#2390), so the test waits for the link's sh
        // to say "up": code of the new image runs only after the exec named it. A gate sh holds
        // the exec until the test writes a line, so the read before that line is always a read
        // before the exec.
        let d = std::env::temp_dir().join(format!("cockpit-alive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::os::unix::fs::symlink("/bin/sh", d.join("cockpit-poll")).unwrap();
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "read _ && exec \"$0\" -c 'echo up; read _'"])
            .arg(d.join("cockpit-poll"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id().to_string();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = out.read_line(&mut line);
            let _ = tx.send(line);
        });
        let before = alive(&pid);
        child.stdin.as_mut().unwrap().write_all(b"\n").expect("the gate took no go");
        let up = rx.recv_timeout(Duration::from_secs(10));
        let live = alive(&pid);
        child.kill().unwrap();
        child.wait().unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        assert!(!before, "a child that has not exec'd the link is no poller");
        assert_eq!(
            up.as_deref(),
            Ok("up\n"),
            "cockpit-poll {pid} said nothing in 10 s: its exec never ran"
        );
        assert!(live);
        assert!(!alive(&pid));
    }

    #[test]
    fn a_board_is_replaced_when_the_pollers_file_has_no_name_and_the_board_is_this_processs() {
        // A file this test holds open stands for the poller's /proc/<pid>/exe: /proc/self/fd/<n>
        // stats the file it names, as exe does, which has no name left once a rename replaced it.
        let d = std::env::temp_dir().join(format!("cockpit-replaced-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (board, other, gone) = (d.join("cockpit-tui"), d.join("other"), d.join("gone"));
        std::fs::write(&board, "old").unwrap();
        std::fs::write(&other, "other").unwrap();
        let old = File::open(&board).unwrap();
        let exe = std::path::PathBuf::from(format!("/proc/self/fd/{}", old.as_raw_fd()));
        let held = replaced(&exe, &board, &board);
        std::fs::write(d.join("new"), "new").unwrap();
        std::fs::rename(d.join("new"), &board).unwrap();
        let (now, not_me, named, no_board, no_exe, no_me) = (
            replaced(&exe, &board, &board),
            replaced(&exe, &board, &other),
            replaced(&other, &board, &board),
            replaced(&exe, &gone, &gone),
            replaced(&gone, &board, &board),
            replaced(&exe, &board, &gone),
        );
        drop(old);
        std::fs::remove_dir_all(&d).unwrap();
        assert!(!held, "the file still at the board path is no replaced board");
        assert!(now, "a new board renamed over the poller's file replaces it");
        assert!(!not_me, "a board path that holds another file than this process's replaces nothing");
        assert!(!named, "a poller's file with a name left, as another checkout's, is not replaced");
        assert!(!no_board, "a board path that names no file replaces nothing");
        assert!(!no_exe, "an exe that cannot be read replaces nothing");
        assert!(!no_me, "a caller whose own exe cannot be read replaces nothing");
    }

    #[test]
    fn a_wait_ends_at_its_time_when_the_fifo_reads_or_once_a_stop_came() {
        let (r, mut w) = std::io::pipe().unwrap();
        let r = File::from(OwnedFd::from(r));
        let t = Instant::now();
        assert_eq!(pause(Some(&r), Duration::from_millis(60)), Woke::Timeout);
        assert!(t.elapsed() >= Duration::from_millis(60));
        assert_eq!(pause(None, Duration::from_millis(1)), Woke::Timeout);
        w.write_all(b"x").unwrap();
        let t = Instant::now();
        assert_eq!(pause(Some(&r), Duration::from_secs(5)), Woke::Ready);
        assert!(t.elapsed() < Duration::from_secs(4));
        // A signal that came before the wait: no wait at all.
        STOP.store(libc::SIGTERM, Ordering::SeqCst);
        let stopped = pause(None, Duration::from_secs(5));
        STOP.store(0, Ordering::SeqCst);
        assert_eq!(stopped, Woke::Signal);
    }

    /// #2718: a save refused on a cut pane listing records `cut:`, and the timer tries again a
    /// minute after it, not a whole interval later. A `failed:` record still waits the interval,
    /// and with the timer off nothing is due.
    #[test]
    fn a_save_refused_on_a_cut_listing_is_tried_again_a_minute_later() {
        let r = |ival: &str, rec: &str| read_interval(&format!("1060\x1f5\x1f{ival}\x1f{rec}\x1f\n"), true).1;
        assert_eq!(
            (
                r("", "1000\ttimer\tcut: x"),
                r("", "1001\ttimer\tcut: x"),
                r("", "1000\tevent\tcut: x"),
                r("", "1000\ttimer\tfailed: x"),
                r("off", "1000\ttimer\tcut: x")
            ),
            (true, false, true, false, false)
        );
    }

    #[test]
    fn the_interval_read_gives_the_wait_and_whether_the_timed_save_is_due() {
        let r = |poll: &str, ival: &str, rec: &str| read_interval(&format!("1000\x1f{poll}\x1f{ival}\x1f{rec}\x1f\n"), true);
        assert_eq!(r("off", "", ""), (None, true));
        assert_eq!(r("", "", "x"), (Some(10), false));
        assert_eq!(r("18446744073709551616", "", "x"), (Some(10), false));
        assert_eq!(r("18446744073709551615", "", "x"), (Some(u64::MAX), false));
        assert_eq!(r("+5", "", "x"), (Some(10), false));
        assert_eq!(r("0", "1", "940\tevent\tsaved a"), (Some(10), true));
        assert_eq!(r("5", "1", "941\tevent\tsaved a"), (Some(5), false));
        assert_eq!(r("5", "off", ""), (Some(5), false));
        assert_eq!(r("5", "x", ""), (Some(5), false));
        assert_eq!(r("5", "", "0000000000000000000005\tevent\tx"), (Some(5), true));
        assert_eq!(r("5", "", "9999999999999999999\tevent\tx"), (Some(5), false));
        assert_eq!(r("5", "", "1\tevent"), (Some(5), false));
        assert_eq!(read_interval("", true), (Some(10), false));
        assert_eq!(read_interval("1000\x1f\x1f\x1f\x1f\n", false), (Some(10), false));
    }
}
