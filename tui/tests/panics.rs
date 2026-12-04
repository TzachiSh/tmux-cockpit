//! #2119: a panic still ends `cockpit-tui` by SIGABRT, as `panic = "abort"` ended it, now that
//! the release profile unwinds. These run the binary cargo builds for the tests, which unwinds as
//! release does, so a panic here dies by the start hook's abort or not at all. Each child runs with
//! no core file.
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, ExitStatus, Stdio};

/// `/dev/full`, where every write fails: `println!` and `eprintln!` panic on it, as their docs say.
fn full() -> File {
    OpenOptions::new().write(true).open("/dev/full").unwrap()
}

/// `cockpit-tui <args>`, stdin empty, stdout and stderr as given, with no core file: its exit
/// status and what it wrote on a piped stderr.
fn run(args: &[&OsStr], stdout: Stdio, stderr: Stdio) -> (ExitStatus, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
    c.args(args).stdin(Stdio::null()).stdout(stdout).stderr(stderr);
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

/// `--version` on a stdout that takes no write: `println!` panics on the main thread. The process
/// dies by SIGABRT after the message, where an unwind would end it with exit 101.
#[test]
fn a_panic_on_the_main_thread_ends_cockpit_tui_by_sigabrt_after_its_message() {
    let (status, err) = run(&[OsStr::new("--version")], full().into(), Stdio::piped());
    assert_eq!(status.signal(), Some(libc::SIGABRT), "{status:?} {err}");
    assert!(err.contains("panicked at"), "{err}");
    assert!(err.contains("failed printing to stdout"), "{err}");
}

/// `cockpit-tui hook` with an argument that is not UTF-8, on a stderr that takes no write: its
/// refusal's `eprintln!` panics before any verb runs. The process dies by SIGABRT, its message
/// lost on that stderr.
#[test]
fn a_panic_in_cockpit_tui_hook_before_its_verb_runs_ends_it_by_sigabrt() {
    let (status, _) = run(&[OsStr::new("hook"), OsStr::from_bytes(b"\xff")], Stdio::null(), full().into());
    assert_eq!(status.signal(), Some(libc::SIGABRT), "{status:?}");
}
