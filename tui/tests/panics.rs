//! #2119: a panic outside a hook plugin still ends `cockpit-tui` by SIGABRT, as `panic = "abort"`
//! ended it, now that the release profile unwinds. These run the binary cargo builds for the tests,
//! which unwinds as release does, so a panic here dies by the start hook's abort or not at all.
//! Each child runs with no core file. Two rows pin that a failed stderr write is no panic: the
//! line is dropped and the exit code stays (#2165). Two more pin it for a terminal restore that
//! fails on the info screen's hangup watch (#2170). The last three rows read the sources: one
//! module alone sets the panic hook (#2125), one alone names ratatui's CrosstermBackend (#2176),
//! and one alone leaves raw mode or the alternate screen, beside push.rs's signal handler (#2181).
mod fake;

use cockpit_tui::hook::ABI;
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

/// `/dev/full`, where every write fails with ENOSPC.
fn full() -> File {
    OpenOptions::new().write(true).open("/dev/full").unwrap()
}

/// `cockpit-tui <args>` with stdin empty.
fn tui<S: AsRef<OsStr>>(args: &[S]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
    c.args(args).stdin(Stdio::null());
    c
}

/// `c` run with stdout and stderr as given and no core file: its exit status and what it wrote on
/// a piped stderr.
fn run(mut c: Command, stdout: Stdio, stderr: Stdio) -> (ExitStatus, String) {
    c.stdout(stdout).stderr(stderr);
    // SAFETY: setrlimit reads one struct and is async-signal-safe. No core file for an abort that
    // is meant.
    unsafe {
        c.pre_exec(|| {
            libc::setrlimit(libc::RLIMIT_CORE, &libc::rlimit { rlim_cur: 0, rlim_max: 0 });
            Ok(())
        })
    };
    let o = c.output().unwrap();
    (o.status, String::from_utf8_lossy(&o.stderr).into_owned())
}

/// An argument that is not UTF-8 is refused before any subcommand runs, with exit 2. On a stderr
/// that takes no write the refusal's line is dropped (out::err_line): the exit stays 2 and no
/// signal ends the process.
#[test]
fn a_refused_argument_on_a_full_stderr_exits_2_with_no_signal() {
    let (status, _) = run(tui(&[OsStr::from_bytes(b"\xff")]), Stdio::null(), full().into());
    assert_eq!(status.signal(), None, "{status:?}");
    assert_eq!(status.code(), Some(2), "{status:?}");
}

/// The same refusal on a stderr pipe whose read end is closed before the spawn, so the write fails
/// with EPIPE: std ignores SIGPIPE before main. The exit stays 2 and no signal ends the process.
#[test]
fn a_refused_argument_on_a_stderr_whose_reader_has_gone_exits_2_with_no_signal() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let (status, _) = run(tui(&[OsStr::from_bytes(b"\xff")]), Stdio::null(), writer.into());
    assert_eq!(status.signal(), None, "{status:?}");
    assert_eq!(status.code(), Some(2), "{status:?}");
}

/// A stand-in tmux that holds its caller while that process lives, at most 10 s: `$PPID` stays
/// in /proc until the test reaps it. It then exits 1, so a hangup watch that never fires ends in a
/// red exit 1, not a hang.
const HELD: &str = "i=0\nwhile [ -d /proc/$PPID ] && [ $i -lt 200 ]; do sleep 0.05; i=$((i + 1)); done\nexit 1\n";

/// `cockpit-tui info %1` whose terminal hangs up at once, with stdout on /dev/full and stderr as
/// given: its exit status and what it wrote on a piped stderr. stdin is a pipe whose writer is
/// dropped before the spawn, so the hangup watch (`backend::exit_on_hangup`) sees POLLHUP at
/// once, and the restore it runs fails on the full stdout. In a session of its own, /dev/tty names
/// no terminal and the watch reads stdin. COCKPIT_TMUX is [`HELD`], so the main thread waits in
/// its first tmux call (`Theme::load`, with NO_COLOR removed) and the watch is the only way out.
/// The stand-in is not named tmux, so the tmux guard lets it run.
fn hangup(name: &str, stderr: Stdio) -> (ExitStatus, String) {
    let s = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-hangup-{name}-{}", std::process::id())));
    let held = s.join("held");
    fake::stub_tmux(&held, HELD);
    let (reader, writer) = std::io::pipe().unwrap();
    drop(writer);
    let mut c = tui(&["info", "%1"]);
    c.stdin(reader)
        .env("COCKPIT_TMUX", held)
        .env_remove("NO_COLOR")
        .env_remove("COCKPIT_LOG");
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        c.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        })
    };
    run(c, full().into(), stderr)
}

/// #2170: the info screen's hangup watch restores the terminal and exits 0. Its restore fails on
/// the full stdout and the line that says so fails on the full stderr. The line is dropped
/// (`out::err_line`), so no panic ends the process: exit 0 and no signal.
#[test]
fn a_hangup_whose_restore_fails_on_a_full_stderr_exits_0_with_no_signal() {
    let (status, _) = hangup("full", full().into());
    assert_eq!(status.signal(), None, "{status:?}");
    assert_eq!(status.code(), Some(0), "{status:?}");
}

