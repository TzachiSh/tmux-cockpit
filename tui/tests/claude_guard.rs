//! The test run's guard against the developer's `claude` (#973): the rows of
//! `tests/claude-guard/runner`, the runner the repo's `.cargo/config.toml`
//! gives cargo, and of the `claude` it puts first on a test binary's PATH.
//!
//! A row starts the runner by its full path on a stand-in for a test binary, a
//! shell script. The stand-in's whole environment is made here: its PATH is
//! this rig's folder with a `claude` of its own that counts its starts, then
//! the default search. So a stand-in that starts `claude` by name finds the
//! guard's, and with the runner broken the rig's, never the developer's.
//! Nothing here sets a variable of this process.
//!
//! In a file of its own and not in tests/run.sh: the runner is what `cargo
//! test` goes through, so its rows run wherever it does, in the tui job too,
//! which never runs the shell suite.
mod fake;
use fake::Scratch;
use std::ffi::OsStr;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::Duration;

const RUNNER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/claude-guard/runner");
const STUB: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/claude-guard/claude");

/// Where cargo puts a test binary, below the target folder.
const TEST: &str = "debug/deps/t-0123456789abcdef";

/// A stand-in that says what it runs as, one `key=value` a line.
const SAYS: &str = "#!/bin/sh\necho \"pid=$$\"\necho \"claude=$(command -v claude)\"\n\
                    echo \"path=$PATH\"\necho \"dir=${COCKPIT_TEST_CLAUDE_GUARD_DIR-}\"\n";

/// A stand-in that starts `claude agents --json` as the product does, by
/// PATH, takes the refusal as the product does, and exits with its first
/// argument, 0 without one.
const STARTS: &str = "#!/bin/sh\nclaude agents --json 2>/dev/null\nexit \"${1:-0}\"\n";

/// One run of the runner: how it ended, what it wrote, the pid it was started
/// as, and what it left in the temp folder.
struct Ran {
    code: Option<i32>,
    /// the signal it died by, and whether that left a core file
    signal: Option<(i32, bool)>,
    out: String,
    err: String,
    pid: u32,
    left: Vec<String>,
}

impl Ran {
    /// The value of the stand-in's `key=` line.
    fn said(&self, key: &str) -> &str {
        let line = self.out.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='));
        line.unwrap_or_else(|| panic!("no {key}= line in {:?}, stderr {:?}", self.out, self.err))
    }

    /// The guard's records on stderr, the runner's first, without their level.
    fn records(&self) -> Vec<&str> {
        self.err.lines().filter_map(|l| l.strip_prefix("claude-guard: error: ")).collect()
    }
}

/// The text of `rec` from `key=` to `end`, or to the end of the record.
fn field<'a>(rec: &'a str, key: &str, end: Option<&str>) -> &'a str {
    let from = rec.find(&format!(" {key}=")).unwrap_or_else(|| panic!("no {key}= in {rec:?}"));
    let rest = &rec[from + key.len() + 2..];
    end.and_then(|e| rest.find(e)).map_or(rest, |to| &rest[..to])
}

/// How long [`ended`] polls a child before it kills it.
const ENDED_FOR: Duration = Duration::from_secs(30);

/// How long [`appears`] polls for a file.
const APPEARS_FOR: Duration = Duration::from_secs(20);

/// How long [`release`] polls for a reader of a fifo.
const RELEASE_FOR: Duration = Duration::from_secs(20);

/// The signals [`a_signal_to_the_runner_waits_for_the_binary_and_its_log`] sends.
const TO_THE_RUNNER: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGHUP, libc::SIGINT];

// The row that starts this binary again waits for it through
// fake::rows_pass_handed, whose bound must outlast the row it runs: at or under
// it, it killed that binary before it could kill its runner, and left the runner
// and its folder (#1061). That row's longest run: for each signal a wait for the
// binary to start, one for its fifo, and one for the runner to end, the last
// also on the path where the release failed.
const _: () = {
    let one_signal = APPEARS_FOR.as_secs() + RELEASE_FOR.as_secs() + ENDED_FOR.as_secs();
    let signal_row = TO_THE_RUNNER.len() as u64 * one_signal;
    assert!(
        fake::HANDED_FOR.as_secs() > signal_row,
        "fake::HANDED_FOR must outlast the signal row's own waits"
    );
};

