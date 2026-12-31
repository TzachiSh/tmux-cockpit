//! Push wakeups over `tmux wait-for`; contract in docs/contributing/tui-code.md, "Push wakeups".
//!
//! Each board waits on a channel of its own, `cockpit-board-<pid>`, and lists
//! it in `@cockpit_board_wake` as the command that wakes it. A hook runs that
//! option with `run-shell -C`, inside the tmux call it already makes. No pid is
//! ever signalled: a stale entry costs one `wait-for -S` on a channel nobody
//! waits on, and the next board to start drops it.
use crate::data::agents::all_digits;
use crate::data::{log, readonly, tmux, tmux_argv, tmux_set};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

/// The option a hook runs to wake every board.
pub const OPTION: &str = "@cockpit_board_wake";

static SIGNALLED: AtomicBool = AtomicBool::new(false);
static DONE: AtomicBool = AtomicBool::new(true);
/// Set by `cleanup()` before it wakes the waiter itself, so the wake ends the
/// thread instead of re-arming it.
static STOPPING: AtomicBool = AtomicBool::new(false);
/// The `tmux wait-for` child: its pid while it runs, 0 between waits, -1 once
/// the board is going. Cleared before the child is reaped, so a pid read from
/// here names our own unreaped child and never a recycled one.
static WAITER: AtomicI32 = AtomicI32::new(0);
/// This board's channel, set once it is listed in the option.
static CHAN: OnceLock<String> = OnceLock::new();
/// The terminal as it was before ratatui took it, so the signal arm can hand it
/// back with tcsetattr -- one of the few calls that is async-signal-safe.
static COOKED: OnceLock<libc::termios> = OnceLock::new();

pub fn channel(pid: u32) -> String {
    format!("cockpit-board-{pid}")
}

/// One entry of the option. The trailing ` ; ` keeps the list a command list.
pub fn entry(chan: &str) -> String {
    format!("wait-for -S {chan} ; ")
}

/// A `set-option -gF` value that drops `chan`'s entry and keeps the rest.
/// `chan` is always `cockpit-board-` and ASCII digits (`board_pid` checks the
/// listed ones), so the ERE holds no metacharacter but the separator: a format
/// modifier ends at `;`, and `[^ ]` stands in for it.
pub fn unlist(chan: &str) -> String {
    format!("#{{s/wait-for -S {chan} [^ ] //:{OPTION}}}")
}

/// The pid of a listed channel, only for the exact form `cockpit-board-<digits>`.
/// `u32::parse` also takes a leading `+`, and a planted `cockpit-board-+123`
/// would make the ERE `-+123`, which matches the real `cockpit-board-123`.
fn board_pid(chan: &str) -> Option<u32> {
    let p = chan.strip_prefix("cockpit-board-")?;
    if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    p.parse().ok()
}

extern "C" fn on_exit_signal(_: libc::c_int) {
    stop_waiter();
    // an atomic load and a killpg: a lookup in flight must not outlive the board
    crate::data::agents::kill_lookup();
    unsafe { restore_now() };
    // the scans' scratch dirs, with async-signal-safe calls only (#2387)
    crate::data::gitsafe::drop_in_flight(crate::data::gitsafe::Caller::Signal);
    // 0, not 128+sig: a torn-down popup wrote no action, which is exactly what
    // exit 0 with an empty $COCKPIT_ACTION means to the wrapper.
    unsafe { libc::_exit(0) };
}

/// Kills the waiter and keeps the thread from starting another. A swap and a
/// kill, so the signal arm may call it; the entry the signal arm leaves listed
/// is dropped by the next board's start.
fn stop_waiter() {
    let p = WAITER.swap(-1, Ordering::SeqCst);
    if p > 0 {
        unsafe { libc::kill(p, libc::SIGKILL) };
    }
}

