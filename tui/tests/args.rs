//! #1860: `cockpit-tui` refuses an argument that is not UTF-8 by its place, before any subcommand
//! runs: one line that names the place and shows the argument with its bad bytes escaped, then
//! the usage `-h` prints, and exit 2. `std::env::args` panicked on one, with exit 101.
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Stdio};

/// `cockpit-tui <args...>`: its exit code, stdout and stderr.
fn run(args: &[&OsStr]) -> (Option<i32>, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (o.status.code(), text(&o.stdout), text(&o.stderr))
}

/// Refused with exit 2: `line` on stderr, then the usage as `-h` prints it, nothing on stdout, and
/// no panic.
fn refused(args: &[&OsStr], line: &str) {
    let (code, out, err) = run(args);
    assert!(!err.contains("panicked"), "{err}");
    assert_eq!(code, Some(2), "{err}");
    assert!(out.is_empty(), "{out}");
    let (_, usage, _) = run(&[OsStr::new("-h")]);
    assert!(usage.starts_with("cockpit-tui board "), "{usage}");
    assert_eq!(err, format!("{line}\n{usage}"));
}

#[test]
fn a_first_argument_that_is_not_utf8_is_refused_as_argument_1() {
    refused(&[OsStr::from_bytes(b"\xff")], r#"cockpit-tui: argument 1 is not UTF-8: "\xFF""#);
}

/// A good first argument runs nothing: `--version` would print and exit 0.
#[test]
fn a_bad_second_argument_after_a_good_one_is_refused_as_argument_2() {
    refused(
        &[OsStr::new("--version"), OsStr::from_bytes(b"a\xffb")],
        r#"cockpit-tui: argument 2 is not UTF-8: "a\xFFb""#,
    );
}
