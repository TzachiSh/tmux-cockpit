//! #2156: a reader that closes stdout before `cockpit-tui` prints ends a printing verb with exit 0
//! and nothing on stderr, as ripgrep and bat end. `println!` panicked there, and the panic hook
//! turned that panic into SIGABRT. Any other failed write says `cockpit-tui: cannot print: <error>`
//! on stderr and exits 1. Each child runs with no core file, so an abort leaves none.
use std::fs::File;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, ExitStatus, Stdio};

/// `cockpit-tui <args>` with `stdout` as its stdout, stdin empty, stderr piped and no core file:
/// its exit status and what it wrote on stderr.
fn run(args: &[&str], stdout: Stdio) -> (ExitStatus, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
    c.args(args).stdin(Stdio::null()).stdout(stdout).stderr(Stdio::piped());
    // SAFETY: setrlimit reads one struct and is async-signal-safe. No core file for an abort.
    unsafe {
        c.pre_exec(|| {
            libc::setrlimit(libc::RLIMIT_CORE, &libc::rlimit { rlim_cur: 0, rlim_max: 0 });
            Ok(())
        })
    };
    let o = c.output().unwrap();
    (o.status, String::from_utf8_lossy(&o.stderr).into_owned())
}

/// `cockpit-tui <args>` on a pipe whose read end is closed before the spawn, so its first write
/// to stdout fails with EPIPE: std ignores SIGPIPE before main. It wants no signal, exit 0 and
/// nothing on stderr.
fn gone_reader(args: &[&str]) {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let (status, err) = run(args, writer.into());
    assert_eq!(status.signal(), None, "{status:?} {err}");
    assert_eq!(status.code(), Some(0), "{err}");
    assert!(err.is_empty(), "{err}");
}

#[test]
fn a_gone_reader_ends_version_with_exit_0_and_nothing_on_stderr() {
    gone_reader(&["--version"]);
}

#[test]
fn a_gone_reader_ends_help_with_exit_0_and_nothing_on_stderr() {
    gone_reader(&["--help"]);
}

/// `git-flags`, a verb of the library's `data::gitsafe`: it prints git's safe flags, one a line,
/// from a constant, and reads no tmux, no HOME and no file.
#[test]
fn a_gone_reader_ends_git_flags_with_exit_0_and_nothing_on_stderr() {
    gone_reader(&["git-flags"]);
}

/// `/dev/full`, where every write fails with ENOSPC: no gone reader, so the line says why and the
/// exit is 1, with no signal.
#[test]
fn a_full_stdout_ends_version_with_exit_1_and_the_cannot_print_line() {
    let full = File::options().write(true).open("/dev/full").unwrap();
    let (status, err) = run(&["--version"], full.into());
    assert_eq!(status.signal(), None, "{status:?} {err}");
    assert_eq!(status.code(), Some(1), "{err}");
    assert!(err.starts_with("cockpit-tui: cannot print: "), "{err}");
}