/// Hand the terminal back using only async-signal-safe calls (`write`,
/// `tcsetattr`); backend::restore() is not.
unsafe fn restore_now() {
    const OUT: &[u8] = b"\x1b[?1049l\x1b[?25h";
    unsafe {
        libc::write(libc::STDOUT_FILENO, OUT.as_ptr().cast(), OUT.len());
        if let Some(t) = COOKED.get() {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, t);
        }
    }
}

/// Whether `pid` is a running cockpit-tui, read from its name and never by
/// signalling it. A listed pid that is not one is a board that died unlisted.
fn is_board(pid: u32) -> bool {
    let comm = match std::fs::read_to_string(format!("/proc/{pid}/comm")) {
        Ok(c) => c,
        Err(_) => return false,
    };
    comm.trim() == "cockpit-tui"
}

/// The tmux argv that lists `chan`, after dropping the entries in `listed` of
/// boards that are gone. Each dropped channel gets one `-S`, which releases a
/// waiter that a SIGKILLed board left behind.
pub fn register_args(listed: &str, chan: &str) -> Vec<String> {
    let mut a: Vec<String> = Vec::new();
    for e in listed.split(" ; ") {
        let Some(old) = e.trim().strip_prefix("wait-for -S ") else {
            continue;
        };
        let Some(pid) = board_pid(old) else {
            continue;
        };
        if old == chan || is_board(pid) {
            continue;
        }
        a.extend(["set-option".into(), "-gF".into(), OPTION.into(), unlist(old), ";".into()]);
        a.extend(["wait-for".into(), "-S".into(), old.into(), ";".into()]);
    }
    a.extend(["set-option".into(), "-ga".into(), OPTION.into(), entry(chan)]);
    a
}

/// `tmux wait-for <chan>`, which ends with this process.
fn wait_cmd(argv: &[String], chan: &str) -> Command {
    use std::os::unix::process::CommandExt;
    let me = std::process::id();
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .args(["wait-for", chan])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: prctl, getppid and _exit are async-signal-safe. A SIGKILLed
    // board takes its waiter along; checked after the prctl, because the
    // board may be gone already by the time the child runs it.
    unsafe {
        cmd.pre_exec(move || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            if libc::getppid() as u32 != me {
                libc::_exit(0);
            }
            Ok(())
        });
    }
    cmd
}

static CLOSED: AtomicBool = AtomicBool::new(false);

/// Whether the pane [`watch_pane`] watches is gone, once.
pub fn pane_closed() -> bool {
    CLOSED.swap(false, Ordering::SeqCst)
}

/// How long a panel goes on without looking for its pane when nothing asks it to.
const LOOK: Duration = Duration::from_secs(30);

/// How long it goes on when tmux did not take its sign or gave no listing.
const RETRY: Duration = Duration::from_secs(1);