/// What `child` wrote and how it ended, polled for and never waited on for
/// good: one still running after [`ENDED_FOR`] is killed and the row fails. A
/// runner that sent itself a signal that stops would hold its row, and cargo,
/// for good.
fn ended(mut child: std::process::Child, what: &str) -> std::process::Output {
    for tries in 0.. {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if tries == ENDED_FOR.as_millis() / 5 {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("{what} had not ended after {} s and was killed", ENDED_FOR.as_secs());
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    child.wait_with_output().unwrap()
}

/// The signals the rows send to the runner or have a stand-in send itself, each
/// at its default and unblocked wherever a runner starts ([`fake::at_default`],
/// #1044). KILL can be neither ignored nor blocked.
const SENT: [libc::c_int; 7] = [
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGUSR1,
    libc::SIGABRT,
    libc::SIGSEGV,
];

struct Rig(Scratch);

impl Rig {
    /// A folder of this row's own, with an empty temp folder and the rig's `claude`.
    fn new(tag: &str) -> Rig {
        let name = format!("cockpit-claudeguard-{tag}-{}", std::process::id());
        let s = Scratch::fresh(std::env::temp_dir().join(name));
        std::fs::create_dir_all(s.join("tmp")).unwrap();
        std::fs::create_dir_all(s.join("own")).unwrap();
        fake::write_exec(&s.join("own/claude"), "#!/bin/sh\necho x >> \"$0.started\"\n");
        Rig(s)
    }

    /// The PATH a run starts with.
    fn path(&self) -> String {
        format!("{}:/bin:/usr/bin", self.0.join("own").display())
    }

    /// A stand-in at `rel` below the rig, the script `body`.
    fn binary(&self, rel: &str, body: &str) -> PathBuf {
        let exe = self.0.join(rel);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fake::write_exec(&exe, body);
        exe
    }

    /// How often the rig's own `claude` was started: the one after the guard's.
    fn own_starts(&self) -> usize {
        std::fs::read_to_string(self.0.join("own/claude.started")).map_or(0, |s| s.lines().count())
    }

    fn command(&self) -> Command {
        self.command_of(Path::new(RUNNER))
    }

    /// The rig's environment for `program`, the runner or a copy of it, with
    /// the signals of [`SENT`] at their default.
    fn command_of(&self, program: &Path) -> Command {
        let mut c = Command::new(program);
        c.env_clear().env("PATH", self.path()).env("TMPDIR", self.0.join("tmp"));
        c.env("RUNNER", RUNNER).stdin(Stdio::null());
        fake::at_default(&mut c, &SENT);
        c
    }

    fn run(&self, exe: &Path, args: &[&str]) -> Ran {
        let mut c = self.command();
        self.ran(c.arg(exe).args(args))
    }

    fn ran(&self, c: &mut Command) -> Ran {
        let child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let pid = child.id();
        let o = ended(child, "the runner");
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        let left = std::fs::read_dir(self.0.join("tmp")).map_or(vec![], |d| {
            d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()
        });
        Ran {
            code: o.status.code(),
            signal: o.status.signal().map(|s| (s, o.status.core_dumped())),
            out: text(&o.stdout),
            err: text(&o.stderr),
            pid,
            left,
        }
    }
}

/// The folder the runner made for `ran`: under the rig's temp folder, by its name.
fn guard_dir(r: &Rig, ran: &Ran) -> PathBuf {
    let dir = Path::new(ran.said("claude")).parent().unwrap().to_path_buf();
    assert_eq!(dir.parent(), Some(r.0.join("tmp").as_path()), "{dir:?}");
    let name = dir.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("cockpit-claude-guard."), "{name}");
    dir
}

/// What cargo starts through the runner, and whether it is a test binary:
/// (row, the path below the target folder, the arguments, guarded).
const RULE: [(&str, &str, &[&str], bool); 15] = [
    ("cargo test", TEST, &["--quiet"], true),
    ("cargo test --release", "release/deps/t-0123456789abcdef", &["--quiet"], true),
    ("an example built as a test", "debug/examples/ev-0123456789abcdef", &[], true),
    ("cargo test --doc, cargo 1.92", "rustdoctestAb12Cd/rust_out", &[], true),
    ("cargo test -- --bench --test", TEST, &["--bench", "--test"], true),
    ("cargo test -- --test --bench", TEST, &["--test", "--bench"], true),
    ("cargo run", "debug/cockpit-tui", &["--quiet"], false),
    ("cargo run, target below a deps/", "deps/target/debug/cockpit-tui", &[], false),
    ("cargo run, a binary named deps", "debug/deps", &["--quiet"], false),
    ("cargo run --example", "debug/examples/panel_eval", &["--quiet"], false),
    ("an example with a dash in its name", "debug/examples/panel-eval", &[], false),
    ("an example ending in 15 hex", "debug/examples/e-0123456789abcde", &[], false),
    (
        "an example ending in 16, one no hex",
        "debug/examples/e-0123456789abcdeg",
        &[],
        false,
    ),
    ("cargo bench", "release/deps/t-0123456789abcdef", &["--bench"], false),
    (
        "cargo bench -- name",
        "release/deps/t-0123456789abcdef",
        &["name", "--bench"],
        false,
    ),
];

/// A stand-in that leaves a file beside itself, so a row can hold it never ran.
const MARKS: &str = "#!/bin/sh\necho x > \"$0.ran\"\n";

/// A copy of the runner beside a copy of the stub at mode 0644. `cp` gives
/// each guard copy that mode less the umask, and a PATH search skips a file it
/// cannot run and starts the next `claude` or `gh` (#1351).
fn runner_beside_a_stub_without_x(r: &Rig) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let runner = r.binary("plain/runner", &std::fs::read_to_string(RUNNER).unwrap());
    let stub = r.0.join("plain/claude");
    std::fs::write(&stub, std::fs::read_to_string(STUB).unwrap()).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o644)).unwrap();
    runner
}

