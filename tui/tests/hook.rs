//! `cockpit-tui hook` (epic #1618): `--abi` and the closed exit set (#1620), and the `sub-*`
//! verbs read back by the board's reader (#1621). A hook's exit 2 blocks Claude Code on
//! PreToolUse, UserPromptSubmit and Stop, so no outcome may map to it. The binary rows touch no
//! tmux, and files only under a fixture dir of their own.
use cockpit_tui::data::subagents::{SubState, read_in, state_dir};
use cockpit_tui::hook::{self, ABI, Exit};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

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
fn a_verb_this_binary_lacks_is_refused_on_the_right_abi() {
    let (code, out, err) = bin(&["--abi", &ABI.to_string(), "running"]);
    assert_eq!((code, out.as_str()), (Some(3), ""));
    assert!(err.contains("no verb running"), "{err}");
}

#[test]
fn a_sub_verb_takes_no_argument() {
    let (code, out, err) = bin(&["--abi", &ABI.to_string(), "sub-start", "x"]);
    assert_eq!((code, out.as_str()), (Some(3), ""));
    assert!(err.contains("sub-start takes no argument"), "{err}");
}

/// A fixture dir, removed when the test ends, pass or fail.
struct Fix(PathBuf);

impl Drop for Fix {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(name: &str) -> Fix {
    let d = std::env::temp_dir().join(format!("cockpit-hook-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Fix(d)
}

/// `cockpit-tui hook --abi <ABI> <verb>` fed `payload` and a newline, its state folder `state`:
/// its exit status and stdout.
fn verb(state: &Path, v: &str, payload: &str) -> (Option<i32>, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["hook", "--abi", &ABI.to_string(), v])
        .env("XDG_STATE_HOME", state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(format!("{payload}\n").as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    (o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned())
}

#[test]
fn a_sub_verb_exits_0_and_prints_nothing_whatever_it_is_fed() {
    let f = fixture("fed");
    let state = f.0.join("state");
    for v in ["sub-start", "sub-stop", "sub-idle", "sub-end", "sub-taskstop", "sub-reconcile"] {
        for p in ["", "garbage", "{}", r#"{"session_id":"../x","agent_id":"a1"}"#] {
            assert_eq!(verb(&state, v, p), (Some(0), String::new()), "{v} {p}");
        }
    }
    assert!(!state.exists(), "a payload with no plain session id writes nothing");
}

#[test]
fn the_board_reads_what_the_sub_verbs_write() {
    let f = fixture("readback");
    let state = f.0.join("state");
    let sid = "aaaaaaaa-1111-4222-8333-444444444444";
    let dir = f.0.join(sid).join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    for id in ["a1", "a2"] {
        let meta = r#"{"agentType":"general-purpose","description":"d"}"#;
        std::fs::write(dir.join(format!("agent-{id}.meta.json")), meta).unwrap();
    }
    let ev = |v: &str, id: &str| verb(&state, v, &format!(r#"{{"session_id":"{sid}","agent_id":"{id}"}}"#));
    assert_eq!(ev("sub-start", "a1"), (Some(0), String::new()));
    assert_eq!(ev("sub-stop", "a1"), (Some(0), String::new()));
    assert_eq!(ev("sub-start", "a2"), (Some(0), String::new()));
    let stop = format!(
        r#"{{"session_id":"{sid}","tool_name":"TaskStop","tool_input":{{"task_id":"a2"}},"tool_response":{{"task_id":"a2","task_type":"local_agent"}}}}"#
    );
    assert_eq!(verb(&state, "sub-taskstop", &stop), (Some(0), String::new()));
    let subs = state_dir(state.to_str(), None).unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let got: Vec<(String, SubState)> = read_in(&dir, now, &subs).into_iter().map(|s| (s.id, s.state)).collect();
    assert_eq!(got, [("a1".to_string(), SubState::Done), ("a2".to_string(), SubState::Stopped)]);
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