/// The same hangup with a stderr that takes the write: the failed restore says why in the crate's
/// own words, and the exit stays 0.
#[test]
fn a_hangup_whose_restore_fails_says_why_on_stderr_and_exits_0() {
    let (status, err) = hangup("said", Stdio::piped());
    assert_eq!(status.code(), Some(0), "{status:?} {err}");
    assert!(err.starts_with("cockpit-tui: cannot restore the terminal: "), "{err}");
}

/// A hook verb's own code panics. `sub-start` reads its payload on a thread, and
/// `std::thread::spawn` "Panics if the OS fails to create a thread". `RUST_MIN_STACK` sizes that
/// thread's stack, and 2^60 bytes is past any user address space, so no stack can be mapped. The
/// process dies by SIGABRT after std's message, where an unwind would end it with exit 101. The
/// message's own text is std's and not pinned. The same call without `RUST_MIN_STACK` exits 0, so
/// the panic is that thread's. The verb writes nothing for an empty payload, and its state folder
/// is one nobody makes.
#[test]
fn a_panic_in_a_hook_verb_ends_cockpit_tui_by_sigabrt_after_its_message() {
    let abi = ABI.to_string();
    let state = std::env::temp_dir().join(format!("cockpit-panics-{}", std::process::id()));
    let verb = |stack: Option<&str>| {
        let mut c = tui(&["hook", "--abi", abi.as_str(), "sub-start"]);
        c.env("XDG_STATE_HOME", &state).env_remove("TMUX").env_remove("TMUX_PANE");
        if let Some(s) = stack {
            c.env("RUST_MIN_STACK", s);
        }
        run(c, Stdio::null(), Stdio::piped())
    };
    let (status, err) = verb(None);
    assert_eq!(status.code(), Some(0), "the control: {status:?} {err}");
    let (status, err) = verb(Some(&(1u64 << 60).to_string()));
    assert_eq!(status.signal(), Some(libc::SIGABRT), "{status:?} {err}");
    assert!(err.contains("panicked at"), "{err}");
}

/// The .rs files under tui/src whose text holds any of `needles`, each as its path below tui/src,
/// sorted.
fn src_files_naming(needles: &[&str]) -> Vec<String> {
    fn walk(d: &Path, needles: &[&str], out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, needles, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                if needles.iter().any(|n| text.contains(n)) {
                    out.push(p);
                }
            }
        }
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    walk(&src, needles, &mut found);
    let mut found: Vec<String> = found.iter().map(|p| p.strip_prefix(&src).unwrap().display().to_string()).collect();
    found.sort();
    found
}

/// #2125: one module alone sets the process's panic hook, tui/src/panics.rs. Between a `take_hook`
/// and a `set_hook` std's default hook is in while other threads run, and a panic on one of them
/// there would end that thread alone. A screen gives its cleanup to `panics::on_panic` instead.
/// The want holds panics.rs itself, so a match that finds nothing fails too.
#[test]
fn only_the_panics_module_takes_or_sets_the_panic_hook() {
    assert_eq!(
        src_files_naming(&["take_hook(", "set_hook("]),
        ["panics.rs"],
        "the files under tui/src that take or set the panic hook"
    );
}

/// #2176: one module alone names ratatui's CrosstermBackend, tui/src/backend.rs, where
/// `WideCellBackend` wraps it. That backend's cursor show writes its own failure and returns
/// `Ok`, so ratatui-core's `Terminal` drop never prints one with std's eprintln macro, which
/// panics on a failed stderr. A terminal over CrosstermBackend itself would print it again. The
/// lint cannot hold this rule: the wrapper's own use is an exception, and the forbid in
/// tui/Cargo.toml allows none. It matches text, so a comment that names the type in another file
/// fails it as well. The want holds backend.rs itself, so a match that finds nothing fails too.
#[test]
fn only_the_backend_module_names_crossterms_backend() {
    assert_eq!(
        src_files_naming(&["CrosstermBackend"]),
        ["backend.rs"],
        "the files under tui/src that name CrosstermBackend"
    );
}

/// #2181: one module alone leaves raw mode or the alternate screen, tui/src/backend.rs, whose
/// `restore` is the one terminal restore of every screen. push.rs is the other: its signal handler
/// puts the saved termios back with async-signal-safe calls only. A second restore would be a
/// second rule for the order, the writer and what a failure says. The lint cannot hold this rule:
/// the restore calls crossterm's functions, and the forbid in tui/Cargo.toml allows no exception.
/// It matches text, so a comment that names one of them in another file fails it, and a raw write
/// of the escape with no raw-mode reset passes it. The want holds both files, so a match that finds
/// nothing fails too.
#[test]
fn only_the_backend_module_leaves_raw_mode_or_the_alternate_screen() {
    assert_eq!(
        src_files_naming(&["disable_raw_mode", "LeaveAlternateScreen", "try_restore", "tcsetattr"]),
        ["backend.rs", "push.rs"],
        "the files under tui/src that leave raw mode or the alternate screen"
    );
}