/// The number in a record's `claude [n]`.
fn nth(argv: &str) -> u32 {
    let n = argv.strip_prefix("claude [").and_then(|a| a.strip_suffix(']'));
    n.and_then(|n| n.parse().ok()).unwrap_or_else(|| panic!("a torn line: {argv:?}"))
}

/// A stand-in that starts `claude` and then dies by the signal named in its
/// first argument, as a test binary that aborts does. It leaves no core file.
const DIES: &str = "#!/bin/sh\nulimit -c 0\nclaude agents --json 2>/dev/null\nkill -s \"$1\" $$\n";

/// Why a box cannot hold the second half of the row below, or None: `pattern`
/// is its `core_pattern`, `hard` this user's hard core limit. Where the pattern
/// pipes cores to a program the kernel ignores a core limit (core(5)), so the
/// runner is dumped whatever it sets. Where the hard limit is 0 nothing is
/// dumped whatever it sets.
fn no_core_half_skipped(pattern: &str, hard: libc::rlim_t) -> Option<String> {
    if pattern.starts_with('|') {
        Some(format!(
            "core_pattern pipes cores to a program, which ignores a core limit: {}",
            pattern.trim()
        ))
    } else {
        (hard == 0).then(|| "this user's hard core limit is 0".to_string())
    }
}

/// The row above, as its skipped half names it in a run's log.
const CORE_ROW: &str = "claude_guard the_runner_that_dies_by_the_binarys_signal_leaves_no_core_file";

/// A stand-in that writes its pid to a file beside itself, then waits for a
/// line on the fifo beside itself, starts `claude` and exits with its first
/// argument, 0 without one.
const WAITS: &str = "#!/bin/sh\necho \"$TMUX_TMPDIR\" > \"$0.ct\"\necho $$ > \"$0.up\"\nread -r _ < \"$0.go\"\n\
                     claude late 2>/dev/null\nexit \"${1:-0}\"\n";

/// `signal` sent to the runner alone while its binary runs: how the runner
/// ended, whether the start the binary made afterwards was reported, and what
/// was left in the temp folder.
fn sent_to_the_runner(signal: i32) -> (Option<i32>, bool, usize) {
    let r = Rig::new(&format!("sent{signal}"));
    let (status, said, left) = signalled(&r, &mut r.command(), signal, &[]);
    let _ = ct_kept(&r);
    (status.signal(), said, left)
}

/// Whether the tmux folder the runner made for a [`WAITS`] stand-in of `r` was
/// still there after the run (#1066); a folder still there is removed, empty or
/// not, as this run made it, so a red run leaves nothing in /tmp.
fn ct_kept(r: &Rig) -> bool {
    let ct = std::fs::read_to_string(r.0.join(format!("{TEST}.ct"))).unwrap_or_default();
    let ct = PathBuf::from(ct.trim_end());
    let ours = ct.starts_with("/tmp") && ct.file_name().is_some_and(|n| n.to_string_lossy().starts_with("ct."));
    let kept = ours && ct.exists();
    if kept {
        drop(std::fs::remove_dir_all(&ct));
    }
    kept
}

/// `c`, a runner of the rig `r`, started on a [`WAITS`] stand-in handed `args`
/// and sent `signal` alone while the stand-in waits: how it ended, whether the
/// start the stand-in made afterwards was reported, and what was left in the
/// temp folder.
fn signalled(r: &Rig, c: &mut Command, signal: i32, args: &[&str]) -> (ExitStatus, bool, usize) {
    let exe = r.binary(TEST, WAITS);
    let (up, go) = (r.0.join(format!("{TEST}.up")), format!("{}.go", exe.display()));
    let fifo = std::ffi::CString::new(go.as_str()).unwrap();
    // SAFETY: `fifo` is a NUL-terminated path under the rig's folder.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    c.arg(&exe).args(args).stdout(Stdio::null()).stderr(Stdio::piped());
    let child = c.spawn().unwrap();
    appears(&up);
    // SAFETY: the pid of this row's own child, held and not yet waited for.
    assert_eq!(unsafe { libc::kill(child.id() as libc::pid_t, signal) }, 0);
    if let Err(e) = release(Path::new(&go)) {
        end_stand_in(&up, &exe);
        drop(ended(child, "the runner"));
        panic!("{e}");
    }
    let o = ended(child, "the runner");
    let said = String::from_utf8_lossy(&o.stderr).contains("argv=claude [late]");
    (o.status, said, std::fs::read_dir(r.0.join("tmp")).unwrap().count())
}