/// What makes [`watch_pane`] look before [`LOOK`] is over.
pub enum Look {
    /// a pane closed
    Wake,
    /// the panel's sign is now this ([`crate::panel::app::App::sign`])
    Sign(&'static str),
    /// the panel's view has this name and this fact now, for its pane's border (`title` in panel/view.rs)
    Title(String, String),
}

/// #3062: watches the pane `pane` of the panel in the pane `own`, for the panel's life. It tells the panel
/// when that pane is gone, which only a listing read whole says, and keeps the panel's sign on it:
/// each look reads the sign too and writes one that is not the last [`Look::Sign`], so a write that tmux
/// did not take, or that the hook wrote over with an older one, is made again. It reads the pane's name, its
/// label and its context gauge too and copies each change to the panel's pane, whose tab shows them while the panel is
/// in front (#3084). cockpit.tmux wakes the channel of
/// each open panel as any pane closes. Two wakes between two waits leave none, so it looks every [`LOOK`]
/// too, beside the wait: a waiter killed at a time limit stays in the server.
pub fn watch_pane(pane: String, own: String) -> Option<Sender<Look>> {
    let (argv, chan) = (tmux_argv(), format!("cockpit-for-{own}"));
    if readonly() || argv.is_empty() || crate::data::refuses(&argv) {
        return None;
    }
    let (ask, asked) = mpsc::channel();
    let wake = ask.clone();
    std::thread::spawn(move || {
        loop {
            if !wait_cmd(&argv, &chan).status().is_ok_and(|s| s.success()) {
                // with the server gone, this process ends before the line
                std::thread::sleep(LOOK);
                log("push: tmux wait-for failed; the panel looks for its pane every 30 s only");
            }
            if wake.send(Look::Wake).is_err() {
                return;
            }
        }
    });
    std::thread::spawn(move || {
        let (mut sign, mut copied) = ("", None);
        let mut title: Option<(String, String)> = None;
        // the panel may stay with what it holds, so its title goes on
        let mut gone = false;
        // the label and the gauge of this one pane, not of each pane in the listing
        let mine = |f: &str| format!("#{{?#{{==:#{{pane_id}},{pane}}},{f},}}");
        let fields = [
            "#{pane_id}",
            "#{@cockpit_panel}",
            &mine("#{?#{E:@cockpit_ctx_on},#{E:@cockpit_ctx_pct},}"),
            &mine("#{s/[\n\t\u{1f}]/ /:#{@cockpit_role}}"),
            &mine("#{s/[\n\t\u{1f}]/ /:#{E:@cockpit_label_under}}"),
        ]
        .join("\u{1f}");
        loop {
            title = title.filter(|(name, fact)| !write_title(&own, name, fact));
            let look = || crate::data::slot_listing("the panel's pane", &fields, '\u{1f}');
            let done = gone
                || look().is_ok_and(|rows| {
                    let row = rows
                        .iter()
                        .find_map(|r| r.strip_prefix(&pane)?.strip_prefix('\u{1f}')?.split_once('\u{1f}'));
                    gone = row.is_none();
                    if gone {
                        CLOSED.store(true, Ordering::SeqCst);
                        // wakes the loop's read, as in `wait_loop`
                        unsafe { libc::raise(libc::SIGWINCH) };
                    }
                    row.is_none_or(|(on, shown)| {
                        let signed = on == sign || write_sign(&own, &pane, sign);
                        if copied.as_deref() != Some(shown) && write_shown(&own, shown) {
                            copied = Some(shown.to_string());
                        }
                        signed && copied.as_deref() == Some(shown)
                    })
                });
            match asked.recv_timeout(if done && title.is_none() { LOOK } else { RETRY }) {
                Ok(Look::Sign(now)) => sign = now,
                Ok(Look::Title(name, fact)) => title = Some((name, fact)),
                _ => {}
            }
        }
    });
    Some(ask)
}

/// The view's name and fact on the panel's own pane `own`, for its border: true when tmux took them. tmux
/// reads a format in them, so each `#` is doubled. Never the pane's own title, which wakes the poller.
fn write_title(own: &str, name: &str, fact: &str) -> bool {
    let plain = |s: &str| crate::branch::semi_esc(crate::pick::clean(s).replace('#', "##"));
    let (fact, end) = crate::chrome::ends(fact);
    let (name, fact, end) = (plain(name), plain(fact), plain(end));
    let sets = [
        ("@cockpit_panel_title", Some(name.as_str())),
        ("@cockpit_panel_fact", Some(fact.as_str())),
        ("@cockpit_panel_end", Some(end.as_str())),
    ];
    crate::data::tmux_write_said(&crate::data::twice_q(own, &sets)).is_ok()
}

/// `rows` as what the panel in the pane `own` needs, and its pane set to that by the one rule for its size
/// (`@cockpit_panel_put`). Returns the columns and the rows the pane has then, which its terminal gets a moment later.
pub fn panel_rows(own: &str, rows: usize) -> Option<(u16, u16)> {
    let rows = rows.to_string();
    let mut args = crate::data::twice_q(own, &[("@cockpit_panel_rows", Some(rows.as_str()))]);
    args.extend([";", "run-shell", "-C", "-t", own, "#{E:@cockpit_panel_put}"]);
    args.extend([";", "display-message", "-p", "-t", own, "#{pane_width} #{pane_height}"]);
    let said = crate::data::tmux_write_said(&args)
        .inspect_err(|e| log(&format!("the panel's size was not set: {e}")))
        .ok()?;
    let (w, h) = said.trim().split_once(' ')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// `sign` on the panel's own pane and on the pane it is for, whose border and board row show it: true when
/// tmux took it. As any pane closes, cockpit.tmux writes the second one again from the first of each open
/// panel, so a panel that was killed leaves none. A write that lands after that sets nothing: tmux itself
/// asks whether the panel's own pane is there, twice as [`twice_q`](crate::data::twice_q) sets twice.
fn write_sign(own: &str, pane: &str, sign: &str) -> bool {
    let (here, set) = (
        format!("#{{==:#{{pane_id}},{own}}}"),
        format!("set-option -pq -t {pane} @cockpit_panel {sign}"),
    );
    let mut args = crate::data::twice_q(own, &[("@cockpit_panel_is", Some(sign))]);
    for _ in 0..2 {
        args.extend([";", "if-shell", "-F", "-t", own, &here, &set]);
    }
    crate::data::tmux_write_said(&args).is_ok()
}

/// #3084: `shown`, the gauge, the name and the label [`watch_pane`] read of the panel's pane, on the panel's own
/// pane `own`, then the session's gauge cells, which the tabs' room takes off: true when tmux took them.
fn write_shown(own: &str, shown: &str) -> bool {
    let (ctx, names) = shown.split_once('\u{1f}').unwrap_or((shown, ""));
    let (role, label) = names.split_once('\u{1f}').unwrap_or(("", names));
    let [role, label] = [role, label].map(|n| crate::branch::semi_esc(n.to_string()));
    let sets = [
        ("@cockpit_for_role", Some(role.as_str())),
        ("@cockpit_for_name", Some(label.as_str())),
        ("@cockpit_for_ctx", Some(ctx)),
    ];
    let cells = crate::panestate::cells(own);
    let mut args = crate::data::twice_q(own, &sets);
    args.extend([";", "if-shell", "-F", "1", &cells[" ; ".len()..]]);
    crate::data::tmux_write_said(&args).is_ok()
}

/// Blocks in `tmux wait-for` until a hook signals the channel, sets the flag,
/// and waits again. Returns once `stop_waiter()` has run.
fn wait_loop(argv: Vec<String>, chan: String) {
    loop {
        let Ok(mut child) = wait_cmd(&argv, &chan).spawn() else {
            return log("push: cannot run tmux wait-for; the 1 s tick only");
        };
        let pid = child.id() as i32;
        if WAITER.compare_exchange(0, pid, Ordering::SeqCst, Ordering::SeqCst).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        // Wait for the exit without reaping, so WAITER is cleared while the pid
        // is still ours: stop_waiter() racing this kills a zombie at worst.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        while unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) } != 0 {
            if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
                break;
            }
        }
        let stopped = WAITER.compare_exchange(pid, 0, Ordering::SeqCst, Ordering::SeqCst).is_err();
        let ok = child.wait().is_ok_and(|s| s.success());
        if stopped || STOPPING.load(Ordering::SeqCst) {
            return;
        }
        if ok {
            SIGNALLED.store(true, Ordering::Relaxed);
            // crossterm retries its poll on EINTR, so a bare flag waits out the
            // timeout; SIGWINCH is the one signal it turns into an event.
            unsafe { libc::raise(libc::SIGWINCH) };
        } else {
            // the server is gone or refused the wait: no tight respawn loop
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

pub struct Push;

impl Push {
    /// Call before `backend::init()`: the saved termios must be the cooked one,
    /// and init's restore, given to the panic hook after this cleanup, then runs
    /// before it ([`crate::panics::on_panic`]).
    pub fn start() -> Self {
        unsafe {
            libc::signal(libc::SIGHUP, on_exit_signal as *const () as libc::sighandler_t);
            libc::signal(libc::SIGTERM, on_exit_signal as *const () as libc::sighandler_t);
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut t) == 0 {
                let _ = COOKED.set(t);
            }
        }
        crate::panics::on_panic(cleanup);
        // A blank COCKPIT_TMUX lists nothing, and argv[0] would be "wait-for".
        let argv = tmux_argv();
        // under the test guard, a caller's server gets no channel and no wait-for (#1089)
        if readonly() || argv.is_empty() || crate::data::refuses(&argv) {
            return Self;
        }
        let chan = channel(std::process::id());
        let listed = tmux(&["show-option", "-gqv", OPTION]).unwrap_or_default();
        let a = register_args(listed.trim_end_matches('\n'), &chan);
        tmux_set(&a.iter().map(String::as_str).collect::<Vec<_>>());
        let _ = CHAN.set(chan.clone());
        DONE.store(false, Ordering::SeqCst);
        STOPPING.store(false, Ordering::SeqCst);
        WAITER.store(0, Ordering::SeqCst);
        std::thread::spawn(move || wait_loop(argv, chan));
        Self
    }

    /// True when something asked for a refresh. A burst collapses to one
    /// refetch, because the flag is a bool and not a queue.
    pub fn pending(&self) -> bool {
        let woke = SIGNALLED.swap(false, Ordering::Relaxed);
        // The only place a pushed refresh is distinguishable from the 1 s tick,
        // so log it for whoever debugs the channel.
        if woke {
            log("push wake");
        }
        woke
    }
}

/// The one unlisting, from `q`, the panic hook or the hangup watch; first wins.
/// DONE starts true, so under COCKPIT_READONLY this is a no-op.
///
/// tmux keeps a channel while it has a waiter or one latched wake, and frees it
/// on the `-S` that finds neither. So the waiter is woken rather than killed: a
/// killed client is dropped from the channel whenever the server reads its EOF,
/// which can come after the next command. Three `-S` in one command then go
/// wake, latch, free, and the channel does not outlive the board. The kill
/// after is for a waiter the wake did not reach, a server gone among them.
///
/// One case leaves the channel latched: a cleanup between two waits, with no
/// wake pending. Then no waiter takes the first `-S`, so the three go latch,
/// free, latch, and tmux keeps that one bit (a small struct) for the server's
/// life. Nothing reads it: the entry is gone and no board waits on that name.
pub fn cleanup() {
    if DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    STOPPING.store(true, Ordering::SeqCst);
    if let Some(c) = CHAN.get() {
        let u = unlist(c);
        let s = ["wait-for", "-S", c];
        let mut a = vec!["set-option", "-gF", OPTION, &u];
        for _ in 0..3 {
            a.push(";");
            a.extend(s);
        }
        tmux_set(&a);
    }
    stop_waiter();
}

impl Drop for Push {
    fn drop(&mut self) {
        cleanup();
    }
}

// The poller's wake (#2255, docs/contributing/tui-code.md "Push wakeups"). `cockpit-tui poll`
// makes one FIFO in `wake` under [`crate::msg::state_root`], `<server pid>.<key or 0>`
// ([`wake_make`]), and waits on it with its tick as the timeout; `cockpit-tui poke` writes one
// byte to each, and is the one writer. A FIFO and not a tmux channel: an agent-view worker's
// hook may not touch tmux (#174), and its poke comes next.
// O_NONBLOCK, so a poke never waits: ENXIO (no reader), ENOENT (gone since the folder was read)
// and EAGAIN (a full pipe, whose reader has wakes waiting) write nothing, and EAGAIN's reader
// counts as woken.

/// One byte to each FIFO in `dir`, and how many FIFOs have a reader woken: one that took the
/// byte or whose pipe is full (#2711). A missing folder wakes none. Err holds one line per FIFO
/// that failed for any reason but ENXIO, ENOENT and EAGAIN.
pub fn poke(dir: &Path) -> Result<usize, String> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(format!("cannot read {}: {e}", dir.display())),
    };
    let (mut woken, mut errs) = (0, Vec::new());
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                errs.push(format!("cannot read {}: {e}", dir.display()));
                continue;
            }
        };
        // file_type is the entry's own, as lstat gives it: a link to a FIFO is no FIFO here.
        match entry.file_type() {
            Ok(t) if t.is_fifo() => {}
            _ => continue,
        }
        let p = entry.path();
        match poke_one(&p) {
            Ok(w) => woken += usize::from(w),
            Err(e) => errs.push(format!("cannot wake {}: {e}", p.display())),
        }
    }
    if errs.is_empty() { Ok(woken) } else { Err(errs.join("\n")) }
}

