//! The agent-view poller's read of the background jobs (#174, #448, #2255).
//!
//! `cockpit-tui poll-jobs` is scripts/agent-poll's one read of `claude agents --json --all`: it
//! runs claude through the board's runner ([`crate::data::agents::claude_agents`]) under its own
//! deadline, and prints what each pane whose screen shows a job marker binds. The bind rule: the
//! marker names one background job by its sessionId, and nothing else binds.

use crate::data::agents::{all_digits, claude_agents};
use crate::data::{global_option, tmux, tmux_said, tmux_set};
use crate::out;
use serde_json::Value;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

/// How long claude has to answer. It takes about 0.3 s, and one that hangs must not hold the
/// poller's tick (#746).
const DEADLINE: Duration = Duration::from_secs(5);

/// Exit codes agent-poll reads, each its own `@cockpit_poll_err` text there (E_CLAUDE, E_FAIL and
/// E_JSON). Any other code, as an older binary's 2 for an unknown verb, is its E_TUI.
const NO_CLAUDE: i32 = 3;
const FAILED: i32 = 4;
const BAD_JSON: i32 = 5;

/// The chars of a job's name a bind keeps.
const NAME_MAX: usize = 120;

/// `cockpit-tui poll-jobs`: stdin holds one `<pane> TAB <marker's session id>` line per pane
/// whose screen shows a marker, and stdout gets [`jobs`]'s lines. 0 with the lines, NO_CLAUDE
/// when no claude is on PATH, FAILED when claude could not run, exited non-zero or ran past
/// DEADLINE, BAD_JSON when its answer is no JSON array of objects. 2 for an argument.
pub fn jobs_main(args: &[String]) -> i32 {
    if !args.is_empty() {
        out::err_line("cockpit-tui poll-jobs: takes no argument");
        return 2;
    }
    let mut panes = String::new();
    if let Err(e) = std::io::stdin().read_to_string(&mut panes) {
        out::err_line(format_args!("cockpit-tui poll-jobs: cannot read the panes on stdin: {e}"));
        return 2;
    }
    let answer = match claude_agents(true, DEADLINE) {
        Ok(a) => a,
        Err(e) if e.kind() == ErrorKind::NotFound => return NO_CLAUDE,
        Err(_) => return FAILED,
    };
    let Some(json) = answer.out.filter(|_| answer.ok) else {
        return FAILED;
    };
    match jobs(&json, &panes) {
        Some(lines) => {
            for l in lines {
                out::line(l);
            }
            0
        }
        None => BAD_JSON,
    }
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

/// What `claude agents --json --all`'s answer `json` says to `panes`, tab-separated lines:
/// first `W <worst> <blocked job's name>`, the worst state of every background job (blocked,
/// failed, working, done, else idle) and, when blocked, the first blocked job's name, else its id,
/// else "session". Then `M <pane> <job id> <state> .<sessionId> <name>` for each pane whose
/// marker's session id is exactly one job's. A job with no id or no name binds nothing, and the
/// "." keeps an empty sessionId a field. `None` when `json` is not an array, or holds an entry
/// that is neither an object nor null.
pub fn jobs(json: &[u8], panes: &str) -> Option<Vec<String>> {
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
    let mut lines = vec![format!("W\t{worst}\t{wname}")];
    for l in panes.split('\n').filter(|l| !l.is_empty()) {
        let mut f = l.split('\t');
        let (Some(pane), Some(sid)) = (f.next(), f.next()) else {
            continue;
        };
        if let [j] = jobs.iter().filter(|j| j.sid == sid).collect::<Vec<_>>()[..] {
            let name: String = j.name.chars().take(NAME_MAX).collect();
            lines.push(format!("M\t{pane}\t{}\t{}\t.{}\t{name}", j.id, j.state, j.sid));
        }
    }
    Some(lines)
}

// The poller (#174, #448, #2255): one per tmux server and Claude config dir (#194), its pid in
// the global @cockpit_poll_pid, or @cockpit_poll_pid_<key> for a dir's (COCKPIT_POLL_KEY, the
// dir's cksum). lib/hook.sh's start_poller starts it from the load and window-event sweeps and
// from a relayed agent notification. It stays for the life of the server: nothing a background
// job does may touch tmux (#174), so no hook could start it when a job appears. It ticks every
// @cockpit_bg_poll seconds ("off" ends it), and 250 ms after a poke on its wake FIFO, which
// tmux's hooks send (push::poke). Each tick is one run of scripts/agent-poll, which reads and
// writes the panes and keeps what the next tick needs in the poller's state. The slot, the
// messages of its start and end and the timed layout save are the poller's own. #2255 PR 3b-2
// moves the tick here.

/// The name the poller runs under, the `/proc/<pid>/comm` that prctl(2)'s PR_SET_NAME sets: every
/// board is a cockpit-tui too, so a pid in the slot is a live poller only under this name.
/// lib/hook.sh's poll_alive is the same check for the sweeps. AGENTS.md:115-119 asks a reader of
/// the slot to call poll_alive rather than write a copy, and names [`alive`] as its twin: the
/// claim runs here, in the binary, which cannot call a shell function. Keep the two in step.
const NAME: &std::ffi::CStr = c"cockpit-poll";

/// The script a tick runs, in the scripts folder the poller is given.
const SCAN: &str = "agent-poll";

/// The slot, and a dir poller's `<SLOT>_<key>` beside `<DIR_OPT>_<key>`, the dir it is for. The
/// sweeps read them through lib/hook.sh's twins, poll_slot and its dir option, which a run.sh row
/// pins to these, as it pins the texts below.
const SLOT: &str = "@cockpit_poll_pid";
const DIR_OPT: &str = "@cockpit_poll_dir";

/// Why the poller did not start, or what it left, in @cockpit_poll_err (docs/states-and-hooks.md).
/// lib/hook.sh's E_CLAIM, which start_poller writes, and E_SAY are the shell's one copy.
const E_WAKE: &str = "no wake FIFO for the poller in the state folder";
const E_CLAIM: &str = "cockpit-tui could not claim the slot for the poller";
const E_STEP: &str = "a step of the poller gave no state";
/// The read errors a tick takes on and takes back: agent-poll's E_CLAUDE, E_FAIL, E_JSON, E_TUI
/// and E_CAP. A first tick that gives no state leaves the release only these to take back of what
/// the poller took on. A second copy, which a run.sh row pins to agent-poll's, until #2255 PR 3b-2
/// moves the tick here.
const E_CLAUDE: &str = "no claude on PATH";
const E_FAIL: &str = "claude agents failed";
const E_JSON: &str = "claude agents gave unreadable json";
const E_TUI: &str = "cockpit-tui could not read the jobs";
const E_CAP: &str = "tmux could not read the claude panes' screens";
const READ_ERRS: [&str; 5] = [E_CLAUDE, E_FAIL, E_JSON, E_TUI, E_CAP];
/// The words before each one in its message.
const E_SAY: &str = "tmux-cockpit: the agent view cannot poll:";
/// A dir refused a poller, as its key's slot holds another dir (#194): `<KEY_CLASH> <key>`.
const KEY_CLASH: &str = "config dirs share a poller key:";
/// lib/hook.sh's POLL_ERR_EMPTY: 1 while @cockpit_poll_err holds nothing, so a write under it
/// replaces no other writer's message.
const EMPTY: &str = "#{?#{@cockpit_poll_err},0,1}";

/// The interval read, one as the poller starts and one a tick: tmux's clock in seconds, @cockpit_bg_poll,
/// @cockpit_layout_interval and @cockpit_layout_last, each ended by a US. The record is last: its
/// outcome may hold anything, newlines too (#1875).
const INTERVAL: &str = "%s\x1f#{@cockpit_bg_poll}\x1f#{@cockpit_layout_interval}\x1f#{@cockpit_layout_last}\x1f";

/// After a poke, how long the poller waits for the rest of a burst before its one tick.
const BURST: Duration = Duration::from_millis(250);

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

/// `cockpit-tui poll <scripts dir> [--once]`: the poller. --once runs one tick and its timed
/// save, with no claim, no wake and no release, for the tests. 0 when it ends by itself, a fault
/// too, 2 for an argument. One ended by a signal dies by it, after release.
///
/// A fault exits 0 on purpose. lib/hook.sh's start_poller (hook.sh:287) starts the poller with
/// `tmux run-shell -b`, and tmux shows a -b job that exits non-zero as `'<cmd>' returned N` on a
/// pane, which it puts in view mode (tmux 3.8 cmd-run-shell.c:278-288, #493). Each fault says why
/// on stderr and, from a step, in @cockpit_poll_err and a message instead.
pub fn poll_main(args: &[String]) -> i32 {
    let (scripts, once) = match args {
        [d] => (d, false),
        [d, o] if o == "--once" => (d, true),
        _ => {
            out::err_line("usage: cockpit-tui poll <scripts dir> [--once]");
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
    // @cockpit_bg_poll off starts no poller: no slot and no tick. The read after each tick decides
    // the wait and the timed save.
    if read_interval(&interval_read(), false).0.is_none() {
        return 0;
    }
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut p = Poller {
        scan: Path::new(scripts).join(SCAN),
        me: std::process::id().to_string(),
        slot: format!("{SLOT}{}", if key.is_empty() { "" } else { "_" }) + &key,
        dir: (!key.is_empty()).then(|| (format!("{DIR_OPT}_{key}"), dir, format!("{KEY_CLASH} {key}"))),
        key,
        state: String::new(),
        wake: None,
        norec: false,
    };
    // A message the option holds may be one a poller before this one said: this one takes it on, so
    // it does not say it again, and takes it back once it no longer holds. Its own (E_WAKE, E_CLAIM,
    // E_STEP) go once its slot and wake are made (run). The rest goes to the tick, which keeps a
    // read error of its own and takes it back at a good read; another writer's message, with its
    // own take-back, it leaves (#1978). A read that fails says why on stderr and reads as unset, as
    // the interval read does: the poller starts and takes nothing on.
    let held = global_option("@cockpit_poll_err").unwrap_or_else(|e| {
        said(e);
        String::new()
    });
    p.state = format!("takeon\t{held}\n");
    if once {
        if p.step(&["tick", "once"]) == Some(0) {
            let (_, due) = p.interval();
            p.timed_save(due);
        }
        p.norec_say();
        return 0;
    }
    // Before the claim: a signal just after it publishes the pid must still end in release.
    for s in SIGNALS {
        // SAFETY: on_signal only stores an atomic. No SA_RESTART: ppoll(2) is never restarted
        // after a handler anyway (signal(7)).
        unsafe {
            let mut a: libc::sigaction = std::mem::zeroed();
            a.sa_sigaction = on_signal as *const () as libc::sighandler_t;
            libc::sigemptyset(&mut a.sa_mask);
            libc::sigaction(s, &a, std::ptr::null_mut());
        }
    }
    p.run(&held);
    p.release();
    p.norec_say();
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
/// 10 when unset, 0, no number or one past u64, as for a read that failed), and whether the timed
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
/// reads the rest as in the future too (#1875).
fn due(now: &str, ival: &str, rec: &str) -> bool {
    let (Ok(Some(secs)), true) = (crate::layout::every(ival), all_digits(now)) else {
        return false;
    };
    if rec.is_empty() {
        return true;
    }
    let mut f = rec.split('\t');
    let (Some(t), Some(_), Some(_)) = (f.next(), f.next(), f.next()) else {
        return false;
    };
    if !all_digits(t) {
        return false;
    }
    match (now.parse::<i128>(), t.parse::<i128>()) {
        (Ok(now), Ok(t)) => now - t >= i128::from(secs),
        _ => false,
    }
}

/// The [`INTERVAL`] read, or why it failed on stderr and "", which reads as unset options.
fn interval_read() -> String {
    tmux_said(&["display-message", "-p", INTERVAL]).unwrap_or_else(|e| {
        said(format_args!("cannot read the interval: {e}"));
        String::new()
    })
}

/// One run of the scan script with `state` on stdin: its exit code and its stdout, the state for
/// the next run. Err when it did not run, or a signal ended it.
fn run_scan(scan: &Path, args: &[&str], state: &str) -> Result<(i32, String), String> {
    let mut child = Command::new(scan)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", scan.display()))?;
    // The script reads all of its stdin before it writes, so the whole state goes first.
    if let Some(mut i) = child.stdin.take() {
        let _ = i.write_all(state.as_bytes());
    }
    let o = child.wait_with_output().map_err(|e| format!("{}: {e}", scan.display()))?;
    match o.status.code() {
        Some(rc) => Ok((rc, String::from_utf8_lossy(&o.stdout).into_owned())),
        None => Err(format!("{} {} ended by a signal", scan.display(), args.join(" "))),
    }
}

/// The fields of the record `name` in the scan's state, a line of `name TAB fields`.
fn field<'a>(state: &'a str, name: &str) -> Option<&'a str> {
    state.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('\t'))
}

/// tmux's equality format: 1 while the option `option` holds `value`. The scripts write it
/// inline (lib/hook.sh's dir slot guard among them); the claim builds it here only because its
/// compare-and-set needs the value this process has just read.
fn equals(option: &str, value: &str) -> String {
    format!("#{{==:#{{{option}}},{value}}}")
}

/// The set-option that writes `why`, one of ours with no ' in it, to @cockpit_poll_err.
fn err_write(why: &str) -> String {
    format!("set-option -g @cockpit_poll_err '{why}'")
}

/// Says `why` once in a message, after E_SAY.
fn err_say(why: &str) {
    tmux_set(&["display-message", "-l", &crate::pick::shown_text(&format!("{E_SAY} {why}"))]);
}

/// Why the poller does not start (E_CLAIM, E_WAKE), in @cockpit_poll_err and once in a message: a
/// poller with no slot or no wake would leave the dir with no poller, or read only on its tick.
/// The message outlives it: the next poller takes it on, and takes it back once its own slot and
/// wake are made. `held`, the poller's own message the option held at its start, goes back only
/// into an empty option, unsaid: the poller before this one said it, and another's take-back of
/// the same text would otherwise leave it said nowhere (#1997).
fn fail(why: &str, held: &str) {
    if why == held {
        tmux_set(&["if-shell", "-F", EMPTY, &err_write(why)]);
    } else {
        tmux_set(&["set-option", "-g", "@cockpit_poll_err", why]);
        err_say(why);
    }
}

/// @cockpit_poll_err's take-back, lib/hook.sh's poll_err_back: unset only while it holds `msg`,
/// and while the format `guard` reads 1 too. The server compares, so a message written since the
/// poller looked stays (#1978). `msg` is one of ours, with no , # or }, which a format would
/// read.
fn take_back(msg: &str, guard: Option<&str>) {
    let is = equals("@cockpit_poll_err", msg);
    let test = guard.map_or_else(|| is.clone(), |g| format!("#{{?{g},{is},0}}"));
    tmux_set(&["if-shell", "-F", &test, "set-option -gu @cockpit_poll_err"]);
}

/// Whether `pid` is a live poller: its /proc comm is [`NAME`]. A pid published in a tmux option
/// outlives its process and the kernel hands the number on (AGENTS.md).
fn alive(pid: &str) -> bool {
    let comm = format!("/proc/{pid}/comm");
    all_digits(pid) && fs::read(comm).is_ok_and(|c| c.trim_ascii_end() == NAME.to_bytes())
}

/// The claim: whether `slot` is `pid`'s, or why a tmux read failed. A compare-and-set inside
/// the tmux server, which runs one command at a time: taken only if it still holds what was read,
/// nothing or a dead poller's pid, so two pollers racing for it cannot both win. Each tick
/// rechecks it (the scan's tick), so a wrong answer from [`alive`] costs one tick. A dir
/// poller's slot is its dir's alone: while `dir option` names another dir, the claim writes
/// `clash message` to @cockpit_poll_err and is refused (#194).
fn claim(pid: &str, slot: &str, dir: Option<(&str, &str, &str)>) -> Result<bool, String> {
    if let Some((opt, mine, clash)) = dir
        && global_option(opt)? != mine
    {
        tmux_set(&["set-option", "-g", "@cockpit_poll_err", clash]);
        return Ok(false);
    }
    let mut cur = global_option(slot)?;
    if !cur.is_empty() && cur != pid && alive(&cur) {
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

/// The poller's wake FIFO ([`crate::push::wake_make`]) for this server and `key`, open read and
/// write, so neither the open nor a poke waits for the other end. Made after the claim: a FIFO of
/// this name is then a dead poller's. Err with why when a step fails.
fn wake_open(key: &str) -> Result<(PathBuf, File), String> {
    let state = std::env::var("XDG_STATE_HOME").ok();
    let home = std::env::var("HOME").ok();
    let root = crate::msg::state_root(state.as_deref(), home.as_deref())?;
    let server = tmux(&["display-message", "-p", "#{pid}"]).unwrap_or_default();
    let server = server.trim_end_matches('\n');
    if !all_digits(server) {
        return Err("no tmux server pid".to_string());
    }
    let f = crate::push::wake_make(&root.join("wake"), server, key)?;
    match OpenOptions::new().read(true).write(true).open(&f) {
        Ok(file) => Ok((f, file)),
        Err(e) => {
            let _ = fs::remove_file(&f);
            Err(format!("cannot open {}: {e}", f.display()))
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
    scan: PathBuf,
    me: String,
    key: String,
    /// This poller's slot, and a dir poller's dir option, its dir and its clash message.
    slot: String,
    dir: Option<(String, String, String)>,
    /// The scan's state, from its last run that ended by itself.
    state: String,
    /// The wake FIFO and its fd, once made.
    wake: Option<(PathBuf, File)>,
    /// A step gave no state: it printed no record, or a signal ended it alone.
    norec: bool,
}

impl Poller {
    /// Claim, wake, then a tick and a wait until a tick says stop, @cockpit_bg_poll says off or a
    /// signal came. A claim or a wake that failed says so on stderr and in @cockpit_poll_err
    /// ([`fail`]). `held` is what @cockpit_poll_err held at the start.
    fn run(&mut self, held: &str) {
        if stopped() {
            return;
        }
        let own = if [E_WAKE, E_CLAIM, E_STEP].contains(&held) { held } else { "" };
        let dir = self.dir.as_ref().map(|(o, d, c)| (o.as_str(), d.as_str(), c.as_str()));
        match claim(&self.me, &self.slot, dir) {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                said(format_args!("cannot claim {}: {e}", self.slot));
                fail(E_CLAIM, own);
                return;
            }
        }
        if stopped() {
            return;
        }
        match wake_open(&self.key) {
            Ok(w) => self.wake = Some(w),
            Err(e) => {
                said(format_args!("no wake FIFO: {e}"));
                fail(E_WAKE, own);
                return;
            }
        }
        // The slot and the wake are made, and the steps run: an E_CLAIM, E_WAKE or E_STEP taken on
        // goes, before the first tick's binds. The tick keeps none of them.
        if !own.is_empty() {
            take_back(own, None);
        }
        let me = self.me.clone();
        while !stopped() {
            if self.step(&["tick", &me]) != Some(0) {
                return;
            }
            let (every, due) = self.interval();
            // off ends it
            let Some(every) = every else {
                return;
            };
            self.timed_save(due);
            if !self.wait(Duration::from_secs(every)) {
                return;
            }
        }
    }

    /// One scan run on this poller's state, which a run that ends by itself with 0 or 1 and a state
    /// record replaces. Its exit code, or None with why said when it did not run or exited
    /// otherwise. A run that printed no record, as one that could not load the libraries, or that
    /// a signal ended alone, gave no state: norec, which [`Self::norec_say`] says once released.
    fn step(&mut self, args: &[&str]) -> Option<i32> {
        match run_scan(&self.scan, args, &self.state) {
            Ok((rc, out)) if !out.starts_with("lasterr\t") => {
                said(format_args!("{} {} exited {rc} with no state", self.scan.display(), args.join(" ")));
                self.norec = true;
                None
            }
            Ok((rc @ (0 | 1), out)) => {
                self.state = out;
                Some(rc)
            }
            Ok((rc, _)) => {
                said(format_args!("{} {} exited {rc}", self.scan.display(), args.join(" ")));
                None
            }
            Err(e) => {
                // A tick a signal ended is no failure: the poller stops by that signal.
                if !stopped() {
                    said(e);
                    self.norec = true;
                }
                None
            }
        }
    }

    /// The [`INTERVAL`] read after a tick: the seconds to the next tick, None for off, and whether
    /// the timed save is due. The timed save is the default poller's alone, as a dir poller comes
    /// and goes.
    fn interval(&self) -> (Option<u64>, bool) {
        read_interval(&interval_read(), self.key.is_empty())
    }

    /// The timed layout save (#1691 task 6), when the [`INTERVAL`] read after the tick found it
    /// `due`. This binary records what came of it, a skip or a failure too, so the next one is a
    /// whole interval later.
    fn timed_save(&self, due: bool) {
        if !due {
            return;
        }
        let run = std::env::current_exe().and_then(|exe| {
            Command::new(exe)
                .args(["layout", "save", "--auto", "timer"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
        });
        if let Err(e) = run {
            said(format_args!("cannot run the timed layout save: {e}"));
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
    /// refused for sharing this key (the claim, start_poller) may take the slot now, so that
    /// message goes, but a poller refused at its claim keeps the one it wrote (#1978). The last
    /// tick's read error goes on the same terms (#2009), or after a first tick that gave no state
    /// the one taken on at the start: another poller that fails the same way puts it back at its
    /// next failing tick (#1997). Both first, as the drop empties the slot. A
    /// drop tmux refused leaves our pid in the slot, which [`alive`] reads as no poller once we are
    /// gone. HUP, INT and TERM are ignored from here, so a signal cannot cut it short (#1411).
    /// Harmless before a claim.
    fn release(&mut self) {
        for s in SIGNALS {
            // SAFETY: SIG_IGN, no handler.
            unsafe { libc::signal(s, libc::SIG_IGN) };
        }
        let mine = equals(&self.slot, &self.me);
        if let Some((_, _, clash)) = &self.dir {
            take_back(clash, Some(&mine));
        }
        // A first tick that gave no state leaves no tick's state: the read error is then what this
        // poller took on at its start (takeon), if a tick takes it on (READ_ERRS), taken back while
        // the option still holds it, so its E_STEP goes into an empty option
        // ([`Self::norec_say`]). Another writer's message stays, and E_STEP is only said. A poller
        // that failed before any tick keeps the message it took on.
        let err = match field(&self.state, "lasterr") {
            None if self.norec => field(&self.state, "takeon").filter(|t| READ_ERRS.contains(t)),
            e => e,
        };
        if let Some(e) = err.filter(|e| !e.is_empty()) {
            take_back(e, Some(&mine));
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

    /// After a step that gave no state, once released: E_STEP, only into an empty
    /// @cockpit_poll_err, and said once. The release has taken back the last whole state's read
    /// error first.
    fn norec_say(&self) {
        if self.norec {
            tmux_set(&["if-shell", "-F", EMPTY, &err_write(E_STEP)]);
            err_say(E_STEP);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{File, STOP, Woke, alive, equals, field, jobs, pause, read_interval};
    use std::io::Write;
    use std::os::fd::OwnedFd;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    fn run(json: &str, panes: &str) -> Option<Vec<String>> {
        jobs(json.as_bytes(), panes)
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
        // The kernel names a process after the file it ran: a sleep run through a link named
        // cockpit-poll is a live poller by its comm, as the poller is by its PR_SET_NAME.
        let d = std::env::temp_dir().join(format!("cockpit-alive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let sleep = ["/bin/sleep", "/usr/bin/sleep"]
            .into_iter()
            .find(|p| std::path::Path::new(p).exists())
            .unwrap();
        std::os::unix::fs::symlink(sleep, d.join("cockpit-poll")).unwrap();
        let mut child = std::process::Command::new(d.join("cockpit-poll")).arg("30").spawn().unwrap();
        let pid = child.id().to_string();
        let live = alive(&pid);
        child.kill().unwrap();
        child.wait().unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        assert!(live);
        assert!(!alive(&pid));
    }

    #[test]
    fn a_state_record_is_found_by_its_whole_name() {
        let s = "slot\t10\nlasterr\t\nslotted\tx\ntakeon\tclaude agents failed\n";
        assert_eq!(field(s, "slot"), Some("10"));
        assert_eq!(field(s, "lasterr"), Some(""));
        assert_eq!(field(s, "takeon"), Some("claude agents failed"));
        assert_eq!(field(s, "idle"), None);
        assert_eq!(field(s, "slot\t1"), None);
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