/// [`WAITS`], and a file beside itself once it has ended: nobody waits for a
/// binary whose runner was killed.
const OUTLIVES: &str = "#!/bin/sh\necho \"$TMUX_TMPDIR\" > \"$0.ct\"\necho $$ > \"$0.up\"\nread -r _ < \"$0.go\"\n\
                        claude late 2>/dev/null\necho x > \"$0.done\"\n";

/// One line into `fifo` for the binary that waits on it. The fifo is opened
/// without waiting, since a write to a fifo nobody reads would hold the row for
/// good. A binary writes that it runs before it opens the fifo, so the open is
/// tried again while it finds no reader (ENXIO), polled for [`RELEASE_FOR`],
/// and then fails (#997).
fn release(fifo: &Path) -> Result<(), String> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let polls = RELEASE_FOR.as_millis() / 10;
    for tries in 0.. {
        let open = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(fifo);
        match open {
            Ok(mut f) => return f.write_all(b"go\n").map_err(|e| format!("{}: {e}", fifo.display())),
            Err(e) if e.raw_os_error() == Some(libc::ENXIO) && tries < polls => {}
            Err(e) => return Err(format!("no binary waits on {}: {e}", fifo.display())),
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    unreachable!()
}

/// Ends the stand-in at `exe` once its row has failed, so a red run leaves no
/// binary blocked on its fifo. Its pid is the one it wrote to `up`, signalled
/// only where that process's command line still names `exe`.
fn end_stand_in(up: &Path, exe: &Path) {
    let pid = std::fs::read_to_string(up).ok().and_then(|s| s.trim().parse::<libc::pid_t>().ok());
    let Some(pid) = pid else { return };
    let args = match std::fs::read(format!("/proc/{pid}/cmdline")) {
        Ok(a) => String::from_utf8_lossy(&a).replace('\0', " "),
        Err(_) => String::new(),
    };
    if args.contains(&*exe.to_string_lossy()) {
        // SAFETY: a pid whose command line names this row's own stand-in.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
}

/// A stand-in that says it runs, then waits for a line on the fifo beside
/// itself and ends well.
const BLOCKS: &str = "#!/bin/sh\n: > \"$0.ran\"\nread -r _ < \"$0.go\"\n";

/// The file `ext` a stand-in at `exe` keeps beside itself.
fn sibling(exe: &Path, ext: &str) -> PathBuf {
    PathBuf::from(format!("{}.{ext}", exe.display()))
}

/// The stand-ins a row started, each ended by [`end_stand_in`] when this is
/// dropped, on every path of the row, a panic's too.
struct Started(Vec<PathBuf>);

impl Drop for Started {
    fn drop(&mut self) {
        self.0.iter().for_each(|exe| end_stand_in(&sibling(exe, "up"), exe));
    }
}

/// The stand-in `name` below the rig, [`BLOCKS`] on a fifo of its own, its pid
/// written beside it as soon as it is started. Returns once its script runs:
/// the command line of a process that has just been started may still be empty
/// for a moment after its exec (#997).
fn blocked(r: &Rig, name: &str, started: &mut Started) -> (PathBuf, std::process::Child) {
    let exe = r.binary(name, BLOCKS);
    let fifo = std::ffi::CString::new(sibling(&exe, "go").to_str().unwrap()).unwrap();
    // SAFETY: `fifo` is a NUL-terminated path under the rig's folder.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let child = Command::new(&exe).stdin(Stdio::null()).spawn().unwrap();
    started.0.push(exe.clone());
    std::fs::write(sibling(&exe, "up"), child.id().to_string()).unwrap();
    appears(&sibling(&exe, "ran"));
    (exe, child)
}

/// The fifo of a stand-in that waits on it, given its line when this is dropped
/// unless [`Unreleased::release`] gave it first. A row that fails before its
/// release, a panic's unwind, so ends its stand-in as a green row does, by the
/// line it waits for, and signals no pid (#1061).
struct Unreleased(Option<PathBuf>);

impl Unreleased {
    fn release(&mut self) -> Result<(), String> {
        release(&self.0.take().expect("released once"))
    }
}

impl Drop for Unreleased {
    fn drop(&mut self) {
        if let Some(fifo) = self.0.take() {
            drop(release(&fifo));
        }
    }
}

/// What `program` wrote to stdout, empty where it could not be run.
fn command_output(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).stdin(Stdio::null()).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// [`WAITS`] with a count between its pid file and its fifo, as a loaded box
/// puts time there.
const LATE: &str = "#!/bin/sh\necho $$ > \"$0.up\"\ni=0\nwhile [ $i -lt 100000 ]; do i=$((i + 1)); done\n\
                    read -r l < \"$0.go\"\necho \"$l\"\n";

/// Polled, never slept for: gives up after [`APPEARS_FOR`].
fn appears(file: &Path) {
    for tries in 0.. {
        if file.exists() {
            return;
        }
        assert!(tries < APPEARS_FOR.as_millis() / 10, "{} never appeared", file.display());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// The runner run by `shell` and killed by USR1, a signal it does not trap,
/// while its binary still waits. The binary then starts `claude`. Returns the
/// folders in the temp folder once the runner was gone, how often the rig's
/// own `claude`, the next on PATH, was started, and the log the guard's folder
/// holds at the end. None where `shell` is at none of `at`, with a line on the
/// real stderr that says which shell.
fn killed_under(shell: &str, at: [&str; 2], flags: &[&str]) -> Option<(usize, usize, String)> {
    use std::io::Write;
    let Some(sh) = at.into_iter().find(|p| Path::new(p).is_file()) else {
        let row = "a_runner_killed_by_a_signal_it_does_not_trap_leaves_the_stub_refusing";
        drop(writeln!(
            std::io::stderr(),
            "claude_guard {row}: SKIPPED under {shell}: no {shell} at {at:?}"
        ));
        return None;
    };
    let r = Rig::new(&format!("killed-{shell}"));
    Some(killed_in(&r, sh, flags, shell))
}

/// [`killed_under`]'s run in the rig `r`, the runner started by the shell at
/// `sh` with `flags`, `shell` naming it in a failed assert.
fn killed_in(r: &Rig, sh: &str, flags: &[&str], shell: &str) -> (usize, usize, String) {
    let exe = r.binary(TEST, OUTLIVES);
    let beside = |ext: &str| PathBuf::from(format!("{}.{ext}", exe.display()));
    let fifo = std::ffi::CString::new(beside("go").to_str().unwrap()).unwrap();
    // SAFETY: `fifo` is a NUL-terminated path under the rig's folder.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    // made after the rig, so dropped before the rig's folder goes
    let mut go = Unreleased(Some(beside("go")));
    let mut c = r.command_of(Path::new(sh));
    let child = c
        .args(flags)
        .arg(RUNNER)
        .arg(&exe)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    appears(&beside("up"));
    // SAFETY: the pid of this row's own child, held and not yet waited for.
    assert_eq!(unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGUSR1) }, 0);
    assert_eq!(ended(child, "the killed runner").status.signal(), Some(libc::SIGUSR1), "{shell}");
    let folders: Vec<PathBuf> = std::fs::read_dir(r.0.join("tmp")).unwrap().map(|e| e.unwrap().path()).collect();
    if let Err(e) = go.release() {
        end_stand_in(&beside("up"), &exe);
        panic!("{e}");
    }
    appears(&beside("done"));
    // The runner's tmux folder in /tmp stays too, empty: the same cost (#1066).
    // This row is its maker, so it removes it.
    let ct = PathBuf::from(std::fs::read_to_string(beside("ct")).unwrap().trim_end());
    assert_eq!(std::fs::remove_dir(&ct).map_err(|e| e.kind()), Ok(()), "{shell}: {ct:?}");
    let log = folders
        .first()
        .map(|f| std::fs::read_to_string(f.join("reached")).unwrap_or_default());
    (folders.len(), r.own_starts(), log.unwrap_or_default())
}

/// What the row below holds of a run: `switch` is COCKPIT_TEST_CLAUDE_GUARD,
/// `dir` the folder the runner says it made, `path` the PATH. Unset or 0, the
/// run is not one the guard was asked for: a binary started by hand, cargo
/// started outside the checkout, or the switch lifted. Else the first `claude`
/// on PATH is the one in that folder.
fn behind_the_guard(switch: Option<&str>, dir: Option<&Path>, path: &OsStr) -> Result<(), String> {
    if matches!(switch, None | Some("0")) {
        return Ok(());
    }
    let first = dir.filter(|d| d.is_absolute()).map(|d| fake::rigs_claude(path, d));
    if matches!(first, Some(Ok(_))) {
        return Ok(());
    }
    Err(format!("the guard's claude is not first on PATH ({first:?}, folder {dir:?})"))
}

/// The line that names the runner under each target's key in the repo's cargo config.
const RUNNER_LINE: &str = "runner = \"tui/tests/claude-guard/runner\"";

/// What the row below says once it has failed: `found` is what
/// [`behind_the_guard`] found. Choosing the words is a diagnosis and no rule.
/// Where `target`, the one these tests were built for, has no key of its own in
/// `config`, the repo's cargo config, no runner ran, and the words are the two
/// lines to add. Where it has one, or either of the two could not be read,
/// another runner took the repo's place.
fn why_no_guard(found: &str, target: Option<&str>, config: Option<&str>) -> String {
    let lift = "or set COCKPIT_TEST_CLAUDE_GUARD=0, which runs the tests with no guard, so that one of them may \
                start your own claude (docs/contributing/testing.md)";
    let keyed = |t: &str, c: &str| c.lines().any(|l| l.trim() == format!("[target.{t}]"));
    match target.zip(config).filter(|(t, c)| !keyed(t, c)) {
        Some((t, _)) => format!(
            "COCKPIT_TEST_CLAUDE_GUARD is set and {found}: the target these tests were built for, {t}, has no \
             runner in the repo's .cargo/config.toml, so no test binary is guarded here (#973). Add \
             there\n[target.{t}]\n{RUNNER_LINE}\n{lift}."
        ),
        None => format!(
            "COCKPIT_TEST_CLAUDE_GUARD is set and {found}: another cargo runner took the place of the repo's \
             (.cargo/config.toml, #973). End yours with `exec {RUNNER} \"$@\"`, {lift}."
        ),
    }
}

/// Where cargo built the binary at `exe`, `<above>/<profile>/deps/<binary>`:
/// the target folder, and the triple when cargo was given `--target`. Read by
/// `.rustc_info.json`, the file cargo keeps its rustc's details in. cargo 1.88
/// and 1.92 write it into the target folder in all four layouts measured (a
/// plain build and a `--target` one, each into a folder cargo made and into one
/// made before) and never into the triple's folder: in `<above>` it is a plain
/// build, in the folder above that a `--target` one (#997). `CACHEDIR.TAG` was
/// read before and cannot tell the four apart. The file is cargo's own and no
/// documented contract. None where neither folder holds it: a binary started
/// by hand, `CARGO_CACHE_RUSTC_INFO=0`, or a cargo that no longer writes it.
/// Then [`built_for`] asks rustc, and [`plain_target`] has none, so the rows
/// that need it print their SKIPPED line. It only chooses words and skips: no
/// row that fails without the guard reads it.
fn built_into(exe: &Path) -> Option<(PathBuf, Option<String>)> {
    let above = exe.parent()?.parent()?.parent()?;
    let made = |d: &Path| d.join(".rustc_info.json").is_file();
    if made(above) {
        return Some((above.to_path_buf(), None));
    }
    let root = above.parent().filter(|r| made(r))?;
    Some((root.to_path_buf(), Some(above.file_name()?.to_string_lossy().into_owned())))
}

/// The target the binary at `exe` was built for: the triple of a `--target`
/// build, and else the one `host` names. None where neither can be read.
fn built_for(exe: &Path, host: impl FnOnce() -> Option<String>) -> Option<String> {
    match built_into(exe) {
        Some((_, Some(triple))) => Some(triple),
        _ => host(),
    }
}

/// The host `rustc -vV` names.
fn rustc_host() -> Option<String> {
    let out = Command::new("rustc").arg("-vV").stdin(Stdio::null()).output().ok()?;
    let said = String::from_utf8_lossy(&out.stdout);
    said.lines().find_map(|l| l.strip_prefix("host: ")).map(str::to_string)
}

/// This binary's own run. The repo's config sets the switch for every cargo
/// started inside the checkout, and `make tui-test` sets it too, so a run with
/// no guard fails here: under a runner of the developer's own that replaced
/// the repo's, and on a target the repo's config has no key for.
#[test]
fn this_run_is_behind_the_guard_where_one_was_asked_for() {
    let var = |k: &str| std::env::var_os(k);
    let (switch, dir) = (var("COCKPIT_TEST_CLAUDE_GUARD"), var("COCKPIT_TEST_CLAUDE_GUARD_DIR"));
    let switch = switch.as_deref().map(|s| s.to_string_lossy());
    let held = behind_the_guard(switch.as_deref(), dir.as_deref().map(Path::new), &var("PATH").unwrap_or_default());
    if let Err(found) = held {
        let config = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../.cargo/config.toml"));
        let target = std::env::current_exe().ok().and_then(|exe| built_for(&exe, rustc_host));
        panic!("{}", why_no_guard(&found, target.as_deref(), config.ok().as_deref()));
    }
}

/// A cargo config with a key for one target, as the repo's has four.
const KEYED: &str = "[env]\nA = \"1\"\n\n[target.x86_64-unknown-linux-gnu]\nrunner = \"r\"\n";

/// What the child half below writes, with the switch as it found it.
const SWITCH_IS: &str = "the-switch-is=";

/// The target folder a plain `cargo test` built the binary at `exe` into,
/// which a second cargo started here finds built: `<target>/debug/deps/<binary>`,
/// by [`built_into`]. None for a binary started by hand or built another way
/// (`--release`, `--target`), where that cargo would build the crate again.
fn plain_target(exe: &Path) -> Option<PathBuf> {
    exe.parent().filter(|d| d.ends_with("debug/deps"))?;
    match built_into(exe)? {
        (target, None) => Some(target),
        (_, Some(_)) => None,
    }
}

/// The triple of a `--target` build in [`LAYOUTS`], its folder's tag and its binary.
const RV: &str = "riscv64gc-unknown-linux-gnu";
const RV_TAG: &str = "riscv64gc-unknown-linux-gnu/CACHEDIR.TAG";
const RV_EXE: &str = "riscv64gc-unknown-linux-gnu/debug/deps/c";
const TAG: &str = "CACHEDIR.TAG";
const INFO: &str = ".rustc_info.json";

/// A target folder as cargo 1.88 and 1.92 left it (#997): (row, the files in it,
/// the binary below it, [`built_for`] with `host` as the host, [`plain_target`]).
type Layout = (
    &'static str,
    &'static [&'static str],
    &'static str,
    &'static str,
    Option<&'static str>,
);

/// `CACHEDIR.TAG` is in the folder cargo made and in a `--target` build's
/// triple folder, and in neither when the folder was made before cargo ran.
const LAYOUTS: [Layout; 7] = [
    ("plain, a folder cargo made", &[TAG, INFO], "debug/deps/c", "host", Some("")),
    ("plain, a folder made before", &[INFO], "debug/deps/c", "host", Some("")),
    ("--target, a folder cargo made", &[TAG, INFO, RV_TAG], RV_EXE, RV, None),
    ("--target, a folder made before", &[INFO, RV_TAG], RV_EXE, RV, None),
    ("plain --release", &[TAG, INFO], "release/deps/c", "host", None),
    ("no .rustc_info.json, plain", &[TAG], "debug/deps/c", "host", None),
    ("no .rustc_info.json, --target", &[TAG, RV_TAG], RV_EXE, "host", None),
];

/// A developer's own runner under a `cfg(..)` key, as one of their configs may
/// hold. `cfg(not(any()))` holds on every target, and is a spelling
/// no config holds. cargo merges two tables of one name and this one wins, so
/// a repo key under this exact spelling is the one this row cannot see. Under
/// any other cfg key, `cfg(all())` and `cfg(unix)` among them, the two clash and
/// the row is red (#997). The runner must run the binary it is handed, as `env`
/// does: on a target with no key of the repo's this key is the one that
/// applies, and a runner that failed the binary would turn this row red there
/// too, with no words of its own, and keep it red with the switch at 0 that the
/// guard's row offers (#973).
const OTHER_CFG_RUNNER: &str = "target.'cfg(not(any()))'.runner='env'";

/// A cargo of `row`'s own, started in the checkout with `config` added to its
/// arguments, runs this binary's `switch_child`, which must pass with the
/// switch at 1. It finds the crate built in the target folder this binary came
/// from. Skipped, with a line on the real stderr, where no cargo started this
/// binary or it was not built the plain way.
fn a_second_cargo_runs_switch_child(row: &str, config: &[&str]) {
    use std::io::Write;
    let target = std::env::current_exe().ok().and_then(|exe| plain_target(&exe));
    let (Some(cargo), Some(target)) = (std::env::var_os("CARGO"), target) else {
        let why = "no cargo started this binary, or it was not built by a plain cargo test";
        return drop(writeln!(std::io::stderr(), "claude_guard {row}: SKIPPED: {why}"));
    };
    let mut c = Command::new(cargo);
    c.args(["test", "--locked", "--test", "claude_guard", "--target-dir"]).arg(target);
    c.args(config)
        .args(["--", "--exact", "switch_child", "--nocapture"])
        .current_dir(env!("CARGO_MANIFEST_DIR"));
    c.env_remove("COCKPIT_TEST_CLAUDE_GUARD").env("CLAUDE_GUARD_SWITCH_CHILD", "1");
    let child = c
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let out = ended(
        child,
        "the second cargo (a build lock another cargo in the checkout holds, or a rebuild)",
    );
    let said = String::from_utf8_lossy(&out.stderr);
    let switch: Vec<&str> = said.lines().filter_map(|l| l.strip_prefix(SWITCH_IS)).collect();
    assert_eq!(
        (out.status.code(), switch.as_slice()),
        (Some(0), ["Some(\"1\")"].as_slice()),
        "{said}"
    );
}

/// The guard's `claude` as the runner places it: a copy in `dir`, with the
/// runner's file beside it when `log` is set. Started by its full path.
fn stub(dir: &Path, log: bool, args: &[&str]) -> std::process::Output {
    fake::write_exec(&dir.join("claude"), &std::fs::read_to_string(STUB).unwrap());
    if log {
        std::fs::write(dir.join("reached"), "").unwrap();
    }
    Command::new(dir.join("claude")).args(args).stdin(Stdio::null()).output().unwrap()
}

// --- gh, refused beside claude (#1346) ---
//
// The panel starts `gh` by PATH to read PRs, issues and CI (#1000). A test that
// reached the developer's gh would call GitHub with their login.

/// A stand-in that starts `gh pr list` by PATH, takes the refusal as the
/// product does, and exits 0.
const STARTS_GH: &str = "#!/bin/sh\ngh pr list 2>/dev/null\nexit 0\n";

/// The runner's line for a binary that started `program`, without its level.
fn started_line(program: &str, exe: &Path) -> String {
    format!(
        "a test started {program}, not its rig's own stub (docs/contributing/testing.md) binary={}",
        exe.display()
    )
}

/// A rig whose own folder, after the guard's on PATH, also holds a `gh` that
/// counts its starts.
fn gh_rig(tag: &str) -> Rig {
    let r = Rig::new(tag);
    fake::write_exec(&r.0.join("own/gh"), "#!/bin/sh\necho x >> \"$0.started\"\n");
    r
}

/// How often the counter at `rel` below the rig was started.
fn starts_of(r: &Rig, rel: &str) -> usize {
    std::fs::read_to_string(r.0.join(format!("{rel}.started"))).map_or(0, |s| s.lines().count())
}

// --- the caller's tmux session, cleared for a test binary (#1066) ---

/// A stand-in that says what of tmux it runs with, one `key=value` a line.
const TMUX_SAYS: &str = "#!/bin/sh\necho \"tmux=${TMUX-unset}\"\necho \"pane=${TMUX_PANE-unset}\"\n\
                         echo \"plugin=${TMUX_COCKPIT_DIR-unset}\"\necho \"tmpdir=${TMUX_TMPDIR-unset}\"\n\
                         [ -d \"${TMUX_TMPDIR-}\" ] && echo isdir=yes || echo isdir=no\n\
                         echo \"mode=$(ls -ld \"${TMUX_TMPDIR-}\" 2>/dev/null | cut -c1-10)\"\n";

/// A folder of this row's own on a short path, for a row that starts a tmux
/// server: a socket's path fails past 107 bytes, and a rig's folder takes about
/// 30 of them before the runner's folder and tmux's own add theirs.
fn short(tag: &str) -> Scratch {
    Scratch::fresh(std::env::temp_dir().join(format!("cg{tag}{}", std::process::id())))
}

/// The folder that holds the `tmux` this process would start, for a rig's PATH,
/// which holds only /bin and /usr/bin. `None` with no tmux on PATH.
fn tmux_dir() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find(|d| d.join("tmux").is_file())
}