/// One byte to the FIFO at `p`, never waiting, and whether a reader is there to wake.
fn poke_one(p: &Path) -> io::Result<bool> {
    let r = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(p)
        .and_then(|mut f| f.write_all(b"x"));
    match r {
        Ok(()) => Ok(true),
        Err(e) if e.raw_os_error() == Some(libc::EAGAIN) => Ok(true),
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENXIO | libc::ENOENT)) => Ok(false),
        Err(e) => Err(e),
    }
}

/// The poller's own wake FIFO in `dir`, `wake` under [`crate::msg::state_root`]:
/// `<server>.<key>`, the key 0 for the default dir. The poller makes it after its claim, so a
/// FIFO of this name is then a dead poller's and goes first, as does one whose server pid is not
/// running. Its path, or why a step failed: the poller then does not start (E_WAKE).
/// The folder is made private, as the FIFOs in it are.
pub fn wake_make(dir: &Path, server: &str, key: &str) -> Result<PathBuf, String> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    for entry in fs::read_dir(dir)
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
        .flatten()
    {
        let name = entry.file_name();
        let Some((pid, k)) = name.to_str().and_then(|n| n.split_once('.')) else {
            continue;
        };
        let fifo = entry.file_type().is_ok_and(|t| t.is_fifo());
        if all_digits(pid) && all_digits(k) && fifo && !Path::new("/proc").join(pid).is_dir() {
            let _ = fs::remove_file(entry.path());
        }
    }
    let f = dir.join(format!("{server}.{}", if key.is_empty() { "0" } else { key }));
    if let Err(e) = fs::remove_file(&f)
        && e.kind() != io::ErrorKind::NotFound
    {
        return Err(format!("cannot remove {}: {e}", f.display()));
    }
    let c = std::ffi::CString::new(f.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
    // SAFETY: mkfifo on a NUL-terminated path.
    if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } != 0 {
        return Err(format!("cannot make {}: {}", f.display(), io::Error::last_os_error()));
    }
    Ok(f)
}

/// `cockpit-tui poke`: 0 when every FIFO was poked or skipped, 1 with what failed on stderr, and
/// in tmux the first failure on the client too. No state folder is such a failure.
pub fn poke_main(args: &[String]) -> i32 {
    if !args.is_empty() {
        crate::out::err_line("cockpit-tui poke: takes no argument");
        return 2;
    }
    let state = std::env::var("XDG_STATE_HOME").ok();
    let home = std::env::var("HOME").ok();
    let r = crate::msg::state_root(state.as_deref(), home.as_deref()).and_then(|root| poke(&root.join("wake")));
    match r {
        Ok(_) => 0,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui poke: {e}"));
            // tmux's hooks drop its output, so in tmux the first fault goes to the client as well.
            if std::env::var_os("TMUX").is_some() {
                let first = e.lines().next().unwrap_or_default();
                let shown = crate::pick::shown_error(&format!("tmux-cockpit: cockpit-tui poke: {first}"));
                crate::data::tmux_set(&["display-message", "-d", "0", "-l", shown.as_str()]);
            }
            1
        }
    }
}
