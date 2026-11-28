//! `cockpit-tui hook` (epic #1618, #1620): `--abi` and the closed exit set. A hook's exit 2 blocks
//! Claude Code on PreToolUse, UserPromptSubmit and Stop, so no outcome may map to it. The binary
//! rows touch no tmux, no file and no environment.
use cockpit_tui::hook::{self, ABI, Exit};
use std::io::{self, Write};
use std::process::{Command, Stdio};

/// `cockpit-tui hook <a>` as built: its exit status, stdout and stderr.
fn bin(a: &[&str]) -> (Option<i32>, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .arg("hook")
        .args(a)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn abi_prints_the_number_alone() {
    assert_eq!(bin(&["--abi"]), (Some(0), format!("{ABI}\n"), String::new()));
}

#[test]
fn another_abi_is_refused_with_3_and_no_stdout() {
    let other = (ABI + 1).to_string();
    let (code, out, err) = bin(&["--abi", &other, "running"]);
    assert_eq!((code, out.as_str()), (Some(3), ""));
    assert!(err.contains(&format!("hook ABI {other} asked")), "{err}");
}

#[test]
fn a_verb_on_the_right_abi_is_refused_while_none_has_moved() {
    let (code, out, err) = bin(&["--abi", &ABI.to_string(), "running"]);
    assert_eq!((code, out.as_str()), (Some(3), ""));
    assert!(err.contains("no verb running"), "{err}");
}

#[test]
fn a_call_of_another_shape_is_refused_with_3() {
    for a in [&[][..], &["--abi", "1"][..], &["--version"][..], &["running"][..]] {
        let (code, out, _) = bin(a);
        assert_eq!((code, out.as_str()), (Some(3), ""), "hook {a:?}");
    }
}

#[test]
fn no_outcome_exits_2() {
    for e in [Exit::Done, Exit::Failed, Exit::Refused] {
        assert_ne!(e.code(), 2, "{e:?}");
    }
}

/// A stdout that refuses every write, as a closed pipe does.
struct Closed;

impl Write for Closed {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }
    fn flush(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::BrokenPipe.into())
    }
}

#[test]
fn abi_on_a_closed_stdout_fails_with_1() {
    assert_eq!(hook::run(&["--abi".to_string()], &mut Closed), Exit::Failed);
    assert_eq!(Exit::Failed.code(), 1);
}
