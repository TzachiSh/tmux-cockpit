//! Fake commands for the tests to exec, written so a fork cannot make that exec
//! fail ETXTBSY ([`write_exec`] and [`copy_exec`], in `exec.rs`, which the lib's test
//! modules share, #2698).
//!
//! Also the shared [`Scratch`] guard (#544), this thread's bytes written
//! ([`thread_wrote`], #1764), the one environment a test binary can take for
//! itself ([`fixed_env`], #957), the `claude` a rig answers a lookup with
//! ([`rig_path`], #972), the rigs' private tmux servers ([`Server`], #1066),
//! the waits for a pane's start-up ([`held_pane`], [`named_pane`] and
//! [`settle`], #1056, #1184), the wait until tmux reads each pane's folder
//! ([`folders`] and [`folders_within`], #2076), the environment lock every
//! check reads under ([`env_lock`], #1110), the canary a row holds set under it
//! beside a child's start ([`beside_a_held_canary`], #1142), and the
//! stream-json events a stand-in claude prints for a reading call
//! ([`result_event`], #1881).
use cockpit_tui::data::Field;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
#[allow(unused_imports)]
pub use test_env::{EnvHeld, env_lock, env_poisoned, remove_var, set_var};

mod exec;
#[allow(unused_imports)]
pub use exec::{copy_exec, write_exec};

/// The lock's token as a rig keeps it: its own, taken for the rig's life, or lent by a
/// holder that outlives the rig, for one built inside another (#1132).
#[allow(dead_code)]
pub enum Held<'a> {
    Own(EnvHeld),
    Lent(&'a EnvHeld),
}

#[allow(dead_code)]
impl Held<'_> {
    /// The token, for [`set_var`] and [`remove_var`].
    pub fn token(&self) -> &EnvHeld {
        match self {
            Held::Own(h) => h,
            Held::Lent(h) => h,
        }
    }
}

/// #2718: the shell function `listed` for a stand-in tmux's list-panes arm, with the rows on
/// stdin and the call's arguments. When the format, the last argument, ends with the server's pid,
/// as `data::pane_listing`'s does, each row comes back as that listing prints it: `1` (the popup
/// test) and `\x1f` first, `\x1f4242` last. Any other format gets the rows as they are. With
/// `STUB_CUTS` set to n and `STUB_CUTN` naming a file that counts the listings, each row of the
/// first n listings stops after its second field, as tmux's format time limit leaves a row: in either
/// format, so a reader that checks no row's end reads what is left of it.
#[allow(dead_code)]
pub const LISTED: &str = r##"listed() {
    n=0
    if [ -n "${STUB_CUTN:-}" ]; then
        n=$(($(cat "$STUB_CUTN" 2>/dev/null || echo 0) + 1)); echo "$n" > "$STUB_CUTN"
    fi
    cut=0; [ "$n" -ge 1 ] && [ "$n" -le "${STUB_CUTS:-0}" ] && cut=1
    end=0; case "$*" in *'#{pid}') end=1 ;; esac
    awk -v cut="$cut" -v end="$end" '{
        r = end ? "1\037" $0 "\0374242" : $0
        if (cut) { split(r, f, "\037"); r = f[1] "\037" f[2] "\037" }
        print r
    }'
}
"##;

/// A stub `tmux` at `path` running `body` in sh. cockpit-tui runs tmux with `-u` after the
/// COCKPIT_TMUX words (`data::split_tmux_argv`); the stub drops it first, so `$1` is the tmux
/// command each stub reads. `workdir`'s read ends in `data::workdir_tail`: the stub answers it
/// with the row `body` gives and, as tmux would, that row's cwd once more at its end (#2467).
#[allow(dead_code)]
pub fn stub_tmux(path: &Path, body: &str) {
    let tail = cockpit_tui::data::workdir_tail();
    let k = Field::Path.i() + 1;
    write_exec(
        path,
        &format!(
            "#!/bin/sh\n[ \"$1\" = -u ] && shift\n\
             if [ \"$1\" = display-message ] && [ -z \"${{STUB_TAILED-}}\" ]; then\n\
             case ${{5-}} in *'{tail}')\n\
             r=$(STUB_TAILED=1 \"$0\" \"$@\") || exit $?\n\
             [ -z \"$r\" ] || printf '%s\\n' \"$r\" | awk -F '\\037' -v OFS='\\037' '{{ print $0, ${k} }}'\n\
             exit 0 ;;\nesac\nfi\n{body}"
        ),
    );
}

/// This thread's count of bytes written, wchar in /proc/thread-self/io: a row reads
/// from it that a copy was written by a child, not by this process (#1339, #1764).
#[allow(dead_code)]
pub fn thread_wrote() -> u64 {
    let io = "/proc/thread-self/io";
    let s = std::fs::read_to_string(io).unwrap_or_else(|e| panic!("{io}: {e}"));
    let Some(n) = s.lines().find_map(|l| l.strip_prefix("wchar:")) else {
        panic!("no wchar in {io}: {s:?}");
    };
    n.trim().parse::<u64>().unwrap()
}

/// A test's own directory, removed when the guard drops: on a pass and on a
/// failing assert's unwind alike, so a run leaves nothing in the temp dir
/// (#543, #544). A crate that loads this module only for `write_exec` leaves it
/// unused, hence the allows.
#[allow(dead_code)]
pub struct Scratch(pub PathBuf);

