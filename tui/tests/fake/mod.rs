//! Fake commands for the tests to exec, written so a fork cannot make that exec
//! fail ETXTBSY ([`write_exec`] and [`copy_exec`], in `exec.rs`, which the lib's test
//! modules share, #2698).
//!
//! Also the shared [`Scratch`] guard (#544), the one environment a test binary can
//! take for itself ([`fixed_env`], #957), the `claude` a rig answers a lookup with
//! ([`rig_path`], #972), the rigs' private tmux servers ([`Server`], #1066),
//! the wait for a pane's start-up ([`settle`], #1056, #1184), the wait until tmux
//! reads each pane's folder ([`folders`] and [`folders_within`], #2076), the
//! environment lock every check reads under ([`env_lock`], #1110), and the
//! stream-json events a stand-in claude prints for a reading call
//! ([`result_event`], #1881).
use cockpit_tui::data::Field;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
#[allow(unused_imports)]
pub use test_env::{EnvHeld, env_lock, remove_var, set_var};

mod exec;
#[allow(unused_imports)]
pub use exec::{copy_exec, write_exec};

/// Whether the git on PATH runs the hooks a repo's config names: 2.54 on (#2895).
#[allow(dead_code)]
pub fn git_runs_config_hooks() -> bool {
    let o = Command::new("git").arg("version").output().unwrap();
    let said = String::from_utf8_lossy(&o.stdout).into_owned();
    let mut v = said
        .trim_start_matches("git version ")
        .split('.')
        .map(|n| n.trim().parse::<u32>().ok());
    match (v.next().flatten(), v.next().flatten()) {
        (Some(major), Some(minor)) => (major, minor) >= (2, 54),
        _ => panic!("no version in {said:?}"),
    }
}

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

/// This binary's socket folder, TMUX_TMPDIR, which the runner made for it with
/// TMUX, TMUX_PANE and TMUX_COCKPIT_DIR cleared (#1066). Red with
/// [`tmux_refusal`]'s line before any tmux runs where that does not hold: from
/// inside a tmux session a plain `tmux` reached the caller's server and a rig's
/// socket went beside it, and tmux 3.8 puts a socket in /tmp when TMUX_TMPDIR
/// names no folder. Read under [`env_lock`]'s lock, which it takes and lets go before
/// it panics: outside it, a sibling's value written under it passed the check (#1089,
/// #1110). On a thread that holds that lock already it panics instead of waiting.
#[allow(dead_code)]
pub fn checked_tmux() -> PathBuf {
    let read = {
        let _read = test_env::for_check("checked_tmux");
        tmux_read()
    };
    read.unwrap_or_else(|why| panic!("{why}"))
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

/// The argv of a pane once its start script has exec'd `bin -c 'sleep 300; :'`.
#[allow(dead_code)]
pub fn started(bin: &Path) -> Vec<String> {
    vec![bin.display().to_string(), "-c".into(), "sleep 300; :".into()]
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

/// `head`'s fields, then empty ones up to `n`, joined on US: a `what` row as tmux prints it.
#[allow(dead_code)]
fn pad_row(head: &[&str], n: usize, what: &str) -> String {
    assert!(head.len() <= n, "a {what} row of {} fields", head.len());
    let mut f = head.to_vec();
    f.resize(n, "");
    f.join("\u{1f}")
}

/// claude's result event for a call that answered `text`, one line: the line a reading
/// call's answer comes from, as a text call's comes from its whole stdout.
#[allow(dead_code)]
pub fn result_event(text: &str) -> String {
    serde_json::json!({"type": "result", "subtype": "success", "is_error": false, "result": text}).to_string()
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

/// For a rig whose caller holds [`env_lock`]'s lock, as `held` proves: refuses a run that
/// kept the caller's log, agents cache or state set (#1066).
#[allow(dead_code)]
pub fn checked_state_held(_held: &EnvHeld) {
    if let Some(why) = state_refusal() {
        panic!("{why}");
    }
}

/// The line [`checked_state_held`] refuses with, or `None`. Read under [`env_lock`]'s lock.
#[allow(dead_code)]
fn state_refusal() -> Option<String> {
    let why = still_set(&["COCKPIT_LOG", "XDG_CACHE_HOME", "XDG_STATE_HOME"]);
    let risk = "A rig would write your own log, agents cache or state, \
                not the ones under its HOME.";
    (!why.is_empty()).then(|| refusal("the caller's state", &why, risk))
}

/// What a failed rerun says: the test asked for, how the child ended and all
/// it wrote, so a child that ran no test is told apart from one that failed.
#[allow(dead_code)]
fn told(test: &str, out: &std::process::Output) -> String {
    let (o, e) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    format!("{test} in a child: {}\nstdout:\n{o}\nstderr:\n{e}", out.status)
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
// Called by the panel eval example, which CI compiles with --all-targets.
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

/// claude's assistant event for one tool call `name` with `input`, one stream-json line
/// (#1881): what a stand-in prints for a reading call that uses a tool.
// Called by the panel eval example, which CI compiles with --all-targets.
#[allow(dead_code)]
pub fn tool_use(id: &str, name: &str, input: serde_json::Value) -> String {
    let call = serde_json::json!({"type": "tool_use", "id": id, "name": name, "input": input});
    serde_json::json!({"type": "assistant", "message": {"content": [call]}}).to_string()
}

/// #2671: the name `@cockpit_claude_pid` gives process `pid`, `<pid>:<start>`, its start the
/// 22nd field of its `/proc` stat, counted after the comm's last `)`, as a claude's SessionStart
/// writes it.
#[allow(dead_code)]
pub fn proc_mark(pid: &str) -> String {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let after = stat.rsplit_once(')').map_or("", |(_, rest)| rest);
    let start = after.split_whitespace().nth(19).unwrap_or_default();
    format!("{pid}:{start}")
}
