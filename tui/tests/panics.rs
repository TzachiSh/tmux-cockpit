//! #2119: a panic outside a hook plugin still ends `cockpit-tui` by SIGABRT, as `panic = "abort"`
//! ended it, now that the release profile unwinds. These run the binary cargo builds for the tests,
//! which unwinds as release does, so a panic here dies by the start hook's abort or not at all.
//! Each child runs with no core file. Two rows pin that a failed stderr write is no panic: the
//! line is dropped and the exit code stays (#2165). The last row reads the sources: one module
//! alone sets the panic hook (#2125).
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

/// #2125: one module alone sets the process's panic hook, tui/src/panics.rs. Between a `take_hook`
/// and a `set_hook` std's default hook is in while other threads run, and a panic on one of them
/// there would end that thread alone. A screen gives its cleanup to `panics::on_panic` instead.
/// The want holds panics.rs itself, so a match that finds nothing fails too.
#[test]
fn only_the_panics_module_takes_or_sets_the_panic_hook() {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                if text.contains("take_hook(") || text.contains("set_hook(") {
                    out.push(p);
                }
            }
        }
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    walk(&src, &mut found);
    let mut found: Vec<String> = found.iter().map(|p| p.strip_prefix(&src).unwrap().display().to_string()).collect();
    found.sort();
    assert_eq!(
        found,
        ["panics.rs"],
        "the files under {} that take or set the panic hook",
        src.display()
    );
}