impl Scratch {
    /// `dir`, emptied of a killed run's leftovers and created.
    #[allow(dead_code)]
    pub fn fresh(dir: PathBuf) -> Self {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A folder at mode 0000 (#1796), or at another mode that shuts a reader out (#1984). It gets 0755
/// back when the guard drops, on a failing assert's unwind too, so that the scratch it is in can be
/// removed: the guard is made after that scratch.
#[allow(dead_code)]
pub struct Shut(PathBuf);

impl Shut {
    /// `None`, and no mode changed, for root, who enters every folder.
    #[allow(dead_code)]
    pub fn new(dir: &Path) -> Option<Self> {
        Self::at(dir, 0o000)
    }

    /// [`Shut::new`] at mode `m`: 0444 lists the folder's files and lets none be looked up (#1984).
    #[allow(dead_code)]
    pub fn at(dir: &Path, m: u32) -> Option<Self> {
        if cockpit_tui::store::euid() == 0 {
            return None;
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(m)).unwrap();
        Some(Shut(dir.to_path_buf()))
    }
}

impl Drop for Shut {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

/// HOME and XDG_CONFIG_HOME for a test binary that calls [`fixed_env`]. Nothing
/// is ever made at it: sysfs takes no entry from a user, and a box without /sys
/// has no such folder.
#[allow(dead_code)]
pub const NO_HOME: &str = "/sys/absent-948";

/// One environment for the whole test binary, set on the first call and never
/// restored. A prompt override under the developer's own config folder and
/// their HOME changed what a write sends (#948), an exported
/// COCKPIT_PANEL_MODEL changed the model and the frames that name it (#953),
/// other binaries read the same three (#957), and an exported
/// COCKPIT_PANEL_EFFORT changes what a local Explain reads (#1666). Each binary
/// is a process of its own, so each calls this from the helper its tests reach
/// the product through. A test that reaches the product without that helper, or
/// reads one of the four itself, calls this first. Not for a binary whose tests
/// set one of the four and put the old value back: a guard taken before the first
/// call would put the developer's value back after it. A crate that loads this
/// module and takes no fixed environment leaves these unused, hence the allows.
/// Writes under [`env_lock`]'s lock, which it takes after its check, so a caller
/// that holds the lock calls this before it takes it: the check's panic says so
/// (#1132).
#[allow(dead_code)]
pub fn fixed_env() {
    // the product's plain tmux reads the caller's server where the runner did
    // not clear its session: refused, in every test that comes through here (#1066)
    checked_tmux();
    // the lock outside the Once, so every caller takes the two in one order: a holder
    // waiting in call_once for a caller that waits inside it for the lock is a hang
    let held = env_lock();
    static SET: Once = Once::new();
    SET.call_once(|| {
        // SAFETY: under the lock, so no check reads meanwhile. std's getenv and
        // setenv share one lock, and a spawn holds it while the child takes the
        // environment. Every read a test thread makes there is a Rust read; the
        // readers that are not Rust are child processes, which get their copy at
        // the spawn. A C function called in the test process that reads the
        // environment (a local time call, a getenv in a linked library) would
        // break this: no binary that calls this makes one today.
        unsafe {
            set_var(&held, "HOME", NO_HOME);
            set_var(&held, "XDG_CONFIG_HOME", NO_HOME);
            remove_var(&held, "COCKPIT_PANEL_MODEL");
            remove_var(&held, "COCKPIT_PANEL_EFFORT");
        }
    });
}

/// What [`assert_fixed_env`] writes to stderr once its four checks held, for
/// [`fixed_env_in_a_child`].
#[allow(dead_code)]
pub const ENV_CHECKED: &str = "the-fixed-environment-held";

/// The four values [`fixed_env`] leaves, then the [`ENV_CHECKED`] line. A
/// binary's own test calls this right after the helper that calls `fixed_env`.
#[allow(dead_code)]
pub fn assert_fixed_env() {
    let now = |k: &str| std::env::var(k).ok();
    assert_eq!(now("HOME").as_deref(), Some(NO_HOME));
    assert_eq!(now("XDG_CONFIG_HOME").as_deref(), Some(NO_HOME));
    assert_eq!(now("COCKPIT_PANEL_MODEL"), None);
    assert_eq!(now("COCKPIT_PANEL_EFFORT"), None);
    eprintln!("{ENV_CHECKED}");
}

/// `test` of this binary, alone, in a process started with all four variables
/// set to other values, with `more` as further arguments of the harness.
#[allow(dead_code)]
fn rerun(test: &str, more: &[&str]) -> std::process::Output {
    let set = [("HOME", "/sys/other-948"), ("XDG_CONFIG_HOME", "/sys/other-948")];
    std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test])
        .args(more)
        .envs(set)
        .env("COCKPIT_PANEL_MODEL", "opus")
        .env("COCKPIT_PANEL_EFFORT", "low")
        .output()
        .unwrap()
}

/// What a failed rerun says: the test asked for, how the child ended and all
/// it wrote, so a child that ran no test is told apart from one that failed.
#[allow(dead_code)]
fn told(test: &str, out: &std::process::Output) -> String {
    let (o, e) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    format!("{test} in a child: {}\nstdout:\n{o}\nstderr:\n{e}", out.status)
}

/// `test`, this binary's test that ends in [`assert_fixed_env`], in a process
/// started with all four variables set. On a box that sets none of them, CI
/// included, a COCKPIT_PANEL_MODEL or COCKPIT_PANEL_EFFORT left in place would
/// pass that test: here it does not (#953, #1666). The exit status alone would pass a name that matches no
/// test, so the marker line is asked for too. A test must not pass its own
/// name: its child would start a child of its own, without end.
#[allow(dead_code)]
pub fn fixed_env_in_a_child(test: &str) {
    let out = rerun(test, &["--nocapture"]);
    let said = String::from_utf8_lossy(&out.stderr);
    let held = said.lines().any(|l| l == ENV_CHECKED);
    assert!(out.status.success() && held, "{}", told(test, &out));
}

/// `test`, a test of this binary that reads one of the four itself and so
/// calls [`fixed_env`] before that read, in a process started with all four
/// set to other values. Run alone there, it compares what it read with what
/// the product reads after the helper's call, and the two differ once its own
/// call is gone. It writes no marker, so the line the harness prints for its
/// pass is asked for beside the exit status. Not its own name, as above.
#[allow(dead_code)]
pub fn passes_in_a_child(test: &str) {
    let out = rerun(test, &[]);
    let (said, passed) = (String::from_utf8_lossy(&out.stdout), format!("test {test} ... ok"));
    let ran = said.lines().any(|l| l == passed);
    assert!(out.status.success() && ran, "{}", told(test, &out));
}

/// The `claude` a rig holds unless it wrote its own: no output and exit 127,
/// the status a shell gives for a command that is not there. The product reads
/// that as no answer, so a lookup goes as it does where claude is not
/// installed, the state CI runs in. It must never print: a JSON array on its
/// stdout would be an answer, and the rig's panes would take sessions from it.
/// Each start appends one line to `claude.started` beside it, so a rig that
/// looks up can hold that its own `claude` was the one started.
#[allow(dead_code)]
const NO_CLAUDE: &str = "#!/bin/sh\necho x >> \"$0.started\"\nexit 127\n";

/// What a spawn searches when PATH is not set at all: glibc's `_CS_PATH`, as
/// `getconf PATH` prints it.
#[allow(dead_code)]
const DEFAULT_PATH: &str = "/bin:/usr/bin";

/// The PATH for a rig whose folder of fakes is `bin`: `bin`, then the PATH of
/// this moment, or [`DEFAULT_PATH`] where none is set, so the rig still finds
/// what a spawn found before it. `bin` is made if it is not there and gets a `claude`
/// ([`NO_CLAUDE`]) unless the rig put one there already. The product looks
/// agents up by starting `claude agents --json`, found by PATH, so a rig that
/// reaches a lookup with no `claude` of its own starts the developer's (#972).
/// This sets nothing: the caller sets PATH where it sets the rest of its
/// environment, under its own lock, and then calls [`assert_claude_is_the_rigs`].
#[allow(dead_code)]
pub fn rig_path(bin: &Path) -> String {
    assert!(bin.is_absolute(), "bin must be absolute: {}", bin.display());
    // a `:` would split it into two entries of the PATH it opens
    let Some(first) = bin.to_str().filter(|b| !b.contains(':')) else {
        panic!("bin must hold no ':' and be UTF-8: {}", bin.display());
    };
    std::fs::create_dir_all(bin).unwrap();
    if !bin.join("claude").exists() {
        write_exec(&bin.join("claude"), NO_CLAUDE);
    }
    match std::env::var("PATH") {
        Ok(old) if !old.is_empty() => format!("{first}:{old}"),
        // an empty PATH names the cwd alone, and so would a trailing `:`
        Ok(_) => first.to_string(),
        Err(std::env::VarError::NotPresent) => format!("{first}:{DEFAULT_PATH}"),
        Err(e) => panic!("PATH: {e}"),
    }
}

/// `c` with each of `signals` at its default action and unblocked in its child,
/// set between the fork and the exec. A process starts with its parent's
/// ignored signals and signal mask: a suite started with `&` from a script
/// ignores INT and QUIT, one under nohup HUP, and bash keeps a mask that dash
/// clears. A shell cannot trap a signal ignored when it started, and a handler
/// never runs for a blocked one. A row that signals a child, or has one signal
/// itself, measures that child and not how the suite was started (#1044, #1061).
/// KILL and STOP can be neither ignored nor blocked.
#[allow(dead_code)]
pub fn at_default(c: &mut Command, signals: &'static [libc::c_int]) {
    use std::os::unix::process::CommandExt;
    let reset = move || {
        // SAFETY: signal, sigemptyset, sigaddset and sigprocmask are
        // async-signal-safe, and nothing here allocates.
        unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            for &s in signals {
                libc::signal(s, libc::SIG_DFL);
                libc::sigaddset(&mut set, s);
            }
            libc::sigprocmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
        }
        Ok(())
    };
    // SAFETY: `reset` makes only async-signal-safe calls and allocates nothing.
    unsafe { c.pre_exec(reset) };
}

/// How long [`rows_pass_handed`] gives its child: past the rows' own bounds, so
/// theirs fire first and a row still ends what it started. The longest is
/// claude_guard.rs's signal row, whose waits are checked against this when
/// that file builds. A bound at or under a row's own killed that child
/// before it could kill its runner, and left the runner running (#1061). A
/// child alive after this is killed, so a hung harness cannot hold the suite for
/// good.
#[allow(dead_code)]
pub const HANDED_FOR: std::time::Duration = std::time::Duration::from_secs(300);

/// `rows` of this binary, matched exactly, in this binary started again with
/// each of `signals` ignored and blocked: the worst state a suite can hand
/// down. Each row that signals a child holds there only by its own
/// [`at_default`] (#1061). The run must name every row passed, since a renamed
/// row runs none. A row must not pass its own name: its child would start a
/// child of its own, without end. Returns the child's pid, for a row that looks
/// for what the child left.
#[allow(dead_code)]
pub fn rows_pass_handed(rows: &[&str], signals: &'static [libc::c_int]) -> u32 {
    handed(rows, signals, &[], HANDED_FOR).unwrap_or_else(|e| panic!("{e}"))
}

/// The bits of the `field` line, `SigIgn:`, `SigCgt:` or `SigBlk:`, of `pid`'s
/// /proc status: None where /proc has no such process.
#[allow(dead_code)]
pub fn status_bits(pid: u32, field: &str) -> Option<u64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let bits = s.lines().find_map(|l| l.strip_prefix(field))?;
    u64::from_str_radix(bits.trim(), 16).ok()
}

/// [`rows_pass_handed`]'s run, with `env` set for the child and `bound` for its
/// wait: the child's pid, or what went wrong with all the child wrote. Where
/// /proc is, the child's own status must show each of `signals` ignored and
/// blocked, read right after its exec, so a helper that hands nothing down
/// fails. The child writes to files in a folder of its own and never to a pipe,
/// which a red row writing more than a pipe holds would fill and then wait on
/// for the whole bound (#1061). The spawn takes [`env_lock`]'s lock and the wait
/// does not, so the child starts with no write a sibling holds under it (#1142).
/// Under that lock already, [`handed_held`]: the rule for a holder is test-env's.
#[allow(dead_code)]
pub fn handed(
    rows: &[&str],
    signals: &'static [libc::c_int],
    // variables set for the child alone
    env: &[(&str, &str)],
    bound: std::time::Duration,
) -> Result<u32, String> {
    handed_with(rows, signals, env, bound, |c| {
        let spawned = {
            let env = test_env::for_check("handed");
            spawn_under(&env, c)
        };
        spawned.unwrap()
    })
}

/// [`handed`] for a caller that holds [`env_lock`]'s lock, as `held` proves.
#[allow(dead_code)]
pub fn handed_held(
    held: &EnvHeld,
    rows: &[&str],
    signals: &'static [libc::c_int],
    env: &[(&str, &str)],
    bound: std::time::Duration,
) -> Result<u32, String> {
    handed_with(rows, signals, env, bound, |c| spawn_held(held, c).unwrap())
}

/// What shows that this thread holds [`env_lock`]'s lock at a spawn: the guard a
/// guard-less start takes for it, or a holder's token.
#[allow(dead_code)]
trait Holds {}
impl Holds for std::sync::MutexGuard<'static, ()> {}
impl Holds for EnvHeld {}

/// `c` spawned while `_lock` is alive, so the child starts with no write a sibling holds
/// under the lock (#1142). The one spawn of handed, handed_held, handed_start, run_by_hand,
/// run_by_hand_held, [`spawn_held`] and [`spawn`], so a spawn there after the
/// guard was let go does not build: the guard is gone before it can be lent. The file's
/// other starts of a child stay outside the lock (#1206): each sets what its child reads
/// itself, as [`Watch::start`] does, or lives only in binaries with no transient writer,
/// one that sets a value under the lock and puts it back later. And `write_exec`'s `cp`,
/// like panel_env's ForkStorm threads, runs under a holder or beside one, where a take
/// here would panic on the holder's thread or wait on it for ever; `Server::stop` and
/// `StandIn`'s Drop run in a drop, where that panic would abort an unwind.
#[allow(dead_code)]
fn spawn_under(_lock: &impl Holds, c: &mut Command) -> std::io::Result<std::process::Child> {
    c.spawn()
}

/// `c` spawned by a caller that holds [`env_lock`]'s lock, as `held` proves: a row that
/// starts a child of its own while its rig lives (#1206). It takes an [`EnvHeld`] alone,
/// which only [`env_lock`] makes, so a token let go before the spawn does not build. The
/// generic [`spawn_under`] stays private: public, it would take any
/// `MutexGuard<'static, ()>`, one a test file makes from a static `Mutex` of its own as
/// well as this lock's. The wait is the caller's.
#[allow(dead_code)]
pub fn spawn_held(held: &EnvHeld, c: &mut Command) -> std::io::Result<std::process::Child> {
    spawn_under(held, c)
}

/// `c` spawned under [`env_lock`]'s lock, taken for the spawn alone, so the child starts
/// with no write a sibling holds under it, and the wait, the caller's, holds nothing
/// (#1206). For a row that starts a child of its own and holds no rig; on a thread that
/// holds the lock already it panics, naming [`spawn_held`].
#[allow(dead_code)]
pub fn spawn(c: &mut Command) -> std::io::Result<std::process::Child> {
    let env = test_env::for_check("spawn");
    spawn_under(&env, c)
}

/// Set by a row that starts a child beside a held canary, for that child alone: the file
/// it writes the moment it starts (#1142).
#[allow(dead_code)]
pub const STARTED: &str = "COCKPIT_TEST_ENV_LOCK_STARTED";

/// The variable [`beside_a_held_canary`] holds set under the lock, as a sibling holds
/// its write.
#[allow(dead_code)]
pub const CANARY: &str = "COCKPIT_TEST_ENV_LOCK_CANARY";

/// How long [`beside_a_held_canary`] waits for its child to start under the canary:
/// 1000 polls of 5 ms. With the fix the child never starts while the lock is held, so
/// every green run waits this out once.
#[allow(dead_code)]
pub const POLLS: usize = 1000;