/// A stand-in that leaves a file in its tmux folder where tmux would put a socket,
/// says the folder, starts `claude` where its second argument says so, and exits
/// with its first argument, 0 without one.
const LEAVES: &str = "#!/bin/sh\nmkdir \"$TMUX_TMPDIR/tmux-0\" && : > \"$TMUX_TMPDIR/tmux-0/left\"\n\
                      echo \"tmpdir=$TMUX_TMPDIR\"\n[ \"$2\" = claude ] && claude late 2>/dev/null\n\
                      exit \"${1:-0}\"\n";

/// The helpers' tmux refusal for `why` and `risk`, word for word as a reader
/// sees it (#1066): its three lines, the two commands copy-ready, the binary's
/// path in single quotes. Its path here holds no quote.
fn tmux_refused(why: &str, risk: &str, exe: &Path) -> String {
    let cleared = "d=$(mktemp -d) && env -u TMUX -u TMUX_PANE -u TMUX_COCKPIT_DIR -u COCKPIT_LOG \
                   -u XDG_CACHE_HOME -u XDG_STATE_HOME TMUX_TMPDIR=\"$d\"";
    format!(
        "tmux refused (#1066): {why}. {risk}\n\
         Run make tui-test from the checkout: it clears these on the four targets \
         .cargo/config.toml names (another: #1090). Or, in tui/: {cleared} cargo test\n\
         This binary alone: {cleared} '{}'",
        exe.display()
    )
}

/// This test binary for [`the_refusals_command_for_the_binary_runs_it`]: itself for
/// `""`, else a copy in `<tmp>/<folder>/` that a `cp` child writes (`fake::copy_exec`),
/// so the copy's own path is the one its refusal prints.
fn pasted_copy(tmp: &Scratch, folder: &str) -> PathBuf {
    let me = std::env::current_exe().unwrap();
    if folder.is_empty() {
        return me;
    }
    let exe = tmp.join(folder).join(me.file_name().unwrap());
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fake::copy_exec(&me, &exe);
    exe
}

/// The list variable `make tui-test-clean` hands the runner (#1066).
const CT_LIST: &str = "COCKPIT_TEST_CLEAN_RUN_CT_LIST";

/// A stand-in that says its tmux folder and exits with its first argument.
const SAYS_CT: &str = "#!/bin/sh\necho \"tmpdir=$TMUX_TMPDIR\"\nexit \"${1:-0}\"\n";

/// `tests/clean-run.sh`, which `make tui-test-clean` is.
const CLEAN_RUN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/clean-run.sh");