/// The child half of a row that starts a child beside a held canary, run as a row of
/// its own binary: writes the file [`STARTED`] names, then finds [`CANARY`] unset.
/// Where `STARTED` is unset it is no child and does nothing.
#[allow(dead_code)]
pub fn sees_no_canary() {
    let Some(started) = std::env::var_os(STARTED) else {
        return;
    };
    std::fs::write(started, "").unwrap();
    assert_eq!(std::env::var_os(CANARY), None, "the child took a write held under the lock");
}

/// `start` on a thread of its own while this thread holds the lock with [`CANARY`] set,
/// as a sibling holds its write: whether the child wrote `started` within [`POLLS`],
/// then, once the canary is removed and the lock let go, what `start` returned. Never a
/// fixed sleep: the poll ends at the child's start or at its bound.
#[allow(dead_code)]
pub fn beside_a_held_canary<F>(started: &Path, start: F) -> (bool, Result<(), String>)
where
    F: FnOnce() -> Result<(), String> + Send + 'static,
{
    let held = env_lock();
    // SAFETY: the lock is held, and every write of this binary takes it.
    unsafe { set_var(&held, CANARY, "/sibling-1142") };
    let t = std::thread::spawn(start);
    let mut began = false;
    for _ in 0..POLLS {
        if started.exists() {
            began = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // SAFETY: as above, still under the lock.
    unsafe { remove_var(&held, CANARY) };
    drop(held);
    let ran = t
        .join()
        .unwrap_or_else(|e| Err(e.downcast_ref::<String>().cloned().unwrap_or_default()));
    (began, ran)
}

/// A child [`handed`] started and has not yet read the end of: its pid, the files it
/// writes to, and why it fails where it was handed less than asked. The child leads a
/// process group of its own, which its end at the bound kills, and so does a drop before
/// its end was read, the unwind of a row that panicked (#1205). That end also kills its
/// rigs' servers and panes, which lead sessions of their own (#1233). Its [`Watch`] kills
/// that group when this process dies by any signal, one it cannot catch included (#1241).
#[allow(dead_code)]
pub struct Handed {
    child: std::process::Child,
    pid: u32,
    /// the TMUX_TMPDIR the child was started with, which its rigs' servers and panes carry,
    /// or why its environ gave no answer
    tmpdir: Result<Option<std::ffi::OsString>, String>,
    /// whether the child is reaped: its pid, and so its group's id, may then be another's
    reaped: bool,
    /// its watchdog, until told the child's end; `None` once told, or where it did not start
    watch: Option<Watch>,
    what: String,
    rows: usize,
    out: PathBuf,
    err: PathBuf,
    /// why the run fails though its rows passed: the child was handed less than asked, or
    /// started with no watchdog
    unhanded: Option<String>,
    // last, so the folder goes after the child's end is read
    _dir: Scratch,
}

/// [`handed`]'s child, started as it starts it, for a row that ends it itself: by
/// [`Handed::end_at_bound`], the bound's own end, without waiting the bound out (#1205).
#[allow(dead_code)]
pub fn handed_start(rows: &[&str], signals: &'static [libc::c_int], env: &[(&str, &str)]) -> Handed {
    start_handed(rows, signals, env, |c| {
        let spawned = {
            let env = test_env::for_check("handed");
            spawn_under(&env, c)
        };
        spawned.unwrap()
    })
}

/// [`handed_start`]'s child with no environment at all, so its /proc environ reads empty
/// for its whole life, for a row that checks what the start stored from that read,
/// [`Handed::tmpdir`] (#1255).
#[allow(dead_code)]
pub fn handed_start_bare(rows: &[&str]) -> Handed {
    start_handed(rows, &[], &[], |c| {
        c.env_clear();
        let spawned = {
            let env = test_env::for_check("handed");
            spawn_under(&env, c)
        };
        spawned.unwrap()
    })
}

/// [`handed`]'s start, its child started by `spawn`.
#[allow(dead_code)]
fn start_handed(
    rows: &[&str],
    signals: &'static [libc::c_int],
    env: &[(&str, &str)],
    spawn: impl FnOnce(&mut Command) -> std::process::Child,
) -> Handed {
    use std::os::unix::process::CommandExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static RUNS: AtomicUsize = AtomicUsize::new(0);
    let run = RUNS.fetch_add(1, Ordering::SeqCst);
    let me = std::process::id();
    let dir = Scratch::fresh(std::env::temp_dir().join(format!("cockpit-handed-{me}-{run}")));
    let (out, err) = (dir.join("out"), dir.join("err"));
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.arg("--exact").args(rows).envs(env.iter().copied());
    let file = |p: &Path| std::fs::File::create(p).unwrap();
    c.stdin(std::process::Stdio::null()).stdout(file(&out)).stderr(file(&err));
    let hand_down = move || {
        // SAFETY: as in `at_default`, the calls here are async-signal-safe.
        unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            for &s in signals {
                libc::signal(s, libc::SIG_IGN);
                libc::sigaddset(&mut set, s);
            }
            libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        }
        Ok(())
    };
    // SAFETY: `hand_down` makes only async-signal-safe calls and allocates nothing.
    unsafe { c.pre_exec(hand_down) };
    // a group of its own, so its end takes what it started along (#1205)
    c.process_group(0);
    let child = spawn(&mut c);
    let pid = child.id();
    // A runner that dies between the spawn above and this start leaves the child unwatched,
    // its group never killed (#1241). The child is unreaped here, so its group is there to
    // join even where it has ended already.
    let watch = Watch::start(pid);
    let unwatched = watch.as_ref().err().map(|e| format!("no watchdog for the child: {e}"));
    // read from the child's own /proc, as it was started, so its end reads no environment
    let tmpdir = tmpdir_of(pid);
    let want = signals.iter().fold(0u64, |m, &s| m | 1 << (s - 1));
    let got = (status_bits(pid, "SigIgn:"), status_bits(pid, "SigBlk:"));
    let has = |bits: Option<u64>| bits.is_some_and(|b| b & want == want);
    // a child handed less runs on to its end: killed now, it would leave what it began
    let unhanded = Path::new("/proc/self").is_dir() && !(has(got.0) && has(got.1));
    let why = || format!("the child was not handed {want:#x} ignored and blocked: {got:x?}");
    let unhanded = unhanded.then(why).or(unwatched);
    let what = rows.join(" ");
    Handed {
        child,
        pid,
        tmpdir,
        reaped: false,
        watch: watch.ok(),
        what,
        rows: rows.len(),
        out,
        err,
        unhanded,
        _dir: dir,
    }
}

#[allow(dead_code)]
impl Handed {
    /// The child's pid.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The TMUX_TMPDIR read from the child's environ at its start, or why that read gave no
    /// answer: what its end sweeps by (#1255).
    pub fn tmpdir(&self) -> Result<Option<std::ffi::OsString>, String> {
        self.tmpdir.clone()
    }

    /// The run's report: how it ended, then all it wrote.
    fn said(&self, status: &str) -> String {
        let read = |p: &Path| std::fs::read(p).unwrap_or_default();
        let read = |p: &Path| String::from_utf8_lossy(&read(p)).into_owned();
        let (what, out, err) = (&self.what, read(&self.out), read(&self.err));
        format!("{what} in a child: {status}\nstdout:\n{out}\nstderr:\n{err}")
    }

    /// `None` while the child runs; once it has ended, reaped, the run's result: its pid
    /// where it passed every row it was handed and its watchdog, told the end, went quietly.
    fn ended(&mut self) -> Option<Result<u32, String>> {
        if !self.exited() {
            return None;
        }
        self.reaped = true;
        let watched = self.watch.take().map(Watch::end);
        let status = self.child.wait().unwrap();
        let passed = std::fs::read_to_string(&self.out).unwrap_or_default();
        let all = passed.contains(&format!(" {} passed; 0 failed", self.rows));
        if let Some(why) = self.unhanded.take() {
            return Some(Err(why));
        }
        // one that did not go quietly killed what the child left, which a row may count
        if let Some(w) = watched.filter(|w| !w.is_some_and(|s| s.success())) {
            let how = format!("{status}, and its watchdog, told the end, ended {w:?}");
            return Some(Err(self.said(&how)));
        }
        Some(if status.success() && all {
            Ok(self.pid)
        } else {
            Err(self.said(&status.to_string()))
        })
    }

    /// The end at `bound`: the child killed and reaped, and the run's report, which names
    /// the servers and panes of its rigs killed with it.
    pub fn end_at_bound(&mut self, bound: std::time::Duration) -> String {
        let swept = self.end();
        let how = format!("had not ended after {bound:?} and was killed");
        let by = match &self.tmpdir {
            Err(why) => format!(" (no sweep by TMUX_TMPDIR: {why})"),
            Ok(_) => String::new(),
        };
        self.said(&format!("{how}, its rigs' servers and panes {swept:?} with it{by}"))
    }

    /// Kills the child's group, then the child, then its rigs' servers and panes, and reaps
    /// it, unless it is reaped already: the pids of those servers and panes. The group while
    /// its leader is unreaped, so the id is still this child's (POSIX XBD 4.17). The pid as
    /// well: in a child that leads no group the killpg finds none (ESRCH), and the wait
    /// would never end. The servers and panes lead sessions of their own, out of the group's
    /// reach, and the row that would sweep them runs no further at the bound (#1233): they
    /// go by [`sweep`], while the unreaped child still holds the pid their sockets are named
    /// by. A child that ended on its own is not killed after: what it left running stays for
    /// the row that counts it (#1205). Its watchdog, in the group, goes with it and is
    /// reaped (#1241).
    fn end(&mut self) -> Vec<u32> {
        if std::mem::replace(&mut self.reaped, true) {
            return vec![];
        }
        // SAFETY: killpg takes plain integers; the group is this child's, unreaped.
        unsafe { libc::killpg(self.pid as libc::pid_t, libc::SIGKILL) };
        let _ = self.child.kill();
        if let Some(w) = self.watch.take() {
            w.end();
        }
        let tmpdir = self.tmpdir.as_ref().ok().and_then(|t| t.as_deref());
        let swept = sweep(self.pid, tmpdir);
        let _ = self.child.wait();
        swept
    }

    /// Whether the child has ended, read without reaping it, so its pid, and its group's
    /// id, stays its own until [`Handed::ended`] reaps it. As data/agents.rs's `exited`:
    /// `info` zeroed first, since xnu leaves it untouched where there is nothing to say (#619).
    fn exited(&self) -> bool {
        // SAFETY: a siginfo_t of zeros is a valid value.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        // SAFETY: waitid writes only into `info`.
        let r = unsafe { libc::waitid(libc::P_PID, self.pid as libc::id_t, &mut info, flags) };
        r != 0 || info.si_signo != 0
    }
}

impl Drop for Handed {
    fn drop(&mut self) {
        self.end();
    }
}

/// The TMUX_TMPDIR in `pid`'s /proc environ, the environment it was started with, by
/// [`tmpdir_in`], waiting 1 ms between reads.
#[allow(dead_code)]
fn tmpdir_of(pid: u32) -> Result<Option<std::ffi::OsString>, String> {
    let at = format!("/proc/{pid}/environ");
    let start = std::time::Instant::now();
    let wait = || {
        std::thread::sleep(std::time::Duration::from_millis(1));
        start.elapsed()
    };
    tmpdir_in(|| std::fs::read(&at).ok(), wait)
}

/// How long [`tmpdir_in`] reads a child's environ again while it reads empty: past any
/// exec on a loaded box, since an answer given up too soon sweeps nothing (#1255).
#[allow(dead_code)]
pub const ENVIRON_FOR: std::time::Duration = std::time::Duration::from_secs(5);

/// The TMUX_TMPDIR in a child's environ, as `read` gives it: `None` where it has none, or
/// where `read` finds no such process. `wait` waits between reads and says how long since
/// the first. An empty read is no answer: std's spawn returns once the child's exec has
/// closed its close-on-exec files, before the kernel sets where the new environ lies, and
/// /proc reads it empty until then (#1255). It is read again for up to [`ENVIRON_FOR`],
/// then an `Err` says so. A zombie's environ is a failed read, not an empty one, on v6.17,
/// which refuses the open once the mm is gone (fs/proc/base.c, `__mem_open`, ESRCH), and
/// on 6.18, where #1260's review measured EACCES: it answers `None` at once. Only a kernel
/// that opens it and reads it empty costs a zombie that wait.
#[allow(dead_code)]
pub fn tmpdir_in(
    mut read: impl FnMut() -> Option<Vec<u8>>,
    mut wait: impl FnMut() -> std::time::Duration,
) -> Result<Option<std::ffi::OsString>, String> {
    use std::os::unix::ffi::OsStringExt;
    loop {
        let Some(env) = read() else { return Ok(None) };
        if !env.is_empty() {
            let value = env.split(|b| *b == 0).find_map(|v| v.strip_prefix(b"TMUX_TMPDIR="));
            return Ok(value.map(|v| std::ffi::OsString::from_vec(v.to_vec())));
        }
        if wait() >= ENVIRON_FOR {
            return Err(format!("environ still empty after {} s", ENVIRON_FOR.as_secs()));
        }
    }
}

/// Kills each server and pane of a rig of the child `pid` that carries `tmpdir`, its
/// TMUX_TMPDIR, as [`rig_of`] reads it from /proc again just before that kill, then removes
/// the socket of each server it killed, at the exact `<tmpdir>/tmux-<uid>/<name>` and only
/// there. Passes until one finds none, at most 500 of 20 ms: a pane a server forked as it
/// was killed is found by the next. The pids it killed. It runs in a drop during an unwind,
/// so nothing in it panics, and it reads no environment, so it takes no lock (#1233).
#[allow(dead_code)]
fn sweep(pid: u32, tmpdir: Option<&std::ffi::OsStr>) -> Vec<u32> {
    let Some(tmpdir) = tmpdir else { return vec![] };
    let (mut killed, mut socks) = (vec![], vec![]);
    for _ in 0..500 {
        let Ok(d) = std::fs::read_dir("/proc") else { break };
        let pid_of = |e: std::fs::DirEntry| e.file_name().to_str()?.parse::<u32>().ok();
        let pids: Vec<u32> = d.flatten().filter_map(pid_of).collect();
        let mut found = false;
        for p in pids {
            let Some(rig) = rig_of(p, pid, Some(tmpdir)) else { continue };
            found = true;
            // SAFETY: kill only signals; `p` was read just above as a rig's of this child.
            unsafe { libc::kill(p as libc::pid_t, libc::SIGKILL) };
            if !killed.contains(&p) {
                killed.push(p);
            }
            // a name with no `/` stays in the folder; one socket per name
            let Rig::Server(name) = rig else { continue };
            if !name.contains('/') && !socks.contains(&name) {
                socks.push(name);
            }
        }
        if !found {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // SAFETY: getuid has no preconditions.
    let folder = Path::new(tmpdir).join(format!("tmux-{}", unsafe { libc::getuid() }));
    for name in socks {
        let _ = std::fs::remove_file(folder.join(name));
    }
    killed
}

// --- the runner's death, by any signal, ends its handed children (#1241) ---

/// The watchdog of a handed child: a shell in that child's process group that reads a pipe
/// whose one write end this process holds. Told the child's end by [`Watch::end`], it ends
/// and kills nothing. When this process dies, by any signal, QUIT and KILL among them, the
/// kernel closes that end, the read sees end-of-file (pipe(7)), and the shell kills every
/// process of its own group (kill(2), pid 0): the child, what the child started, and
/// itself. Its own group, so a reused id is never hit. A handler in this process could
/// do none of that for a KILL, and a QUIT reached it only from a terminal (#1241). It does
/// not reach the rigs' servers and panes, which lead sessions of their own: see #1249.
///
/// The write end is close-on-exec from its creation: std makes a piped stdin by
/// `pipe2(.., O_CLOEXEC)` on Linux (library/std/src/sys/pal/unix/pipe.rs). A child another
/// thread starts at the same instant therefore holds it only until its exec, and cannot
/// keep the watchdog from its end-of-file. The start sets all its child reads: an absolute
/// path, no environment, and `/` for a cwd. It reads no variable a sibling holds under
/// [`env_lock`]'s lock, so it stays outside that lock (#1206).
#[allow(dead_code)]
pub struct Watch(std::process::Child);

#[allow(dead_code)]
impl Watch {
    /// Starts the watchdog of the group `pid` leads. The leader must be unreaped: one that
    /// has ended and is not yet reaped still holds its group's id, and the watchdog joins it.
    pub fn start(pid: u32) -> std::io::Result<Watch> {
        use std::os::unix::process::CommandExt;
        use std::process::Stdio;
        let mut c = Command::new("/bin/sh");
        c.args(["-c", r#"read -r said; [ "$said" = end ] || kill -s KILL 0"#]);
        c.env_clear().current_dir("/").process_group(pid as i32);
        c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        c.spawn().map(Watch)
    }

    /// The watchdog's pid.
    pub fn pid(&self) -> u32 {
        self.0.id()
    }

    /// Tells the watchdog the child's end, then reaps it: how it ended, a success where it
    /// went quietly, or `None` where the wait failed. A write that fails finds it gone
    /// already, killed with its group. It runs in a drop during an unwind, so it never
    /// panics.
    pub fn end(mut self) -> Option<std::process::ExitStatus> {
        use std::io::Write;
        if let Some(mut said) = self.0.stdin.take() {
            let _ = said.write_all(b"end\n");
        }
        self.0.wait().ok()
    }
}

/// [`handed`]'s body, its child started by `spawn`.
#[allow(dead_code)]
fn handed_with(
    rows: &[&str],
    signals: &'static [libc::c_int],
    env: &[(&str, &str)],
    bound: std::time::Duration,
    spawn: impl FnOnce(&mut Command) -> std::process::Child,
) -> Result<u32, String> {
    let mut h = start_handed(rows, signals, env, spawn);
    let step = std::time::Duration::from_millis(20);
    for tries in 0.. {
        if let Some(run) = h.ended() {
            return run;
        }
        if tries == bound.as_millis() / step.as_millis() {
            return Err(h.end_at_bound(bound));
        }
        std::thread::sleep(step);
    }
    unreachable!()
}

/// Whether a spawn by this user could start `p`: a file the kernel lets it
/// execute, which a mode without the owner's bit or a noexec mount does not.
#[allow(dead_code)]
fn runs(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c` is a NUL-terminated path, and access only reads it.
    p.is_file() && unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0
}

/// The first `claude` a spawn would find on `path`, the value of a PATH: `Ok`
/// with it when it lies under `dir`, else `Err` with it, or with `None` when
/// no entry holds one. It reads and never runs what it finds, so checking a
/// rig that forgot [`rig_path`] starts nothing.
///
/// The walk follows a spawn's for a rig this module builds, and no further
/// (#975). An empty entry is the cwd. A `claude` that is no file, or that this
/// user may not execute (its mode, a noexec mount), is passed over. The one
/// found is the rig's by where its name leads, not by its spelling: a link in
/// the rig's bin to a `claude` outside and an entry `<rig>/../out` are not the
/// rig's. One case is left out: a `claude` whose interpreter is missing. A
/// spawn passes over it and starts the next one, and this walk stops at it and
/// says `Ok`. [`write_exec`] with a `#!/bin/sh` body does not make one.
#[allow(dead_code)]
pub fn rigs_claude(path: &std::ffi::OsStr, dir: &Path) -> Result<PathBuf, Option<PathBuf>> {
    rigs_first("claude", path, dir)
}

/// [`rigs_claude`]'s walk for the command `name`.
#[allow(dead_code)]
fn rigs_first(name: &str, path: &std::ffi::OsStr, dir: &Path) -> Result<PathBuf, Option<PathBuf>> {
    assert!(dir.is_absolute(), "dir must be absolute: {}", dir.display());
    let cwd = |e: PathBuf| if e.as_os_str().is_empty() { PathBuf::from(".") } else { e };
    let real = |p: &Path| p.canonicalize().ok();
    let inside = |p: &Path| real(p).zip(real(dir)).is_some_and(|(p, d)| p.starts_with(d));
    match std::env::split_paths(path).map(|e| cwd(e).join(name)).find(|p| runs(p)) {
        Some(found) if inside(&found) => Ok(found),
        other => Err(other),
    }
}

/// For a rig, once its environment is set: the `claude` a lookup would start
/// now is one under `dir`, the rig's own folder. It fails where no `claude` is
/// on PATH at all too, so it holds on a box without one as on a developer's.
#[allow(dead_code)]
pub fn assert_claude_is_the_rigs(dir: &Path) {
    let path = std::env::var_os("PATH").expect("PATH is not set");
    if let Err(found) = rigs_claude(&path, dir) {
        let dir = dir.display();
        panic!("the first claude on PATH is {found:?}, not one under {dir} (#972)");
    }
}

// --- the rigs' private tmux servers (#1066) ---

/// The variables of a caller's tmux session: the server and pane a plain
/// `tmux` reaches, and the live plugin's folder.
#[allow(dead_code)]
const SESSION: [&str; 3] = ["TMUX", "TMUX_PANE", "TMUX_COCKPIT_DIR"];

/// What a refusal hands the reader to paste: a folder for TMUX_TMPDIR and what
/// the runner clears, ahead of the command.
#[allow(dead_code)]
const CLEARED: &str = "d=$(mktemp -d) && env -u TMUX -u TMUX_PANE -u TMUX_COCKPIT_DIR -u COCKPIT_LOG \
                       -u XDG_CACHE_HOME -u XDG_STATE_HOME TMUX_TMPDIR=\"$d\"";

/// The message a check refuses with, three lines: what is set or unset and what
/// that would do, the gate and a bare cargo run that clear it, and this binary
/// alone. cargo's runner clears these for a test binary on the four targets
/// .cargo/config.toml names (#1066), and clears nothing with
/// COCKPIT_TEST_CLAUDE_GUARD=0 or on another target (#1090), so a run there
/// meets this from any shell: TMUX_TMPDIR is unset in one outside tmux too.
#[allow(dead_code)]
fn refusal(what: &str, why: &[String], risk: &str) -> String {
    let exe = std::env::current_exe().unwrap();
    format!(
        "{what} refused (#1066): {}. {risk}\n\
         Run make tui-test from the checkout: it clears these on the four targets \
         .cargo/config.toml names (another: #1090). Or, in tui/: {CLEARED} cargo test\n\
         This binary alone: {CLEARED} {}",
        why.join(", "),
        sh_quoted(&exe.to_string_lossy())
    )
}

/// `s` as one word for sh, in single quotes, each `'` in it closed, escaped and
/// reopened: a checkout's path may hold a space (#997) or a quote.
#[allow(dead_code)]
fn sh_quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The variables of `vars` that are set, as one reason, or none.
#[allow(dead_code)]
fn still_set(vars: &[&str]) -> Vec<String> {
    let set: Vec<&str> = vars.iter().copied().filter(|v| std::env::var_os(v).is_some()).collect();
    if set.is_empty() {
        vec![]
    } else {
        vec![format!("{} set", set.join(", "))]
    }
}

/// The line [`checked_tmux`] refuses with, or `None` where this binary may run
/// tmux: none of [`SESSION`] set, and TMUX_TMPDIR an existing folder. Read under
/// [`env_lock`]'s lock, by the checks alone.
#[allow(dead_code)]
fn tmux_refusal() -> Option<String> {
    let mut why = still_set(&SESSION);
    let mut risk = vec![];
    if !why.is_empty() {
        risk.push("A plain tmux in a test would reach your own tmux server.");
    }
    let folder = match std::env::var_os("TMUX_TMPDIR").map(PathBuf::from) {
        None => Some("TMUX_TMPDIR not set".to_string()),
        Some(f) if !f.is_dir() => Some(format!("TMUX_TMPDIR {} no folder", f.display())),
        Some(_) => None,
    };
    if let Some(f) = folder {
        why.push(f);
        risk.push("A rig's tmux socket would land beside your own tmux server's.");
    }
    (!why.is_empty()).then(|| refusal("tmux", &why, &risk.join(" ")))
}

/// For a rig that sets HOME and reaches the product's log, agents cache or state:
/// red with [`refusal`]'s line where COCKPIT_LOG, XDG_CACHE_HOME or XDG_STATE_HOME
/// is still set, as the runner unsets all three (#1066). A caller's log took the
/// rig's lines (data.rs:58), a caller's cache folder held the agents cache
/// (data/agents.rs:162), and a caller's state folder the hooks' subagent log
/// (data/subagents.rs:525) and the review folder (data/info.rs:108), each in
/// place of the one under the rig's HOME. Takes [`env_lock`]'s lock for the read
/// and lets it go before it panics, so a sibling's write under that lock is never
/// read as the caller's (#1110). Under that lock already, [`checked_state_held`].
#[allow(dead_code)]
pub fn checked_state() {
    let why = {
        let _read = test_env::for_check("checked_state");
        state_refusal()
    };
    if let Some(why) = why {
        panic!("{why}");
    }
}

/// [`checked_state`] for a caller that holds [`env_lock`]'s lock, as `held` proves.
#[allow(dead_code)]
pub fn checked_state_held(_held: &EnvHeld) {
    if let Some(why) = state_refusal() {
        panic!("{why}");
    }
}

/// The line [`checked_state`] refuses with, or `None`. Read under [`env_lock`]'s lock.
#[allow(dead_code)]
fn state_refusal() -> Option<String> {
    let why = still_set(&["COCKPIT_LOG", "XDG_CACHE_HOME", "XDG_STATE_HOME"]);
    let risk = "A rig would write your own log, agents cache or state, \
                not the ones under its HOME.";
    (!why.is_empty()).then(|| refusal("the caller's state", &why, risk))
}

/// `test` of this binary, alone, in a child started by hand with `set` in its
/// environment and no runner between it and this one: how it ended and all it
/// wrote, for a row that holds a refusal word for word. Not the row's own name.
/// As in [`handed`], the spawn takes [`env_lock`]'s lock and the wait does not
/// (#1142). Under that lock already, [`run_by_hand_held`].
#[allow(dead_code)]
pub fn run_by_hand(test: &str, set: &[(&str, &str)]) -> (Option<i32>, String) {
    let mut c = by_hand(test, set);
    let spawned = {
        let env = test_env::for_check("run_by_hand");
        spawn_under(&env, &mut c)
    };
    said_by_hand(spawned.unwrap())
}

/// [`run_by_hand`] for a caller that holds [`env_lock`]'s lock, as `held` proves.
#[allow(dead_code)]
pub fn run_by_hand_held(held: &EnvHeld, test: &str, set: &[(&str, &str)]) -> (Option<i32>, String) {
    said_by_hand(spawn_held(held, &mut by_hand(test, set)).unwrap())
}

/// [`run_by_hand`]'s command. Its own pipes: a spawn hands the child this
/// process's stdout and stderr unless told otherwise, where `output` makes pipes.
#[allow(dead_code)]
fn by_hand(test: &str, set: &[(&str, &str)]) -> Command {
    use std::process::Stdio;
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", test]).envs(set.iter().copied());
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    c
}

/// How `child`, a [`run_by_hand`] child, ended and all it wrote.
#[allow(dead_code)]
fn said_by_hand(child: std::process::Child) -> (Option<i32>, String) {
    let out = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out.status.code(), said)
}

/// Set for a [`passes_homeless`] child alone: the row it names runs its half there.
#[allow(dead_code)]
pub const HOMELESS: &str = "COCKPIT_TEST_HOMELESS";

/// `test`, this binary's own, alone in a child started under `held` with no HOME, `set`
/// in its environment and `cwd` as its folder, where a path made from the unset HOME
/// would land; it must pass (#1597). Not the row's own name.
#[allow(dead_code)]
pub fn passes_homeless(held: &EnvHeld, test: &str, cwd: &Path, set: &[(&str, &str)]) {
    let mut c = by_hand(test, set);
    c.env_remove("HOME").env(HOMELESS, "1").current_dir(cwd);
    let (code, said) = said_by_hand(spawn_held(held, &mut c).unwrap());
    let passed = format!("test {test} ... ok");
    assert!(code == Some(0) && said.lines().any(|l| l == passed), "{test}: {code:?}\n{said}");
}

/// What a plain `tmux` got from this binary's tests, every test but `skip`, started by
/// hand with no TMUX_TMPDIR, as on a target with no runner key (#1090) or with the
/// claude guard at 0: one argv per call, from a stub `tmux` first on PATH that exits 1
/// and opens no socket. A plain tmux that gets past the product's own refusal
/// (`data::tmux`, #1089) shows here. Started that way for real, it would reach the
/// default socket in /tmp/tmux-<uid>, beside the caller's server (#1066).
#[allow(dead_code)]
pub fn unchecked_tmux_calls(skip: &str) -> Vec<String> {
    let s = Scratch::fresh(std::env::temp_dir().join(format!("cockpit-unchecked-{}", std::process::id())));
    write_exec(&s.join("tmux"), "#!/bin/sh\necho \"$*\" >> \"$0.calls\"\nexit 1\n");
    let path = format!("{}:{}", s.display(), std::env::var("PATH").unwrap_or_default());
    let mut c = Command::new(std::env::current_exe().unwrap());
    // as a bare start: cargo's COCKPIT_TEST_TMUX_GUARD=1 removed, so a debug build's own
    // keying is what refuses (#1089)
    c.args(["--skip", skip])
        .env_remove("TMUX_TMPDIR")
        .env_remove("COCKPIT_TEST_TMUX_GUARD");
    c.env("PATH", path);
    let out = c.stdin(std::process::Stdio::null()).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("test result:"), "the child ran no tests: {said}");
    let calls = std::fs::read_to_string(s.join("tmux.calls")).unwrap_or_default();
    calls.lines().map(String::from).collect()
}

/// This binary's socket folder, TMUX_TMPDIR, which the runner made for it with
/// TMUX, TMUX_PANE and TMUX_COCKPIT_DIR cleared (#1066). Red with
/// [`tmux_refusal`]'s line before any tmux runs where that does not hold: from
/// inside a tmux session a plain `tmux` reached the caller's server and a rig's
/// socket went beside it, and tmux 3.8 puts a socket in /tmp when TMUX_TMPDIR
/// names no folder. Read under [`env_lock`]'s lock, which it takes and lets go before
/// it panics: outside it, a sibling's value written under it passed the check (#1089,
/// #1110). Under that lock already, [`checked_tmux_held`].
#[allow(dead_code)]
pub fn checked_tmux() -> PathBuf {
    let read = {
        let _read = test_env::for_check("checked_tmux");
        tmux_read()
    };
    read.unwrap_or_else(|why| panic!("{why}"))
}

/// [`checked_tmux`] for a caller that holds [`env_lock`]'s lock, as `held` proves.
#[allow(dead_code)]
pub fn checked_tmux_held(_held: &EnvHeld) -> PathBuf {
    tmux_read().unwrap_or_else(|why| panic!("{why}"))
}

/// TMUX_TMPDIR, or [`tmux_refusal`]'s line. Read under [`env_lock`]'s lock.
#[allow(dead_code)]
fn tmux_read() -> Result<PathBuf, String> {
    match tmux_refusal() {
        Some(why) => Err(why),
        None => Ok(PathBuf::from(std::env::var_os("TMUX_TMPDIR").unwrap())),
    }
}

/// A rig's private tmux server on the socket `sock`, named by `-L`, never the
/// user's (AGENTS.md), in the folder [`checked_tmux`] holds. Every rig starts
/// its server through [`Server::start`].
/// Dropped, it kills the server and removes its socket file, which kill-server
/// leaves behind by any exit path (tests/run.sh, the note above kill_socks).
#[allow(dead_code)]
pub struct Server {
    pub sock: String,
    /// the socket file, asked of the server once it runs; empty before
    path: String,
    /// whether a start was run: with none there is nothing to kill, and a kill-server
    /// would make tmux's own folder in the socket folder for nothing
    started: bool,
}

#[allow(dead_code)]
impl Server {
    /// The guard of `sock`, with no server yet.
    pub fn new(sock: &str) -> Server {
        Server {
            sock: sock.to_string(),
            path: String::new(),
            started: false,
        }
    }

    /// Starts the server: `tmux -L <sock> -f /dev/null`, then what `with` adds,
    /// the command that makes its first session. Whether that ran and exited 0.
    /// A start that ran and failed is red with its status and stderr, so a rig
    /// names why (#1084). `false` where tmux is not there to run.
    pub fn start(&mut self, with: impl FnOnce(&mut Command)) -> bool {
        checked_tmux();
        let mut c = Command::new("tmux");
        c.args(["-L", &self.sock, "-f", "/dev/null"]);
        // kill-server is a TERM the server sends itself, then a HUP to each pane,
        // which starts with the server's mask: both at their default and unblocked,
        // so a suite started with them blocked leaves no server or pane (#1061, #1066)
        at_default(&mut c, &[libc::SIGTERM, libc::SIGHUP]);
        with(&mut c);
        self.started = true;
        let Ok(o) = c.output() else { return false };
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "the server on {} did not start: {}: {err}", self.sock, o.status);
        self.path = tmux_on(&self.sock, &["display-message", "-p", "#{socket_path}"]);
        true
    }
}

impl Server {
    /// Kills the server and removes its socket file, once. A rig calls it before it
    /// removes the folder its panes run in, so the server ends, and kill-server's HUP
    /// reaches each pane, while that folder is still there (#1066).
    pub fn stop(&mut self) {
        if !std::mem::take(&mut self.started) {
            return;
        }
        let _ = Command::new("tmux").args(["-L", &self.sock, "kill-server"]).output();
        if self.path.ends_with(&self.sock) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A stand-in for the caller's own tmux server (#1066): a `-S` server in a
/// folder of its own, `<at>/s/tmux-<uid>/default`, so that a plain `tmux` finds it
/// both ways it finds the caller's, by TMUX ([`StandIn::tmux`]) and as the
/// default socket of TMUX_TMPDIR `<at>/s`. It holds a hostile agent list, one
/// that names ssh and the shells, and a hostile theme, and logs every command a
/// client sends it (`-vv`, in `at`). Never the live server: its socket is a path
/// under `at`, started with none of the caller's session. Killed when dropped.
#[allow(dead_code)]
pub struct StandIn {
    at: PathBuf,
    sock: PathBuf,
    /// TMUX, as tmux sets it in a pane of this server
    pub tmux: String,
    pub pane: String,
}

#[allow(dead_code)]
impl StandIn {
    /// `None` where tmux is not there to run.
    pub fn start(at: &Path) -> Option<StandIn> {
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        let folder = at.join("s").join(format!("tmux-{uid}"));
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder).unwrap();
        let mut s = StandIn {
            at: at.to_path_buf(),
            sock: folder.join("default"),
            tmux: String::new(),
            pane: String::new(),
        };
        let hostile = "|bash|sh|dash|zsh|fish|ssh|mosh|vim|nvim|less|man|claude|codex|";
        let mut c = s.command();
        c.args(["-vv", "-f", "/dev/null", "new-session", "-d", "-c"])
            .arg(at)
            .arg("sleep 300");
        c.args([";", "set-option", "-s", "theme", "light"]);
        c.args([";", "set-option", "-g", "@cockpit_agents_glob", hostile]);
        for role in ["@thm_fg", "@thm_dim", "@thm_error", "@thm_sel"] {
            c.args([";", "set-option", "-g", role, "#ff00ff"]);
        }
        let o = c.output().ok()?;
        assert!(
            o.status.success(),
            "the stand-in did not start: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        let ask = |what: &str| {
            let o = s.command().args(["display-message", "-p", what]).output().unwrap();
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        let (pid, pane) = (ask("#{pid}"), ask("#{pane_id}"));
        s.tmux = format!("{},{pid},0", s.sock.display());
        s.pane = pane;
        Some(s)
    }

    /// The folder to hand on as TMUX_TMPDIR, where its socket is the default.
    pub fn folder(&self) -> PathBuf {
        self.at.join("s")
    }

    fn command(&self) -> Command {
        let mut c = Command::new("tmux");
        c.arg("-S").arg(&self.sock).current_dir(&self.at);
        c.env_remove("TMUX").env_remove("TMUX_PANE").env_remove("TMUX_COCKPIT_DIR");
        c
    }

    /// The commands its clients have sent it so far, read from its `-vv` log.
    pub fn commands(&self) -> usize {
        let logs = std::fs::read_dir(&self.at).unwrap().flatten().map(|e| e.path());
        let name = |p: &PathBuf| p.file_name().unwrap().to_string_lossy().starts_with("tmux-server-");
        let text = logs.filter(name).map(|p| std::fs::read_to_string(p).unwrap_or_default());
        let line = |l: &str| l.contains(" message: client-") && l.contains(" command: ");
        text.map(|t| t.lines().filter(|l| line(l)).count()).sum()
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = self.command().arg("kill-server").output();
    }
}

/// Whether the process `p` is a server or a pane of a rig of this binary started again
/// as `pid` ([`rows_pass_handed`]), read from /proc/<p> alone. A rig's socket is named
/// `cockpit-<what>-<pid>`, the pid of the binary that started it, here that child of
/// this row's own. A server is a `tmux` whose `-L` names such a socket, a pane a process
/// whose TMUX, which tmux sets for each pane, names one. Both must also carry this
/// binary's own TMUX_TMPDIR, which the child had from it and handed to every server
/// and pane, so a server another run leaked under a reused pid is never taken.
#[allow(dead_code)]
fn rig_process(p: u32, pid: u32) -> bool {
    rig_of(p, pid, std::env::var_os("TMUX_TMPDIR").as_deref()).is_some()
}

/// What [`rig_of`] found a process to be.
#[allow(dead_code)]
enum Rig {
    /// a server, with the name its `-L` gives its socket
    Server(String),
    Pane,
}

/// [`rig_process`]'s reading of the process `p` for the child `pid`, with `tmpdir` for the
/// TMUX_TMPDIR it must carry: a server of a rig of that child, a pane of one, or `None`.
#[allow(dead_code)]
fn rig_of(p: u32, pid: u32, tmpdir: Option<&std::ffi::OsStr>) -> Option<Rig> {
    let at = Path::new("/proc").join(p.to_string());
    let rigs = |sock: &str| sock.starts_with("cockpit-") && sock.ends_with(&format!("-{pid}"));
    let own = tmpdir.map(|d| {
        let mut v = b"TMUX_TMPDIR=".to_vec();
        v.extend_from_slice(std::os::unix::ffi::OsStrExt::as_bytes(d));
        v
    });
    let line = std::fs::read(at.join("cmdline")).unwrap_or_default();
    let args: Vec<String> = line.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    let tmux = args.first().is_some_and(|a| a.rsplit('/').next() == Some("tmux"));
    let named = args.windows(2).find(|w| w[0] == "-L" && rigs(&w[1]));
    let server = named.filter(|_| tmux).map(|w| w[1].clone());
    let env = std::fs::read(at.join("environ")).unwrap_or_default();
    let vars: Vec<&[u8]> = env.split(|b| *b == 0).collect();
    let pane = vars.iter().filter_map(|v| v.strip_prefix(b"TMUX=")).any(|v| {
        let sock = String::from_utf8_lossy(v).split(',').next().unwrap_or_default().to_string();
        rigs(sock.rsplit('/').next().unwrap_or_default())
    });
    let ours = own.is_some_and(|o| vars.contains(&o.as_slice()));
    let found = server.map(Rig::Server).or(pane.then_some(Rig::Pane));
    found.filter(|_| ours)
}

/// The processes [`rig_process`] takes for `pid`, read from /proc.
#[allow(dead_code)]
pub fn servers_left(pid: u32) -> Vec<u32> {
    let Ok(d) = std::fs::read_dir("/proc") else { return vec![] };
    let pids = d.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
    pids.filter(|p| rig_process(*p, pid)).collect()
}

/// For a row that started this binary again as `pid`: no server and no pane of
/// its rigs is left. Red where [`servers_left_killed`] polled to its end, with what it
/// read then, even none.
#[allow(dead_code)]
pub fn assert_no_server_left(pid: u32) {
    if let Some(left) = servers_left_killed(pid) {
        panic!("the child {pid} left its rigs' servers or panes, now killed: {left:?}");
    }
}

/// The servers and panes of the rigs of the child `pid`: `None` once a poll finds none,
/// polled for 10 s since kill-server ends a server and its panes after the command
/// returns. Where every poll found some, what a read after them finds, each ended with
/// KILL: read again, /proc/<pid> alone, by [`rig_process`] just before its own kill, so
/// none is left, and no process is signalled that was not just verified. That read may
/// find none, where the last ended after the last poll.
#[allow(dead_code)]
pub fn servers_left_killed(pid: u32) -> Option<Vec<u32>> {
    let step = std::time::Duration::from_millis(20);
    for _ in 0..500 {
        if servers_left(pid).is_empty() {
            return None;
        }
        std::thread::sleep(step);
    }
    let left = servers_left(pid);
    for p in &left {
        if rig_process(*p, pid) {
            // SAFETY: kill only signals; `p` was read again as this run's just above.
            unsafe { libc::kill(*p as libc::pid_t, libc::SIGKILL) };
        }
    }
    Some(left)
}

/// cargo's runner for this repo, which a row starts itself to show what it hands
/// a test binary (.cargo/config.toml, #973, #1066).
#[allow(dead_code)]
const RUNNER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/claude-guard/runner");

/// This binary's tests but `skip`, started again through the runner beside a
/// [`StandIn`] for the caller's own tmux server, with TMUX, TMUX_PANE and
/// TMUX_TMPDIR in the runner's environment naming it, as from a shell inside
/// that session (#1066). Red where a test fails there, or where any test sent
/// the stand-in a command. `skip` is the calling row's own name, so its child
/// starts no child of its own.
#[allow(dead_code)]
pub fn tests_beside_a_server(skip: &str) {
    let at = Scratch::fresh(std::env::temp_dir().join(format!("cstand-{}", std::process::id())));
    let Some(s) = StandIn::start(&at.join("s")) else {
        eprintln!("SKIP: no tmux on PATH");
        return;
    };
    let mut c = Command::new(RUNNER);
    c.arg(std::env::current_exe().unwrap()).args(["--skip", skip, "--exact"]);
    c.env("TMUX", &s.tmux).env("TMUX_PANE", &s.pane).env("TMUX_TMPDIR", s.folder());
    c.env("TMUX_COCKPIT_DIR", at.join("plugin"));
    let before = s.commands();
    let out = c.stdin(std::process::Stdio::null()).output().unwrap();
    let got = s.commands() - before;
    assert!(out.status.success(), "{}", told(&format!("all but {skip}"), &out));
    assert_eq!(got, 0, "the tests sent the caller's server {got} commands");
}

/// Set in the child of a row that starts this whole binary again, so that rows
/// of that kind return at once there rather than start children of their own.
#[allow(dead_code)]
const WHOLE_CHILD: &str = "COCKPIT_TEST_WHOLE_CHILD";

/// Whether this binary runs as the child of [`tests_leave_alone`]: a row of
/// that kind then has nothing to do.
#[allow(dead_code)]
pub fn in_a_whole_child() -> bool {
    std::env::var_os(WHOLE_CHILD).is_some()
}

/// The files the product's reading names under each of these variables, made
/// in a canary so that a read of one is an open the watch sees: a lookup of a
/// path that is not there makes no event. data/agents.rs:162 and
/// panel/prompts.rs:30.
#[allow(dead_code)]
fn canary_files(var: &str) -> &'static [&'static str] {
    match var {
        "XDG_CACHE_HOME" => &["tmux-cockpit/agents.json"],
        "XDG_CONFIG_HOME" => &[
            "tmux-cockpit/prompts/ask-code.txt",
            "tmux-cockpit/prompts/explain.txt",
            "tmux-cockpit/prompts/explain.explore.txt",
            "tmux-cockpit/prompts/fix.txt",
            "tmux-cockpit/prompts/write.txt",
            "tmux-cockpit/prompts/write.examples.txt",
            "tmux-cockpit/prompts/write.explore.txt",
        ],
        _ => &[],
    }
}

/// This binary's tests, started again with each of `vars` set to a canary of
/// this call's own: COCKPIT_LOG a file, any other a folder holding the files
/// [`canary_files`] names. An inotify watch on every canary folder sees each
/// open, write, create, rename and delete under them while the child runs. Red
/// where a test fails there. Returns what the child touched, as `<var>: <path>`:
/// nothing, where no test reads or writes the caller's copy (#1066). In that
/// child it returns nothing at once, so the row that calls it starts no other.
/// The canaries sit outside the parent's TMPDIR, in [`canary_home`], and the
/// child gets a TMPDIR of its own, a fresh folder under the parent's, so a test
/// that walks either TMPDIR never opens them (#2454). That holds only while the
/// target is not under TMPDIR. tests/clean-run.sh does not see the canary folder,
/// and Scratch removes it. What the child leaves in its TMPDIR is returned too, as
/// `TMPDIR: <path>`, and Scratch removes that folder after the scan.
#[allow(dead_code)]
pub fn tests_leave_alone(vars: &[&str]) -> Vec<String> {
    tests_leave_alone_with(vars, &[])
}

/// [`tests_leave_alone`] with `set` in the child's environment too.
#[allow(dead_code)]
pub fn tests_leave_alone_with(vars: &[&str], set: &[(&str, &str)]) -> Vec<String> {
    if in_a_whole_child() {
        return vec![];
    }
    // one folder per call: two such rows of one binary run at once
    static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let me = std::process::id();
    let at = Scratch::fresh(canary_home().join(format!("ccan-{me}-{n}")));
    let tmp = Scratch::fresh(std::env::temp_dir().join(format!("ccan-tmp-{me}-{n}")));
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.env(WHOLE_CHILD, "1").env("TMPDIR", &tmp.0).envs(set.iter().copied());
    let walk = |d: &Path| std::fs::read_dir(d).unwrap().flatten().map(|e| e.path());
    let mut folders = vec![];
    for v in vars {
        let dir = at.join(v);
        std::fs::create_dir(&dir).unwrap();
        for f in canary_files(v) {
            std::fs::create_dir_all(dir.join(f).parent().unwrap()).unwrap();
            std::fs::write(dir.join(f), "canary #1066 {{\n").unwrap();
        }
        c.env(v, if *v == "COCKPIT_LOG" { dir.join("log") } else { dir.clone() });
        let mut todo = vec![dir.clone()];
        while let Some(d) = todo.pop() {
            todo.extend(walk(&d).filter(|p| p.is_dir()));
            folders.push((v.to_string(), d));
        }
    }
    // SAFETY: inotify_init1 takes flags only.
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    assert!(fd >= 0, "inotify_init1: {}", std::io::Error::last_os_error());
    let mask = libc::IN_OPEN | libc::IN_MODIFY | libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_DELETE;
    let mut watched = std::collections::HashMap::new();
    for (v, d) in &folders {
        let path = std::ffi::CString::new(d.to_str().unwrap()).unwrap();
        // SAFETY: `fd` is this call's inotify, `path` a NUL-terminated folder name.
        let wd = unsafe { libc::inotify_add_watch(fd, path.as_ptr(), mask) };
        assert!(wd >= 0, "inotify_add_watch {}: {}", d.display(), std::io::Error::last_os_error());
        watched.insert(wd, (v.clone(), d.clone()));
    }
    let out = c.stdin(std::process::Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{}", told("the whole binary beside canaries", &out));
    let mut touched = vec![];
    let mut buf = [0u8; 65536];
    loop {
        // SAFETY: `buf` is ours and its length is passed.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            break;
        }
        let mut i = 0;
        while i < n as usize {
            // SAFETY: the kernel writes whole inotify_event records into `buf`.
            let e = unsafe { std::ptr::read_unaligned(buf[i..].as_ptr().cast::<libc::inotify_event>()) };
            let name = &buf[i + 16..i + 16 + e.len as usize];
            let name = String::from_utf8_lossy(name).trim_end_matches('\0').to_string();
            if let Some((v, d)) = watched.get(&e.wd) {
                touched.push(format!("{v}: {}", d.join(name).strip_prefix(&at.0).unwrap().display()));
            }
            i += 16 + e.len as usize;
        }
    }
    // SAFETY: closes this call's own fd.
    unsafe { libc::close(fd) };
    // the child's own TMPDIR, which its Scratch removes after this scan;
    // clean-run chmods first; here a file, an empty folder, or a folder this
    // cannot read is named by itself, and any other folder by what it holds
    let mut todo = vec![tmp.0.clone()];
    while let Some(d) = todo.pop() {
        for p in walk(&d) {
            let full = std::fs::read_dir(&p).is_ok_and(|mut r| r.next().is_some());
            if p.symlink_metadata().is_ok_and(|m| m.is_dir()) && full {
                todo.push(p);
            } else {
                touched.push(format!("TMPDIR: {}", p.strip_prefix(&tmp.0).unwrap().display()));
            }
        }
    }
    touched.sort();
    touched.dedup();
    touched
}

/// The target's tmp folder, where [`tests_leave_alone`] puts its canaries alone,
/// the child's TMPDIR being a folder of its own under the parent's (#2454): no
/// test walks it, tests/clean-run.sh does not see it, and Scratch removes each
/// canary folder. A killed run's folder is cleared only by the next run of the
/// same name. A test binary is `<target>/<profile>/deps/<bin>` and an example
/// `<target>/<profile>/examples/<bin>`, so the target is three folders up.
#[allow(dead_code)]
pub fn canary_home() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let Some(target) = exe.ancestors().nth(3) else {
        panic!(
            "{} is not <target>/<profile>/<deps or examples>/<bin>: no target folder for the canaries",
            exe.display()
        );
    };
    let tmp = target.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    tmp
}

// --- pane start-up waits for the basket_claude tests (#1056) ---

/// One tmux command on the private server `sock`, its output trimmed.
#[allow(dead_code)]
fn tmux_on(sock: &str, args: &[&str]) -> String {
    let out = std::process::Command::new("tmux").args(["-L", sock]).args(args).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

/// Waits until tmux can read the folder of every pane of session `target` on the private
/// server `sock` (#2076). tmux 3.8 enters the pane's folder before it forks the pane's process
/// (spawn.c:469, `if (chdir(new_wp->cwd) == 0)`, before the fork at :478), and reads
/// `pane_current_path` from the /proc cwd of the process that holds the pane's terminal: the
/// folder is empty until the child has taken that terminal, which can come after the command
/// that made the pane has returned, and then it is the pane's folder. If tmux cannot enter the
/// folder, the child starts in HOME or "/" (spawn.c:471-474), so this waits only for a folder,
/// and the caller's own assert checks its value. Polled `tries` times, 20 ms apart; `Err` names
/// the panes whose folder it still cannot read, or says that tmux listed none: [`tmux_on`]
/// drops a failed listing's error, so an empty one is no answer.
#[allow(dead_code)]
pub fn folders_within(sock: &str, target: &str, tries: usize) -> Result<(), String> {
    let f = "#{window_index}.#{pane_index}#{?pane_current_path,,-}";
    let mut out = String::new();
    for _ in 0..tries {
        out = tmux_on(sock, &["list-panes", "-s", "-t", target, "-F", f]);
        if !out.is_empty() && !out.lines().any(|l| l.ends_with('-')) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let ms = tries * 20;
    let left: Vec<&str> = out.lines().filter_map(|l| l.strip_suffix('-')).collect();
    let why = if out.is_empty() {
        format!("tmux listed no pane of {target} in {ms} ms (#2076)")
    } else {
        format!(
            "panes {} of {target} have no folder after {ms} ms: tmux cannot read their process's cwd yet (#2076)",
            left.join(" ")
        )
    };
    Err(why)
}

/// [`folders_within`] for 10 s, red with its `Err`.
#[allow(dead_code)]
pub fn folders(sock: &str, target: &str) {
    if let Err(e) = folders_within(sock, target, 500) {
        panic!("{e}");
    }
}

/// As a basket_claude test's `Server::pane`, a new window on the private server
/// `sock` running a copy of bash named `name` in `dir`, but the pane's process
/// holds 0.3 s before it execs `name` (#1056): the start-up window held open, so
/// a read that does not wait for [`settle`] finds the `held` script, not `name`.
/// The pane, and the argv its process has once settled ([`started`]).
#[allow(dead_code)]
pub fn held_pane(sock: &str, dir: &Path, name: &str) -> (String, Vec<String>) {
    let bin = dir.join(name);
    // made once: a later row's pane runs the same copy
    if !bin.exists() {
        copy_exec(Path::new("/bin/bash"), &bin);
    }
    let hold = dir.join("held");
    write_exec(&hold, "#!/bin/sh\nsleep 0.3\nexec \"$@\"\n");
    let cmd = format!("{} {} -c 'sleep 300; :'", hold.display(), bin.display());
    let d = dir.display().to_string();
    let pane = tmux_on(sock, &["new-window", "-d", "-P", "-F", "#{pane_id}", "-c", &d, &cmd]);
    (pane, started(&bin))
}

/// As [`held_pane`], but the start script first writes `name` into its own
/// comm, so for its 0.3 s comm reads `name` while argv[0] is still the script's
/// shell: the gap inside an exec, where the kernel sets comm before the argv
/// tmux reads (#1056). Where a process cannot write its own comm, the row would
/// hold no such gap: it says SKIP with the cause ([`comm_skip`]) and starts a
/// [`held_pane`]. So it does where there is no /proc, where `names` reads
/// nothing.
#[allow(dead_code)]
pub fn named_pane(sock: &str, dir: &Path, name: &str) -> (String, Vec<String>) {
    if !Path::new("/proc/self").is_dir() {
        eprintln!("SKIP: no /proc, so no comm to set ahead of argv[0]; a held row instead");
        return held_pane(sock, dir, name);
    }
    if let Some(skip) = comm_skip(Path::new("/proc/thread-self/comm")) {
        eprintln!("{skip}");
        return held_pane(sock, dir, name);
    }
    let bin = dir.join(name);
    // made once: a later row's pane runs the same copy
    if !bin.exists() {
        copy_exec(Path::new("/bin/bash"), &bin);
    }
    let named = dir.join("named");
    let body = concat!(
        "#!/bin/sh\n",
        // a failed write is said on the pane's screen, which settle's red prints
        "printf %s \"${1##*/}\" > /proc/$$/comm ||\n",
        "    { echo \"$0: no comm write\"; exec sleep 300; }\n",
        "sleep 0.3\nexec \"$@\"\n"
    );
    write_exec(&named, body);
    let cmd = format!("{} {} -c 'sleep 300; :'", named.display(), bin.display());
    let d = dir.display().to_string();
    let pane = tmux_on(sock, &["new-window", "-d", "-P", "-F", "#{pane_id}", "-c", &d, &cmd]);
    (pane, started(&bin))
}

/// The argv of a pane once its start script has exec'd `bin -c 'sleep 300; :'`.
#[allow(dead_code)]
pub fn started(bin: &Path) -> Vec<String> {
    vec![bin.display().to_string(), "-c".into(), "sleep 300; :".into()]
}

/// Where a process cannot write its own comm at `comm`, the SKIP line that says
/// so with the error, else `None`. Tried on this thread's own name, under the
/// kernel's rule the start script's write meets too. A box that mounts /proc
/// read-only, or forbids the write by policy, holds no comm-ahead gap (#1068).
#[allow(dead_code)]
pub fn comm_skip(comm: &Path) -> Option<String> {
    let me = std::fs::read_to_string(comm).unwrap_or_default();
    let e = std::fs::write(comm, me.trim_end()).err()?;
    let at = comm.display();
    Some(format!("SKIP: {at} cannot be written ({e}): no comm-ahead row, a held one instead"))
}

/// Waits until the pane's own process, on the private server `sock`, runs as
/// `comm` with exactly the arguments `argv` (#1056, #1184). Not by
/// pane_current_command: while a pane starts, tmux 3.8 reads it as the pane's
/// argv, then `tmux`, then the shell, then the name, so its first read can
/// already be the name. The pane's pid keeps through each exec.
/// Two checks: its comm (cut to 15 bytes, as the kernel cuts it), which only
/// moves forward, and its whole NUL-split cmdline, as the kernel sets comm
/// before the new argv. Not argv[0] alone: tmux runs a one-string start as
/// `<default-shell> -c '<string>'`, so a pane wanted as bash under a bash
/// default shell reads comm bash and argv[0] bash before the bash it execs
/// exists; only the rest of its argv tells them apart (#1184).
/// Red, naming both reads last and the pane's screen, when it never gets there.
/// No row pins the comm check, as the argv is the new one only after comm is.
/// Without /proc `names` reads nothing, and the wait is red at once.
#[allow(dead_code)]
pub fn settle(sock: &str, pane: &str, comm: &str, argv: &[&str]) {
    if let Err(e) = settle_within(sock, pane, comm, argv, 500) {
        panic!("{e}");
    }
}

/// [`settle`] bounded to `tries` reads, 10 ms apart: `Err` with what it read
/// last where [`settle`] would be red, so a row can hold a pane short of its
/// exec and see the wait not end there (#1184). It takes no env lock.
#[allow(dead_code)]
pub fn settle_within(sock: &str, pane: &str, comm: &str, argv: &[&str], tries: usize) -> Result<(), String> {
    let pid = tmux_on(sock, &["display-message", "-p", "-t", pane, "#{pane_pid}"]);
    // tmux gives no pane_pid once the pane's pty is closed: its process ended (#1339)
    if pid.is_empty() {
        return Err(format!("pane {pane} has no process (it ended)"));
    }
    let mut last = (String::new(), None);
    for _ in 0..tries {
        last = names(&pid);
        let (got, args) = &last;
        let Some(args) = args else {
            return Err(format!("pane {pane}: no /proc, so its process {pid} cannot be read"));
        };
        // /proc's comm is cut to 15 bytes
        let comm_ok = got == comm || got == comm.get(..15).unwrap_or(comm);
        // and the whole argv: a -c shell shares comm and argv[0] with the shell it execs
        if comm_ok && args.as_slice() == argv {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (got, args) = last;
    let last = format!("comm {got:?}, argv {args:?}");
    let screen = tmux_on(sock, &["capture-pane", "-p", "-t", pane]);
    Err(format!(
        "pane {pane} never ran comm {comm:?}, argv {argv:?}: its process {pid} read {last} last; screen {screen:?}"
    ))
}

/// What [`settle`] reads of a process: its comm, and its cmdline split at each
/// NUL, the argv tmux names a pane by. Where there is no /proc it reads nothing:
/// an empty comm and `None`.
#[allow(dead_code)]
fn names(pid: &str) -> (String, Option<Vec<String>>) {
    if !Path::new("/proc/self").is_dir() {
        return (String::new(), None);
    }
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    // each argument ends in a NUL; an empty cmdline is no argument at all
    let raw = raw.strip_suffix(&[0]).unwrap_or(&raw);
    let argv = raw.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned());
    let argv = if raw.is_empty() { vec![] } else { argv.collect() };
    (comm.trim_end().to_string(), Some(argv))
}

/// Until the thread `tid` of `t` sleeps or has ended: 4000 tries of 5 ms at most, a
/// failsafe only, since a row's verdict is the thread's own end. A thread that waits
/// for a lock sleeps there.
#[allow(dead_code)]
pub fn asleep_or_done(t: &std::thread::JoinHandle<()>, tid: i32) {
    let state = || std::fs::read_to_string(format!("/proc/self/task/{tid}/stat")).unwrap_or_default();
    for tries in 0.. {
        let s = state();
        let asleep = s.rsplit_once(") ").is_some_and(|(_, r)| r.starts_with('S'));
        if t.is_finished() || asleep {
            return;
        }
        assert!(tries < 4000, "the thread neither slept nor ended after {tries} tries");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

// ---- gh, the what-changed collector's second command found by PATH (#1000) ----

/// [`rigs_claude`]'s walk for `gh`. A `gh` reached outside a rig runs as the
/// developer's GitHub login, so no rig may leave one ahead of its own.
#[allow(dead_code)]
pub fn rigs_gh(path: &std::ffi::OsStr, dir: &Path) -> Result<PathBuf, Option<PathBuf>> {
    rigs_first("gh", path, dir)
}

/// For a rig that hands a spawn the PATH value `path`: the `gh` that spawn
/// would find is one under `dir`, the rig's own folder. It fails where no `gh`
/// is on that PATH at all, too.
#[allow(dead_code)]
pub fn assert_gh_is_the_rigs(path: &std::ffi::OsStr, dir: &Path) {
    if let Err(found) = rigs_gh(path, dir) {
        let dir = dir.display();
        panic!("the first gh on PATH is {found:?}, not one under {dir} (#1000)");
    }
}

/// A row as tmux prints the board's FIELDS for one pane: each field `set` names, by name, and
/// the rest empty, joined on US (#1374). The binary passes its own format, so every row tmux
/// prints has every field, and a fake's row does too.
#[allow(dead_code)]
pub fn board_row_at(set: &[(Field, &str)]) -> String {
    board_whole(&fields_row(set))
}

/// The head of a FIELDS row: each field `set` names, by name, the rest empty, up to the last
/// field it names, joined on US. A test calls it for a head that its rig pads later.
#[allow(dead_code)]
pub fn fields_row(set: &[(Field, &str)]) -> String {
    let n = set.iter().map(|&(k, _)| k.i() + 1).max().unwrap_or(0);
    let (mut f, mut seen) = (vec![""; n], vec![false; n]);
    for &(k, v) in set {
        assert!(!seen[k.i()], "a row names {k:?} twice");
        (f[k.i()], seen[k.i()]) = (v, true);
    }
    f.join("\u{1f}")
}

/// `row`, the head of a FIELDS row, padded with empty fields up to FIELDS' count, as tmux prints
/// it (#1374).
#[allow(dead_code)]
pub fn board_whole(row: &str) -> String {
    let head: Vec<&str> = row.split('\u{1f}').collect();
    pad_row(&head, cockpit_tui::data::FIELDS_N, "board")
}

/// A row as tmux prints info's own `display-message` format for one pane, padded as
/// [`board_whole`] pads (#1396).
#[allow(dead_code)]
pub fn info_row(head: &[&str]) -> String {
    pad_row(head, cockpit_tui::data::info::FORMAT_N, "info")
}

/// `head`'s fields, then empty ones up to `n`, joined on US: a `what` row as tmux prints it.
#[allow(dead_code)]
fn pad_row(head: &[&str], n: usize, what: &str) -> String {
    assert!(head.len() <= n, "a {what} row of {} fields", head.len());
    let mut f = head.to_vec();
    f.resize(n, "");
    f.join("\u{1f}")
}

/// claude's assistant event for one tool call `name` with `input`, one stream-json line
/// (#1881): what a stand-in prints for a reading call that uses a tool.
#[allow(dead_code)]
pub fn tool_use(id: &str, name: &str, input: serde_json::Value) -> String {
    let call = serde_json::json!({"type": "tool_use", "id": id, "name": name, "input": input});
    serde_json::json!({"type": "assistant", "message": {"content": [call]}}).to_string()
}

/// claude's user event with the result of tool call `id`, refused or not, one line.
#[allow(dead_code)]
pub fn tool_result(id: &str, refused: bool) -> String {
    let r = serde_json::json!({"type": "tool_result", "tool_use_id": id, "is_error": refused});
    serde_json::json!({"type": "user", "message": {"content": [r]}}).to_string()
}

/// claude's result event for a call that answered `text`, one line: the line a reading
/// call's answer comes from, as a text call's comes from its whole stdout.
#[allow(dead_code)]
pub fn result_event(text: &str) -> String {
    serde_json::json!({"type": "result", "subtype": "success", "is_error": false, "result": text}).to_string()
}

/// The client a goto test hands [`cockpit_tui::branch::goto`] (#2590): goto moves only a client
/// it is given, and with none it writes nothing.
#[allow(dead_code)]
pub const HERE_CLIENT: &str = "/dev/pts/1";

/// An origin with [`HERE_CLIENT`] and no pane, for a goto that reaches a pane in the tree.
#[allow(dead_code)]
pub fn here() -> cockpit_tui::branch::Origin {
    cockpit_tui::branch::Origin {
        pane: None,
        client: Some(HERE_CLIENT.into()),
    }
}
