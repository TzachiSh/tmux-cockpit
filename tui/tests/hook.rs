//! `cockpit-tui hook` (epic #1618): `--abi` and the closed exit set (#1620), and the `sub-*`
//! verbs read back by the board's reader (#1621). A hook's exit 2 blocks Claude Code on
//! PreToolUse, UserPromptSubmit and Stop, so no outcome may map to it. The `sub-*` rows touch no
//! tmux but the trace's, which run a stub tmux in pane %5 (#2119). The `acct-note` and `accounts`
//! rows (#1603) and the `session` row (#1624) run a stub tmux. Each row writes only under a
//! fixture dir of its own.
mod fake;

use cockpit_tui::data::Field;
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
    let (code, out, err) = bin(&["--abi", &ABI.to_string(), "sub-taskstop"]);
    assert_eq!((code, out.as_str()), (Some(3), ""));
    assert!(err.contains("no verb sub-taskstop"), "{err}");
}

/// #2112: review-gate's `session-id` is gone. Stop's id is the session plugin's, under
/// `sub-reconcile`, so the binary has no such verb.
#[test]
fn session_id_is_a_verb_this_binary_lacks() {
    let (code, out, err) = bin(&["--abi", &ABI.to_string(), "session-id"]);
    assert_eq!((code, out.as_str()), (Some(3), ""));
    assert!(err.contains("no verb session-id"), "{err}");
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

/// A new folder for the tag `name`, its own each call: tests run side by side, so the folder's
/// name holds a per-process count too, and two calls with one tag never share, or wipe, one
/// folder (#2716).
fn fixture(name: &str) -> Fix {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("cockpit-hook-{}-{n}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Fix(d)
}

/// #2716: two fixtures with one tag are two folders, and the second leaves the first's files.
#[test]
fn one_fixture_tag_twice_gives_two_folders_and_neither_wipes_the_other() {
    let a = fixture("tag-twice");
    std::fs::write(a.0.join("mark"), "a").unwrap();
    let b = fixture("tag-twice");
    assert_ne!(a.0, b.0, "two fixtures with one tag share one folder");
    assert!(a.0.join("mark").exists(), "the second fixture with a tag wiped the first's folder");
}

/// `cockpit-tui hook --abi <ABI> <verb>` fed `payload` and a newline, its state folder `state`:
/// its exit status and stdout.
fn verb(state: &Path, v: &str, payload: &str) -> (Option<i32>, String) {
    verb_on(state, v, payload, &[])
}

/// [`verb`], with `env` set for the binary too.
fn verb_on(state: &Path, v: &str, payload: &str, env: &[(&str, &str)]) -> (Option<i32>, String) {
    let (code, out, _) = verb_said(state, v, payload, env);
    (code, out)
}

/// #2112: the hook's state call for pane %5 with the pane's own part ([`cockpit_tui::panestate::own_call`]),
/// as one line of a stand-in's log, at the second the call wrote in `@cockpit_fg`, the hook's clock.
/// [`verb_said`] runs the hook with no config dir and the env scrub off.
fn own_state(calls: &str, r: cockpit_tui::panestate::Req) -> String {
    let n = calls
        .split_once("@cockpit_fg ")
        .and_then(|(_, rest)| rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .unwrap_or_else(|| panic!("the call writes no @cockpit_fg second: {calls}"));
    cockpit_tui::panestate::own_call("%5", r, n, &cockpit_tui::panestate::Own::default(), Some(0)).join(" ")
}

/// [`verb_on`], with its stderr too.
fn verb_said(state: &Path, v: &str, payload: &str, env: &[(&str, &str)]) -> (Option<i32>, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["hook", "--abi", &ABI.to_string(), v])
        .env("XDG_STATE_HOME", state)
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB")
        .env_remove("COCKPIT_TMUX_REVIEW")
        .env_remove("COCKPIT_MSG")
        .env_remove("CLAUDE_PID")
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(format!("{payload}\n").as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn a_sub_verb_exits_0_and_prints_nothing_for_a_payload_that_names_no_other_event() {
    let f = fixture("fed");
    let state = f.0.join("state");
    for v in ["sub-start", "sub-stop", "sub-idle", "sub-end", "sub-reconcile"] {
        for p in ["", "garbage", "{}", r#"{"session_id":"../x","agent_id":"a1"}"#] {
            assert_eq!(verb(&state, v, p), (Some(0), String::new()), "{v} {p}");
        }
    }
    assert!(!state.exists(), "a payload with no plain session id writes nothing");
}

/// Ruling 4 on #2119: a payload whose `hook_event_name` names another event is a fault, though its
/// session id is plain, for `pre-tool`, `post-tool` and `needs-input` too (#2112). The verb exits 1
/// with both names on stderr and writes nothing. The same payload with the verb's own event exits 0
/// and writes as before. sub-end goes first, so the rows the others write stay for the last check.
#[test]
fn a_sub_verb_whose_payload_names_another_event_fails_with_why() {
    let f = fixture("other-event");
    let state = f.0.join("state");
    let verbs = [
        ("sub-end", "SessionEnd"),
        ("sub-start", "SubagentStart"),
        ("sub-stop", "SubagentStop"),
        ("sub-idle", "TeammateIdle"),
        ("sub-reconcile", "Stop"),
        ("pre-tool", "PreToolUse"),
        ("post-tool", "PostToolUse"),
        ("needs-input", "PermissionRequest"),
    ];
    let pay = |e: &str| format!(r#"{{"session_id":"s1","agent_id":"a1","hook_event_name":"{e}"}}"#);
    for (v, own) in verbs {
        let why = format!("cockpit-tui: hook: the payload's hook_event_name is Notification, not {own}\n");
        assert_eq!(
            verb_said(&state, v, &pay("Notification"), &[]),
            (Some(1), String::new(), why),
            "{v}"
        );
    }
    assert!(!state.exists(), "a payload for another event writes nothing");
    for (v, own) in verbs {
        assert_eq!(verb_said(&state, v, &pay(own), &[]), (Some(0), String::new(), String::new()), "{v}");
    }
    let log = std::fs::read_to_string(state.join("tmux-cockpit/subs/s1.log")).unwrap_or_default();
    let rows: Vec<&str> = log.lines().filter_map(|l| l.split_once('\t').map(|(_, r)| r)).collect();
    assert_eq!(rows, ["start\ta1", "stop\ta1", "idle\ta1", "bail\tarray"]);
}

/// #2340: a pretty-printed payload, one member per line, reads whole: sub-start writes its start
/// row from the members after its first line.
#[test]
fn a_pretty_printed_payload_reads_whole() {
    let f = fixture("pretty");
    let state = f.0.join("state");
    let pay = concat!(
        "{\n  \"session_id\": \"s1\",\n",
        "  \"hook_event_name\": \"SubagentStart\",\n  \"agent_id\": \"a1\"\n}"
    );
    assert_eq!(verb(&state, "sub-start", pay), (Some(0), String::new()));
    let log = std::fs::read_to_string(state.join("tmux-cockpit/subs/s1.log")).unwrap_or_default();
    let rows: Vec<&str> = log.lines().filter_map(|l| l.split_once('\t').map(|(_, r)| r)).collect();
    assert_eq!(rows, ["start\ta1"]);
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
    assert_eq!(verb(&state, "post-tool", &stop), (Some(0), String::new()));
    let subs = state_dir(state.to_str(), None).unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let got: Vec<(String, SubState)> = read_in(&dir, now, &subs).into_iter().map(|s| (s.id, s.state)).collect();
    assert_eq!(got, [("a1".to_string(), SubState::Done), ("a2".to_string(), SubState::Stopped)]);
}

/// #2119: the env of a sub verb in pane %5, whose stub tmux logs each call to `calls`, its first
/// two arguments and each option it names, as the records in between hold a newline. It answers
/// `STUB_TRACE` as `@cockpit_trace`'s record and `STUB_SWITCH` as subagent-log's switch, or fails
/// with tmux's words under `STUB_FAIL`.
fn trace_rig(f: &Fix, stub: (&'static str, &str)) -> Vec<(&'static str, String)> {
    let d = f.0.display();
    let body = format!(
        "us=$(printf '\\037'); n=\n\
         for a; do case $a in *\"$us\"*) ;; @*) n=\"$n $a\" ;; esac; done\n\
         printf '%s %s%s\\n' \"$1\" \"$2\" \"$n\" >> '{d}/calls'\n\
         [ -z \"$STUB_FAIL\" ] || {{ echo 'no server running on /zz' >&2; exit 1; }}\n\
         printf 'status\\037on\\0371\\n'\n\
         [ -z \"$STUB_TRACE\" ] || printf '@cockpit_trace\\037%s\\0371\\n' \"$STUB_TRACE\"\n\
         [ -z \"$STUB_SWITCH\" ] || printf '@cockpit_plugin_subagent-log\\037%s\\0371\\n' \"$STUB_SWITCH\"\n"
    );
    fake::stub_tmux(&f.0.join("stub-tmux"), &body);
    vec![
        ("COCKPIT_TMUX", format!("{d}/stub-tmux")),
        ("TMUX", "/zz/default,1,0".into()),
        ("TMUX_PANE", "%5".into()),
        (stub.0, stub.1.into()),
    ]
}

/// #2119: a sub verb in a tmux pane reads `@cockpit_trace` and subagent-log's switch with one tmux
/// call at each call. With `on` each call leaves a line, which names the pane and that one call.
#[test]
fn a_sub_verb_in_a_pane_reads_cockpit_trace_once_and_on_leaves_a_line_each_call() {
    let f = fixture("trace-on");
    let rig = trace_rig(&f, ("STUB_TRACE", "on"));
    let env: Vec<(&str, &str)> = rig.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let (state, sid) = (f.0.join("state"), "aaaaaaaa-1111-4222-8333-444444444444");
    for id in ["a1", "a2"] {
        let p = format!(r#"{{"session_id":"{sid}","agent_id":"{id}"}}"#);
        assert_eq!(verb_on(&state, "sub-stop", &p, &env), (Some(0), String::new()), "{id}");
    }
    let calls = std::fs::read_to_string(f.0.join("calls")).unwrap_or_default();
    assert_eq!(calls, "show-options -g\n".repeat(2));
    let trace = std::fs::read_to_string(state.join(format!("tmux-cockpit/trace/{sid}.jsonl"))).unwrap_or_default();
    let lines: Vec<serde_json::Value> = trace.lines().map(|l| serde_json::from_str(l).expect("a JSON line")).collect();
    assert_eq!(lines.len(), 2, "{trace}");
    for l in &lines {
        let names = (&l["pane"], &l["tmux_calls"], &l["plugins"][0]["name"]);
        assert_eq!(
            names,
            (&serde_json::json!("%5"), &serde_json::json!(1), &serde_json::json!("subagent-log")),
            "{l}"
        );
    }
}

/// #2119, ruling 7: in a tmux pane, a read of `@cockpit_trace` that fails, and a value that names
/// no mode, fail the sub verb with why, and no plugin runs, so nothing is written.
#[test]
fn a_sub_verb_whose_trace_read_fails_or_names_no_mode_runs_no_plugin_and_exits_1() {
    let f = fixture("trace-bad");
    let state = f.0.join("state");
    let p = r#"{"session_id":"aaaaaaaa-1111-4222-8333-444444444444","agent_id":"a1"}"#;
    for (stub, why) in [
        (
            ("STUB_FAIL", "1"),
            "tmux gave no @cockpit_trace, @cockpit_plugin_subagent-log, @cockpit_plugin_session, @cockpit_plugin_wake, @cockpit_plugin_pane-state, @cockpit_plugin_review-gate, @cockpit_plugin_writes, @cockpit_rewake_cap: no server running on /zz",
        ),
        (("STUB_TRACE", "loud"), r#"@cockpit_trace is "loud": off, on or errors"#),
    ] {
        let rig = trace_rig(&f, stub);
        let env: Vec<(&str, &str)> = rig.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let want = (Some(1), String::new(), format!("cockpit-tui: hook: {why}\n"));
        assert_eq!(verb_said(&state, "sub-stop", p, &env), want, "{stub:?}");
    }
    assert!(!state.exists(), "no plugin ran");
}

/// #2119: subagent-log's switch rides the trace's one read. With `off` two calls of sub-stop make
/// two tmux calls, each one `show-options -g` with no name (#2608), exit 0, and write no subagent
/// log row.
#[test]
fn a_sub_verb_reads_its_plugin_switches_in_the_one_call() {
    let f = fixture("switch-off");
    let rig = trace_rig(&f, ("STUB_SWITCH", "off"));
    let env: Vec<(&str, &str)> = rig.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let state = f.0.join("state");
    for id in ["a1", "a2"] {
        let p = format!(r#"{{"session_id":"aaaaaaaa-1111-4222-8333-444444444444","agent_id":"{id}"}}"#);
        assert_eq!(verb_on(&state, "sub-stop", &p, &env), (Some(0), String::new()), "{id}");
    }
    let calls = std::fs::read_to_string(f.0.join("calls")).unwrap_or_default();
    assert_eq!(calls, "show-options -g\n".repeat(2));
    assert!(!state.join("tmux-cockpit/subs").exists(), "subagent-log ran");
}

/// #2119: an observed subagent-log runs and its row is dropped, and under the default `errors`
/// the call's line names that drop and the switch.
#[test]
fn an_observed_subagent_log_writes_nothing_and_the_default_trace_names_it() {
    let f = fixture("switch-observe");
    let rig = trace_rig(&f, ("STUB_SWITCH", "observe"));
    let env: Vec<(&str, &str)> = rig.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let (state, sid) = (f.0.join("state"), "aaaaaaaa-1111-4222-8333-444444444444");
    let p = format!(r#"{{"session_id":"{sid}","agent_id":"a1"}}"#);
    assert_eq!(verb_on(&state, "sub-stop", &p, &env), (Some(0), String::new()));
    assert!(!state.join("tmux-cockpit/subs").exists(), "a subagent log row");
    let trace = std::fs::read_to_string(state.join(format!("tmux-cockpit/trace/{sid}.jsonl"))).unwrap_or_default();
    let lines: Vec<serde_json::Value> = trace.lines().map(|l| serde_json::from_str(l).expect("a JSON line")).collect();
    assert_eq!(lines.len(), 1, "{trace}");
    let got = &lines[0]["plugins"][0];
    let want = (
        &serde_json::json!("subagent-log"),
        &serde_json::json!([]),
        &serde_json::json!(["subs"]),
        &serde_json::json!("observe"),
    );
    assert_eq!((&got["name"], &got["effects"], &got["dropped"], &got["switch"]), want, "{got}");
}

/// #2119, ruling 7: a switch set to no switch's name fails the sub verb with why, and no plugin
/// runs, so nothing is written.
#[test]
fn a_switch_set_to_no_switchs_name_fails_the_sub_verb_and_runs_no_plugin() {
    let f = fixture("switch-bad");
    let rig = trace_rig(&f, ("STUB_SWITCH", "loud"));
    let env: Vec<(&str, &str)> = rig.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let state = f.0.join("state");
    let p = r#"{"session_id":"aaaaaaaa-1111-4222-8333-444444444444","agent_id":"a1"}"#;
    let why = r#"cockpit-tui: hook: @cockpit_plugin_subagent-log is "loud": on, off or observe"#;
    assert_eq!(verb_said(&state, "sub-stop", p, &env), (Some(1), String::new(), format!("{why}\n")));
    assert!(!state.exists(), "no plugin ran");
}

/// #2255: sub-reconcile's wake pokes each FIFO in `wake/` after the writes, and a poke that fails
/// exits 1 with its words on stderr. The subagent log row it comes after is written.
#[test]
fn a_stop_whose_poke_fails_exits_1_with_why() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture("wake-fails");
    let (state, sid) = (f.0.join("state"), "aaaaaaaa-1111-4222-8333-444444444444");
    let root = state.join("tmux-cockpit");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(root.join("wake"), "").unwrap();
    let why = format!(
        "cockpit-tui: hook: cannot read {}: Not a directory (os error 20)\n",
        root.join("wake").display()
    );
    let p = format!(r#"{{"session_id":"{sid}"}}"#);
    assert_eq!(verb_said(&state, "sub-reconcile", &p, &[]), (Some(1), String::new(), why));
    assert!(root.join(format!("subs/{sid}.log")).exists(), "the log row");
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
    for e in [Exit::Done, Exit::Failed, Exit::Refused, Exit::Nested] {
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

/// #1814: the account folder `.claude-<name>` under `home`. Its path.
fn claude_dir(home: &Path, name: &str) -> PathBuf {
    let d = home.join(format!(".claude-{name}"));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// #1603: a home whose one account is the folder `.claude-2` (#1814), and a stub tmux, not named
/// tmux so no guard takes it for the caller's: `display-message` prints pane %5's FIELDS row,
/// marked by the hooks, its `@cockpit_cfg` that folder and its `@cockpit_cfg_unseen` `unseen`.
/// The env for the binary: `COCKPIT_TMUX` and `HOME`.
fn acct_rig(f: &Fix, unseen: &str) -> [(&'static str, String); 2] {
    let cfg = claude_dir(&f.0, "2").display().to_string();
    let mut row = vec![""; cockpit_tui::data::FIELDS_N];
    (
        row[Field::Id.i()],
        row[Field::State.i()],
        row[Field::Cfg.i()],
        row[Field::CfgUnseen.i()],
    ) = ("%5", "idle", cfg.as_str(), unseen);
    std::fs::write(f.0.join("row"), row.join("\u{1f}") + "\n").unwrap();
    let d = f.0.display();
    let body = format!("case \"$1\" in\ndisplay-message) cat '{d}/row' ;;\nesac\n");
    fake::stub_tmux(&f.0.join("stub-tmux"), &body);
    [("COCKPIT_TMUX", format!("{d}/stub-tmux")), ("HOME", d.to_string())]
}

/// #1603: a reading at `now`, its 5h window `u5` used and the weekly 12%, the 5h reset an hour
/// away and the weekly a day.
fn reading_at(now: u64, u5: u8) -> String {
    format!("{}_{u5}_{}_12_{}", now / 60 * 60, now + 3600, now + 86400)
}

/// #1603: a reading now, its 5h window 40% used.
fn open_reading() -> String {
    reading_at(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs(), 40)
}

#[test]
fn acct_note_keeps_a_reading_for_its_panes_account_where_accounts_reads_it() {
    let f = fixture("acct");
    let state = f.0.join("state");
    let env = acct_rig(&f, "");
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let r = open_reading();
    assert_eq!(verb_on(&state, "acct-note", &format!("%5 {r}"), &env), (Some(0), String::new()));
    let kept = std::fs::read_to_string(state.join("tmux-cockpit/accounts/2"));
    assert_eq!(kept.ok(), Some(format!("{r}\n")));
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .arg("accounts")
        .env("XDG_STATE_HOME", &state)
        .envs(env.iter().copied())
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    let two = std::fs::canonicalize(f.0.join(".claude-2")).unwrap();
    assert!(
        out.starts_with(&format!("2  {}  5h 60% ", two.display())) && out.contains(" · 7d 88% "),
        "{out}"
    );
}

/// #1817: acct-note files no reading for a pane the account mod bills to another account, here
/// 3 over its login 2: no run has shown whose allowance the status line reports then.
#[test]
fn acct_note_files_no_reading_for_a_billed_pane() {
    let f = fixture("acct-billed");
    let state = f.0.join("state");
    let env = acct_rig(&f, "");
    claude_dir(&f.0, "3");
    let row = std::fs::read_to_string(f.0.join("row")).unwrap();
    let mut r: Vec<&str> = row.trim_end_matches('\n').split('\u{1f}').collect();
    r[Field::Bill.i()] = "3";
    std::fs::write(f.0.join("row"), r.join("\u{1f}") + "\n").unwrap();
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let note = format!("%5 {}", open_reading());
    assert_eq!(verb_on(&state, "acct-note", &note, &env), (Some(0), String::new()));
    for n in ["2", "3"] {
        assert!(!state.join("tmux-cockpit/accounts").join(n).exists(), "no reading under {n}");
    }
}

#[test]
fn acct_note_keeps_no_older_reading_over_a_fuller_one() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture("acct-older");
    let state = f.0.join("state");
    let env = acct_rig(&f, "");
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let (full, older) = (reading_at(now, 100), reading_at(now, 40));
    let kept = state.join("tmux-cockpit/accounts/2");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    // 0700, as the hook makes it, so the folder is no reason to keep nothing (#1921)
    std::fs::set_permissions(kept.parent().unwrap(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(&kept, format!("{full}\n")).unwrap();
    assert_eq!(verb_on(&state, "acct-note", &format!("%5 {older}"), &env), (Some(0), String::new()));
    assert_eq!(
        std::fs::read_to_string(&kept).ok(),
        Some(format!("{full}\n")),
        "a lower share under the same reset"
    );
}

#[test]
fn acct_note_keeps_nothing_for_a_pane_whose_account_is_not_known() {
    let f = fixture("acct-unseen");
    let state = f.0.join("state");
    let env = acct_rig(&f, "1");
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let line = format!("%5 {}", open_reading());
    assert_eq!(verb_on(&state, "acct-note", &line, &env), (Some(0), String::new()));
    assert!(!state.join("tmux-cockpit/accounts").exists(), "the scrub hid the pane's dir");
}

/// #2358: `acct-note`, the status line's verb, fails on a TMUX_PANE that is no pane id as every
/// verb does, though its pane comes in its line: exit 1, nothing on stdout, the value on stderr,
/// which agent-context's `hook_run` shows on the client, and no reading kept. agent-context runs
/// it only for a TMUX_PANE that starts with % and a digit, so a value such as %1x is the one that
/// reaches it.
#[test]
fn acct_note_fails_on_a_pane_that_is_no_pane_id_and_keeps_nothing() {
    let f = fixture("acct-pane");
    let state = f.0.join("state");
    let env = acct_rig(&f, "");
    let mut env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    env.push(("TMUX_PANE", "%1x"));
    let why = "cockpit-tui: hook: %1x is no pane id, so it wrote nothing\n".to_string();
    let note = format!("%5 {}", open_reading());
    assert_eq!(
        verb_said(&state, "acct-note", &note, &env),
        (Some(1), String::new(), why),
        "acct-note %1x"
    );
    assert!(!state.exists(), "acct-note keeps no reading for a pane that is no pane id");
}

/// #1604: [`acct_rig`]'s home and row, its stub tmux also giving `@cockpit_switch` as
/// [`set_mode`] writes it, and writing each `if-shell` it gets to the file `if-shell`, one argument
/// a line, and fails it under `STUB_IFFAIL`, or answers it past the 2 s tmux gets under
/// `STUB_IFSLOW` (#2695). The env for `acct-note`.
fn edge_rig(f: &Fix, mode: Option<&str>) -> Vec<(&'static str, String)> {
    let env = acct_rig(f, "");
    set_mode(f, mode);
    let d = f.0.display();
    let body = format!(
        "case \"$1\" in\n\
         display-message) cat '{d}/row' ;;\n\
         show-options) printf 'status\\037on\\0371\\n'\n\
           [ ! -f '{d}/switch' ] ||\n\
           printf '@cockpit_switch\\037%s\\0371\\n' \"$(cat '{d}/switch')\" ;;\n\
         if-shell) printf '%s\\n' \"$@\" > '{d}/if-shell'\n\
           [ -z \"$STUB_IFSLOW\" ] || sleep 3\n\
           [ -z \"$STUB_IFFAIL\" ] || {{ echo 'zz no pane' >&2; exit 1; }} ;;\n\
         esac\n"
    );
    fake::stub_tmux(&f.0.join("stub-tmux"), &body);
    env.to_vec()
}

/// #1604: `acct-note` on [`edge_rig`] for `%5 <new>`, over `was` kept for account 2: its exit and
/// stdout, what account 2's file then holds, and the `if-shell` tmux got, if any.
fn edge_note(f: &Fix, env: &[(&'static str, String)], was: &str, new: &str) -> ((Option<i32>, String), Option<String>, Option<String>) {
    keep_reading(f, "2", was);
    let _ = std::fs::remove_file(f.0.join("if-shell"));
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let state = f.0.join("state");
    let ran = verb_on(&state, "acct-note", &format!("%5 {new}"), &env);
    (ran, text_of(&state.join("tmux-cockpit/accounts/2")), text_of(&f.0.join("if-shell")))
}

/// #1604: a reading that closes account 2, kept over one that left it open, has tmux start
/// agent-state's `account-auto-all` for 2 in auto mode, apart from the status line, while the
/// plugin's `@cockpit_state_cmd` is set.
#[test]
fn acct_note_at_the_closing_edge_asks_tmux_to_run_account_auto_all() {
    let f = fixture("acct-edge");
    let env = edge_rig(&f, Some("auto"));
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let full = reading_at(now, 100);
    let (ran, kept, asked) = edge_note(&f, &env, &reading_at(now, 40), &full);
    assert_eq!((ran, kept), ((Some(0), String::new()), Some(format!("{full}\n"))));
    let run = "run-shell -b \"exec #{@cockpit_state_cmd} account-auto-all 2\"";
    assert_eq!(asked, Some(format!("if-shell\n-F\n-t\n%5\n#{{@cockpit_state_cmd}}\n{run}\n")));
}

/// #1604: off the edge `acct-note` asks tmux for no auto mode: a reading that keeps the account
/// open, and one kept over a reading that had already closed it.
#[test]
fn acct_note_off_the_edge_asks_tmux_for_no_auto_mode() {
    let f = fixture("acct-no-edge");
    let env = edge_rig(&f, Some("auto"));
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    for (was, new) in [
        (reading_at(now, 30), reading_at(now, 40)),
        (reading_at(now, 100), reading_at(now, 100)),
    ] {
        let (ran, kept, asked) = edge_note(&f, &env, &was, &new);
        assert_eq!(
            (ran, kept, asked),
            ((Some(0), String::new()), Some(format!("{new}\n")), None),
            "{was} then {new}"
        );
    }
}

/// #1604: while the switch is a key, unset or `key`, the closing edge starts nothing.
#[test]
fn acct_note_at_the_edge_starts_nothing_while_the_switch_is_a_key() {
    let f = fixture("acct-edge-key");
    let env = edge_rig(&f, None);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let full = reading_at(now, 100);
    for mode in [None, Some("key")] {
        set_mode(&f, mode);
        let (ran, kept, asked) = edge_note(&f, &env, &reading_at(now, 40), &full);
        assert_eq!(
            (ran, kept, asked),
            ((Some(0), String::new()), Some(format!("{full}\n")), None),
            "{mode:?}"
        );
    }
}

/// #1604: a closing edge whose `if-shell` tmux refuses, as for a pane gone since the reading,
/// fails the hook, exit 1, which hook_run shows on the client: the edge comes once, so no pane
/// would move and nothing would say why. The reading is kept first.
#[test]
fn acct_note_at_the_edge_says_when_tmux_starts_nothing() {
    let f = fixture("acct-edge-iffail");
    let mut env = edge_rig(&f, Some("auto"));
    env.push(("STUB_IFFAIL", "1".into()));
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let full = reading_at(now, 100);
    let (ran, kept, asked) = edge_note(&f, &env, &reading_at(now, 40), &full);
    assert_eq!((ran, kept), ((Some(1), String::new()), Some(format!("{full}\n"))));
    assert!(asked.is_some(), "tmux was asked");
}

/// #2695: the edge's `if-shell` that tmux refuses is said in the edge's words with tmux's, and one
/// tmux does not answer in 2 s says that it may still start, not that tmux started none.
#[test]
fn acct_note_at_the_edge_says_a_start_tmux_does_not_answer_may_still_happen() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let said = |stub: &'static str| {
        let f = fixture(&format!("acct-edge-{stub}"));
        let mut env = edge_rig(&f, Some("auto"));
        env.push((stub, "1".into()));
        keep_reading(&f, "2", &reading_at(now, 40));
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let note = format!("%5 {}", reading_at(now, 100));
        let (code, out, err) = verb_said(&f.0.join("state"), "acct-note", &note, &env);
        (code, out, err, f.0.join("if-shell").exists())
    };
    let refused = "cockpit-tui: hook: tmux started no account-auto-all for 2: zz no pane\n";
    assert_eq!(said("STUB_IFFAIL"), (Some(1), String::new(), refused.to_string(), true));
    let late = "cockpit-tui: hook: tmux did not answer if-shell in 2 s; it may still do it\n";
    assert_eq!(said("STUB_IFSLOW"), (Some(1), String::new(), late.to_string(), true));
}

/// #1604: a `@cockpit_switch` the closing edge does not know fails the hook, exit 1, which
/// hook_run shows on the client. The reading is kept first, and nothing starts.
#[test]
fn acct_note_at_the_edge_says_a_switch_mode_it_does_not_know() {
    let f = fixture("acct-edge-off");
    let env = edge_rig(&f, Some("off"));
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let full = reading_at(now, 100);
    let (ran, kept, asked) = edge_note(&f, &env, &reading_at(now, 40), &full);
    assert_eq!((ran, kept, asked), ((Some(1), String::new()), Some(format!("{full}\n")), None));
}

#[test]
fn accounts_says_why_when_it_lists_none() {
    let f = fixture("acct-none");
    let env = acct_rig(&f, "");
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let state = f.0.join("state");
    // `home` for HOME, the rig's by default
    let said = |home: Option<&str>, args: &[&str], code: i32, why: &str| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
        c.arg("accounts").args(args).envs(env.iter().copied()).env("XDG_STATE_HOME", &state);
        if let Some(h) = home {
            c.env("HOME", h);
        }
        let o = c.output().unwrap();
        let out = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
        assert!(
            o.status.code() == Some(code) && out.starts_with("cockpit-tui: accounts") && out.contains(why),
            "{:?} {out}",
            o.status.code()
        );
    };
    // #1814: a home with no `.claude` and only a `.claude-3` that is a file lists none
    let bare = f.0.join("bare");
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::write(bare.join(".claude-3"), "").unwrap();
    let bare = bare.display().to_string();
    said(
        Some(bare.as_str()),
        &[],
        1,
        "no account: no ~/.claude folder, and no ~/.claude-<name> folder",
    );
    said(Some("rel"), &[], 1, "no account: HOME is not an absolute path");
    said(None, &["x"], 2, &format!("usage: cockpit-tui {VERBS}"));
}

/// The `accounts` verbs as `cockpit-tui accounts` and `cockpit-tui -h` both give them.
const VERBS: &str = "accounts [pick | start <name> %N | switch %N [--seen <account>] [--yes[=text|=background]] | auto %N [limit] | auto-all <name> | add %N | login <dir> [<dev>:<ino>] | dirs | token <name> | kept <file> | claude]";

/// #1815: `cockpit-tui -h` gives the `accounts` verbs as `accounts` gives them.
#[test]
fn the_usage_gives_the_accounts_verbs_as_accounts_does() {
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .arg("-h")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let usage = String::from_utf8_lossy(&o.stdout);
    assert!(usage.contains(&format!(" | {VERBS} | ")), "{usage}");
}

/// #1814: the accounts are the config folders: `.claude` named `main`, then each
/// `.claude-<name>` named by its suffix, all-digit names by number, none of them holding a login
/// file (#1846); a name outside the rule, one named `main` and a link to a folder listed already
/// are none. Each line names its folder. The skipped go to stderr, as `accounts_says_which_folders_it_skips_and_why`
/// reads them.
#[test]
fn accounts_lists_the_config_folders_each_with_its_folder() {
    let f = fixture("acct-find");
    let env = acct_rig(&f, "");
    std::fs::create_dir_all(f.0.join(".claude")).unwrap();
    for n in ["3", "10", "b/projects", "a.b", "main"] {
        claude_dir(&f.0, n);
    }
    std::os::unix::fs::symlink(f.0.join(".claude-2"), f.0.join(".claude-l")).unwrap();
    let env: Vec<(&str, String)> = env
        .into_iter()
        .chain([("XDG_STATE_HOME", f.0.join("state").display().to_string())])
        .collect();
    let (code, out, _) = accounts_out(&[], &env);
    let real = |d: &str| std::fs::canonicalize(f.0.join(d)).unwrap().display().to_string();
    let dw = real(".claude-10").len();
    let want: String = [
        ("main", ".claude"),
        ("2", ".claude-2"),
        ("3", ".claude-3"),
        ("10", ".claude-10"),
        ("b", ".claude-b"),
    ]
    .iter()
    .map(|(n, d)| format!("{n:<4}  {:<dw$}  no reading\n", real(d)))
    .collect();
    assert_eq!((code, out), (Some(0), want));
}

/// #1814: `accounts` says on stderr which `.claude-…` entries it skipped, one line each with why,
/// in their paths' order: after the list, and with no account before the reason. The list on
/// stdout stays the accounts alone.
#[test]
fn accounts_says_which_folders_it_skips_and_why() {
    let f = fixture("acct-skip");
    let env = acct_rig(&f, "");
    for n in ["a.b", "main"] {
        claude_dir(&f.0, n);
    }
    std::fs::write(f.0.join(".claude-f"), "").unwrap();
    std::os::unix::fs::symlink(f.0.join(".claude-2"), f.0.join(".claude-l")).unwrap();
    let mut env: Vec<(&str, String)> = env
        .into_iter()
        .chain([("XDG_STATE_HOME", f.0.join("state").display().to_string())])
        .collect();
    let said = |home: &Path, skipped: &[(&str, &str)]| -> String {
        skipped
            .iter()
            .map(|(e, why)| format!("cockpit-tui: accounts: skipped {}: {why}\n", home.join(e).display()))
            .collect()
    };
    let bad = "bad name, a name is letters, digits, - and _";
    let two = std::fs::canonicalize(f.0.join(".claude-2")).unwrap();
    assert_eq!(
        accounts_out(&[], &env),
        (
            Some(0),
            format!("2  {}  no reading\n", two.display()),
            said(
                &f.0,
                &[
                    (".claude-a.b", bad),
                    (".claude-f", "not a folder"),
                    (".claude-l", "same folder as 2"),
                    (".claude-main", "clashes with main, the name of ~/.claude"),
                ]
            )
        )
    );
    // a home whose every entry is skipped: each says why, then the reason there is no account
    let bare = f.0.join("bare");
    claude_dir(&bare, "work.old");
    std::fs::write(bare.join(".claude-3"), "").unwrap();
    env.retain(|(k, _)| *k != "HOME");
    env.push(("HOME", bare.display().to_string()));
    let none = "cockpit-tui: accounts: no account: no ~/.claude folder, and no ~/.claude-<name> folder\n";
    assert_eq!(
        accounts_out(&[], &env),
        (
            Some(1),
            String::new(),
            said(&bare, &[(".claude-3", "not a folder"), (".claude-work.old", bad)]) + none
        )
    );
}

/// #2062: `accounts dirs` prints each account as `<name>\t<dir>`, a line each, in the order
/// `accounts` lists them, the dir resolved, for a script that reads each account's folder. A name
/// outside the rule, one named `main` and a link to a folder listed already are none, and the
/// skipped are `accounts`' to name, so its stderr is empty.
#[test]
fn accounts_dirs_prints_each_account_and_its_folder_a_tab_apart() {
    let f = fixture("acct-dirs");
    let env = acct_rig(&f, "");
    std::fs::create_dir_all(f.0.join(".claude")).unwrap();
    for n in ["3", "10", "b/projects", "a.b", "main"] {
        claude_dir(&f.0, n);
    }
    std::os::unix::fs::symlink(f.0.join(".claude-2"), f.0.join(".claude-l")).unwrap();
    let real = |d: &str| std::fs::canonicalize(f.0.join(d)).unwrap().display().to_string();
    let want: String = [
        ("main", ".claude"),
        ("2", ".claude-2"),
        ("3", ".claude-3"),
        ("10", ".claude-10"),
        ("b", ".claude-b"),
    ]
    .iter()
    .map(|(n, d)| format!("{n}\t{}\n", real(d)))
    .collect();
    assert_eq!(accounts_out(&["dirs"], &env), (Some(0), want, String::new()));
}

/// #2714: `accounts` lists a folder never used when tmux's `@cockpit_pool` names it, and skips
/// one another tool made, with only its `settings.json`, saying why and how to let it in.
/// `accounts dirs`, which install.sh --check reads with no tmux, reads no pool, so it lists
/// neither.
#[test]
fn accounts_takes_a_pooled_folder_and_dirs_reads_no_pool() {
    let f = fixture("acct-pool");
    let env: Vec<(&str, String)> = acct_rig(&f, "")
        .into_iter()
        .chain([("XDG_STATE_HOME", f.0.join("state").display().to_string())])
        .collect();
    claude_dir(&f.0, "work");
    let mem = claude_dir(&f.0, "mem");
    std::fs::write(mem.join("settings.json"), "{}").unwrap();
    let d = f.0.display();
    let body = format!(
        "case \"$1\" in\nshow-options) printf '@cockpit_pool\\037main work\\0371\\n' ;;\ndisplay-message) cat '{d}/row' ;;\nesac\n"
    );
    fake::stub_tmux(&f.0.join("stub-tmux"), &body);
    let real = |d: &str| std::fs::canonicalize(f.0.join(d)).unwrap().display().to_string();
    let skipped = format!(
        "cockpit-tui: accounts: skipped {0}: never used, no login in its .claude.json and no projects folder: log in once with CLAUDE_CONFIG_DIR='{0}' claude, or name mem in @cockpit_pool\n",
        mem.display()
    );
    let (code, out, err) = accounts_out(&[], &env);
    let names: Vec<&str> = out.lines().filter_map(|l| l.split_whitespace().next()).collect();
    assert_eq!((code, names, err), (Some(0), vec!["2", "work"], skipped));
    assert_eq!(
        accounts_out(&["dirs"], &env),
        (Some(0), format!("2\t{}\n", real(".claude-2")), String::new())
    );
}

/// #2714: when `@cockpit_pool` cannot be read and a folder needed it, `accounts start` on a name
/// it does not find says so, as the name may be one only the pool names, and not just that it is
/// no account.
#[test]
fn accounts_start_on_a_name_not_found_says_the_pool_could_not_be_read() {
    let f = fixture("acct-start-pool");
    let env = acct_rig(&f, "");
    claude_dir(&f.0, "work");
    let (code, _, err) = accounts_out(&["start", "work", "%5"], &env);
    let said =
        "\"work\" is not an account (a folder only @cockpit_pool names is left out, as the pool cannot be read: tmux gave no @cockpit_pool";
    assert!(code == Some(1) && err.contains(said), "{code:?} {err}");
}

/// #2062: a folder that holds a newline is one a line cannot carry, so `accounts dirs` exits 1
/// and prints none of the list, not the accounts before it either.
#[test]
fn accounts_dirs_refuses_a_folder_a_line_cannot_carry() {
    let f = fixture("acct-dirs-nl");
    let env = acct_rig(&f, "");
    std::fs::create_dir_all(f.0.join(".claude")).unwrap();
    // its projects folder makes the link's folder an account (#2714)
    let nl = f.0.join("a\nb");
    std::fs::create_dir_all(nl.join("projects")).unwrap();
    std::os::unix::fs::symlink(&nl, f.0.join(".claude-x")).unwrap();
    let (code, out, err) = accounts_out(&["dirs"], &env);
    // the reason names the folder as store::shown gives it, which drops the newline
    let named = std::fs::canonicalize(&nl).unwrap().display().to_string().replace('\n', "");
    let why = format!("cockpit-tui: accounts: {named} holds a newline, which a line of accounts dirs cannot carry\n");
    assert_eq!((code, out.as_str(), err), (Some(1), "", why));
}

/// #2062: a stdout that takes no write, `/dev/full`: the list is not printed, so the exit is 1
/// and stderr says why, as `resume command` says it, and a script never takes a cut list for a
/// whole one.
#[test]
fn accounts_dirs_says_when_it_cannot_print() {
    let Ok(full) = std::fs::OpenOptions::new().write(true).open("/dev/full") else {
        eprintln!("SKIP: no /dev/full");
        return;
    };
    let f = fixture("acct-dirs-full");
    let env = acct_rig(&f, "");
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["accounts", "dirs"])
        .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
        .stdin(Stdio::null())
        .stdout(full)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        o.status.code() == Some(1) && err.starts_with("cockpit-tui: accounts: cannot print: "),
        "{:?} {err}",
        o.status.code()
    );
}

/// #2062: with no account `accounts dirs` prints nothing and exits 0, a list with no folder to
/// read, where `accounts` says why there is none. A HOME it cannot look under is exit 1 with the
/// reason, as `accounts` gives it.
#[test]
fn accounts_dirs_with_no_account_prints_nothing() {
    let f = fixture("acct-dirs-none");
    let empty = f.0.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let home = |h: &str| [("HOME", h.to_string())];
    let none = accounts_out(&["dirs"], &home(&empty.display().to_string()));
    assert_eq!(none, (Some(0), String::new(), String::new()));
    let why = "cockpit-tui: accounts: no account: HOME is not an absolute path\n";
    assert_eq!(accounts_out(&["dirs"], &home("rel")), (Some(1), String::new(), why.to_string()));
}

/// #1814: what `accounts` may not look in says so with the OS error, never nothing in its place: a
/// HOME it may not list is an error, and a `.claude` or `.claude-<name>` it may not look at is
/// skipped.
#[test]
fn accounts_says_why_it_cannot_look_in_home_or_a_folder() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture("acct-shut");
    let home = f.0.join("home");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    claude_dir(&home, "s");
    let mode = |m: u32| std::fs::set_permissions(&home, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o300);
    let root = std::fs::read_dir(&home).is_ok();
    mode(0o755);
    if root {
        return; // root lists every folder
    }
    let env = [
        ("HOME", home.display().to_string()),
        ("XDG_STATE_HOME", f.0.join("state").display().to_string()),
    ];
    // `accounts` with HOME at mode `h`, given back before an assert
    let run = |h: u32| {
        mode(h);
        let o = accounts_out(&[], &env);
        mode(0o755);
        o
    };
    let denied = "Permission denied (os error 13)";
    let at = |e: &str| home.join(e).display().to_string();
    let none = "cockpit-tui: accounts: no account: no ~/.claude folder, and no ~/.claude-<name> folder\n";
    let unread = format!("cockpit-tui: accounts: HOME {} cannot be read, {denied}\n", home.display());
    assert_eq!(run(0o300), (Some(1), String::new(), unread), "a HOME it may not list");
    let unresolved = |e: &str| format!("cockpit-tui: accounts: skipped {}: cannot be resolved, {denied}\n", at(e));
    assert_eq!(
        run(0o600),
        (Some(1), String::new(), unresolved(".claude") + &unresolved(".claude-s") + none),
        "a HOME it may not look in"
    );
}

/// #1724: a home with the accounts `main`, the default `~/.claude`, and `2` (#1814), and a stub
/// tmux. It answers `%5`'s window, `@3` or `STUB_WIN` when set (#2537), and folder, the one `cwd`
/// names (`w/a b'c`, which is there, #1796), and `%7` with nothing, as tmux does for a pane that is
/// gone; and the board's FIELDS read with `row` when that file is there, else with `shell-row`,
/// %5's row as a shell's, whole, as tmux prints it, and fails that read under `STUB_ROWFAIL`
/// (#2467). It gives the agent list as `|claude|` (#2056). Each new-window it gets goes to a file
/// named for it, one argument a line, fails under `STUB_FAIL`, and is answered past the 2 s tmux
/// gets under `STUB_SLOW` (#2695).
fn start_rig(f: &Fix) -> Vec<(&'static str, String)> {
    std::fs::create_dir_all(f.0.join(".claude")).unwrap();
    claude_dir(&f.0, "2");
    let d = f.0.display();
    std::fs::create_dir_all(f.0.join("w/a b'c")).unwrap();
    std::fs::write(f.0.join("cwd"), format!("{d}/w/a b'c")).unwrap();
    let shell = fake::board_row_at(&[(Field::Id, "%5"), (Field::Cmd, "bash")]);
    std::fs::write(f.0.join("shell-row"), shell + "\n").unwrap();
    let body = format!(
        "case \"$1\" in\n\
         display-message) case \"$*\" in\n\
           *'-t %7 '*) printf '\\n' ;;\n\
           *' #{{window_id}}'*'#{{@cockpit_dir}}'*) printf '%s\\037%s\\037%s\\n' \"${{STUB_WIN-@3}}\" \"$(cat '{d}/cwd')\" \"$(cat '{d}/dir' 2>/dev/null)\" ;;\n\
           *' #{{window_id}}'*) printf '%s\\037%s\\n' \"${{STUB_WIN-@3}}\" \"$(cat '{d}/cwd')\" ;;\n\
           *) [ -z \"$STUB_ROWFAIL\" ] || exit 1; cat '{d}/row' 2>/dev/null || cat '{d}/shell-row' ;;\n\
         esac ;;\n\
         show-option) case \"$*\" in\n\
           *@cockpit_agents_glob*) printf '|claude|\\n' ;;\n\
         esac ;;\n\
         new-window) printf '%s\\n' \"$@\" > '{d}/'\"$1\"; [ -z \"$STUB_SLOW\" ] || sleep 3\n\
           [ -z \"$STUB_FAIL\" ] ;;\n\
         esac\n"
    );
    fake::stub_tmux(&f.0.join("stub-tmux"), &body);
    vec![
        ("COCKPIT_TMUX", format!("{d}/stub-tmux")),
        ("HOME", d.to_string()),
        ("XDG_STATE_HOME", format!("{d}/state")),
        ("COCKPIT_CLAUDE", "/o p/zz-claude".into()),
    ]
}

/// `cockpit-tui accounts <a>` on `env`: its exit status, its stdout and its stderr.
fn accounts_out(a: &[&str], env: &[(&str, String)]) -> (Option<i32>, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .arg("accounts")
        .args(a)
        .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// `cockpit-tui accounts <a>` on `env`: its exit status, and stdout then stderr.
fn accounts_on(a: &[&str], env: &[(&str, String)]) -> (Option<i32>, String) {
    let (code, out, err) = accounts_out(a, env);
    (code, out + &err)
}

/// #2467: from a shell pane whose @cockpit_dir names a folder, the window opens in that folder,
/// the one the bar and every shell reader name for the pane, not in its cwd.
#[test]
fn accounts_start_from_a_shell_pane_opens_in_its_cockpit_dir() {
    let f = fixture("acct-start-dir");
    let env = start_rig(&f);
    let dir = format!("{}/w/hand", f.0.display());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(f.0.join("dir"), &dir).unwrap();
    let p2 = std::fs::canonicalize(f.0.join(".claude-2")).unwrap();
    assert_eq!(accounts_on(&["start", "2", "%5"], &env), (Some(0), String::new()));
    let set = format!(
        "env {} 'CLAUDE_CONFIG_DIR={}' {} '/o p/zz-claude'",
        stripped(),
        p2.display(),
        none_word(&f)
    );
    let run = entered(
        &dir,
        &format!("cockpit: claude for 2 did not start: {dir} is gone or can't be entered"),
        &set,
    );
    let opened = std::fs::read_to_string(f.0.join("new-window")).ok();
    assert_eq!(opened, Some(format!("new-window\n-a\n-t\n@3\n-c\n{dir}\n{run}\n")));
}

#[test]
fn accounts_start_opens_the_accounts_window_after_the_panes_in_its_folder() {
    let f = fixture("acct-start");
    let mut env = start_rig(&f);
    let p2 = std::fs::canonicalize(f.0.join(".claude-2")).unwrap();
    let nw = f.0.join("new-window");
    let opened = || std::fs::read_to_string(&nw).ok();
    assert_eq!(accounts_on(&["start", "2", "%5"], &env), (Some(0), String::new()));
    let set = format!(
        "env {} 'CLAUDE_CONFIG_DIR={}' {} '/o p/zz-claude'",
        stripped(),
        p2.display(),
        none_word(&f)
    );
    let cwd = format!("{}/w/a b'c", f.0.display());
    let run = entered(
        &cwd,
        &format!("cockpit: claude for 2 did not start: {cwd} is gone or can't be entered"),
        &set,
    );
    assert_eq!(opened(), Some(format!("new-window\n-a\n-t\n@3\n-c\n{cwd}\n{run}\n")));
    // the default dir runs with the variable unset, as the board names it for a pane with none
    assert_eq!(accounts_on(&["start", "main", "%5"], &env), (Some(0), String::new()));
    let unset = format!("env {} -u CLAUDE_CONFIG_DIR {} '/o p/zz-claude'", stripped(), none_word(&f));
    let run = entered(
        &cwd,
        &format!("cockpit: claude for main did not start: {cwd} is gone or can't be entered"),
        &unset,
    );
    assert_eq!(opened(), Some(format!("new-window\n-a\n-t\n@3\n-c\n{cwd}\n{run}\n")));
    let said = |a: &[&str], env: &[(&str, String)], why: &str| {
        let (code, out) = accounts_on(a, env);
        assert!(code == Some(1) && out.contains(why), "{a:?}: {code:?} {out}");
    };
    said(&["start", "p9", "%5"], &env, "\"p9\" is not an account");
    said(&["start", "2", "%7"], &env, "%7 is not there");
    env.push(("STUB_FAIL", "1".into()));
    said(&["start", "2", "%5"], &env, "tmux opened no window for 2");
}

/// #2467: a read of the pane tmux does not answer leaves its folder unknown, as `workdir` says with
/// its exit 3: `accounts start` opens no window and says why, exit 1.
#[test]
fn accounts_start_opens_no_window_when_tmux_does_not_answer_the_pane_read() {
    let f = fixture("acct-start-rowfail");
    let mut env = start_rig(&f);
    env.push(("STUB_ROWFAIL", "1".into()));
    let line = "cockpit-tui: accounts: no window opened for 2: tmux did not answer the read of the pane\n";
    assert_eq!(accounts_on(&["start", "2", "%5"], &env), (Some(1), line.to_string()));
    assert!(!f.0.join("new-window").exists(), "no window opens");
}

/// #2695: a window tmux does not answer in 2 s may still open: `accounts start` says so, not that
/// tmux opened no window, so a second try from the picker is not made blind. The stand-in took the
/// new-window first.
#[test]
fn accounts_start_says_a_window_tmux_does_not_answer_may_still_open() {
    let f = fixture("acct-start-late");
    let mut env = start_rig(&f);
    env.push(("STUB_SLOW", "1".into()));
    let late = "cockpit-tui: accounts: tmux did not answer new-window in 2 s; it may still do it\n".to_string();
    assert_eq!(accounts_on(&["start", "2", "%5"], &env), (Some(1), late));
    assert!(f.0.join("new-window").exists(), "tmux got the new-window");
}

#[test]
fn accounts_start_takes_the_folder_the_board_shows_for_an_agents_pane() {
    let f = fixture("acct-start-dir");
    let env = start_rig(&f);
    let tree = f.0.join("tree b");
    std::fs::create_dir_all(&tree).unwrap();
    let tree = std::fs::canonicalize(&tree).unwrap().display().to_string();
    // an idle agent whose @cockpit_dir (Field::Dir) names another tree than tmux's folder
    let mut row = vec![""; cockpit_tui::data::FIELDS_N];
    (row[Field::Id.i()], row[Field::State.i()], row[Field::Dir.i()]) = ("%5", "idle", tree.as_str());
    std::fs::write(f.0.join("row"), row.join("\u{1f}") + "\n").unwrap();
    assert_eq!(accounts_on(&["start", "2", "%5"], &env), (Some(0), String::new()));
    let got = std::fs::read_to_string(f.0.join("new-window")).unwrap_or_default();
    assert_eq!(got.lines().nth(5), Some(tree.as_str()), "{got}");
}

/// The accounts picker reads the accounts before it opens its screen: with none it says why and
/// exits 2, which scripts/tm shows. The menu's verb is gone, so a board asked for it answers with
/// its usage.
#[test]
fn accounts_pick_with_no_account_says_why_and_the_menu_verb_is_gone() {
    let f = fixture("acct-pick");
    let mut env = start_rig(&f);
    let (code, out) = accounts_on(&["menu", "%5", "/dev/pts/9"], &env);
    assert!(
        code == Some(2) && out.contains("usage: cockpit-tui accounts [pick | start"),
        "{code:?} {out}"
    );
    assert_eq!(accounts_on(&["pick", "%5"], &env).0, Some(2), "pick takes no argument");
    let empty = f.0.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    env.retain(|(k, _)| *k != "HOME");
    env.push(("HOME", empty.display().to_string()));
    let (code, out) = accounts_on(&["pick"], &env);
    assert!(code == Some(2) && out.contains("no account: no ~/.claude folder"), "{code:?} {out}");
}

/// #1941: an `accounts/` folder open to others would refuse every row's reading, and a row has no
/// room for the reason. The picker says it once, whole with its fix, and exits 2 before it opens
/// its screen, which scripts/tm shows until a key.
#[test]
fn accounts_pick_says_once_and_whole_why_it_refuses_an_open_accounts_folder() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture("acct-pick-open");
    let env = start_rig(&f);
    let dir = f.0.join("state/tmux-cockpit/accounts");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, out, err) = accounts_out(&["pick"], &env);
    let want = "tmux-cockpit/accounts is not a private folder: it has mode 755: chmod 700 it\n";
    assert!(
        code == Some(2) && out.is_empty() && err.lines().count() == 1 && err.ends_with(want),
        "{code:?} {out} {err}"
    );
}

#[test]
fn accounts_start_refuses_a_claude_path_that_holds_an_equals_sign() {
    let f = fixture("acct-start-eq");
    let mut env = start_rig(&f);
    // env would take the path for a setting and run no claude at all
    env.retain(|(k, _)| *k != "COCKPIT_CLAUDE");
    env.push(("COCKPIT_CLAUDE", "/o=p/zz-claude".into()));
    let (code, out) = accounts_on(&["start", "2", "%5"], &env);
    assert!(code == Some(1) && out.contains("\"/o=p/zz-claude\" holds ="), "{code:?} {out}");
    assert!(!f.0.join("new-window").exists(), "no window opens");
}

#[test]
fn accounts_start_refuses_a_claude_path_that_starts_with_a_dash() {
    let f = fixture("acct-start-dash");
    let mut env = start_rig(&f);
    // env -u, and a script's interpreter, would read it as an option and run no claude
    env.retain(|(k, _)| *k != "COCKPIT_CLAUDE");
    env.push(("COCKPIT_CLAUDE", "-zz/claude".into()));
    let (code, out) = accounts_on(&["start", "main", "%5"], &env);
    assert!(code == Some(1) && out.contains("\"-zz/claude\" starts with -"), "{code:?} {out}");
    assert!(!f.0.join("new-window").exists(), "no window opens");
}

/// #1815: [`start_rig`]'s home and env, its stub tmux answering `%5`'s window, `%7` with nothing,
/// the board's FIELDS read of a pane with `row` when that file is there, else with start_rig's
/// `shell-row` (#2467), the board's list-panes with `rows` when that file is there, as each listing
/// asks for them and cut in the first `STUB_CUTS` listings ([`fake::LISTED`], #2718), each
/// list-panes adding a line to `list-panes` (#1816), the agent list with `claude`, or nothing under
/// `STUB_NOGLOB` (#2056), and `@cockpit_tui_cmd` with `'/b/c t'` unless `STUB_NOCMD` is set. Under
/// `STUB_NOLIST` its list-panes, under `STUB_OPTFAIL` its show-options, which reads
/// `@cockpit_tui_cmd`, and under `STUB_GLOBFAIL` its show-option of the agent list, fail with words
/// of their own. It writes new-window's arguments to `new-window`, fails it under `STUB_FAIL`, and
/// answers it past the 2 s tmux gets under `STUB_SLOW` (#2695). Its `TMUX_COCKPIT_DIR` is a plugin
/// folder whose install.sh writes its arguments and CLAUDE_CONFIG_DIR to `install.log`, and fails
/// under `INSTALL_FAIL`. Its `COCKPIT_CLAUDE` is a stub by full path, `zz-claude`, that adds to
/// `claude.log` a line of its arguments, its CLAUDE_CONFIG_DIR and each of [`LOGIN_VARS`] it was
/// given. On `auth login` it then exits 0. Else it prints `STUB_OUT`, nothing when that is unset,
/// and exits `STUB_AUTH`, 0 when that is unset; `kill` ends it by a signal. `STUB_SWAP` names a
/// folder of the fixture's that it first moves to `moved`, putting a link to it in its place: never
/// a folder it was told by CLAUDE_CONFIG_DIR, which a mutant could leave as the caller's own.
fn add_rig(f: &Fix) -> Vec<(&'static str, String)> {
    let mut env = start_rig(f);
    let d = f.0.display();
    let body = format!(
        "{listed}case \"$1\" in\n\
         display-message) case \"$*\" in\n\
           *'-t %7 '*) printf '\\n' ;;\n\
           *' #{{pane_id}}'*) cat '{d}/row' 2>/dev/null || cat '{d}/shell-row' ;;\n\
           *) printf '@3\\037%s\\n' \"$(cat '{d}/cwd')\" ;;\n\
         esac ;;\n\
         list-panes) echo >> '{d}/list-panes'\n\
           [ -z \"$STUB_NOLIST\" ] || {{ echo 'zz no list' >&2; exit 1; }}\n\
           {{ cat '{d}/rows' 2>/dev/null || :; }} | listed \"$@\" ;;\n\
         show-options) [ -z \"$STUB_OPTFAIL\" ] || {{ echo 'zz no option' >&2; exit 1; }}\n\
           printf 'status\\037on\\0371\\n'\n\
           [ -z \"$STUB_POOL\" ] || printf '@cockpit_pool\\037%s\\0371\\n' \"$STUB_POOL\"\n\
           [ -n \"$STUB_NOCMD\" ] || printf '@cockpit_tui_cmd\\037%s\\0371\\n' \"'/b/c t'\" ;;\n\
         show-option) case \"$*\" in\n\
           *@cockpit_agents_glob*) [ -z \"$STUB_GLOBFAIL\" ] || {{ echo 'zz no glob' >&2; exit 1; }}\n\
             [ -n \"$STUB_NOGLOB\" ] || printf '|claude|\\n' ;;\n\
           *) printf '|claude|\\n' ;;\n\
         esac ;;\n\
         new-window) printf '%s\\n' \"$@\" > '{d}/new-window'; [ -z \"$STUB_SLOW\" ] || sleep 3\n\
           [ -z \"$STUB_FAIL\" ] ;;\n\
         esac\n",
        listed = fake::LISTED
    );
    fake::stub_tmux(&f.0.join("stub-tmux"), &body);
    let plugin = f.0.join("plugin");
    std::fs::create_dir_all(&plugin).unwrap();
    let install = format!("#!/bin/sh\nprintf '%s %s\\n' \"$*\" \"$CLAUDE_CONFIG_DIR\" >> '{d}/install.log'\n[ -z \"$INSTALL_FAIL\" ]\n");
    fake::write_exec(&plugin.join("install.sh"), &install);
    env.push(("TMUX_COCKPIT_DIR", plugin.display().to_string()));
    let given: String = LOGIN_VARS.iter().map(|v| format!("${{{v}+ {v}}}")).collect();
    let claude = format!(
        "#!/bin/sh\n\
         printf '%s|%s|%s\\n' \"$*\" \"$CLAUDE_CONFIG_DIR\" \"{given}\" >> '{d}/claude.log'\n\
         [ \"$*\" != 'auth login' ] || exit 0\n\
         case $STUB_SWAP in '{d}/'*) mv \"$STUB_SWAP\" '{d}/moved' && ln -s '{d}/moved' \"$STUB_SWAP\" ;; esac\n\
         [ \"$STUB_AUTH\" != kill ] || kill -9 $$\n\
         printf '%s' \"${{STUB_OUT-}}\"\n\
         exit \"${{STUB_AUTH:-0}}\"\n"
    );
    fake::write_exec(&f.0.join("zz-claude"), &claude);
    env.retain(|(k, _)| *k != "COCKPIT_CLAUDE");
    env.push(("COCKPIT_CLAUDE", format!("{d}/zz-claude")));
    env
}

/// #1815: what can log claude in from the caller's environment, which `accounts login` asks
/// claude with none of, and which a claude `accounts start` opens gets none of (#1958).
const LOGIN_VARS: [&str; 13] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "ANTHROPIC_PROFILE",
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_ORGANIZATION_ID",
];

/// #1958: the words the board's `env` starts with, `-u` and each of [`LOGIN_VARS`].
fn stripped() -> String {
    LOGIN_VARS.map(|v| format!("-u {v}")).join(" ")
}

/// #1862: what `claude auth status` prints for a folder that is not logged in, as the docs give
/// it (<https://code.claude.com/docs/en/cli-reference>): JSON whose `authMethod` is `none`.
const NOT_LOGGED_IN: &str = r#"{"authMethod":"none"}"#;

/// #1815: the folder `d`'s mark as `accounts add` hands it on: its own entry's device and inode.
fn mark_of(d: &Path) -> String {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(d).unwrap();
    format!("{}:{}", m.dev(), m.ino())
}

/// The lines of `f`, or none when it is not there.
fn lines_of(f: &Path) -> Vec<String> {
    std::fs::read_to_string(f)
        .map(|s| s.lines().map(String::from).collect())
        .unwrap_or_default()
}

/// `s` as one shell word, as cockpit-tui quotes one: in single quotes, each `'` and `\` outside.
fn shq(s: &str) -> String {
    let mut word = String::from("'");
    for c in s.chars() {
        match c {
            '\'' => word.push_str(r"'\''"),
            '\\' => word.push_str(r"'\\'"),
            c => word.push(c),
        }
    }
    word.push('\'');
    word
}

/// #1815: Add account makes the next `.claude-<N>` from 2 up that no entry holds, mode 0700 and
/// empty, and opens a window after the pane's, in home, that runs `accounts login` on it and its
/// mark with the board's command from `@cockpit_tui_cmd`, which logs claude in under it. For a
/// pane that is gone, or with no `@cockpit_tui_cmd`, it makes nothing, and when tmux opens no
/// window the folder goes again.
#[test]
fn accounts_add_makes_the_next_folder_and_logs_in_in_a_window_after_the_pane() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture("acct-add");
    let mut env = add_rig(&f);
    // `.claude-2` is an account, and a file holds the name `.claude-3`
    std::fs::write(f.0.join(".claude-3"), "").unwrap();
    assert_eq!(accounts_on(&["add", "%5"], &env), (Some(0), String::new()));
    let h = f.0.display().to_string();
    let four = format!("{h}/.claude-4");
    let mode = std::fs::metadata(&four).map(|m| m.permissions().mode() & 0o7777);
    assert_eq!(mode.ok(), Some(0o700), "a folder of its own");
    assert_eq!(std::fs::read_dir(&four).map(|d| d.count()).ok(), Some(0), "made empty");
    let run = format!("exec '/b/c t' accounts login {} {}", shq(&four), shq(&mark_of(Path::new(&four))));
    let want = format!("new-window\n-a\n-t\n@3\n-n\nadd account 4\n-c\n{h}\n{run}\n");
    assert_eq!(std::fs::read_to_string(f.0.join("new-window")).ok(), Some(want));
    let said = |a: &[&str], env: &[(&str, String)], why: &str| {
        let (code, out) = accounts_on(a, env);
        assert!(code == Some(1) && out.contains(why), "{a:?}: {code:?} {out}");
    };
    said(&["add", "%7"], &env, "%7 is not there");
    assert!(!f.0.join(".claude-5").exists(), "no folder for a pane that is gone");
    env.push(("STUB_NOCMD", "1".into()));
    said(&["add", "%5"], &env, "@cockpit_tui_cmd is not set");
    assert!(!f.0.join(".claude-5").exists(), "no folder with no command to finish it");
    env.retain(|(k, _)| *k != "STUB_NOCMD");
    env.push(("STUB_FAIL", "1".into()));
    said(&["add", "%5"], &env, "tmux opened no window to log in");
    assert!(!f.0.join(".claude-5").exists(), "the folder goes with the window");
    assert!(Path::new(&four).is_dir(), "the first add's folder stays");
}

/// #2695: when tmux does not answer the login window's new-window, the window may still open and
/// log in under the folder, so Add account keeps it, empty, names it and exits 1.
#[test]
fn accounts_add_keeps_the_folder_for_a_window_tmux_did_not_answer() {
    let f = fixture("acct-add-late");
    let mut env = add_rig(&f);
    env.push(("STUB_SLOW", "1".into()));
    let n = (2..).find(|n| !f.0.join(format!(".claude-{n}")).exists()).unwrap();
    let dir = f.0.join(format!(".claude-{n}"));
    let (code, out) = accounts_on(&["add", "%5"], &env);
    let want = format!(
        "tmux did not answer new-window in 2 s; it may still do it. {} is kept for its login. If no Add account window opens, it is empty and safe to remove",
        dir.display()
    );
    assert!(code == Some(1) && out.contains(&want), "{code:?} {out}");
    assert_eq!(std::fs::read_dir(&dir).map(|d| d.count()).ok(), Some(0), "kept, empty");
    assert!(f.0.join("new-window").exists(), "the window was asked for");
}

/// #1815: when tmux does not answer for `@cockpit_tui_cmd`, Add account says so in tmux's words,
/// not that the option is unset, and makes no folder.
#[test]
fn accounts_add_gives_tmuxs_words_when_tmux_gives_no_boards_command() {
    let f = fixture("acct-add-opt");
    let mut env = add_rig(&f);
    env.push(("STUB_OPTFAIL", "1".into()));
    let (code, out) = accounts_on(&["add", "%5"], &env);
    let why = "tmux gave no @cockpit_tui_cmd: zz no option";
    assert!(
        code == Some(1) && out.contains(why) && !out.contains("is not set"),
        "{code:?} {out}"
    );
    assert!(!f.0.join(".claude-3").exists(), "no folder");
}

/// #1815: once claude says the folder is logged in, `accounts login` runs the plugin's
/// install.sh --hooks for the account's folder, then copies into its `.claude.json` main's trust
/// values alone: each folder `~/.claude.json` holds `hasTrustDialogAccepted: true` for, under its
/// exact key. A project's other values, `false`, a value that is not `true`, and the file's own
/// keys stay out; the account's own values, their order and the file's mode stay.
#[test]
fn accounts_login_installs_the_hooks_and_copies_only_mains_trust_values() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture("acct-login");
    let env = add_rig(&f);
    let four = claude_dir(&f.0, "4").display().to_string();
    let main = concat!(
        r#"{"oauthAccount":{"emailAddress":"zz-secret-1"},"mcpServers":{"s":{"env":{"T":"zz-secret-2"}}},"#,
        r#""projects":{"/p/a b":{"hasTrustDialogAccepted":true,"mcpServers":{"m":{"env":{"K":"zz-secret-3"}}},"#,
        r#""lastPrompt":"zz-secret-4"},"/p/b":{"hasTrustDialogAccepted":true},"#,
        r#""/p/c":{"hasTrustDialogAccepted":false},"/p/d":{},"/p/e":{"hasTrustDialogAccepted":"true"},"#,
        r#""/p/é/":{"hasTrustDialogAccepted":true}}}"#
    );
    std::fs::write(f.0.join(".claude.json"), main).unwrap();
    let target = Path::new(&four).join(".claude.json");
    let own = r#"{"userID":"own","projects":{"/p/b":{"allowedTools":["Bash"],"hasTrustDialogAccepted":false}}}"#;
    std::fs::write(&target, own).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
    let (code, out, err) = accounts_out(&["login", &four], &env);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    let installed = std::fs::read_to_string(f.0.join("install.log")).ok();
    assert_eq!(installed, Some(format!("--hooks {four}\n")));
    let want = r#"{
  "userID": "own",
  "projects": {
    "/p/b": {
      "allowedTools": [
        "Bash"
      ],
      "hasTrustDialogAccepted": true
    },
    "/p/a b": {
      "hasTrustDialogAccepted": true
    },
    "/p/é/": {
      "hasTrustDialogAccepted": true
    }
  }
}"#;
    assert_eq!(std::fs::read_to_string(&target).ok().as_deref(), Some(want));
    let mode = std::fs::metadata(&target).map(|m| m.permissions().mode() & 0o7777);
    assert_eq!(mode.ok(), Some(0o644), "its mode kept");
    let mut left: Vec<String> = std::fs::read_dir(&four)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, [".claude.json"], "no temp file left");
    for line in [
        "account 4 is logged in",
        "3 more folders trusted",
        "no claude in tmux runs on account 4 as the board sees it; one started outside tmux, or in a pane whose cockpit hooks have not run on it, is not seen",
        "Enter closes this window",
    ] {
        assert!(out.contains(line), "{line:?} in {out}");
    }
}

/// #2714: the same-login check reads no `@cockpit_pool`: a folder only the pool lets in holds no
/// login it could share. So `accounts login` asks nothing of `.claude-x`, which the pool names and
/// whose `.claude.json` cannot be read, and names no account x.
#[test]
fn accounts_login_asks_no_folder_only_the_pool_lets_in_for_the_same_login() {
    let f = fixture("acct-login-pool");
    let mut env = add_rig(&f);
    env.push(("STUB_POOL", "main x".into()));
    let four = claude_dir(&f.0, "4");
    std::fs::write(
        four.join(".claude.json"),
        r#"{"oauthAccount":{"emailAddress":"zz@x.y","organizationUuid":"o"}}"#,
    )
    .unwrap();
    let x = claude_dir(&f.0, "x");
    std::fs::write(x.join(".claude.json"), "{not json").unwrap();
    let (code, out) = accounts_on(&["login", &four.display().to_string()], &env);
    assert!(
        out.contains("account 4 is logged in as zz@x.y") && !out.contains("account x"),
        "{code:?} {out}"
    );
}

/// #1815: no trust is written while a claude runs on the account as the board sees it: a pane the
/// hooks marked whose `@cockpit_cfg` is the account's folder and whose agent runs. Its hooks are
/// installed still. A pane on another account, or one on it whose agent ended, does not hold it
/// back.
#[test]
fn accounts_login_copies_no_trust_while_a_claude_runs_on_the_folder() {
    let f = fixture("acct-login-busy");
    let mut env = add_rig(&f);
    // a proc where pid 4242 runs a shell and nothing under it: an agent that ended
    env.push(("COCKPIT_PROC_DIR", fake_procs(&f, &[("4242", "", "bash", "4242")])));
    let four = claude_dir(&f.0, "4").display().to_string();
    let two = f.0.join(".claude-2").display().to_string();
    let main = r#"{"projects":{"/p/a":{"hasTrustDialogAccepted":true}}}"#;
    std::fs::write(f.0.join(".claude.json"), main).unwrap();
    let target = Path::new(&four).join(".claude.json");
    let own = r#"{"projects":{}}"#;
    std::fs::write(&target, own).unwrap();
    let row = |id: &str, cmd: &str, cfg: &str| {
        let mut r = vec![""; cockpit_tui::data::FIELDS_N];
        (
            r[Field::Id.i()],
            r[Field::Cmd.i()],
            r[Field::State.i()],
            r[Field::Pid.i()],
            r[Field::Cfg.i()],
        ) = (id, cmd, "idle", "4242", cfg);
        r[Field::Win.i()] = "@1";
        r.join("\u{1f}") + "\n"
    };
    std::fs::write(f.0.join("rows"), row("%5", "claude", &four) + &row("%6", "claude", &two)).unwrap();
    let (code, out) = accounts_on(&["login", &four], &env);
    let busy = "claude runs on account 4 in %5, so no trust was copied";
    assert!(code == Some(1) && out.contains(busy), "{code:?} {out}");
    assert_eq!(std::fs::read_to_string(&target).ok().as_deref(), Some(own), "not written");
    let installed = std::fs::read_to_string(f.0.join("install.log")).ok();
    assert_eq!(installed, Some(format!("--hooks {four}\n")), "the hooks still");
    std::fs::write(f.0.join("rows"), row("%6", "claude", &two) + &row("%7", "bash", &four)).unwrap();
    let (code, out) = accounts_on(&["login", &four], &env);
    assert!(code == Some(0) && out.contains("1 more folder trusted"), "{code:?} {out}");
    // all trusted already: it says so and writes nothing
    let before = std::fs::read_to_string(&target).ok();
    let (code, out) = accounts_on(&["login", &four], &env);
    assert!(code == Some(0) && out.contains("trusts each folder"), "{code:?} {out}");
    assert_eq!(std::fs::read_to_string(&target).ok(), before);
}

/// #1815: whether the login finished is `claude auth status`'s answer, from the claude the login
/// window runs (`COCKPIT_CLAUDE`), under the folder, with none of the variables that log claude in
/// from the caller's environment. `accounts login` first runs `claude auth login` the same way
/// (#1817).
#[test]
fn accounts_login_asks_claude_auth_status_under_the_folder_with_no_login_from_the_env() {
    let f = fixture("acct-login-ask");
    let mut env = add_rig(&f);
    for v in LOGIN_VARS {
        env.push((v, "zz".into()));
    }
    let four = claude_dir(&f.0, "4").display().to_string();
    let (code, out) = accounts_on(&["login", &four], &env);
    assert!(code == Some(0) && out.contains("account 4 is logged in"), "{code:?} {out}");
    let log = f.0.join("claude.log");
    assert_eq!(lines_of(&log), [format!("auth login|{four}|"), format!("auth status|{four}|")]);
    // the stub names a login variable it is given
    let st = Command::new(f.0.join("zz-claude"))
        .arg("x")
        .env_clear()
        .env("CLAUDE_CONFIG_DIR", "c")
        .env("ANTHROPIC_PROFILE", "zz")
        .status()
        .unwrap();
    assert!(st.success());
    assert_eq!(lines_of(&log)[2], "x|c| ANTHROPIC_PROFILE");
}

/// #1815: claude says the folder is not logged in, so its login did not finish: `accounts login`
/// removes the folder when the mark of the add that made it comes with the call, and says so. A
/// path that is not `$HOME/.claude-<N>` as that add makes one, or is a link, is left as it is, its
/// own mark or not.
#[test]
fn accounts_login_removes_the_folder_a_login_did_not_finish_and_only_that() {
    let f = fixture("acct-login-none");
    let mut env = add_rig(&f);
    env.push(("STUB_AUTH", "1".into()));
    env.push(("STUB_OUT", NOT_LOGGED_IN.into()));
    let four = f.0.join(".claude-4");
    std::fs::create_dir_all(&four).unwrap();
    std::fs::write(four.join(".claude.json"), "{}").unwrap();
    let (code, out) = accounts_on(&["login", &four.display().to_string(), &mark_of(&four)], &env);
    let gone = out.contains("the login did not finish") && out.contains("Enter closes this window");
    assert!(code == Some(1) && gone, "{code:?} {out}");
    assert!(!four.exists(), "removed");
    assert!(!f.0.join("install.log").exists(), "no hooks for no account");
    std::fs::create_dir_all(f.0.join("real")).unwrap();
    std::os::unix::fs::symlink(f.0.join("real"), f.0.join(".claude-5")).unwrap();
    let kept = [".claude-5", ".claude-b", ".claude-06", ".claude-1", "x/.claude-7"].map(|d| f.0.join(d));
    for d in &kept[1..] {
        std::fs::create_dir_all(d).unwrap();
    }
    for d in &kept {
        let (code, out) = accounts_on(&["login", &d.display().to_string(), &mark_of(d)], &env);
        assert!(
            code == Some(1) && out.contains("is no folder accounts add makes"),
            "{d:?}: {code:?} {out}"
        );
        assert!(d.exists(), "{d:?} stays");
    }
    assert!(f.0.join("real").is_dir(), "a link's folder stays");
}

/// #1815: a `.claude-<N>` that holds sessions and history but no login, as one used with an API
/// key or logged out does. `accounts login` on it without the mark of the add that made it, or
/// with another mark, says the login is not finished and removes nothing. Nor does it remove a
/// link put in the folder's place while claude answers, or the folder the link names.
#[test]
fn accounts_login_removes_only_a_folder_this_add_made() {
    let f = fixture("acct-login-mark");
    let mut env = add_rig(&f);
    env.push(("STUB_AUTH", "1".into()));
    env.push(("STUB_OUT", NOT_LOGGED_IN.into()));
    let seven = f.0.join(".claude-7");
    std::fs::create_dir_all(seven.join("projects")).unwrap();
    std::fs::write(seven.join("history.jsonl"), "{}\n").unwrap();
    let dir = seven.display().to_string();
    let mark = mark_of(&seven);
    let other = format!("{mark}0");
    for a in [&["login", dir.as_str()][..], &["login", dir.as_str(), other.as_str()][..]] {
        let (code, out) = accounts_on(a, &env);
        let kept = out.contains("the login is not finished") && out.contains("it stays");
        assert!(code == Some(1) && kept, "{a:?}: {code:?} {out}");
        assert!(seven.join("history.jsonl").exists(), "{a:?}: the folder and its files stay");
    }
    // the stub moves the folder to `moved` and puts a link to it in its place
    env.push(("STUB_SWAP", dir.clone()));
    let (code, out) = accounts_on(&["login", &dir, &mark], &env);
    assert!(code == Some(1) && out.contains("it stays"), "{code:?} {out}");
    assert!(seven.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()), "the link stays");
    assert!(f.0.join("moved/history.jsonl").exists(), "the folder it names stays");
    assert_eq!(
        lines_of(&f.0.join("claude.log")).len(),
        6,
        "claude logged in and was asked each time"
    );
}

/// #1815: when `claude auth status` ends with no answer, neither exit 0 nor exit 1 with JSON whose
/// `authMethod` is `none`, `accounts login` cannot tell whether the login finished: it says what
/// happened, removes nothing, even with the mark of the add that made the folder, runs no step and
/// exits 1. Here exit 1 with no output, as a crash of claude ends (#1862), another exit, a signal,
/// and no claude to run.
#[test]
fn accounts_login_removes_nothing_when_claude_gives_no_answer() {
    let f = fixture("acct-login-noword");
    let env = add_rig(&f);
    let four = f.0.join(".claude-4");
    std::fs::create_dir_all(&four).unwrap();
    let dir = four.display().to_string();
    let mark = mark_of(&four);
    let claude = format!("{}/zz-claude", f.0.display());
    let none = format!("{}/none/zz-claude", f.0.display());
    let cases = [
        (
            &["login", dir.as_str(), mark.as_str()][..],
            ("STUB_AUTH", "1"),
            format!("as {claude} auth status exited 1 with no output,"),
        ),
        (
            &["login", dir.as_str()][..],
            ("STUB_AUTH", "2"),
            format!("as {claude} auth status exited 2,"),
        ),
        (
            &["login", dir.as_str(), mark.as_str()][..],
            ("STUB_AUTH", "2"),
            format!("as {claude} auth status exited 2,"),
        ),
        (
            &["login", dir.as_str(), mark.as_str()][..],
            ("STUB_AUTH", "kill"),
            format!("as {claude} auth status was ended by a signal,"),
        ),
        (
            &["login", dir.as_str(), mark.as_str()][..],
            ("COCKPIT_CLAUDE", none.as_str()),
            format!("as {none} auth status could not run, No such file or directory"),
        ),
    ];
    for (a, (k, v), why) in cases {
        let mut env = env.clone();
        env.retain(|(e, _)| *e != k);
        env.push((k, v.to_string()));
        let (code, out) = accounts_on(a, &env);
        let word = format!("no word on whether {dir} is logged in, ");
        assert!(
            code == Some(1) && out.contains(&word) && out.contains(&why),
            "{a:?} {k}={v}: {code:?} {out}"
        );
        assert!(out.contains("so it is left as it is and no step ran"), "{out}");
        assert!(four.is_dir(), "{a:?} {k}={v}: the folder stays");
    }
    assert!(!f.0.join("install.log").exists(), "no step ran");
}

/// #1815: when the accounts cannot be read, the board cannot tell which panes run on the account,
/// so `accounts login` copies no trust and says why, though it installs the hooks. Here HOME cannot
/// be listed while each path under it still resolves, and a claude runs on the folder, which the
/// same call sees once HOME can be listed again.
#[test]
fn accounts_login_copies_no_trust_when_the_accounts_cannot_be_read() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture("acct-login-unread");
    let env = add_rig(&f);
    let four = claude_dir(&f.0, "4");
    let dir = four.display().to_string();
    let (target, own) = untrusted(&f.0, &four);
    let mut r = vec![""; cockpit_tui::data::FIELDS_N];
    (r[Field::Id.i()], r[Field::Cmd.i()], r[Field::State.i()], r[Field::Cfg.i()]) = ("%5", "claude", "idle", dir.as_str());
    r[Field::Win.i()] = "@1";
    std::fs::write(f.0.join("rows"), r.join("\u{1f}") + "\n").unwrap();
    std::fs::set_permissions(&f.0, std::fs::Permissions::from_mode(0o300)).unwrap();
    let (code, out) = accounts_on(&["login", &dir], &env);
    std::fs::set_permissions(&f.0, std::fs::Permissions::from_mode(0o755)).unwrap();
    let why = format!(
        "the board cannot tell whether a claude runs on account 4, so no trust was copied: HOME {} cannot be read",
        f.0.display()
    );
    assert!(code == Some(1) && out.contains(&why), "{code:?} {out}");
    assert_eq!(std::fs::read_to_string(&target).ok().as_deref(), Some(own), "not written");
    assert_eq!(lines_of(&f.0.join("install.log")), [format!("--hooks {dir}")], "the hooks still");
    let (code, out) = accounts_on(&["login", &dir], &env);
    let busy = "claude runs on account 4 in %5, so no trust was copied";
    assert!(code == Some(1) && out.contains(busy), "{code:?} {out}");
}

/// #1815: when tmux gives no list of panes, the board cannot tell whether a claude runs on the
/// account: `accounts login` copies no trust, says so in tmux's words, and exits 1.
#[test]
fn accounts_login_copies_no_trust_when_tmux_gives_no_pane_list() {
    let f = fixture("acct-login-nolist");
    let mut env = add_rig(&f);
    env.push(("STUB_NOLIST", "1".into()));
    let four = claude_dir(&f.0, "4");
    let (target, own) = untrusted(&f.0, &four);
    let (code, out) = accounts_on(&["login", &four.display().to_string()], &env);
    let why = "the board cannot tell whether a claude runs on account 4, so no trust was copied: tmux gave no list of panes: zz no list";
    assert!(code == Some(1) && out.contains(why), "{code:?} {out}");
    assert_eq!(std::fs::read_to_string(&target).ok().as_deref(), Some(own), "not written");
}

/// #2718: the board reads the account's panes through the one pane listing. Cut at each of its
/// three reads, the listing leaves the board unable to tell whether a claude runs on the account:
/// `accounts login` copies no trust, says why and exits 1. Before, the cut row was left out, and
/// main's trust was copied into the folder of an account a claude runs on.
#[test]
fn accounts_login_copies_no_trust_when_tmux_cuts_the_pane_list_at_each_read() {
    let f = fixture("acct-login-cut");
    let mut env = add_rig(&f);
    env.push(("STUB_CUTS", "99".into()));
    env.push(("STUB_CUTN", f.0.join("cutn").display().to_string()));
    let four = claude_dir(&f.0, "4");
    let dir = four.display().to_string();
    let (target, own) = untrusted(&f.0, &four);
    let mut r = vec![""; cockpit_tui::data::FIELDS_N];
    (r[Field::Id.i()], r[Field::Cmd.i()], r[Field::State.i()], r[Field::Cfg.i()]) = ("%5", "claude", "idle", dir.as_str());
    r[Field::Win.i()] = "@1";
    std::fs::write(f.0.join("rows"), r.join("\u{1f}") + "\n").unwrap();
    let (code, out) = accounts_on(&["login", &dir], &env);
    let why = "the board cannot tell whether a claude runs on account 4, so no trust was copied: tmux cut the pane listing three times";
    assert!(code == Some(1) && out.contains(why), "{code:?} {out}");
    assert_eq!(std::fs::read_to_string(&target).ok().as_deref(), Some(own), "not written");
}

/// #1815: a main `~/.claude.json` under `home` that trusts one folder, and the account folder
/// `dir`'s own `.claude.json`, which trusts none: that file's path and text.
fn untrusted(home: &Path, dir: &Path) -> (PathBuf, &'static str) {
    let main = r#"{"projects":{"/p/a":{"hasTrustDialogAccepted":true}}}"#;
    std::fs::write(home.join(".claude.json"), main).unwrap();
    let own = r#"{"projects":{}}"#;
    std::fs::write(dir.join(".claude.json"), own).unwrap();
    (dir.join(".claude.json"), own)
}

/// #1815: `accounts login` says each step it could not take and exits 1: an install.sh that
/// fails, no TMUX_COCKPIT_DIR to find install.sh by. With no `.claude.json` in home, or none in
/// the account, it copies no trust, makes no file, and says so.
#[test]
fn accounts_login_says_each_step_it_could_not_take() {
    let f = fixture("acct-login-steps");
    let mut env = add_rig(&f);
    let four = claude_dir(&f.0, "4").display().to_string();
    let said = |env: &[(&str, String)], code: i32, why: &str| {
        let (c, out) = accounts_on(&["login", &four], env);
        assert!(c == Some(code) && out.contains(why), "{why}: {c:?} {out}");
    };
    let none = format!("{}/.claude.json is not there, so no trust was copied", f.0.display());
    said(&env, 0, &none);
    let main = r#"{"projects":{"/p/a":{"hasTrustDialogAccepted":true}}}"#;
    std::fs::write(f.0.join(".claude.json"), main).unwrap();
    said(&env, 0, &format!("{four}/.claude.json is not there, so no trust was copied"));
    assert!(!Path::new(&four).join(".claude.json").exists(), "none is made");
    env.push(("INSTALL_FAIL", "1".into()));
    said(&env, 1, "install.sh --hooks failed");
    env.retain(|(k, _)| *k != "TMUX_COCKPIT_DIR");
    env.push(("TMUX_COCKPIT_DIR", String::new()));
    said(&env, 1, "TMUX_COCKPIT_DIR is not set, so the hooks were not installed");
}

/// The text of `f`, or `None` when it cannot be read.
fn text_of(f: &Path) -> Option<String> {
    std::fs::read_to_string(f).ok()
}

/// #1816: `accounts start` on an account other than main first gives it each folder main trusts
/// and it does not, by Add account's rule, while no claude runs on it, then opens its window. A
/// copy that went through says nothing. A start that opens no window, here for a pane that is
/// gone, writes nothing.
#[test]
fn accounts_start_copies_mains_new_trust_values_into_an_idle_account() {
    let f = fixture("acct-start-trust");
    let env = add_rig(&f);
    let main = concat!(
        r#"{"projects":{"/p/a":{"hasTrustDialogAccepted":true},"#,
        r#""/p/new":{"hasTrustDialogAccepted":true}}}"#
    );
    std::fs::write(f.0.join(".claude.json"), main).unwrap();
    let target = f.0.join(".claude-2/.claude.json");
    let own = r#"{"projects":{"/p/a":{"hasTrustDialogAccepted":true}}}"#;
    std::fs::write(&target, own).unwrap();
    let (code, out) = accounts_on(&["start", "2", "%7"], &env);
    assert!(code == Some(1) && out.contains("%7 is not there"), "{code:?} {out}");
    assert_eq!(text_of(&target).as_deref(), Some(own), "no window, no write");
    assert_eq!(accounts_on(&["start", "2", "%5"], &env), (Some(0), String::new()));
    let want = r#"{
  "projects": {
    "/p/a": {
      "hasTrustDialogAccepted": true
    },
    "/p/new": {
      "hasTrustDialogAccepted": true
    }
  }
}"#;
    assert_eq!(text_of(&target).as_deref(), Some(want), "each folder main trusts and 2 does not");
    let p2 = std::fs::canonicalize(f.0.join(".claude-2")).unwrap();
    let set = format!("CLAUDE_CONFIG_DIR={}", p2.display());
    assert!(text_of(&f.0.join("new-window")).is_some_and(|w| w.contains(&set)), "its window");
    assert_eq!(text_of(&f.0.join(".claude.json")).as_deref(), Some(main), "main's own stays");
}

/// #1816: while a claude runs on the account as the board sees it, `accounts start` copies no
/// trust, says why, and opens the window all the same, exit 0. So it does when the board cannot
/// tell, here as tmux gives no list of panes, in tmux's words.
#[test]
fn accounts_start_copies_no_trust_while_a_claude_runs_on_the_account_and_starts_still() {
    let f = fixture("acct-start-busy");
    let mut env = add_rig(&f);
    let two = f.0.join(".claude-2");
    let dir = two.display().to_string();
    let (target, own) = untrusted(&f.0, &two);
    let mut r = vec![""; cockpit_tui::data::FIELDS_N];
    (r[Field::Id.i()], r[Field::Cmd.i()], r[Field::State.i()], r[Field::Cfg.i()]) = ("%5", "claude", "idle", dir.as_str());
    r[Field::Win.i()] = "@1";
    std::fs::write(f.0.join("rows"), r.join("\u{1f}") + "\n").unwrap();
    let nw = f.0.join("new-window");
    let busy = "cockpit-tui: accounts: claude runs on account 2 in %5, so no trust was copied\n";
    assert_eq!(accounts_on(&["start", "2", "%5"], &env), (Some(0), busy.to_string()));
    assert_eq!(text_of(&target).as_deref(), Some(own), "not written");
    assert!(text_of(&nw).is_some_and(|w| w.contains("CLAUDE_CONFIG_DIR=")), "the window opens");
    std::fs::remove_file(&nw).unwrap();
    env.push(("STUB_NOLIST", "1".into()));
    let (code, out) = accounts_on(&["start", "2", "%5"], &env);
    let why = "the board cannot tell whether a claude runs on account 2, so no trust was copied: tmux gave no list of panes: zz no list";
    assert!(code == Some(0) && out.contains(why), "{code:?} {out}");
    assert_eq!(text_of(&target).as_deref(), Some(own), "not written");
    assert!(nw.exists(), "the window opens");
}

/// #2013: so it does while a claude whose @panestate agent-state unset runs on the account: the
/// pane runs claude and holds a session id, and its hooks recorded the account's dir.
#[test]
fn accounts_start_copies_no_trust_while_a_claude_with_no_panestate_runs_on_the_account() {
    let f = fixture("acct-start-unset");
    let env = add_rig(&f);
    let two = f.0.join(".claude-2");
    let dir = two.display().to_string();
    let (target, own) = untrusted(&f.0, &two);
    let mut r = vec![""; cockpit_tui::data::FIELDS_N];
    (r[Field::Id.i()], r[Field::Cmd.i()], r[Field::Sess.i()], r[Field::Cfg.i()]) =
        ("%5", "claude", "11111111-2222-4333-8444-555555555555", dir.as_str());
    r[Field::Win.i()] = "@1";
    std::fs::write(f.0.join("rows"), r.join("\u{1f}") + "\n").unwrap();
    let busy = "cockpit-tui: accounts: claude runs on account 2 in %5, so no trust was copied\n";
    assert_eq!(accounts_on(&["start", "2", "%5"], &env), (Some(0), busy.to_string()));
    assert_eq!(text_of(&target).as_deref(), Some(own), "not written");
}

/// #2544: the panes a claude runs on for an account leave out a row whose pane id (`%²`) or
/// window id (`@x`) breaks its rule, and the read logs one line that counts both: only %5 holds
/// the trust back. A row one field short of FIELDS (`%6x`, #1374) is left out uncounted,
/// whatever its ids.
#[test]
fn accounts_start_names_no_pane_whose_id_is_not_a_tmux_id_and_logs_one_count() {
    let f = fixture("acct-start-ids");
    let mut env = add_rig(&f);
    let log = f.0.join("tui.log");
    env.push(("COCKPIT_LOG", log.display().to_string()));
    let two = f.0.join(".claude-2");
    let dir = two.display().to_string();
    untrusted(&f.0, &two);
    let row = |id: &str, win: &str| {
        let mut r = vec![""; cockpit_tui::data::FIELDS_N];
        (r[Field::Id.i()], r[Field::Cmd.i()], r[Field::State.i()], r[Field::Cfg.i()]) = (id, "claude", "idle", dir.as_str());
        r[Field::Win.i()] = win;
        r.join("\u{1f}") + "\n"
    };
    let whole = row("%6x", "@1");
    let short = whole.trim_end_matches('\n').rsplit_once('\u{1f}').unwrap().0.to_string() + "\n";
    std::fs::write(f.0.join("rows"), row("%²", "@1") + &row("%4", "@x") + &short + &row("%5", "@1")).unwrap();
    let busy = "cockpit-tui: accounts: claude runs on account 2 in %5, so no trust was copied\n";
    let got = accounts_on(&["start", "2", "%5"], &env);
    assert_eq!(
        got,
        (Some(0), busy.to_string()),
        "accounts: a row whose ids are not tmux ids is a pane"
    );
    let said = text_of(&log).unwrap_or_default();
    let counts: Vec<&str> = said
        .lines()
        .filter(|l| l.contains(" list-panes: skipped "))
        .map(|l| l.split_once(' ').map_or(l, |(_, t)| t))
        .collect();
    let want = ["accounts list-panes: skipped 2 rows whose ids are not tmux ids"];
    assert_eq!(counts, want, "accounts: one count line");
}

/// #2056: account 2 while an idle claude runs on it: %5 runs `claude`, its hooks set no
/// @panestate, and it holds a session id and the account's dir. Its process is named `claude`,
/// with nothing under it. Under `knob` the agent list cannot tell that command from a shell's, so
/// the board cannot tell whether a claude runs there. The fixture, its env, account 2's
/// `.claude.json` and its text, and %5's FIELDS row, in a [`Blind`].
fn blind_rig(name: &str, knob: &'static str) -> Blind {
    let f = fixture(name);
    let mut env = add_rig(&f);
    env.push((knob, "1".into()));
    // a proc where pid 4242 runs claude and nothing under it
    env.push(("COCKPIT_PROC_DIR", fake_procs(&f, &[("4242", "", "claude", "4242")])));
    let two = f.0.join(".claude-2");
    let dir = two.display().to_string();
    let (target, own) = untrusted(&f.0, &two);
    let mut r = vec![""; cockpit_tui::data::FIELDS_N];
    (
        r[Field::Id.i()],
        r[Field::Cmd.i()],
        r[Field::Sess.i()],
        r[Field::Pid.i()],
        r[Field::Cfg.i()],
    ) = ("%5", "claude", "11111111-2222-4333-8444-555555555555", "4242", dir.as_str());
    r[Field::Win.i()] = "@1";
    let row = r.join("\u{1f}") + "\n";
    std::fs::write(f.0.join("rows"), &row).unwrap();
    Blind { f, env, target, own, row }
}

/// [`blind_rig`]'s fixture `f`, its `env`, account 2's `.claude.json` (`target`) and its text
/// (`own`), and %5's FIELDS `row`, owned.
struct Blind {
    f: Fix,
    env: Vec<(&'static str, String)>,
    target: PathBuf,
    own: &'static str,
    row: String,
}

/// #2056: `accounts start 2` from `pane` on [`blind_rig`] copies no trust, says `why`, and opens
/// the window all the same, exit 0. The board's read of `pane` gives its own row: %5's, the
/// claude's, or %6's, a pane marked with @panestate, its folder the rig's cwd.
fn start_blind(name: &str, knob: &'static str, why: &str, pane: &str) {
    let Blind {
        f,
        env,
        target,
        own,
        row: five,
    } = blind_rig(name, knob);
    let cwd = format!("{}/w/a b'c", f.0.display());
    let row = match pane {
        "%5" => five,
        "%6" => {
            fake::board_row_at(&[
                (Field::Id, "%6"),
                (Field::Cmd, "bash"),
                (Field::State, "idle"),
                (Field::Path, cwd.as_str()),
            ]) + "\n"
        }
        _ => panic!("no row for {pane}"),
    };
    std::fs::write(f.0.join("row"), row).unwrap();
    let line = format!("cockpit-tui: accounts: the board cannot tell whether a claude runs on account 2, so no trust was copied: {why}\n");
    assert_eq!(accounts_on(&["start", "2", pane], &env), (Some(0), line));
    assert_eq!(text_of(&target).as_deref(), Some(own), "not written");
    assert!(
        text_of(&f.0.join("new-window")).is_some_and(|w| w.contains("CLAUDE_CONFIG_DIR=")),
        "the window opens"
    );
}

/// #2467: with the agent list unread, the start from a pane marked with @panestate opens the
/// window: the mark makes it an agent's without the list, so its folder is known.
#[test]
fn accounts_start_copies_no_trust_while_the_agent_list_is_unread() {
    let why = "tmux did not answer the read of the agent list, @cockpit_agents_glob";
    start_blind("acct-start-glob-unread", "STUB_GLOBFAIL", why, "%6");
}

/// #2467: with the agent list unread, the start from %5, a pane with no @panestate, opens no
/// window, writes nothing and exits 1. Which folder it works in needs the list: a claude's comes
/// from its session, a shell's from its cwd, and a wrong one is worse than a retry once tmux
/// answers.
#[test]
fn accounts_start_opens_no_window_from_an_unmarked_pane_while_the_agent_list_is_unread() {
    let Blind { f, env, target, own, row } = blind_rig("acct-start-glob-unmarked", "STUB_GLOBFAIL");
    std::fs::write(f.0.join("row"), row).unwrap();
    let line = "cockpit-tui: accounts: no window opened for 2: tmux did not answer the read of the agent list, @cockpit_agents_glob\n";
    assert_eq!(accounts_on(&["start", "2", "%5"], &env), (Some(1), line.to_string()));
    assert_eq!(text_of(&target).as_deref(), Some(own), "not written");
    assert!(!f.0.join("new-window").exists(), "no window opens");
}

/// #2056: an empty agent list, as on a server cockpit.tmux has not loaded, is no answer either.
/// The list is read, so %5's folder is known, and the start from it opens the window.
#[test]
fn accounts_start_copies_no_trust_while_the_agent_list_is_empty() {
    start_blind(
        "acct-start-glob-empty",
        "STUB_NOGLOB",
        "the agent list, @cockpit_agents_glob, is empty: cockpit.tmux sets it, so load the plugin in the tmux config",
        "%5",
    );
}

/// #1816: main is never written. `accounts start main` asks the board for no pane and copies no
/// trust, though `~/.claude` holds a `.claude.json` that lacks a folder main trusts. A start on
/// another account copies from main and never to it, though that account trusts a folder main
/// does not.
#[test]
fn accounts_start_never_writes_main() {
    let f = fixture("acct-start-main");
    let env = add_rig(&f);
    let main = r#"{"projects":{"/p/a":{"hasTrustDialogAccepted":true}}}"#;
    std::fs::write(f.0.join(".claude.json"), main).unwrap();
    let inner = f.0.join(".claude/.claude.json");
    std::fs::write(&inner, r#"{"projects":{}}"#).unwrap();
    let two = f.0.join(".claude-2/.claude.json");
    std::fs::write(&two, r#"{"projects":{"/p/b":{"hasTrustDialogAccepted":true}}}"#).unwrap();
    assert_eq!(accounts_on(&["start", "main", "%5"], &env), (Some(0), String::new()));
    assert!(text_of(&f.0.join("new-window")).is_some_and(|w| w.contains(&format!("env {} -u CLAUDE_CONFIG_DIR '", stripped()))));
    assert!(!f.0.join("list-panes").exists(), "no pane asked for");
    assert_eq!(text_of(&inner).as_deref(), Some(r#"{"projects":{}}"#), "~/.claude's not written");
    assert_eq!(accounts_on(&["start", "2", "%5"], &env), (Some(0), String::new()));
    assert_eq!(lines_of(&f.0.join("list-panes")).len(), 1, "one ask, for 2");
    assert!(text_of(&two).is_some_and(|t| t.contains("\"/p/a\"")), "2 takes main's");
    assert_eq!(text_of(&f.0.join(".claude.json")).as_deref(), Some(main), "main's not written");
}

/// #2612: the word that sets `ANTHROPIC_CONFIG_DIR` to the rig's empty profile folder, under its
/// `XDG_STATE_HOME`, which a start runs claude with.
fn none_word(f: &Fix) -> String {
    shq(&format!("ANTHROPIC_CONFIG_DIR={}/state/tmux-cockpit/anthropic-none", f.0.display()))
}

/// #1796: the line a window runs to start `words` in `folder`: `/bin/sh` enters the folder first,
/// or shows `why` and runs nothing.
fn entered(folder: &str, why: &str, words: &str) -> String {
    let guard = r#"'cd -- "$1" 2>/dev/null || { [ -z "$2" ] || tmux display-message -d 0 -l "$2"; exit 1; }; shift 2; exec "$@"'"#;
    format!("exec /bin/sh -c {guard} sh {} {} {words}", shq(folder), shq(why))
}

/// #1796: the account's window enters its folder itself before claude starts, so tmux cannot
/// start claude in another folder. Its command is that line for the account's claude, with a
/// message that names the account and the folder, its `#` doubled for the draw, and says both
/// faults, which the window cannot tell apart.
#[test]
fn accounts_start_runs_claude_through_a_line_that_enters_its_folder() {
    let f = fixture("acct-start-enter");
    let env = start_rig(&f);
    let dir = f.0.join("w/d #1");
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.display().to_string();
    std::fs::write(f.0.join("cwd"), &dir).unwrap();
    assert_eq!(accounts_on(&["start", "2", "%5"], &env), (Some(0), String::new()));
    let p2 = std::fs::canonicalize(f.0.join(".claude-2")).unwrap();
    let set = format!(
        "env {} {} {} '/o p/zz-claude'",
        stripped(),
        shq(&format!("CLAUDE_CONFIG_DIR={}", p2.display())),
        none_word(&f)
    );
    let fesc = dir.replace('#', "##");
    let why = format!("cockpit: claude for 2 did not start: {fesc} is gone or can't be entered");
    let want = format!("new-window\n-a\n-t\n@3\n-c\n{fesc}\n{}\n", entered(&dir, &why, &set));
    assert_eq!(text_of(&f.0.join("new-window")), Some(want));
}

/// #1796: `accounts start 2` for a pane in `cwd`, which tmux could not enter. It exits 1 with the
/// account, the folder, less a control character (`\x07`), and `why`, and opens no window. It
/// copies no trust, though main trusts a folder that the account, with no claude on it, does not.
fn start_refused(f: &Fix, cwd: &Path, why: &str) {
    let env = add_rig(f);
    let (target, own) = untrusted(&f.0, &f.0.join(".claude-2"));
    std::fs::write(f.0.join("cwd"), cwd.display().to_string()).unwrap();
    let shown = cwd.display().to_string().replace('\x07', "");
    let line = format!("cockpit-tui: accounts: no window opened for 2: {shown} {why}\n");
    assert_eq!(accounts_on(&["start", "2", "%5"], &env), (Some(1), line));
    assert!(!f.0.join("new-window").exists(), "no window opens");
    assert_eq!(text_of(&target).as_deref(), Some(own), "no trust is copied");
}

#[test]
fn accounts_start_opens_no_window_in_a_folder_that_is_gone() {
    let f = fixture("acct-start-gone");
    start_refused(&f, &f.0.join("go\x07ne"), "is gone");
}

#[test]
fn accounts_start_opens_no_window_in_a_folder_that_cant_be_entered() {
    let f = fixture("acct-start-shut");
    let dir = f.0.join("shut");
    std::fs::create_dir(&dir).unwrap();
    let Some(_shut) = fake::Shut::new(&dir) else {
        return; // root enters every folder
    };
    start_refused(&f, &dir, "can't be entered");
}

/// #1725: [`start_rig`]'s home, `main` and `2`, with `3` too, and a stub tmux for
/// `accounts switch`. `display-message` gives `%7` nothing, as tmux does for a pane that is gone,
/// another pane window `@3` and the folder `cwd` holds, and the board's FIELDS read the file
/// `row-<pane>` for a pane that has one (#1604), else `row`. `show-options` gives `@cockpit_pool`,
/// the file `pool`, and `@cockpit_switch`, the file `switch` (#1604), each as its record, and
/// `show-option` the agent list `|claude|`. A
/// `display-message -l` goes to the file `message`, one argument a line. `list-panes` lists the
/// file `rows`, or none, as each listing asks for them and cut in the first `STUB_CUTS` listings
/// ([`fake::LISTED`], #2718), and fails under `STUB_NOLIST` (#1604). Each respawn-pane or new-window
/// goes to a file named for it, one argument a line, fails under `STUB_FAIL`, and is answered past
/// the 2 s tmux gets under `STUB_SLOW` (#2695). The row is pane %5's: claude, `done`, in that
/// folder, on `main`, and the pool is `main 2 3`. The env, and the row's fields, to change one and
/// [`put_row`] it. #2696: the stub tmux adds each call's verb to the file `calls`, and the claude
/// is [`switch_claude`]: on `auth status` it adds the folder it was asked for, the last part of
/// `CLAUDE_CONFIG_DIR` or `main` with none, to `auth.log`, and answers by the file
/// `auth-<folder>`: `out` not logged in, `slow` nothing for 60 s, `garbled` an exit 1 with words
/// that are no JSON, and logged in with no such file.
/// A file `flip` takes the place of the row first ([`flip_at_check`]), and a file `flip-pool`
/// then becomes `poolfail`, under which each show-options fails (#2714). #2673: an `if-shell`, a
/// restart behind the draft mark, writes its branch to the file `respawn-pane` while the file
/// `draft` holds `0 4:5`, as the rig writes it, or is not there, a pane whose claude 4:5 the mod
/// wrote `0` for, and its state passes the gate's state test: done or error for auto mode's, the
/// state named for a hand restart's. Else it prints what the branch tmux would take prints. The
/// state is the file `panestate`, done when it is not there, apart from the FIELDS row's. A read
/// of `#{@cockpit_draft}` gives the file `draft`, the pane's claude 4:5 and that state, as the
/// switch reads them. A file `flip-draft` takes the place of `draft` at the login check.
/// #2673: each `set-option`, and an `if-shell` on the bill test of auto mode's spent mark as
/// `if-shell <test> | <then> | <else>`, are added to the file `sets`, one call a line. #2695: with
/// `STUB_SPENTSLOW` set, that if-shell holds its answer 3 s, past the 2 s the board waits.
fn switch_rig(f: &Fix) -> (Vec<(&'static str, String)>, Vec<String>) {
    let mut env = start_rig(f);
    claude_dir(&f.0, "3");
    let d = f.0.display();
    let body = format!(
        "{listed}echo \"$1\" >> '{d}/calls'\n\
         case \"$1\" in\n\
         display-message) case \"$*\" in\n\
           *' -l '*) printf '%s\\n' \"$@\" > '{d}/message' ;;\n\
           *'-t %7 '*) printf '\\n' ;;\n\
           *'#{{@cockpit_draft}}'*) if [ -f '{d}/draft-one' ]; then printf '0 4:5\\n'; else printf '%s\\037%s\\037%s\\n' \"$(cat '{d}/draft' 2>/dev/null)\" \"$(cat '{d}/claude' 2>/dev/null || echo 4:5)\" \"$(cat '{d}/panestate' 2>/dev/null || echo done)\"; fi ;;\n\
           *' #{{window_id}}'*) printf '%s\\037%s\\n' \"${{STUB_WIN-@3}}\" \"$(cat '{d}/cwd')\" ;;\n\
           *'#{{@cockpit_bill_mod}}'*) cat '{d}/marks' 2>/dev/null || printf '\\037\\037\\n' ;;\n\
           *) t=; p=; for a; do [ \"$p\" != -t ] || t=$a; p=$a; done\n\
              if [ -f '{d}/row-'\"$t\" ]; then cat '{d}/row-'\"$t\"; else cat '{d}/row'; fi ;;\n\
         esac ;;\n\
         show-options) n=$(($(cat '{d}/shows' 2>/dev/null || echo 0) + 1)); echo \"$n\" > '{d}/shows'\n\
           [ \"$n\" != \"${{STUB_POOLFAIL-0}}\" ] || {{ echo 'zz no pool' >&2; exit 1; }}\n\
           [ ! -f '{d}/poolfail' ] || {{ echo 'zz no pool' >&2; exit 1; }}\n\
           printf '@cockpit_pool\\037%s\\0371\\n' \"$(cat '{d}/pool')\"\n\
           [ ! -f '{d}/switch' ] || printf '@cockpit_switch\\037%s\\0371\\n' \"$(cat '{d}/switch')\" ;;\n\
         show-option) case \"$*\" in\n\
           *@cockpit_agents_glob*) printf '|claude|\\n' ;;\n\
         esac ;;\n\
         list-panes) [ -z \"$STUB_NOLIST\" ] || {{ echo 'zz no list' >&2; exit 1; }}\n\
           {{ cat '{d}/rows' 2>/dev/null || :; }} | listed \"$@\" ;;\n\
         set-option) printf '%s\\n' \"$*\" >> '{d}/sets' ;;\n\
         respawn-pane|new-window) printf '%s\\n' \"$@\" > '{d}/'\"$1\"; [ -z \"$STUB_SLOW\" ] || sleep 3\n\
           [ -z \"$STUB_FAIL\" ] ;;\n\
         if-shell) case \"$5\" in *'#{{==:#{{@cockpit_bill}},'*) printf 'if-shell %s | %s | %s\\n' \"$5\" \"$6\" \"$7\" >> '{d}/sets'; [ -z \"$STUB_SPENTSLOW\" ] || sleep 3; exit 0 ;; esac\n\
           st=$(cat '{d}/panestate' 2>/dev/null || echo done); ok=\n\
           case \"$5\" in\n\
           *'#{{m/r:^(done|error)$,#{{@panestate}}}}'*) case $st in done|error) ok=1 ;; esac ;;\n\
           *) w=$(printf '%s' \"$5\" | sed 's/.*#{{@panestate}},//; s/}}.*//'); [ \"$st\" != \"$w\" ] || ok=1 ;;\n\
           esac\n\
           [ -n \"$ok\" ] && [ \"$(cat '{d}/draft' 2>/dev/null || echo '0 4:5')\" = '0 4:5' ] || {{ echo cockpit-draft-left; exit 0; }}\n\
           printf '%s\\n' \"$6\" > '{d}/respawn-pane'; [ -z \"$STUB_SLOW\" ] || sleep 3\n\
           [ -z \"$STUB_FAIL\" ] ;;\n\
         esac\n",
        listed = fake::LISTED
    );
    fake::stub_tmux(&f.0.join("stub-tmux"), &body);
    std::fs::create_dir_all(f.0.join("o p")).unwrap();
    let claude = format!(
        "#!/bin/sh\n\
         [ \"$*\" = 'auth status' ] || exit 0\n\
         n=${{CLAUDE_CONFIG_DIR:-main}}; n=${{n##*/}}\n\
         echo \"$n\" >> '{d}/auth.log'\n\
         [ ! -f '{d}/flip' ] || mv '{d}/flip' '{d}/row'\n\
         [ ! -f '{d}/flip-pool' ] || mv '{d}/flip-pool' '{d}/poolfail'\n\
         [ ! -f '{d}/flip-draft' ] || mv '{d}/flip-draft' '{d}/draft'\n\
         case $(cat '{d}/auth-'\"$n\" 2>/dev/null) in\n\
           out) echo '{{\"authMethod\":\"none\"}}'; exit 1 ;;\n\
           slow) exec sleep 60 ;;\n\
           garbled) echo 'zz not json'; exit 1 ;;\n\
         esac\n\
         echo '{{\"authMethod\":\"claude.ai\"}}'\n"
    );
    fake::write_exec(&f.0.join("o p/zz-claude"), &claude);
    env.retain(|(k, _)| *k != "COCKPIT_CLAUDE");
    env.push(("COCKPIT_CLAUDE", switch_claude(f)));
    std::fs::write(f.0.join("pool"), "main 2 3\n").unwrap();
    std::fs::write(f.0.join("draft"), "0 4:5").unwrap();
    let mut row = vec![String::new(); cockpit_tui::data::FIELDS_N];
    (row[Field::Id.i()], row[Field::Cmd.i()], row[Field::State.i()], row[Field::Path.i()]) =
        ("%5".into(), "claude".into(), "done".into(), format!("{d}/w/a b'c"));
    row[Field::Win.i()] = "@1".into();
    put_row(f, &row);
    (env, row)
}

/// #2696: the path of [`switch_rig`]'s claude, in a folder whose name holds a space.
fn switch_claude(f: &Fix) -> String {
    format!("{}/o p/zz-claude", f.0.display())
}

/// #2696: [`switch_rig`]'s claude answers `auth status` for `folder`, `.claude-<name>` or `main`,
/// as `how` says.
fn set_auth(f: &Fix, folder: &str, how: &str) {
    std::fs::write(f.0.join(format!("auth-{folder}")), how).unwrap();
}

/// #2696: the folders [`switch_rig`]'s claude was asked `auth status` for, in order.
fn auth_log(f: &Fix) -> Vec<String> {
    text_of(&f.0.join("auth.log"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

/// #1725: `row` as the switch stub's FIELDS row for %5.
fn put_row(f: &Fix, row: &[String]) {
    std::fs::write(f.0.join("row"), row.join("\u{1f}") + "\n").unwrap();
}

/// #1725: `r` as account `name`'s kept reading, in the rig's state folder, private as the store
/// wants it.
fn keep_reading(f: &Fix, name: &str, r: &str) {
    use std::os::unix::fs::PermissionsExt;
    let dir = f.0.join("state/tmux-cockpit/accounts");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(dir.join(name), format!("{r}\n")).unwrap();
}

/// #2696: what the switch by hand prints on stdout before it asks claude whether each of `names`
/// is logged in.
fn checked(names: &[&str]) -> String {
    names
        .iter()
        .map(|n| format!("cockpit: checking the login of {n} (up to 10 s)\n"))
        .collect()
}

/// #2696: [`switch_refused`] for a refusal that comes after the switch asked claude whether each
/// of `names` is logged in, which it says on stdout first ([`checked`]).
fn refused_after(f: &Fix, env: &[(&str, String)], names: &[&str], why: &str) {
    let line = format!("{}cockpit-tui: accounts: {why}\n", checked(names));
    assert_eq!(accounts_on(&["switch", "%5"], env), (Some(1), line));
    assert!(!f.0.join("respawn-pane").exists(), "{why}: nothing restarts");
}

/// #1725: `accounts switch %5` on `env` exits 1 with `why` and restarts nothing.
fn switch_refused(f: &Fix, env: &[(&str, String)], why: &str) {
    let line = format!("cockpit-tui: accounts: {why}\n");
    assert_eq!(accounts_on(&["switch", "%5"], env), (Some(1), line));
    assert!(!f.0.join("respawn-pane").exists(), "{why}: nothing restarts");
}

/// #1725: `accounts switch %5` restarts the pane's claude, done on `main`, under the first open
/// account of the pool after it, `3`, as `2` is closed: respawn-pane on %5 itself, in its folder,
/// with the line an account's window runs, and no window, behind the draft gate (#2673). A turn
/// that ended on an error moves too,
/// with `--yes` (#2671). The same call then unsets each option the hooks wrote about the claude it ended (#1604).
#[test]
fn accounts_switch_restarts_the_pane_under_the_next_open_account() {
    let f = fixture("acct-switch");
    let (env, mut row) = switch_rig(&f);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    keep_reading(&f, "2", &reading_at(now, 100));
    assert_eq!(accounts_on(&["switch", "%5"], &env), (Some(0), checked(&["3"]) + &restarts("3")));
    let p3 = std::fs::canonicalize(f.0.join(".claude-3")).unwrap();
    let set = format!(
        "env {} 'CLAUDE_CONFIG_DIR={}' {} {}",
        stripped(),
        p3.display(),
        none_word(&f),
        shq(&switch_claude(&f))
    );
    let cwd = format!("{}/w/a b'c", f.0.display());
    let why = format!("cockpit: claude for 3 did not start: {cwd} is gone or can't be entered");
    let respawn = f.0.join("respawn-pane");
    let want = format!(
        "respawn-pane\n-k\n-t\n%5\n-c\n{cwd}\n{}\n{}",
        entered(&cwd, &why, &set),
        forgot("%5")
    );
    assert_eq!(text_of(&respawn), Some(gated(&want)));
    assert!(!f.0.join("new-window").exists(), "no window opens");
    std::fs::remove_file(&respawn).unwrap();
    // #2671: an error leaves no count of its background commands, so its restart needs --yes
    row[Field::State.i()] = "error".into();
    put_row(&f, &row);
    assert_eq!(
        accounts_on(&["switch", "%5", "--yes"], &env),
        (Some(0), checked(&["3"]) + &restarts("3"))
    );
    assert!(respawn.exists(), "an error state moves");
}

/// #2695: a restart tmux does not answer in 2 s may still happen: the switch exits 4 and says so,
/// not that tmux did not restart the pane. The stand-in took the respawn-pane first.
#[test]
fn accounts_switch_says_a_restart_tmux_does_not_answer_may_still_happen() {
    let f = fixture("acct-switch-late");
    let (mut env, _) = switch_rig(&f);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    keep_reading(&f, "2", &reading_at(now, 100));
    env.push(("STUB_SLOW", "1".into()));
    let late = "cockpit-tui: accounts: tmux did not answer respawn-pane in 2 s; it may still do it\n".to_string();
    assert_eq!(accounts_on(&["switch", "%5"], &env), (Some(4), checked(&["3"]) + &late));
    assert!(f.0.join("respawn-pane").exists(), "tmux got the respawn-pane");
}

/// #2696: how the switch says to log in to the one account it passed over as not logged in.
const LOG_IN_ONE: &str = "start a claude under it from the accounts picker and run /login";

/// #2696: a restart asks whether the account it picks is logged in, and asks for that account
/// alone: with 2 logged in, `accounts switch %5` restarts the pane under 2, and claude was asked
/// for 2's folder once.
#[test]
fn accounts_switch_asks_the_login_of_the_account_it_restarts_under_alone() {
    let f = fixture("acct-switch-login");
    let (env, _) = switch_rig(&f);
    assert_eq!(accounts_on(&["switch", "%5"], &env), (Some(0), checked(&["2"]) + &restarts("2")));
    assert!(f.0.join("respawn-pane").exists(), "it restarts");
    assert_eq!(auth_log(&f), [".claude-2"]);
}

/// #2696: an account claude says is not logged in is passed over, though its reading keeps it
/// open: the switch restarts the pane under the next open one, 3, and its line names 2 and how to
/// log in to it.
#[test]
fn accounts_switch_passes_over_an_account_that_is_not_logged_in() {
    let f = fixture("acct-switch-out");
    let (env, _) = switch_rig(&f);
    set_auth(&f, ".claude-2", "out");
    let said = checked(&["2", "3"]) + &restarts("3").replace('\n', &format!("; passed over 2, not logged in: {LOG_IN_ONE}\n"));
    assert_eq!(accounts_on(&["switch", "%5"], &env), (Some(0), said));
    let moved = text_of(&f.0.join("respawn-pane")).unwrap_or_default();
    assert!(moved.contains("/.claude-3'"), "{moved:?}");
    assert_eq!(auth_log(&f), [".claude-2", ".claude-3"]);
}

/// #2696: with no other account logged in the switch moves nothing, names each one and how to log
/// in, and asks tmux for no write: the login check comes before every write.
#[test]
fn accounts_switch_with_no_logged_in_account_left_writes_nothing() {
    let f = fixture("acct-switch-none");
    let (env, _) = switch_rig(&f);
    set_auth(&f, ".claude-2", "out");
    set_auth(&f, ".claude-3", "out");
    let why = "no other account in @cockpit_pool is open: 2 not logged in, 3 not logged in; to log in, start a claude under each from the accounts picker and run /login";
    refused_after(&f, &env, &["2", "3"], why);
    let calls = text_of(&f.0.join("calls")).unwrap_or_default();
    let writes = ["respawn-pane", "new-window", "set-option", "set", "set-environment"];
    assert!(!calls.lines().any(|c| writes.contains(&c)), "{calls:?}");
    assert_eq!(auth_log(&f), [".claude-2", ".claude-3"]);
}

/// #2696: a login check that gives no answer, in time or that can be read, refuses the switch
/// with why: no other account is asked, and nothing restarts. A check that runs past
/// PICK_WAIT, 10 s, is killed.
#[test]
fn accounts_switch_refuses_when_the_login_check_gives_no_answer() {
    for (how, why) in [
        ("slow", "gave no answer in 10s".to_string()),
        ("garbled", "exited 1 with output that is not JSON: zz not json".to_string()),
    ] {
        let f = fixture(&format!("acct-switch-{how}"));
        let (env, _) = switch_rig(&f);
        set_auth(&f, ".claude-2", how);
        let said = format!(
            "%5 was not restarted under 2: no word on whether 2 is logged in, as {} auth status {why}",
            switch_claude(&f)
        );
        refused_after(&f, &env, &["2"], &said);
        assert_eq!(auth_log(&f), [".claude-2"], "{how}");
    }
}

/// #2696: [`switch_rig`]'s claude puts `row`, with `field` set to `value`, in place of %5's row
/// the first time it answers `auth status`: the pane as it is once the login check is done.
fn flip_at_check(f: &Fix, row: &[String], field: Field, value: &str) {
    let mut r = row.to_vec();
    r[field.i()] = value.into();
    std::fs::write(f.0.join("flip"), r.join("\u{1f}") + "\n").unwrap();
}

/// #2696: a pane that starts a turn while the switch waits for the login check is not restarted,
/// as the restart would kill that turn: the switch reads it once more before it writes.
#[test]
fn accounts_switch_leaves_a_pane_that_started_working_during_the_login_check() {
    let f = fixture("acct-switch-turn-started");
    let (env, row) = switch_rig(&f);
    flip_at_check(&f, &row, Field::State, "running");
    let why = "%5 started working (running) after the switch read it, so its account was not switched: nothing changed";
    refused_after(&f, &env, &["2"], why);
}

/// #2696: two runs of the switch on one pane, each between its read and its write: the other's
/// restart gave the pane a new process, whose claude is done too, while this one waited for the
/// login check. This one leaves it, or it would kill the claude the other just started.
#[test]
fn accounts_switch_leaves_a_pane_another_run_restarted_during_the_login_check() {
    let f = fixture("acct-switch-twice");
    let (env, row) = switch_rig(&f);
    flip_at_check(&f, &row, Field::Pid, "999999999");
    let why = "%5 runs another claude than when it was read: nothing changed";
    refused_after(&f, &env, &["2"], why);
}

/// #2695: the switch copies main's trust into the account it restarts under before its last look
/// at the pane, so only that look stands between the copy and the restart. A switch the look
/// refuses keeps the copy, which grants nothing main does not.
#[test]
fn accounts_switch_takes_its_last_look_after_the_trust_copy() {
    let f = fixture("acct-switch-trust-first");
    let (env, row) = switch_rig(&f);
    let (target, own) = untrusted(&f.0, &f.0.join(".claude-2"));
    flip_at_check(&f, &row, Field::State, "running");
    let why = "%5 started working (running) after the switch read it, so its account was not switched: nothing changed";
    refused_after(&f, &env, &["2"], why);
    let copied = text_of(&target).filter(|t| t.as_str() != own && t.contains("/p/a"));
    assert!(copied.is_some(), "the copy came before the look: {:?}", text_of(&target));
}

/// #2695: a pane another run restarted during the login check, whose new claude's hooks have not
/// run yet, has no state: the switch names the restart, not a turn it started.
#[test]
fn accounts_switch_names_a_restart_whose_hooks_have_not_run_yet() {
    let f = fixture("acct-switch-restart-fresh");
    let (env, mut row) = switch_rig(&f);
    row[Field::Pid.i()] = "999999999".into();
    flip_at_check(&f, &row, Field::State, "");
    let why = "%5 runs another claude than when it was read: nothing changed";
    refused_after(&f, &env, &["2"], why);
}

/// #2696: a pane that is on another account once the login check is done is left as it is.
#[test]
fn accounts_switch_leaves_a_pane_moved_to_another_account_during_the_login_check() {
    let f = fixture("acct-switch-moved");
    let (env, row) = switch_rig(&f);
    let three = f.0.join(".claude-3").display().to_string();
    flip_at_check(&f, &row, Field::Cfg, &three);
    let why = "%5 is on 3, not main as when the switch read it: nothing changed";
    refused_after(&f, &env, &["2"], why);
}

/// #2714: a pane moved during the login check to an account only the pool lets in, while the
/// pool cannot be read, reads as on no account, and the refusal says the pool could not be read.
#[test]
fn accounts_switch_leaves_a_pane_moved_to_a_pool_only_account_and_says_the_pool_could_not_be_read() {
    let f = fixture("acct-switch-pool-moved");
    let (env, row) = switch_rig(&f);
    let work = claude_dir(&f.0, "work");
    std::fs::write(f.0.join("pool"), "main 2 3 work\n").unwrap();
    flip_at_check(&f, &row, Field::Cfg, &work.display().to_string());
    std::fs::write(f.0.join("flip-pool"), "").unwrap();
    let (code, out) = accounts_on(&["switch", "%5"], &env);
    let said = format!(
        "{}cockpit-tui: accounts: %5 is on no account, not main as when the switch read it: nothing changed (a folder only @cockpit_pool names is left out, as the pool cannot be read: tmux gave no @cockpit_pool",
        checked(&["2"])
    );
    assert!(code == Some(1) && out.starts_with(&said), "{code:?} {out}");
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #2714: a pane on an account only the pool lets in, when the list's read of @cockpit_pool
/// fails, reads as on no account, and the refusal says the pool could not be read. The stub
/// fails its first show-options, the list's.
#[test]
fn accounts_switch_on_a_pane_of_a_pool_only_account_says_the_pool_could_not_be_read() {
    let f = fixture("acct-switch-pool-pane");
    let (mut env, mut row) = switch_rig(&f);
    let work = claude_dir(&f.0, "work");
    std::fs::write(f.0.join("pool"), "main 2 3 work\n").unwrap();
    row[Field::Cfg.i()] = work.display().to_string();
    put_row(&f, &row);
    env.push(("STUB_POOLFAIL", "1".into()));
    let (code, out) = accounts_on(&["switch", "%5"], &env);
    let said = "cockpit-tui: accounts: the board names no account for %5, so the switch cannot tell which one it leaves (a folder only @cockpit_pool names is left out, as the pool cannot be read: tmux gave no @cockpit_pool";
    assert!(code == Some(1) && out.starts_with(said), "{code:?} {out}");
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #2696: two accounts passed over are named in pool order, with how to log in to each.
#[test]
fn accounts_switch_names_each_account_it_passed_over() {
    let f = fixture("acct-switch-each");
    let (env, _) = switch_rig(&f);
    claude_dir(&f.0, "4");
    std::fs::write(f.0.join("pool"), "main 2 3 4\n").unwrap();
    set_auth(&f, ".claude-2", "out");
    set_auth(&f, ".claude-3", "out");
    let each = "; passed over 2, 3, not logged in: start a claude under each from the accounts picker and run /login\n";
    let said = checked(&["2", "3", "4"]) + &restarts("4").replace('\n', each);
    assert_eq!(accounts_on(&["switch", "%5"], &env), (Some(0), said));
    assert_eq!(auth_log(&f), [".claude-2", ".claude-3", ".claude-4"]);
}

/// #2537: a window field that is no window id ([`cockpit_tui::board::is_window_id`]) is refused,
/// with what it held: `accounts start` opens no window on it, and `accounts switch`, which reads
/// the same reply for the folder, restarts nothing.
#[test]
fn accounts_refuse_a_window_field_that_is_no_window_id() {
    for (i, field) in ["@", "@1x"].into_iter().enumerate() {
        let f = fixture(&format!("acct-badwin{i}"));
        let (mut env, _) = switch_rig(&f);
        env.push(("STUB_WIN", field.into()));
        let why = format!("tmux named no window for %5: {field:?}");
        let (code, out) = accounts_on(&["start", "2", "%5"], &env);
        assert!(!f.0.join("new-window").exists(), "{field:?}: no window opens");
        assert_eq!((code, out), (Some(1), format!("cockpit-tui: accounts: {why}\n")), "{field:?}");
        switch_refused(&f, &env, &why);
    }
}

/// #1604: [`auto_rig`]'s closed main and its pane %5, done, with pane %6 running on main before it
/// and pane %8 done on account 3 after it in tmux's list of panes, each with its own row. The env.
fn auto_all_rig(f: &Fix, mode: Option<&str>) -> Vec<(&'static str, String)> {
    let (env, row) = auto_rig(f, mode, true);
    let three = f.0.join(".claude-3").display().to_string();
    let pane = |id: &str, state: &str, cfg: &str| {
        let mut r = row.clone();
        (r[Field::Id.i()], r[Field::State.i()], r[Field::Cfg.i()]) = (id.into(), state.into(), cfg.into());
        r.join("\u{1f}")
    };
    let (six, eight) = (pane("%6", "running", ""), pane("%8", "done", &three));
    std::fs::write(f.0.join("row-%6"), format!("{six}\n")).unwrap();
    std::fs::write(f.0.join("row-%8"), format!("{eight}\n")).unwrap();
    std::fs::write(f.0.join("rows"), [six, row.join("\u{1f}"), eight].join("\n") + "\n").unwrap();
    env
}

/// #1604: `accounts auto-all main` runs auto mode for each pane the board names main for, in
/// tmux's order. Running %6 stays, with the switch's refusal logged, and done %5 moves to 2. %8, on
/// account 3, is not asked.
#[test]
fn accounts_auto_all_moves_the_idle_panes_on_the_account_and_logs_the_busy_one() {
    let f = fixture("acct-auto-all");
    let env = auto_all_rig(&f, Some("auto"));
    assert_eq!(accounts_on(&["auto-all", "main"], &env), (Some(0), String::new()));
    let moved = text_of(&f.0.join("respawn-pane")).unwrap_or_default();
    assert!(moved.starts_with("'respawn-pane' '-k' '-t' '%5' "), "{moved:?}");
    let log = auto_log(&f);
    let busy = "%6 is running a turn: switch it once it is done";
    let moves = "accounts auto %5: cockpit: t:1 · l#[i]ne moved from main to 2: main closed ";
    assert!(
        log.len() == 2
            && log[0].starts_with("accounts auto %6: stays, main closed ")
            && log[0].ends_with(busy)
            && log[1].starts_with(moves),
        "{log:?}"
    );
}

/// #2695: auto mode's restart that tmux does not answer in 2 s may still happen: its line says
/// so, and not that the pane stays.
#[test]
fn accounts_auto_says_a_restart_tmux_does_not_answer_may_still_happen() {
    let f = fixture("acct-auto-late");
    let (mut env, _) = auto_rig(&f, Some("auto"), true);
    env.push(("STUB_SLOW", "1".into()));
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    let log = auto_log(&f);
    let late = "accounts auto %5: tmux did not answer respawn-pane in 2 s; it may still do it";
    assert!(log.iter().any(|l| l == late) && !log.iter().any(|l| l.contains("stays")), "{log:?}");
    assert!(f.0.join("respawn-pane").exists(), "tmux got the respawn-pane");
}

/// #2696: auto mode's line names the account the switch passed over as not logged in, and how to
/// log in to it.
#[test]
fn accounts_auto_names_the_account_it_passed_over() {
    let f = fixture("acct-auto-out");
    let (env, _) = auto_rig(&f, Some("auto"), true);
    set_auth(&f, ".claude-2", "out");
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    let log = auto_log(&f);
    let tail = format!(", restarted: its claude has not loaded the account mod; passed over 2, not logged in: {LOG_IN_ONE}");
    assert!(
        log.len() == 1 && log[0].contains(" moved from main to 3: main closed ") && log[0].ends_with(&tail),
        "{log:?}"
    );
}

/// #2696: an auto-all run asks each account's login once: two idle panes on closed main, %6 and
/// %5, both move to 2, and claude was asked for 2's folder once.
#[test]
fn accounts_auto_all_asks_each_accounts_login_once() {
    let f = fixture("acct-auto-all-once");
    let env = auto_all_rig(&f, Some("auto"));
    let six = text_of(&f.0.join("row-%6")).unwrap_or_default();
    let six = six.trim_end_matches('\n');
    let mut row: Vec<&str> = six.split('\u{1f}').collect();
    row[Field::State.i()] = "done";
    let done = row.join("\u{1f}");
    std::fs::write(f.0.join("row-%6"), format!("{done}\n")).unwrap();
    let rows = text_of(&f.0.join("rows")).unwrap_or_default().replace(six, &done);
    std::fs::write(f.0.join("rows"), rows).unwrap();
    assert_eq!(accounts_on(&["auto-all", "main"], &env), (Some(0), String::new()));
    let log = auto_log(&f);
    assert!(
        log.len() == 2 && log.iter().all(|l| l.contains(" moved from main to 2: main closed ")),
        "{log:?}"
    );
    assert_eq!(auth_log(&f), [".claude-2"]);
}

/// #1604: while the switch is a key, unset or `key`, `accounts auto-all` asks tmux for no list of
/// panes, moves none and says nothing.
#[test]
fn accounts_auto_all_leaves_every_pane_while_the_switch_is_a_key() {
    let f = fixture("acct-auto-all-key");
    let mut env = auto_all_rig(&f, None);
    env.push(("STUB_NOLIST", "1".into()));
    for mode in [None, Some("key")] {
        set_mode(&f, mode);
        assert_eq!(accounts_on(&["auto-all", "main"], &env), (Some(0), String::new()), "{mode:?}");
    }
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
    assert_eq!(auto_log(&f), Vec::<String>::new(), "nothing is logged");
}

/// #1604: with no list of panes from tmux, `accounts auto-all` cannot name the account's panes:
/// exit 1, with why on stderr and in the log, and nothing moves.
#[test]
fn accounts_auto_all_logs_why_it_cannot_name_the_panes() {
    let f = fixture("acct-auto-all-nolist");
    let mut env = auto_all_rig(&f, Some("auto"));
    env.push(("STUB_NOLIST", "1".into()));
    let why = "tmux gave no list of panes: zz no list";
    assert_eq!(
        accounts_on(&["auto-all", "main"], &env),
        (Some(1), format!("cockpit-tui: accounts: {why}\n"))
    );
    assert_eq!(auto_log(&f), vec![format!("accounts auto-all main: {why}")]);
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #2718: a pane listing tmux cut at each of its three reads leaves `accounts auto-all` unable to
/// name the account's panes: exit 1, with why on stderr and in the log, and nothing moves. Before,
/// the cut rows were left out: the run moved no pane and said nothing. The log holds each cut
/// first, with the listing's label (#2699).
#[test]
fn accounts_auto_all_logs_why_when_tmux_cuts_the_pane_list_at_each_read() {
    let f = fixture("acct-auto-all-cut");
    let mut env = auto_all_rig(&f, Some("auto"));
    env.push(("STUB_CUTS", "99".into()));
    env.push(("STUB_CUTN", f.0.join("cutn").display().to_string()));
    let why = "tmux cut the pane listing three times";
    assert_eq!(
        accounts_on(&["auto-all", "main"], &env),
        (Some(1), format!("cockpit-tui: accounts: {why}\n"))
    );
    let want = [
        "tmux cut account panes -, try 1 of 3".to_string(),
        "tmux cut account panes -, try 2 of 3".to_string(),
        "tmux cut the account panes - three times".to_string(),
        format!("accounts auto-all main: {why}"),
    ];
    assert_eq!(auto_log(&f), want);
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #1604: agent-state hands `accounts auto-all` any word, and in auto mode it refuses one that
/// names no account, the empty word too: exit 1, with why on stderr and in the log, and nothing
/// moves.
#[test]
fn accounts_auto_all_logs_a_word_that_names_no_account() {
    let f = fixture("acct-auto-all-noname");
    let env = auto_all_rig(&f, Some("auto"));
    let why = |w: &str| format!("account {w} is not listed (cockpit-tui accounts says why), so no pane is named for it");
    for w in ["x  y", ""] {
        let said = format!("cockpit-tui: accounts: {}\n", why(w));
        assert_eq!(accounts_on(&["auto-all", w], &env), (Some(1), said), "{w:?}");
    }
    let want: Vec<String> = ["x  y", ""].iter().map(|w| format!("accounts auto-all {w}: {}", why(w))).collect();
    assert_eq!(auto_log(&f), want);
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #2714: when the switch's own read of @cockpit_pool works but the read its account list took
/// did not, a name the pool gives that the list left out is refused with the list's read error,
/// as the folder may be one only the pool names. The stub fails its first show-options.
#[test]
fn accounts_switch_refusing_a_pool_name_says_the_list_could_not_read_the_pool() {
    let f = fixture("acct-switch-pool");
    let (mut env, _) = switch_rig(&f);
    claude_dir(&f.0, "work");
    std::fs::write(f.0.join("pool"), "main 2 3 work\n").unwrap();
    env.push(("STUB_POOLFAIL", "1".into()));
    let (code, out) = accounts_on(&["switch", "%5"], &env);
    let said = "cockpit-tui: accounts: @cockpit_pool names \"work\", which is not an account (cockpit-tui accounts lists them) (a folder only @cockpit_pool names is left out, as the pool cannot be read: tmux gave no @cockpit_pool";
    assert!(code == Some(1) && out.starts_with(said), "{code:?} {out}");
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #2714: auto-all on a name its account list left out, as the read of @cockpit_pool failed, says
/// so after its own reason, as the name may be one only the pool names. The stub's first
/// show-options is `@cockpit_switch`'s, its second the list's.
#[test]
fn accounts_auto_all_on_a_name_left_out_says_the_pool_could_not_be_read() {
    let f = fixture("acct-auto-all-pool");
    let mut env = auto_all_rig(&f, Some("auto"));
    claude_dir(&f.0, "work");
    env.push(("STUB_POOLFAIL", "2".into()));
    let (code, out) = accounts_on(&["auto-all", "work"], &env);
    let said = "cockpit-tui: accounts: account work is not listed (cockpit-tui accounts says why), so no pane is named for it (a folder only @cockpit_pool names is left out, as the pool cannot be read: tmux gave no @cockpit_pool";
    assert!(code == Some(1) && out.starts_with(said), "{code:?} {out}");
}

/// #2714: the board's account list logs a read of @cockpit_pool that failed when a folder needed
/// it, here through `accounts auto`, whose pane's account the list names. The stub's first
/// show-options is `@cockpit_switch`'s, its second the list's.
#[test]
fn the_account_list_logs_a_pool_it_could_not_read() {
    let f = fixture("acct-auto-pool-log");
    let (mut env, _) = auto_rig(&f, Some("auto"), false);
    claude_dir(&f.0, "work");
    env.push(("STUB_POOLFAIL", "2".into()));
    accounts_on(&["auto", "%5"], &env);
    let said = "accounts: a folder only @cockpit_pool names is left out, as the pool cannot be read: tmux gave no @cockpit_pool";
    let log = auto_log(&f);
    assert!(log.iter().any(|l| l.starts_with(said)), "{log:?}");
}

/// #1817: what `accounts switch %5` says on stderr when it restarts the pane under account `to`,
/// as its claude has not loaded the account mod.
fn restarts(to: &str) -> String {
    format!("cockpit-tui: accounts: %5 restarts under {to}, not through the account mod: its claude has not loaded the account mod\n")
}

/// #1604: what `accounts switch` unsets on `pane` after its respawn, one argument a line as the
/// stub writes them: each option the hooks write about the claude a restart ends. The folder's
/// options are not among them.
fn forgot(pane: &str) -> String {
    [
        "@panestate",
        "@panestate_msg",
        "@panestate_ask",
        "@panestate_since",
        "@panestate_rl",
        "@panestate_ctx",
        "@cockpit_cfg",
        "@cockpit_cfg_unseen",
        "@cockpit_session",
        "@cockpit_transcript",
        "@cockpit_resume_dir",
        "@cockpit_subs",
        "@cockpit_fg",
        "@cockpit_agentview",
        "@cockpit_review",
        "@cockpit_review_queued",
        "@cockpit_review_err",
        "@cockpit_title",
        "@cockpit_claude_pid",
        "@cockpit_bg",
        "@cockpit_bg_ids",
        "@cockpit_spent",
        "@cockpit_bill",
        "@cockpit_bill_file",
        "@cockpit_bill_mod",
        "@cockpit_bill_said",
        "@cockpit_draft",
    ]
    .iter()
    .map(|o| format!(";\nset-option\n-pqu\n-t\n{pane}\n{o}\n"))
    .collect()
}

/// #2838: a fake proc under the fixture, for `COCKPIT_PROC_DIR`: each of `procs`, `(pid, children,
/// comm, session)`, with its children file, its comm and a stat that names its session, as the
/// walk to the pane's claude and [`cockpit_tui::data::bg_tree`] read them, every start time
/// 987654. The proc's path, for the env.
fn fake_procs(f: &Fix, procs: &[(&str, &str, &str, &str)]) -> String {
    let root = f.0.join("proc");
    std::fs::create_dir_all(root.join("self/task")).unwrap();
    for (pid, kids, comm, sess) in procs {
        let task = root.join(pid).join("task").join(pid);
        std::fs::create_dir_all(&task).unwrap();
        std::fs::write(task.join("children"), kids).unwrap();
        std::fs::write(root.join(pid).join("comm"), format!("{comm}\n")).unwrap();
        let stat = format!("{pid} ({comm}) S 1 {sess} {sess} 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 987654 0 0\n");
        std::fs::write(root.join(pid).join("stat"), stat).unwrap();
    }
    root.display().to_string()
}

/// #2838: [`auto_rig`]'s processes, as [`fake_procs`] takes them.
const AUTO_PROCS: [(&str, &str, &str, &str); 2] = [("4242", "4243 ", "claude", "4242"), ("4243", "", "node", "4242")];

/// #2838: [`AUTO_PROCS`] with one more child of claude, 4244, a shell that leads its own session,
/// as Claude Code's backgrounded one does.
const BG_PROCS: [(&str, &str, &str, &str); 3] = [
    ("4242", "4243 4244 ", "claude", "4242"),
    ("4243", "", "node", "4242"),
    ("4244", "", "bash", "4244"),
];

/// #2838: the claude of [`AUTO_PROCS`] as `@cockpit_claude_pid` names it, its pid and the start
/// time [`fake_procs`] writes.
const AUTO_CLAUDE: &str = "4242:987654";

/// #1604: [`switch_rig`] for `accounts auto`: `@cockpit_switch` is `mode`, or unset for none, the
/// log is the file `tui.log`, and `main`, the pane's account, has a kept reading that keeps it
/// closed or not. The pane is named `t:1 · l#[i]ne`, whose `#[` a tmux message reads as a style.
fn auto_rig(f: &Fix, mode: Option<&str>, closed: bool) -> (Vec<(&'static str, String)>, Vec<String>) {
    let (mut env, mut row) = switch_rig(f);
    set_mode(f, mode);
    env.push(("COCKPIT_LOG", f.0.join("tui.log").display().to_string()));
    // #2838: the pane runs claude 4242, and under it 4243, a helper in claude's session, as an MCP
    // server is: no background command, so auto mode's restart goes
    env.push(("COCKPIT_PROC_DIR", fake_procs(f, &AUTO_PROCS)));
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    keep_reading(f, "main", &reading_at(now, if closed { 100 } else { 40 }));
    (row[Field::Wher.i()], row[Field::Name.i()], row[Field::Pid.i()]) = ("t:1".into(), "l#[i]ne".into(), "4242".into());
    put_row(f, &row);
    (env, row)
}

/// #1604: `@cockpit_switch` as the stub gives it: `mode`, or unset.
fn set_mode(f: &Fix, mode: Option<&str>) {
    match mode {
        Some(m) => std::fs::write(f.0.join("switch"), format!("{m}\n")).unwrap(),
        None => {
            let _ = std::fs::remove_file(f.0.join("switch"));
        }
    }
}

/// #1604: the lines of [`auto_rig`]'s log, each without its time.
fn auto_log(f: &Fix) -> Vec<String> {
    let text = text_of(&f.0.join("tui.log")).unwrap_or_default();
    text.lines().map(|l| l.split_once(' ').map_or(l, |(_, s)| s).to_string()).collect()
}

/// #1604: while the switch is a key, unset or `key`, `accounts auto` moves no pane, though its
/// account is closed, and says nothing.
#[test]
fn accounts_auto_leaves_a_pane_while_the_switch_is_a_key() {
    let f = fixture("acct-auto-key");
    let (env, _) = auto_rig(&f, None, true);
    for mode in [None, Some("key")] {
        set_mode(&f, mode);
        assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()), "{mode:?}");
        assert!(!f.0.join("respawn-pane").exists(), "{mode:?}: nothing restarts");
    }
    assert_eq!(auto_log(&f), Vec::<String>::new(), "nothing is logged");
}

/// #1604: in auto mode a pane whose own account its kept reading keeps open stays, with nothing
/// said. A turn that failed on `rate_limit` logs that the reading does not close it: no run
/// has shown whether the reading reaches 100% before a turn fails on the limit.
#[test]
fn accounts_auto_leaves_a_pane_whose_account_is_open() {
    let f = fixture("acct-auto-open");
    let (env, _) = auto_rig(&f, Some("auto"), false);
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    assert_eq!(auto_log(&f), Vec::<String>::new(), "nothing is logged");
    assert_eq!(accounts_on(&["auto", "%5", "limit"], &env), (Some(0), String::new()));
    let line = "accounts auto %5: the turn failed on rate_limit, but the kept reading does not close main (a window open), so it stays";
    assert_eq!(auto_log(&f), [line]);
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #1604: in auto mode a done pane whose own account is closed moves as `accounts switch` moves
/// it, to `2`, the first open account of the pool after `main`, and the same call forgets the
/// claude it ended. The move is logged and shown on tmux's client with the pane's label and how
/// long main stays closed.
#[test]
fn accounts_auto_moves_a_pane_whose_account_is_closed() {
    let f = fixture("acct-auto-move");
    let (env, _) = auto_rig(&f, Some("auto"), true);
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    let p2 = std::fs::canonicalize(f.0.join(".claude-2")).unwrap();
    let set = format!(
        "env {} 'CLAUDE_CONFIG_DIR={}' {} {}",
        stripped(),
        p2.display(),
        none_word(&f),
        shq(&switch_claude(&f))
    );
    let cwd = format!("{}/w/a b'c", f.0.display());
    let why = format!("cockpit: claude for 2 did not start: {cwd} is gone or can't be entered");
    let want = format!(
        "respawn-pane\n-k\n-t\n%5\n-c\n{cwd}\n{}\n{}",
        entered(&cwd, &why, &set),
        forgot("%5")
    );
    assert_eq!(text_of(&f.0.join("respawn-pane")), Some(gated(&want)));
    let said = "cockpit: t:1 · l#[i]ne moved from main to 2: main closed ";
    let shown = text_of(&f.0.join("message")).unwrap_or_default();
    let doubled = said.replace('#', "##");
    assert!(shown.starts_with(&format!("display-message\n-t\n%5\n-l\n{doubled}")), "{shown:?}");
    let log = auto_log(&f);
    assert!(
        log.len() == 1
            && log[0].starts_with(&format!("accounts auto %5: {said}"))
            && log[0].ends_with(", restarted: its claude has not loaded the account mod"),
        "{log:?}"
    );
}

/// #2673: `lines`, one argument a line as the stub writes an argv, as auto mode's draft gate puts
/// them in its if-shell's branch, and the stub writes that branch: a `;` bare, each other
/// argument in single quotes with its `'` as `'\''`, then a newline.
fn gated(lines: &str) -> String {
    let word = |a: &str| {
        if a == ";" {
            a.to_string()
        } else {
            format!("'{}'", a.replace('\'', "'\\''"))
        }
    };
    lines.trim_end_matches('\n').split('\n').map(word).collect::<Vec<_>>().join(" ") + "\n"
}

/// #2673: auto mode restarts no pane whose draft mark reads `1`, text typed or queued, none, a
/// claude without the mod's mark, or `0` of another claude, one the pane no longer runs, read in
/// the restart's own tmux call, and logs why with the rule. A pane the stub's mark gives `0` moves
/// ([`accounts_auto_moves_a_pane_whose_account_is_closed`]).
#[test]
fn accounts_auto_restarts_no_pane_whose_draft_mark_is_not_0() {
    let f = fixture("acct-auto-draft");
    let (env, _) = auto_rig(&f, Some("auto"), true);
    let rule = "; auto mode restarts no pane that may hold unsent or queued text, and m restarts it by hand";
    for (mark, why) in [
        ("1 4:5", "it holds unsent or queued text"),
        (
            "",
            "its claude has no draft mark from the account mod, so nobody can tell whether it holds unsent or queued text",
        ),
        (
            "0 4:6",
            "its draft mark is from another claude than the one it runs, so nobody can tell whether it holds unsent or queued text",
        ),
    ] {
        std::fs::write(f.0.join("draft"), mark).unwrap();
        let _ = std::fs::remove_file(f.0.join("tui.log"));
        assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()), "{mark:?}");
        assert!(!f.0.join("respawn-pane").exists(), "{mark:?}: nothing restarts");
        let log = auto_log(&f);
        assert!(
            log.len() == 1
                && log[0].starts_with("accounts auto %5: stays, main closed ")
                && log[0].ends_with(&format!(": %5 was not restarted under 2: {why}{rule}")),
            "{mark:?}: {log:?}"
        );
    }
}

/// #2838: after a turn that ended in an error, auto mode restarts no pane whose claude still runs a
/// background command, a child of it that leads its own session, nor one whose processes it cannot
/// read or whose claude is not the one its `@cockpit_claude_pid` names, and logs why with the rule.
/// The rig's helper in claude's session restarts
/// ([`accounts_auto_restarts_a_claude_on_error_with_no_background_command`]).
#[test]
fn accounts_auto_leaves_a_claude_that_may_still_run_a_background_command() {
    let f = fixture("acct-auto-bg");
    let (env, mut row) = auto_rig(&f, Some("auto"), true);
    row[Field::State.i()] = "error".into();
    put_row(&f, &row);
    let rule = "; auto mode restarts no pane whose claude may still run a background command, and m restarts it by hand";
    let no_claude = [("4242", "4243 ", "bash", "4242"), ("4243", "", "node", "4242")];
    let cannot = "cannot tell whether a background command it started still runs";
    for (procs, named, unreadable, why) in [
        (
            &BG_PROCS[..],
            AUTO_CLAUDE,
            false,
            "a background command it started is still running (1), and a restart would lose track of it".to_string(),
        ),
        (
            &no_claude[..],
            AUTO_CLAUDE,
            false,
            format!("{cannot}: no claude was found in its process tree"),
        ),
        (
            &AUTO_PROCS[..],
            AUTO_CLAUDE,
            true,
            format!("{cannot}: the stat of process 4243 under its claude cannot be read"),
        ),
        (
            &AUTO_PROCS[..],
            "4:5",
            false,
            format!("{cannot}: the claude in its process tree is not the one its hooks named"),
        ),
    ] {
        let _ = std::fs::remove_dir_all(f.0.join("proc"));
        fake_procs(&f, procs);
        std::fs::write(f.0.join("claude"), named).unwrap();
        if unreadable {
            // a folder where the stat goes: a read error that is not the process's end
            std::fs::remove_file(f.0.join("proc/4243/stat")).unwrap();
            std::fs::create_dir(f.0.join("proc/4243/stat")).unwrap();
        }
        let _ = std::fs::remove_file(f.0.join("tui.log"));
        assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()), "{why}");
        assert!(!f.0.join("respawn-pane").exists(), "{why}: nothing restarts");
        let log = auto_log(&f);
        assert!(
            log.len() == 1
                && log[0].starts_with("accounts auto %5: stays, main closed ")
                && log[0].ends_with(&format!(": %5 was not restarted under 2: {why}{rule}")),
            "{why}: {log:?}"
        );
    }
}

/// #2838: after a turn that ended in an error, a claude whose only child stays in its session, as
/// an MCP server does, runs no background command, and auto mode restarts it: auto's main case.
#[test]
fn accounts_auto_restarts_a_claude_on_error_with_no_background_command() {
    let f = fixture("acct-auto-bg-none");
    let (env, mut row) = auto_rig(&f, Some("auto"), true);
    row[Field::State.i()] = "error".into();
    put_row(&f, &row);
    std::fs::write(f.0.join("claude"), AUTO_CLAUDE).unwrap();
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    assert!(f.0.join("respawn-pane").exists(), "the pane restarts: {:?}", auto_log(&f));
}

/// #2838: a move through the account mod restarts nothing, so auto mode reads no processes for it,
/// even after a turn that ended in an error while a background command runs. The claude's mod is
/// loaded, its mark naming the claude in the pane, and account 2 keeps a setup-token file the mod
/// would take.
#[test]
fn accounts_auto_through_the_account_mod_reads_no_processes() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture("acct-auto-bg-mod");
    let (mut env, mut row) = auto_rig(&f, Some("auto"), true);
    row[Field::State.i()] = "error".into();
    put_row(&f, &row);
    fake_procs(&f, &BG_PROCS);
    std::fs::write(f.0.join("claude"), AUTO_CLAUDE).unwrap();
    std::fs::write(f.0.join("marks"), format!("4242\u{1f}loaded {AUTO_CLAUDE}\u{1f}\n")).unwrap();
    let tokens = f.0.join(".config/tmux-cockpit/tokens");
    std::fs::create_dir_all(&tokens).unwrap();
    std::fs::set_permissions(&tokens, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(tokens.join("2"), "zz-token\n").unwrap();
    std::fs::set_permissions(tokens.join("2"), std::fs::Permissions::from_mode(0o600)).unwrap();
    env.push(("XDG_CONFIG_HOME", f.0.join(".config").display().to_string()));
    let _ = accounts_on(&["auto", "%5"], &env);
    assert!(!f.0.join("respawn-pane").exists(), "the mod restarts nothing");
    let log = auto_log(&f);
    assert!(!log.iter().any(|l| l.contains("background command")), "{log:?}");
}

/// #2838: the hand switch reads no processes: with a yes it restarts a claude whose turn ended in an
/// error while a background command of it runs, as the person was asked.
#[test]
fn a_hand_switch_with_yes_reads_no_processes() {
    let f = fixture("acct-switch-bg");
    let (mut env, mut row) = switch_rig(&f);
    env.push(("COCKPIT_PROC_DIR", fake_procs(&f, &BG_PROCS)));
    (row[Field::State.i()], row[Field::Pid.i()]) = ("error".into(), "4242".into());
    put_row(&f, &row);
    std::fs::write(f.0.join("claude"), AUTO_CLAUDE).unwrap();
    let (code, out) = accounts_on(&["switch", "%5", "--yes"], &env);
    assert_eq!(code, Some(0), "{out}");
    assert!(f.0.join("respawn-pane").exists(), "{out}");
}

/// #2838, #2673: a pane auto mode's background hold leaves on its closed account gets the spent
/// mark, as the draft gate's does: the closed window's end, a unix second past now, and the claude
/// its `@cockpit_claude_pid` names, behind the if-shell on the bill it read.
#[test]
fn accounts_auto_marks_a_pane_its_background_hold_left_as_spent() {
    let f = fixture("acct-auto-bg-spent");
    let (env, mut row) = auto_rig(&f, Some("auto"), true);
    row[Field::State.i()] = "error".into();
    put_row(&f, &row);
    fake_procs(&f, &BG_PROCS);
    std::fs::write(f.0.join("claude"), AUTO_CLAUDE).unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
    let sets = last_sets(&f);
    let set = sets.split(" | ").nth(1).unwrap_or_default();
    let w: Vec<&str> = set.split(" ; ").next().unwrap_or_default().split(' ').collect();
    assert!(
        sets.starts_with("if-shell ")
            && w.len() == 7
            && w[..5] == ["set-option", "-pq", "-t", "%5", "@cockpit_spent"]
            && w[5]
                .strip_prefix('\'')
                .and_then(|e| e.parse::<u64>().ok())
                .is_some_and(|end| end > now)
            && w[6] == format!("{AUTO_CLAUDE}'"),
        "{sets:?}"
    );
}

/// #2673, #2838: the retry the draft mark asks for runs auto mode's own run, `accounts auto %N`
/// with no `limit` (`panestate::Req::Retry`). On a pane its background hold left after a turn that
/// failed on its limit, that run finds the command still running, leaves the pane again and writes
/// the spent mark again.
#[test]
fn a_retry_on_a_pane_its_background_hold_left_holds_it_again() {
    let f = fixture("acct-auto-bg-retry");
    let (env, mut row) = auto_rig(&f, Some("auto"), true);
    row[Field::State.i()] = "error".into();
    put_row(&f, &row);
    fake_procs(&f, &BG_PROCS);
    std::fs::write(f.0.join("claude"), AUTO_CLAUDE).unwrap();
    let spent = |what: &str| {
        let sets = last_sets(&f);
        let set = sets.split(" | ").nth(1).unwrap_or_default();
        assert!(
            sets.starts_with("if-shell ")
                && set.starts_with("set-option -pq -t %5 @cockpit_spent '")
                && set.contains(&format!(" {AUTO_CLAUDE}' ; ")),
            "{what}: {sets:?}"
        );
    };
    assert_eq!(accounts_on(&["auto", "%5", "limit"], &env).0, Some(0));
    spent("the turn's end");
    std::fs::remove_file(f.0.join("sets")).unwrap();
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
    spent("the retry");
}

/// #2838: a draft read tmux answers with fewer fields names no claude, so auto mode's hold cannot
/// tell and says tmux did not tell which claude its hooks named, and the spent mark is unset, as it
/// names no claude.
#[test]
fn accounts_auto_cannot_tell_when_tmux_names_no_claude() {
    let f = fixture("acct-auto-bg-noname");
    let (env, mut row) = auto_rig(&f, Some("auto"), true);
    row[Field::State.i()] = "error".into();
    put_row(&f, &row);
    std::fs::write(f.0.join("draft-one"), "").unwrap();
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
    let why = "cannot tell whether a background command it started still runs: tmux did not tell which claude its hooks named; auto mode restarts no pane whose claude may still run a background command, and m restarts it by hand";
    let log = auto_log(&f);
    assert!(
        log.len() == 1 && log[0].ends_with(&format!(": %5 was not restarted under 2: {why}")),
        "{log:?}"
    );
    let unset = "set-option -pqu -t %5 @cockpit_spent ; set-option -pqu -t %5 @cockpit_spent";
    assert_eq!(last_sets(&f), unset);
}

/// #2838: after a turn that ended well, a `Stop` counted the claude's background shells, so auto
/// mode reads no processes, and a claude with a child that leads its own session restarts.
#[test]
fn accounts_auto_reads_no_processes_after_a_turn_that_ended_well() {
    let f = fixture("acct-auto-bg-done");
    let (env, _) = auto_rig(&f, Some("auto"), true);
    fake_procs(&f, &BG_PROCS);
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    assert!(f.0.join("respawn-pane").exists(), "the pane restarts");
}

/// #2673: the last `set-option` call [`switch_rig`]'s stub saw, one argument a word, or the last
/// `if-shell` behind the bill test, as `if-shell <test> | <then> | <else>`.
fn last_sets(f: &Fix) -> String {
    text_of(&f.0.join("sets"))
        .unwrap_or_default()
        .lines()
        .last()
        .unwrap_or_default()
        .to_string()
}

/// #2673: auto mode leaves its spent mark on a pane whose restart its draft gate left, for a `1`,
/// no mark or another claude's, twice with `-q` in one call behind an if-shell on the bill it read:
/// the closed window's end, a unix second past now, and the claude the mark was read for, and else
/// unsets it. The login account's bill is empty, and a bill of account 3 is that name. A mark that
/// reads `0` for its claude once the turn started leaves the pane with the mark unset with no test,
/// and so does a pane whose account its kept reading keeps open. A restart forgets it with the
/// claude ([`accounts_auto_moves_a_pane_whose_account_is_closed`]'s [`forgot`]).
#[test]
fn accounts_auto_marks_a_pane_its_draft_gate_left_as_spent() {
    let f = fixture("acct-auto-spent");
    let (env, mut row) = auto_rig(&f, Some("auto"), true);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let marked = |bill: &str, what: &str| {
        let sets = last_sets(&f);
        let test = format!("if-shell #{{?#{{==:#{{@cockpit_bill}},{bill}}},1,0}} | ");
        let unset = " | set-option -pqu -t %5 @cockpit_spent ; set-option -pqu -t %5 @cockpit_spent";
        let body = sets.strip_prefix(&test).and_then(|s| s.strip_suffix(unset)).unwrap_or_default();
        let one: Vec<&str> = body.split(" ; ").collect();
        let w: Vec<&str> = one[0].split(' ').collect();
        assert!(
            one.len() == 2
                && one[0] == one[1]
                && w.len() == 7
                && w[..5] == ["set-option", "-pq", "-t", "%5", "@cockpit_spent"]
                && w[5]
                    .strip_prefix('\'')
                    .and_then(|e| e.parse::<u64>().ok())
                    .is_some_and(|end| end > now)
                && w[6] == "4:5'",
            "{what}: {sets:?}"
        );
    };
    for mark in ["1 4:5", "", "0 4:6"] {
        std::fs::write(f.0.join("draft"), mark).unwrap();
        assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()), "{mark:?}");
        marked("", mark);
    }
    keep_reading(&f, "3", &reading_at(now, 100));
    keep_reading(&f, "main", &reading_at(now, 40));
    row[Field::Bill.i()] = "3".into();
    put_row(&f, &row);
    std::fs::write(f.0.join("draft"), "1 4:5").unwrap();
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()), "bill 3");
    marked("3", "bill 3");
    row[Field::Bill.i()] = String::new();
    put_row(&f, &row);
    keep_reading(&f, "main", &reading_at(now, 100));
    let unset = "set-option -pqu -t %5 @cockpit_spent ; set-option -pqu -t %5 @cockpit_spent";
    std::fs::write(f.0.join("draft"), "0 4:5").unwrap();
    std::fs::write(f.0.join("panestate"), "running").unwrap();
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    assert!(!f.0.join("respawn-pane").exists(), "a turn started: nothing restarts");
    assert_eq!(last_sets(&f), unset, "a turn started");
    std::fs::remove_file(f.0.join("panestate")).unwrap();
    std::fs::remove_file(f.0.join("sets")).unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    keep_reading(&f, "main", &reading_at(now, 40));
    std::fs::write(f.0.join("draft"), "1 4:5").unwrap();
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    assert_eq!(last_sets(&f), unset, "the account is open");
}

/// #2695: a spent mark tmux does not answer in 2 s is logged under its name as late, as it may
/// still land, and not as unwritten.
#[test]
fn a_spent_mark_tmux_answers_late_is_logged_as_late() {
    let f = fixture("acct-auto-spent-late");
    let (mut env, _) = auto_rig(&f, Some("auto"), true);
    env.push(("STUB_SPENTSLOW", "1".into()));
    std::fs::write(f.0.join("draft"), "1 4:5").unwrap();
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    let log = auto_log(&f);
    let late = "accounts auto %5: @cockpit_spent: tmux did not answer if-shell in 2 s; it may still do it";
    assert!(log.iter().any(|l| l == late), "{log:?}");
    assert!(!log.iter().any(|l| l.contains("did not write")), "{log:?}");
}

/// #2673: a hand switch with `--yes` restarts a pane whatever its draft mark reads, with no
/// if-shell: the person was asked, as the owner ruled on 2026-12-24 that `m` asks when unsent
/// text may be lost.
#[test]
fn a_hand_switch_with_yes_restarts_whatever_the_draft_mark_reads() {
    let f = fixture("acct-switch-draft");
    let (env, _) = switch_rig(&f);
    std::fs::write(f.0.join("draft"), "1 4:5").unwrap();
    assert_eq!(
        accounts_on(&["switch", "%5", "--yes"], &env),
        (Some(0), checked(&["2"]) + &restarts("2"))
    );
    let moved = text_of(&f.0.join("respawn-pane")).unwrap_or_default();
    assert!(moved.starts_with("respawn-pane\n-k\n-t\n%5\n"), "{moved:?}");
}

/// #2673: without `--yes`, a hand switch whose pick is a restart asks first when the draft mark
/// does not read `0` for the pane's claude: a `1`, none, as from a claude without the account
/// mod, or another claude's. It says why and how to restart anyway, exits 1, asks claude for no
/// login and restarts nothing.
#[test]
fn a_hand_switch_asks_before_a_restart_that_could_lose_unsent_text() {
    let f = fixture("acct-switch-unsent");
    let (env, _) = switch_rig(&f);
    let nobody = "nobody can tell whether it holds unsent or queued text";
    for (mark, why) in [
        ("1 4:5", "it holds unsent or queued text".to_string()),
        ("", format!("its claude has no draft mark from the account mod, so {nobody}")),
        (
            "0 4:6",
            format!("its draft mark is from another claude than the one it runs, so {nobody}"),
        ),
    ] {
        std::fs::write(f.0.join("draft"), mark).unwrap();
        let line = format!("%5 was not restarted: {why}, and a restart loses any such text: pass --yes=text to restart it anyway");
        switch_refused(&f, &env, &line);
        assert!(auth_log(&f).is_empty(), "{mark:?}: no login asked");
    }
}

/// #2673: a hand restart nobody said yes to runs behind the draft gate, read in the restart's own
/// tmux call: a mark that turns `1` after the switch read it, here while claude was asked for a
/// login, leaves the pane, and the switch says why and how to restart anyway, and exits 1.
#[test]
fn a_hand_restart_leaves_a_pane_whose_draft_mark_turns_1() {
    let f = fixture("acct-switch-flip");
    let (env, _) = switch_rig(&f);
    std::fs::write(f.0.join("flip-draft"), "1 4:5").unwrap();
    let why = "%5 was not restarted under 2: it holds unsent or queued text: pass --yes=text to restart it anyway";
    refused_after(&f, &env, &["2"], why);
}

/// #2671, #2673: a yes covers only what it names. A claude whose turn ended in an error, so a
/// background command may still run, with a draft mark of `1`, so text is typed: with no yes the
/// switch names both and `--yes`; `--yes=background` still refuses for the text, and `--yes=text`
/// with a mark of `0` still refuses for the background command, each naming `--yes`, as the other
/// flag alone would drop the first. Each exits 1, asks claude for no login and restarts nothing.
#[test]
fn a_yes_covers_only_what_it_names() {
    let f = fixture("acct-switch-covers");
    let (env, mut row) = switch_rig(&f);
    row[Field::State.i()] = "error".into();
    put_row(&f, &row);
    let typed = "it holds unsent or queued text, and a restart loses any such text";
    let bg = "it ended its turn in an error, so a background command may still be running, and claude would lose track of it";
    for (mark, flag, why) in [
        ("1 4:5", None, format!("{typed}, and {bg}: pass --yes to restart it anyway")),
        (
            "1 4:5",
            Some("--yes=background"),
            format!("{typed}: pass --yes to restart it anyway"),
        ),
        ("0 4:5", Some("--yes=text"), format!("{bg}: pass --yes to restart it anyway")),
    ] {
        std::fs::write(f.0.join("draft"), mark).unwrap();
        let args: Vec<&str> = ["switch", "%5"].into_iter().chain(flag).collect();
        let line = format!("cockpit-tui: accounts: %5 was not restarted: {why}\n");
        assert_eq!(accounts_on(&args, &env), (Some(1), line), "{mark} {flag:?}");
        assert!(!f.0.join("respawn-pane").exists(), "{flag:?}: nothing restarts");
        assert!(auth_log(&f).is_empty(), "{flag:?}: no login asked");
    }
}

/// #2673: a yes to the background command alone keeps the draft gate in the restart's own tmux
/// call: a mark that turns `1` while claude is asked for a login leaves the pane, and the switch
/// names `--yes`, as `--yes=text` alone would drop the yes to the background.
#[test]
fn a_yes_to_the_background_alone_keeps_the_draft_gate() {
    let f = fixture("acct-switch-bggate");
    let (env, mut row) = switch_rig(&f);
    row[Field::State.i()] = "error".into();
    put_row(&f, &row);
    std::fs::write(f.0.join("flip-draft"), "1 4:5").unwrap();
    let why = "%5 was not restarted under 2: it holds unsent or queued text: pass --yes to restart it anyway";
    let line = format!("{}cockpit-tui: accounts: {why}\n", checked(&["2"]));
    assert_eq!(accounts_on(&["switch", "%5", "--yes=background"], &env), (Some(1), line));
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #2116: the move's message names an agent with no session name by its folder's name,
/// Field::AgentName, as its tab and its board row do, through `agent_at`'s read, never by its
/// window.
#[test]
fn accounts_auto_names_an_agent_with_no_session_name_by_its_folder() {
    let f = fixture("acct-auto-folder");
    let (env, mut row) = auto_rig(&f, Some("auto"), true);
    row[Field::AgentName.i()] = "zz-folder".into();
    put_row(&f, &row);
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    let said = "cockpit: t:1 · zz-folder moved from main to 2: main closed ";
    let log = auto_log(&f);
    assert!(
        log.len() == 1
            && log[0].starts_with(&format!("accounts auto %5: {said}"))
            && log[0].ends_with(", restarted: its claude has not loaded the account mod"),
        "{log:?}"
    );
}

/// #1604: in auto mode the switch's every refusal stands, here a turn that runs and no other open
/// account. Each is logged with the switch's reason and exits 0, as the hook that runs it can do
/// nothing with an error. Nothing restarts and nothing is shown.
#[test]
fn accounts_auto_logs_what_the_switch_refuses() {
    let f = fixture("acct-auto-refused");
    let (env, mut row) = auto_rig(&f, Some("auto"), true);
    row[Field::State.i()] = "running".into();
    put_row(&f, &row);
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    row[Field::State.i()] = "done".into();
    put_row(&f, &row);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    for n in ["2", "3"] {
        keep_reading(&f, n, &reading_at(now, 100));
    }
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    let log = auto_log(&f);
    let busy = ": %5 is running a turn: switch it once it is done";
    assert!(
        log.len() == 2 && log[0].starts_with("accounts auto %5: stays, main closed "),
        "{log:?}"
    );
    assert!(log[0].ends_with(busy), "{log:?}");
    assert!(log[1].contains(": no other account in @cockpit_pool is open: 2 closed "), "{log:?}");
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
    assert!(!f.0.join("message").exists(), "nothing is shown");
}

/// #1604: an `@cockpit_switch` that is neither `key` nor `auto` is an error, logged and on
/// stderr, and moves nothing: no value falls back to one of them. `off` is no value either.
#[test]
fn accounts_auto_refuses_a_switch_mode_it_does_not_know() {
    let f = fixture("acct-auto-mode");
    let (env, _) = auto_rig(&f, None, true);
    for mode in ["on", "off", "Auto"] {
        set_mode(&f, Some(mode));
        let why = format!("@cockpit_switch is {mode:?}: key or auto");
        assert_eq!(
            accounts_on(&["auto", "%5"], &env),
            (Some(1), format!("cockpit-tui: accounts: {why}\n"))
        );
        assert_eq!(auto_log(&f).last().cloned(), Some(format!("accounts auto %5: {why}")));
    }
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #2699: an `@cockpit_switch` record tmux's format time limit cut, its value ended by a newline
/// with no pid after it, is cut at each of the option read's three tries: `accounts auto` exits 1,
/// and the log holds each cut with the label `option read` and then the run's own line.
#[test]
fn accounts_auto_logs_each_cut_of_the_option_read() {
    let f = fixture("acct-auto-cut");
    let (env, _) = auto_rig(&f, Some("auto\nzz"), true);
    let why = "tmux cut the option read of @cockpit_switch";
    assert_eq!(
        accounts_on(&["auto", "%5"], &env),
        (Some(1), format!("cockpit-tui: accounts: {why}\n"))
    );
    let want = [
        "tmux cut option read -, try 1 of 3".to_string(),
        "tmux cut option read -, try 2 of 3".to_string(),
        "tmux cut the option read - three times".to_string(),
        format!("accounts auto %5: {why}"),
    ];
    assert_eq!(auto_log(&f), want);
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #1604: auto mode leaves a pane the board names no account for, as it cannot read that
/// account's reading: one whose hooks saw no config dir, `?`, and one with no state and no session
/// from its hooks. Nothing is logged, even after a turn that failed on `rate_limit`.
#[test]
fn accounts_auto_leaves_a_pane_the_board_names_no_account_for() {
    let f = fixture("acct-auto-none");
    let (env, mut row) = auto_rig(&f, Some("auto"), true);
    row[Field::CfgUnseen.i()] = "1".into();
    put_row(&f, &row);
    assert_eq!(accounts_on(&["auto", "%5", "limit"], &env), (Some(0), String::new()));
    (row[Field::State.i()], row[Field::CfgUnseen.i()]) = ("-".into(), String::new());
    put_row(&f, &row);
    assert_eq!(accounts_on(&["auto", "%5", "limit"], &env), (Some(0), String::new()));
    assert_eq!(auto_log(&f), Vec::<String>::new(), "nothing is logged");
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #1604: a kept reading the pane's account has that is no reading, or that cannot be read, leaves
/// auto mode unable to tell whether the account is closed, as it leaves the switch for another
/// account. Each is logged with what the reading said, and the pane stays.
#[test]
fn accounts_auto_says_why_it_cannot_tell_whether_the_account_is_closed() {
    let f = fixture("acct-auto-unread");
    let (env, _) = auto_rig(&f, Some("auto"), true);
    let kept = f.0.join("state/tmux-cockpit/accounts/main");
    std::fs::write(&kept, "40_x\n").unwrap();
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    std::fs::remove_file(&kept).unwrap();
    std::fs::create_dir(&kept).unwrap();
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    let stays = ", so it cannot tell whether main is closed, and it stays";
    let log = auto_log(&f);
    assert_eq!(
        log.first().cloned(),
        Some(format!("accounts auto %5: account main: not a reading: \"40_x\"{stays}"))
    );
    let unread = "accounts auto %5: account main: cannot read its reading: ";
    assert!(log.len() == 2 && log[1].starts_with(unread) && log[1].ends_with(stays), "{log:?}");
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #1604: after a turn that failed on `rate_limit`, a kept reading that does not close the account
/// is logged as the reading says it: no reading, or every window reset since.
#[test]
fn accounts_auto_with_limit_says_what_the_reading_says() {
    let f = fixture("acct-auto-limit");
    let (env, _) = auto_rig(&f, Some("auto"), true);
    std::fs::remove_file(f.0.join("state/tmux-cockpit/accounts/main")).unwrap();
    assert_eq!(accounts_on(&["auto", "%5", "limit"], &env), (Some(0), String::new()));
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    keep_reading(&f, "main", &format!("{}_40_{}_-_-", now - 60, now - 600));
    assert_eq!(accounts_on(&["auto", "%5", "limit"], &env), (Some(0), String::new()));
    let says = |what: &str| {
        format!("accounts auto %5: the turn failed on rate_limit, but the kept reading does not close main ({what}), so it stays")
    };
    assert_eq!(auto_log(&f), [says("no reading"), says("reset since its reading")]);
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #1604: why a move copied no trust goes to the log in auto mode, before the move's line, as its
/// stderr goes nowhere. By hand the switch says the same on stderr.
#[test]
fn accounts_auto_logs_why_it_copied_no_trust() {
    let f = fixture("acct-auto-trust");
    let (mut env, _) = auto_rig(&f, Some("auto"), true);
    env.push(("STUB_NOLIST", "1".into()));
    let why = "the board cannot tell whether a claude runs on account 2, so no trust was copied: tmux gave no list of panes: zz no list";
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    let log = auto_log(&f);
    assert!(
        log.len() == 2 && log[0] == format!("accounts auto %5: {why}") && log[1].starts_with("accounts auto %5: cockpit: "),
        "{log:?}"
    );
    std::fs::remove_file(f.0.join("respawn-pane")).unwrap();
    assert_eq!(
        accounts_on(&["switch", "%5"], &env),
        (
            Some(0),
            format!("{}cockpit-tui: accounts: {why}\n{}", checked(&["2"]), restarts("2"))
        )
    );
}

/// #1725: a claude whose turn may still run is not restarted, as that would lose the turn: one
/// running, one waiting on an answer, and one whose hooks have set no state yet.
#[test]
fn accounts_switch_leaves_a_turn_that_may_run() {
    let f = fixture("acct-switch-busy");
    let (env, mut row) = switch_rig(&f);
    for (state, why) in [("running", "is running a turn"), ("needs-input", "waits for an answer in its turn")] {
        row[Field::State.i()] = state.into();
        put_row(&f, &row);
        switch_refused(&f, &env, &format!("%5 {why}: switch it once it is done"));
    }
}

/// #2671: the session id of a claude with no state from its hooks, as its SessionStart wrote it:
/// with @panestate unset, the account read names the pane's account only for a claude whose
/// session runs (`data::session_runs`).
const SESSION: &str = "11111111-2222-4333-8444-555555555555";

/// #2671: by hand, a claude the switch doubts, with no state from its hooks, as before its first
/// prompt or after Esc, or with the hooks' error, is restarted only with `--yes`: without it the
/// switch says why and how, exits 1, asks no login and writes nothing.
#[test]
fn accounts_switch_restarts_a_claude_it_doubts_only_with_yes() {
    let f = fixture("acct-switch-ask");
    let (env, mut row) = switch_rig(&f);
    // a claude with no state has had its SessionStart, which names its session: the account read
    // needs it with @panestate unset (data::session_runs)
    row[Field::Sess.i()] = SESSION.into();
    let tail =
        "so a background command may still be running, and claude would lose track of it: pass --yes=background to restart it anyway";
    for (state, why) in [
        ("-", "has no state from its hooks, as before its first prompt or after Esc"),
        ("error", "ended its turn in an error"),
    ] {
        row[Field::State.i()] = state.into();
        put_row(&f, &row);
        switch_refused(&f, &env, &format!("%5 was not restarted: it {why}, {tail}"));
        assert!(auth_log(&f).is_empty(), "{state}: no login asked");
        assert_eq!(
            accounts_on(&["switch", "%5", "--yes"], &env),
            (Some(0), checked(&["2"]) + &restarts("2")),
            "{state}"
        );
        assert!(f.0.join("respawn-pane").exists(), "{state}: --yes restarts it");
        std::fs::remove_file(f.0.join("respawn-pane")).unwrap();
        std::fs::remove_file(f.0.join("auth.log")).unwrap();
    }
}

/// #2671: `row` as a pane whose turn Esc cut: the hooks' running, and a transcript under the rig's
/// main account whose newest turn row is the interrupt.
fn esc_cut_row(f: &Fix, row: &mut [String]) {
    let pj = f.0.join(".claude/projects/-w");
    std::fs::create_dir_all(&pj).unwrap();
    let t = pj.join("s1.jsonl");
    let rows = [
        r#"{"type":"user","message":{"role":"user","content":"go"}}"#,
        r#"{"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
    ];
    std::fs::write(&t, rows.join("\n") + "\n").unwrap();
    (row[Field::State.i()], row[Field::Transcript.i()]) = ("running".into(), t.display().to_string());
    put_row(f, row);
}

/// #2671: the switch reads a turn Esc cut as the board's fetch does (`esc_cut`): by hand it is a
/// claude with no state, restarted only with `--yes`.
#[test]
fn accounts_switch_reads_a_turn_esc_cut_as_the_board_does() {
    let f = fixture("acct-switch-esc");
    let (env, mut row) = switch_rig(&f);
    esc_cut_row(&f, &mut row);
    let why = "%5 was not restarted: it has no state from its hooks, as before its first prompt or after Esc, so a background command may still be running, and claude would lose track of it: pass --yes=background to restart it anyway";
    switch_refused(&f, &env, why);
    assert_eq!(
        accounts_on(&["switch", "%5", "--yes"], &env),
        (Some(0), checked(&["2"]) + &restarts("2"))
    );
    assert!(f.0.join("respawn-pane").exists(), "--yes restarts it");
}

/// #2671: the board's question and the switch take one pick (`Read::pick`). A claude with no state
/// whose account mod is loaded, its mark naming the claude in the pane, would go through the mod,
/// but the next account keeps no setup-token file, which the mod would refuse: the pick is a
/// restart, so without `--yes` the switch refuses and writes nothing, and with it restarts, naming
/// the token file.
#[test]
fn accounts_switch_takes_a_refused_token_file_as_a_restart_it_asks_about() {
    let f = fixture("acct-switch-token");
    let (mut env, mut row) = switch_rig(&f);
    env.push(("COCKPIT_PROC_DIR", fake_procs(&f, &[("4242", "", "claude", "4242")])));
    std::fs::write(f.0.join("marks"), "4242\u{1f}loaded 4242:987654\u{1f}\n").unwrap();
    (row[Field::State.i()], row[Field::Sess.i()]) = ("-".into(), SESSION.into());
    put_row(&f, &row);
    let why = "%5 was not restarted: it has no state from its hooks, as before its first prompt or after Esc, so a background command may still be running, and claude would lose track of it: pass --yes=background to restart it anyway";
    switch_refused(&f, &env, why);
    let (code, out) = accounts_on(&["switch", "%5", "--yes"], &env);
    assert_eq!(code, Some(0), "{out}");
    let token = "%5 restarts under 2, not through the account mod: 2's setup-token file at ";
    assert!(
        out.contains(token) && out.contains(" is refused: the file is missing or not reachable"),
        "{out}"
    );
}

/// #2671: auto mode gains nothing from that read: a turn Esc cut has no state, which it leaves.
#[test]
fn accounts_auto_leaves_a_turn_esc_cut() {
    let f = fixture("acct-auto-esc");
    let (env, mut row) = auto_rig(&f, Some("auto"), true);
    esc_cut_row(&f, &mut row);
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    let log = auto_log(&f);
    let why = ": %5 has no state from its hooks yet, so a turn may be running: switch it once it is done";
    assert!(log.len() == 1 && log[0].ends_with(why), "{log:?}");
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #2671: by hand, tasks that hold the turn, `@cockpit_bg`, or a value there that is no count, keep
/// a claude, done or with no state from its hooks, and `--yes` does not move it: each refusal says
/// why and what to do.
#[test]
fn accounts_switch_by_hand_leaves_a_claude_whose_tasks_hold_its_turn() {
    let f = fixture("acct-switch-bg");
    let (env, mut row) = switch_rig(&f);
    for state in ["done", "-"] {
        for (bg, why) in [
            ("2", "%5 has background tasks that hold its turn: switch it once they are done"),
            (
                "x",
                "send %5 a prompt, which clears @cockpit_bg, then switch it once its turn is done: @cockpit_bg reads \"x\", not a count of tasks",
            ),
        ] {
            (row[Field::State.i()], row[Field::Bg.i()]) = (state.into(), bg.into());
            put_row(&f, &row);
            switch_refused(&f, &env, why);
            let line = format!("cockpit-tui: accounts: {why}\n");
            assert_eq!(
                accounts_on(&["switch", "%5", "--yes"], &env),
                (Some(1), line),
                "{state} {bg}: --yes"
            );
            assert!(!f.0.join("respawn-pane").exists(), "{state} {bg}: nothing restarts");
        }
    }
}

/// #2671: a claude the switch read as done that has no state from its hooks by its last look, as
/// after a prompt and an Esc during the login check, or the hooks' error, as after a turn that
/// failed then, is left: the first read asked no yes.
#[test]
fn accounts_switch_leaves_a_claude_that_turned_doubtful_during_the_login_check() {
    let f = fixture("acct-switch-turned-doubt");
    let (env, row) = switch_rig(&f);
    for (state, now) in [("", "no state from its hooks"), ("error", "error")] {
        put_row(&f, &row);
        flip_at_check(&f, &row, Field::State, state);
        let why = format!("%5 started working ({now}) after the switch read it, so its account was not switched: nothing changed");
        refused_after(&f, &env, &["2"], &why);
    }
}

/// #2673: a yes to the background command restarts a claude its draft gate holds to the
/// `@panestate` the switch read, not to done or error: one with no state from its hooks, as before
/// its first prompt, and one whose turn Esc cut, which tmux still holds `running`. Each restarts.
#[test]
fn a_yes_to_the_background_restarts_a_fresh_claude_and_a_cut_turn() {
    let f = fixture("acct-switch-bgstate");
    let (env, mut row) = switch_rig(&f);
    for (cut, state) in [(false, ""), (true, "running")] {
        if cut {
            esc_cut_row(&f, &mut row);
        } else {
            (row[Field::State.i()], row[Field::Sess.i()]) = ("-".into(), SESSION.into());
            put_row(&f, &row);
        }
        std::fs::write(f.0.join("panestate"), state).unwrap();
        assert_eq!(
            accounts_on(&["switch", "%5", "--yes=background"], &env),
            (Some(0), checked(&["2"]) + &restarts("2")),
            "{state:?}"
        );
        assert!(f.0.join("respawn-pane").exists(), "{state:?}: it restarts");
        std::fs::remove_file(f.0.join("respawn-pane")).unwrap();
        std::fs::remove_file(f.0.join("auth.log")).unwrap();
    }
}

/// #2673: a hand restart with a yes to the background whose `@panestate` is no state a hook writes,
/// as one set by hand, refuses after the login check and restarts nothing: the draft gate puts no
/// such value in its test.
#[test]
fn a_hand_restart_refuses_a_state_the_gate_cannot_test() {
    let f = fixture("acct-switch-oddstate");
    let (env, _) = switch_rig(&f);
    std::fs::write(f.0.join("panestate"), "a,b").unwrap();
    let why = "%5 was not restarted under 2: its @panestate reads \"a,b\", which the draft gate cannot test";
    let line = format!("{}cockpit-tui: accounts: {why}\n", checked(&["2"]));
    assert_eq!(accounts_on(&["switch", "%5", "--yes=background"], &env), (Some(1), line));
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #2673: a yes to text covers no background command: a claude read as done whose turn ends in an
/// error during the login check is left at the second read with `--yes=text`, as the first read
/// was free.
#[test]
fn a_yes_to_text_leaves_a_claude_that_turned_doubtful_during_the_login_check() {
    let f = fixture("acct-switch-text-doubt");
    let (env, row) = switch_rig(&f);
    flip_at_check(&f, &row, Field::State, "error");
    let why = "%5 started working (error) after the switch read it, so its account was not switched: nothing changed";
    let line = format!("{}cockpit-tui: accounts: {why}\n", checked(&["2"]));
    assert_eq!(accounts_on(&["switch", "%5", "--yes=text"], &env), (Some(1), line));
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #2671: auto mode keeps the hooks' done or error alone: a claude with no state from its hooks
/// stays, though a person could move it after a yes, and the log says why.
#[test]
fn accounts_auto_leaves_a_claude_that_has_not_had_a_turn() {
    let f = fixture("acct-auto-fresh");
    let (env, mut row) = auto_rig(&f, Some("auto"), true);
    (row[Field::State.i()], row[Field::Sess.i()]) = ("-".into(), SESSION.into());
    put_row(&f, &row);
    assert_eq!(accounts_on(&["auto", "%5"], &env), (Some(0), String::new()));
    let log = auto_log(&f);
    let why = ": %5 has no state from its hooks yet, so a turn may be running: switch it once it is done";
    assert!(
        log.len() == 1 && log[0].starts_with("accounts auto %5: stays, main closed ") && log[0].ends_with(why),
        "{log:?}"
    );
    assert!(!f.0.join("respawn-pane").exists(), "nothing restarts");
}

/// #1984: the refusal for a claude whose background subagents still run.
const SUBS_RUN: &str = "%5 has background subagents still running: switch it once they are done";

/// #1984: in the project folder `pj`, the session `s1`'s transcript, and beside it, in its
/// `subagents/` folder, one background subagent whose meta file says it has `finished` or not, as
/// Claude Code writes them. The transcript's path.
fn session_with_subagent(pj: &Path, finished: bool) -> String {
    std::fs::create_dir_all(pj.join("s1/subagents")).unwrap();
    std::fs::write(pj.join("s1.jsonl"), "").unwrap();
    let meta = format!(r#"{{"agentType":"Explore","description":"bg","finished":{finished}}}"#);
    std::fs::write(pj.join("s1/subagents/agent-a1.meta.json"), meta).unwrap();
    pj.join("s1.jsonl").display().to_string()
}

/// #1984: a claude whose turn is over, done or error, is not restarted while a background subagent
/// its files say runs, as the restart would end it. The files are found by its transcript, as the
/// board finds them. Once they say the subagent is done it moves, whatever the hook counted at its
/// last Stop: with files to read, the files decide, as on the badge.
#[test]
fn accounts_switch_leaves_a_claude_whose_subagent_still_runs() {
    let f = fixture("acct-switch-subs");
    let (env, mut row) = switch_rig(&f);
    let pj = f.0.join(".claude/projects/-w");
    row[Field::Transcript.i()] = session_with_subagent(&pj, false);
    for state in ["done", "error"] {
        row[Field::State.i()] = state.into();
        put_row(&f, &row);
        switch_refused(&f, &env, SUBS_RUN);
    }
    session_with_subagent(&pj, true);
    row[Field::Subs.i()] = "2".into();
    put_row(&f, &row);
    // #2671: an error's restart needs --yes
    assert_eq!(
        accounts_on(&["switch", "%5", "--yes"], &env),
        (Some(0), checked(&["2"]) + &restarts("2"))
    );
    assert!(f.0.join("respawn-pane").exists(), "its subagent is done: it moves");
}

/// #1984: with no subagent files to read, as for a session the board finds no transcript of, the
/// hook's count of the background subagents in flight at the claude's last Stop, `@cockpit_subs`
/// (Field::Subs), says they still run: the switch leaves the claude. At 0 it moves.
#[test]
fn accounts_switch_leaves_a_claude_whose_hooks_count_subagents_in_flight() {
    let f = fixture("acct-switch-subs-n");
    let (env, mut row) = switch_rig(&f);
    row[Field::Subs.i()] = "2".into();
    put_row(&f, &row);
    switch_refused(&f, &env, SUBS_RUN);
    row[Field::Subs.i()] = "0".into();
    put_row(&f, &row);
    assert_eq!(accounts_on(&["switch", "%5"], &env), (Some(0), checked(&["2"]) + &restarts("2")));
}

/// #1984: the switch reads a pane's subagents as the board's fetch does. With no
/// `@cockpit_transcript`, it finds the session's `subagents/` folder by the session id
/// (Field::Sess) and the pane's folder, beside the transcript Claude Code writes under an account's
/// `projects/`, and leaves the claude while a subagent there runs.
#[test]
fn accounts_switch_finds_the_subagents_by_the_session_as_the_board_does() {
    let f = fixture("acct-switch-subs-sid");
    let (env, mut row) = switch_rig(&f);
    let slug: String = row[Field::Path.i()]
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b == b'-' { b as char } else { '-' })
        .collect();
    session_with_subagent(&f.0.join(".claude/projects").join(slug), false);
    row[Field::Sess.i()] = "s1".into();
    put_row(&f, &row);
    switch_refused(&f, &env, SUBS_RUN);
}

/// #1984: the refusal for a claude whose subagent files the switch cannot all read, before the
/// reader's words.
const SUBS_UNREAD: &str = "%5 was not restarted, as the switch cannot tell whether its background subagents still run";

/// #1984: a claude whose session's hook log is there but cannot be read, a folder at `<sid>.log`
/// in the hooks' private `subs/`, is not restarted, though its one subagent's meta says it
/// finished: a resume after that meta is in the log alone. The refusal names the file in the
/// reader's words (#1954).
#[test]
fn accounts_switch_leaves_a_claude_whose_hook_log_it_cannot_read() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture("acct-switch-log");
    let (env, mut row) = switch_rig(&f);
    row[Field::Transcript.i()] = session_with_subagent(&f.0.join(".claude/projects/-w"), true);
    put_row(&f, &row);
    let subs = f.0.join("state/tmux-cockpit/subs");
    std::fs::create_dir_all(subs.join("s1.log")).unwrap();
    std::fs::set_permissions(&subs, std::fs::Permissions::from_mode(0o700)).unwrap();
    let log = cockpit_tui::store::shown(&subs.join("s1.log"));
    switch_refused(&f, &env, &format!("{SUBS_UNREAD}: cannot read {log}: not a regular file"));
}

/// #1984: a claude whose session's `subagents/` folder is there but cannot be listed is not
/// restarted, as no subagent of it can be read. The refusal names the folder.
#[test]
fn accounts_switch_leaves_a_claude_whose_subagents_folder_it_cannot_list() {
    let f = fixture("acct-switch-ls");
    let (env, mut row) = switch_rig(&f);
    let pj = f.0.join(".claude/projects/-w");
    row[Field::Transcript.i()] = session_with_subagent(&pj, true);
    put_row(&f, &row);
    let dir = pj.join("s1/subagents");
    let Some(_shut) = fake::Shut::new(&dir) else {
        return; // root lists every folder
    };
    let why = format!(
        "{SUBS_UNREAD}: cannot read {}: Permission denied (os error 13)",
        cockpit_tui::store::shown(&dir)
    );
    switch_refused(&f, &env, &why);
}

/// #1984: a claude whose subagent's meta file is there but cannot be read is not restarted, as
/// that subagent may run. The refusal names the file.
#[test]
fn accounts_switch_leaves_a_claude_whose_subagent_meta_it_cannot_read() {
    use std::os::unix::fs::PermissionsExt;
    if cockpit_tui::store::euid() == 0 {
        return; // root reads a mode 000 file
    }
    let f = fixture("acct-switch-meta");
    let (env, mut row) = switch_rig(&f);
    let pj = f.0.join(".claude/projects/-w");
    row[Field::Transcript.i()] = session_with_subagent(&pj, false);
    put_row(&f, &row);
    let meta = pj.join("s1/subagents/agent-a1.meta.json");
    std::fs::set_permissions(&meta, std::fs::Permissions::from_mode(0o000)).unwrap();
    let why = format!(
        "{SUBS_UNREAD}: cannot read {}: Permission denied (os error 13)",
        cockpit_tui::store::shown(&meta)
    );
    switch_refused(&f, &env, &why);
}

/// #2026: `accounts switch %5` refused for its subagent's `file`, which is there and cannot be
/// used: `why`, in the reader's words.
fn switch_refused_on(f: &Fix, env: &[(&str, String)], file: &Path, why: &str) {
    switch_refused(
        f,
        env,
        &format!("{SUBS_UNREAD}: cannot read {}: {why}", cockpit_tui::store::shown(file)),
    );
}

/// #2026: a claude whose one subagent's meta file is a folder is not restarted, though the meta
/// said finished before: that subagent may run. The refusal names the path, as for a meta it
/// cannot read (#1984).
#[test]
fn accounts_switch_leaves_a_claude_whose_subagent_meta_is_not_a_file() {
    let f = fixture("acct-switch-metadir");
    let (env, mut row) = switch_rig(&f);
    let pj = f.0.join(".claude/projects/-w");
    row[Field::Transcript.i()] = session_with_subagent(&pj, true);
    put_row(&f, &row);
    let meta = pj.join("s1/subagents/agent-a1.meta.json");
    std::fs::remove_file(&meta).unwrap();
    std::fs::create_dir(&meta).unwrap();
    switch_refused_on(&f, &env, &meta, "not a regular file");
}

/// #2026: a claude whose one subagent's meta file is over 64 KB is not restarted, though that text
/// says finished: no meta claude writes is that long. The refusal names the file.
#[test]
fn accounts_switch_leaves_a_claude_whose_subagent_meta_is_over_64_kb() {
    let f = fixture("acct-switch-metalong");
    let (env, mut row) = switch_rig(&f);
    let pj = f.0.join(".claude/projects/-w");
    row[Field::Transcript.i()] = session_with_subagent(&pj, true);
    put_row(&f, &row);
    let meta = pj.join("s1/subagents/agent-a1.meta.json");
    let long = format!(
        r#"{{"agentType":"Explore","description":"{}","finished":true}}"#,
        "d".repeat(64 * 1024)
    );
    std::fs::write(&meta, long).unwrap();
    switch_refused_on(&f, &env, &meta, "over 64 KB");
}

/// #2026: a claude whose one subagent's meta file is not a JSON object is not restarted: that
/// subagent may run. The refusal names the file.
#[test]
fn accounts_switch_leaves_a_claude_whose_subagent_meta_is_not_a_json_object() {
    let f = fixture("acct-switch-metatext");
    let (env, mut row) = switch_rig(&f);
    let pj = f.0.join(".claude/projects/-w");
    row[Field::Transcript.i()] = session_with_subagent(&pj, true);
    put_row(&f, &row);
    let meta = pj.join("s1/subagents/agent-a1.meta.json");
    std::fs::write(&meta, "[1]").unwrap();
    switch_refused_on(&f, &env, &meta, "not a JSON object");
}

/// #2026: a claude whose one subagent's transcript the stat cannot reach, a link loop, is not
/// restarted. Its meta never says finished and was last written an hour ago, so with no last
/// write off the transcript that subagent reads as end-unknown, which the switch would take for
/// ended. The refusal names the transcript.
#[test]
fn accounts_switch_leaves_a_claude_whose_subagent_transcript_it_cannot_stat() {
    let f = fixture("acct-switch-rowsloop");
    let (env, mut row) = switch_rig(&f);
    let pj = f.0.join(".claude/projects/-w");
    row[Field::Transcript.i()] = session_with_subagent(&pj, false);
    put_row(&f, &row);
    let meta = pj.join("s1/subagents/agent-a1.meta.json");
    let hour_ago = SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(&meta)
        .unwrap()
        .set_modified(hour_ago)
        .unwrap();
    let rows = pj.join("s1/subagents/agent-a1.jsonl");
    std::os::unix::fs::symlink(&rows, &rows).unwrap();
    switch_refused_on(&f, &env, &rows, "Too many levels of symbolic links (os error 40)");
}

/// #2026: a claude whose one subagent's transcript path is a folder is not restarted, though its
/// meta says finished. The refusal names the path, as for a meta path that is not a regular file.
#[test]
fn accounts_switch_leaves_a_claude_whose_subagent_transcript_is_not_a_file() {
    let f = fixture("acct-switch-rowsdir");
    let (env, mut row) = switch_rig(&f);
    let pj = f.0.join(".claude/projects/-w");
    row[Field::Transcript.i()] = session_with_subagent(&pj, true);
    put_row(&f, &row);
    let rows = pj.join("s1/subagents/agent-a1.jsonl");
    std::fs::create_dir(&rows).unwrap();
    switch_refused_on(&f, &env, &rows, "not a regular file");
}

/// #1984: a claude whose session's `subagents/` folder is at mode 0444, which lists its files and
/// lets none be looked up, is not restarted, though its one subagent's meta says it finished and
/// `@cockpit_subs` is 0: the files cannot say whether a subagent runs. The refusal names the meta.
#[test]
fn accounts_switch_leaves_a_claude_whose_subagent_meta_it_cannot_stat() {
    let f = fixture("acct-switch-stat");
    let (env, mut row) = switch_rig(&f);
    let pj = f.0.join(".claude/projects/-w");
    row[Field::Transcript.i()] = session_with_subagent(&pj, true);
    row[Field::Subs.i()] = "0".into();
    put_row(&f, &row);
    let dir = pj.join("s1/subagents");
    let Some(_shut) = fake::Shut::at(&dir, 0o444) else {
        return; // root looks up every file
    };
    let why = format!(
        "{SUBS_UNREAD}: cannot read {}: Permission denied (os error 13)",
        cockpit_tui::store::shown(&dir.join("agent-a1.meta.json"))
    );
    switch_refused(&f, &env, &why);
}

/// #1984: the read-failure refusal comes before the state ones. A claude running a turn whose
/// subagent meta file cannot be read gets that file named, the fact the person can act on, and
/// not the running turn. The pane is refused either way.
#[test]
fn accounts_switch_names_a_file_it_cannot_read_before_a_running_turn() {
    use std::os::unix::fs::PermissionsExt;
    if cockpit_tui::store::euid() == 0 {
        return; // root reads a mode 000 file
    }
    let f = fixture("acct-switch-order");
    let (env, mut row) = switch_rig(&f);
    let pj = f.0.join(".claude/projects/-w");
    row[Field::Transcript.i()] = session_with_subagent(&pj, false);
    row[Field::State.i()] = "running".into();
    put_row(&f, &row);
    let meta = pj.join("s1/subagents/agent-a1.meta.json");
    std::fs::set_permissions(&meta, std::fs::Permissions::from_mode(0o000)).unwrap();
    let why = format!(
        "{SUBS_UNREAD}: cannot read {}: Permission denied (os error 13)",
        cockpit_tui::store::shown(&meta)
    );
    switch_refused(&f, &env, &why);
}

/// #2029: a done claude with no subagent files whose `@cockpit_subs` (Field::Subs) is set and is
/// not a count is not restarted: the hook's count is unknown, not 0. The refusal names the pane and
/// the value, in the reader's words.
#[test]
fn accounts_switch_leaves_a_claude_whose_hook_count_is_not_a_count() {
    let f = fixture("acct-switch-subs-x");
    let (env, mut row) = switch_rig(&f);
    row[Field::Subs.i()] = "x".into();
    put_row(&f, &row);
    let why = format!("{SUBS_UNREAD}: cannot read @cockpit_subs of %5: \"x\" is not a count");
    switch_refused(&f, &env, &why);
}

/// #2029: a `@cockpit_subs` that is not a count is kept also when the subagent files decide. A
/// done claude whose one subagent file says it finished, so the files count none running and the
/// hook's count is not asked, and whose Field::Subs is `x`, is not restarted. The refusal names the
/// pane and the value.
#[test]
fn accounts_switch_leaves_a_claude_whose_hook_count_is_not_a_count_though_its_files_decide() {
    let f = fixture("acct-switch-subs-x-files");
    let (env, mut row) = switch_rig(&f);
    row[Field::Transcript.i()] = session_with_subagent(&f.0.join(".claude/projects/-w"), true);
    row[Field::Subs.i()] = "x".into();
    put_row(&f, &row);
    let why = format!("{SUBS_UNREAD}: cannot read @cockpit_subs of %5: \"x\" is not a count");
    switch_refused(&f, &env, &why);
}

/// #1725: what the switch cannot move is refused with why, and nothing restarts: a pane that is
/// gone, one that runs no claude, one the board names no account for (`?`), no pool, a pool that
/// leaves the pane's account out, no other account open, a reading that is no reading, and a folder
/// that is gone. When tmux refuses the restart, it says so.
#[test]
fn accounts_switch_refuses_what_it_cannot_move() {
    let f = fixture("acct-switch-no");
    let (mut env, mut row) = switch_rig(&f);
    let gone = "cockpit-tui: accounts: %7 is not there\n".to_string();
    assert_eq!(accounts_on(&["switch", "%7"], &env), (Some(1), gone));
    row[Field::Cmd.i()] = "bash".into();
    put_row(&f, &row);
    switch_refused(&f, &env, "%5 runs no claude, so there is nothing to switch");
    (row[Field::Cmd.i()], row[Field::CfgUnseen.i()]) = ("claude".into(), "1".into());
    put_row(&f, &row);
    switch_refused(
        &f,
        &env,
        "the board names no account for %5, so the switch cannot tell which one it leaves",
    );
    row[Field::CfgUnseen.i()] = String::new();
    put_row(&f, &row);
    std::fs::write(f.0.join("pool"), "\n").unwrap();
    let unset = r#"no @cockpit_pool: set it to the accounts the switch may use, in order, as in set -g @cockpit_pool "main 2 3""#;
    switch_refused(&f, &env, unset);
    std::fs::write(f.0.join("pool"), "2 3\n").unwrap();
    switch_refused(
        &f,
        &env,
        "%5 runs on account main, which @cockpit_pool leaves out, so it stays there",
    );
    std::fs::write(f.0.join("pool"), "main 2 3\n").unwrap();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    // 2h01m30s ahead, read 60 s back for the grace: it says 2h01m for the first 30 s
    let closed = format!("{}_100_{}_12_{}", now / 60 * 60, now + 7230, now + 86400);
    keep_reading(&f, "2", &closed);
    keep_reading(&f, "3", &closed);
    switch_refused(
        &f,
        &env,
        "no other account in @cockpit_pool is open: 2 closed 2h01m, 3 closed 2h01m",
    );
    keep_reading(&f, "2", "junk");
    switch_refused(
        &f,
        &env,
        r#"account 2: not a reading: "junk", so the switch cannot tell whether it is open"#,
    );
    keep_reading(&f, "2", &open_reading());
    let away = f.0.join("away");
    row[Field::Path.i()] = away.display().to_string();
    put_row(&f, &row);
    std::fs::write(f.0.join("cwd"), &row[Field::Path.i()]).unwrap();
    switch_refused(&f, &env, &format!("%5 was not restarted under 2: {} is gone", away.display()));
    row[Field::Path.i()] = format!("{}/w/a b'c", f.0.display());
    put_row(&f, &row);
    std::fs::write(f.0.join("cwd"), &row[Field::Path.i()]).unwrap();
    env.push(("STUB_FAIL", "1".into()));
    let refused = checked(&["2"]) + "cockpit-tui: accounts: tmux did not restart %5 under 2\n";
    assert_eq!(accounts_on(&["switch", "%5"], &env), (Some(1), refused));
}

/// #2358: a TMUX_PANE that is set, not empty, and no pane id is the verb's error, `session`'s
/// and a sub verb's alike: exit 1 with the value on stderr, before any tmux call or write. `-t`
/// takes a session name too, and would write on that session's active pane. An empty one is no
/// pane, as agent-state passes it for a hook that has none: exit 0 and no tmux call. The
/// control, %1, reads the pane.
#[test]
fn a_pane_that_is_no_pane_id_fails_the_verb_before_any_tmux_call_or_write() {
    let f = fixture("session-pane");
    let state = f.0.join("state");
    // not named tmux: under TMUX the test guard refuses a program named tmux with no -L or -S
    let (log, stub) = (f.0.join("calls"), f.0.join("tmux-log"));
    fake::stub_tmux(&stub, &format!("printf '%s\\n' \"$*\" >> '{}'\n", log.display()));
    let ses = r#"{"hook_event_name":"UserPromptSubmit","session_id":"11111111-2222-4333-8444-555555555555"}"#;
    let sub = r#"{"hook_event_name":"SubagentStart","session_id":"s1","agent_id":"a1"}"#;
    let on = |v: &str, pay: &str, pane: &str| {
        let env = [
            ("TMUX", "/zz/default,1,0"),
            ("TMUX_PANE", pane),
            ("COCKPIT_TMUX", stub.to_str().unwrap()),
        ];
        verb_said(&state, v, pay, &env)
    };
    for (v, pay) in [("session", ses), ("sub-start", sub)] {
        for pane in ["main", "%", "%1x"] {
            let why = format!("cockpit-tui: hook: {pane} is no pane id, so it wrote nothing\n");
            assert_eq!(on(v, pay, pane), (Some(1), String::new(), why), "{v} {pane}");
        }
    }
    let why = "cockpit-tui: hook: %1 x is no pane id, so it wrote nothing\n".to_string();
    assert_eq!(on("sub-start", sub, "%1\nx"), (Some(1), String::new(), why), "sub-start newline");
    assert!(
        !log.exists(),
        "a pane that is no pane id calls no tmux: {:?}",
        std::fs::read_to_string(&log)
    );
    assert!(!state.exists(), "a pane that is no pane id writes nothing");
    assert_eq!(on("session", ses, "").0, Some(0), "an empty TMUX_PANE is no pane");
    assert!(
        !log.exists(),
        "an empty TMUX_PANE calls no tmux: {:?}",
        std::fs::read_to_string(&log)
    );
    on("session", ses, "%1");
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(calls.contains("display-message -p -t %1 "), "the control: {calls}");
}

/// #2112: `session` on pane %1 in a tmux pane, its tmux a stub ([`fake::stub_tmux`]) that logs
/// each call after the `-u`: the exit, the stdout, the stderr and the calls logged, for `payload`.
fn session_logged(name: &str, payload: &str) -> (Option<i32>, String, String, String) {
    let f = fixture(name);
    // not named tmux: under TMUX the test guard refuses a program named tmux with no -L or -S
    let (log, stub) = (f.0.join("calls"), f.0.join("tmux-log"));
    // the pane reads ride in the switches' read under their keys, which tmux prints with the
    // fields after them, here empty as for a pane with no id (#2336)
    let body = format!(
        "printf '%s\\n' \"$*\" >> '{}'\n[ \"$1\" != show-options ] || printf 'status\\037on\\0371\\n'\n{READS}",
        log.display()
    );
    fake::stub_tmux(&stub, &body);
    let env = [
        ("TMUX", "/zz/default,1,0"),
        ("TMUX_PANE", "%1"),
        ("COCKPIT_TMUX", stub.to_str().unwrap()),
    ];
    let (code, out, err) = verb_said(&f.0, "session", payload, &env);
    (code, out, err, std::fs::read_to_string(&log).unwrap_or_default())
}

/// #2112: a `session` payload that names no event exits 1 and says so, before any tmux call: no
/// event is guessed. No name and no payload each say so, and a name that is not a string says
/// that. The control, the same payload as a UserPromptSubmit, reads the pane.
#[test]
fn a_session_payload_that_names_no_event_exits_1_and_calls_no_tmux() {
    const ID: &str = "11111111-2222-4333-8444-555555555555";
    let none = "the payload names no hook_event_name";
    for (p, why) in [
        (format!(r#"{{"session_id":"{ID}","cwd":"/"}}"#), none),
        (
            format!(r#"{{"hook_event_name":7,"session_id":"{ID}","cwd":"/"}}"#),
            "the payload's hook_event_name is not a string",
        ),
        (String::new(), none),
    ] {
        assert_eq!(
            session_logged("session-no-event", &p),
            (Some(1), String::new(), format!("cockpit-tui: hook: {why}\n"), String::new()),
            "{p}"
        );
    }
    let ok = format!(r#"{{"hook_event_name":"UserPromptSubmit","session_id":"{ID}","cwd":"/"}}"#);
    let (code, _, _, calls) = session_logged("session-no-event", &ok);
    assert_eq!(code, Some(0));
    // the session plugin's read and pane-state's, both in the one read
    assert_eq!(calls.matches("display-message -p -t %1 ").count(), 2, "the control: {calls}");
}

/// #2112: a `session` payload that names an event other than SessionStart, UserPromptSubmit and
/// CwdChanged exits 1, names it, and calls no tmux. The control, the same payload as a
/// SessionStart, reads the pane.
#[test]
fn a_session_payload_that_names_another_event_exits_1_and_calls_no_tmux() {
    const ID: &str = "11111111-2222-4333-8444-555555555555";
    let pay = |e: &str| format!(r#"{{"hook_event_name":"{e}","session_id":"{ID}","cwd":"/"}}"#);
    for e in ["Stop", "Notification", "SessionEnd"] {
        let why = format!("cockpit-tui: hook: the payload's hook_event_name is {e}, not SessionStart, UserPromptSubmit or CwdChanged\n");
        assert_eq!(
            session_logged("session-other-event", &pay(e)),
            (Some(1), String::new(), why, String::new()),
            "{e}"
        );
    }
    let (code, _, _, calls) = session_logged("session-other-event", &pay("SessionStart"));
    assert_eq!(code, Some(0));
    // the session plugin's read and pane-state's, both in the one read, as pane-state holds
    // SessionStart's grant (#2112)
    assert_eq!(calls.matches("display-message -p -t %1 ").count(), 2, "the control: {calls}");
}

/// #2112: a joined read whose answer holds no line for the pane read's key, as from a stand-in tmux
/// that prints nothing, is no answer to that read: with exit 0 only tmux's format time limit loses
/// a key, so the read is taken again, three times in all (#2704). The verb then exits 1 with the
/// read's words, and no plugin runs, so the three reads are the only calls and nothing is written. The read holds the session
/// plugin's display-message and pane-state's, each plugin's own (`Plugin::reads`). Calls are
/// counted by the `\x1e` the stand-in writes before each, as a format holds a newline.
#[test]
fn a_joined_read_with_no_answer_for_the_pane_read_fails_the_verb_and_runs_no_plugin() {
    let f = fixture("session-no-read");
    // not named tmux: under TMUX the test guard refuses a program named tmux with no -L or -S
    let (log, stub) = (f.0.join("calls"), f.0.join("tmux-log"));
    fake::stub_tmux(&stub, &format!("printf '\\036%s\\n' \"$*\" >> '{}'\n", log.display()));
    let env = [
        ("TMUX", "/zz/default,1,0"),
        ("TMUX_PANE", "%1"),
        ("COCKPIT_TMUX", stub.to_str().unwrap()),
    ];
    let state = f.0.join("state");
    let p = r#"{"hook_event_name":"UserPromptSubmit","session_id":"11111111-2222-4333-8444-555555555555","cwd":"/"}"#;
    let why = "cockpit-tui: hook: tmux gave no answer to the pane read of %1\n".to_string();
    assert_eq!(verb_said(&state, "session", p, &env), (Some(1), String::new(), why));
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(calls.matches('\u{1e}').count(), 3, "three reads, no write: {calls}");
    // @cockpit_trace, the switch of each plugin in plugins::ALL (tui/src/hook/plugins.rs), then
    // @cockpit_rewake_cap, all in one show-options -g with no name (#2608)
    assert_eq!(calls.matches("show-options -g -F ").count(), 3, "three reads: {calls}");
    assert_eq!(calls.matches("display-message -p -t %1 ").count(), 6, "{calls}");
    assert!(!calls.contains("set-option -p") && !calls.contains("if-shell"), "no write: {calls}");
    assert!(!state.exists(), "no plugin ran");
}

/// #2596: a joined read whose record of a switch comes back with its end cut, the server's pid
/// empty, as when tmux's format time limit trips inside it, is the verb's error and not the switch
/// unset. Here review-gate's switch is set off: read as unset it would run as on. The verb exits 1
/// with the read's words, which name every option asked ([`SWITCHES`]), as a cut line may have lost
/// its name (#2608). The read is taken again, three times in all, each answer cut the same way
/// (#2704), so no plugin runs, the three reads are the only calls, and nothing is written.
/// The other record and the pane reads come back whole ([`READS`]). cockpit-tui's log holds each
/// cut and the verb's line with the kind cut (#2699).
#[test]
fn a_cut_switch_record_fails_the_verb_and_runs_no_plugin() {
    let f = fixture("session-cut-record");
    // not named tmux: under TMUX the test guard refuses a program named tmux with no -L or -S
    let (log, stub) = (f.0.join("calls"), f.0.join("tmux-log"));
    let tui_log = f.0.join("tui.log");
    let body = format!(
        "printf '\\036%s\\n' \"$*\" >> '{}'\n\
         printf '@cockpit_plugin_session\\037on\\0371\\n@cockpit_plugin_review-gate\\037off\\037\\n'\n\
         {READS}",
        log.display()
    );
    fake::stub_tmux(&stub, &body);
    let env = [
        ("TMUX", "/zz/default,1,0"),
        ("TMUX_PANE", "%1"),
        ("COCKPIT_TMUX", stub.to_str().unwrap()),
        ("COCKPIT_LOG", tui_log.to_str().unwrap()),
    ];
    let state = f.0.join("state");
    let p = r#"{"hook_event_name":"UserPromptSubmit","session_id":"11111111-2222-4333-8444-555555555555","cwd":"/"}"#;
    let why = format!("cockpit-tui: hook: tmux cut the option read of {SWITCHES}\n");
    assert_eq!(verb_said(&state, "session", p, &env), (Some(1), String::new(), why));
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(calls.matches('\u{1e}').count(), 3, "three reads, no write: {calls}");
    assert!(!calls.contains("set-option -p") && !calls.contains("if-shell"), "no write: {calls}");
    assert!(!state.exists(), "no plugin ran");
    let want = [
        "tmux cut hook read %1, try 1 of 3",
        "tmux cut hook read %1, try 2 of 3",
        "tmux cut the hook read %1 three times",
        "hook session %1: failed, cut",
    ];
    assert_eq!(logged(&tui_log), want, "{calls}");
}

/// #2608: a joined read whose answer holds the asked records whole and one empty line, as when
/// tmux's format time limit trips on a record's name and value, is the verb's error and not an
/// option unset. Here review-gate's switch is set off, and its record is whole: the empty line could
/// be any option's. The read is taken again, three times in all, each answer the same (#2704), so
/// the verb exits 1 with the read's words and runs no plugin, the three reads the only calls and
/// nothing written. The pane reads come back whole ([`READS`]).
#[test]
fn an_empty_line_in_the_option_read_fails_the_verb_and_runs_no_plugin() {
    let f = fixture("session-empty-record");
    // not named tmux: under TMUX the test guard refuses a program named tmux with no -L or -S
    let (log, stub) = (f.0.join("calls"), f.0.join("tmux-log"));
    let body = format!(
        "printf '\\036%s\\n' \"$*\" >> '{}'\n\
         printf '@cockpit_plugin_session\\037on\\0371\\n\\n@cockpit_plugin_review-gate\\037off\\0371\\n'\n\
         {READS}",
        log.display()
    );
    fake::stub_tmux(&stub, &body);
    let env = [
        ("TMUX", "/zz/default,1,0"),
        ("TMUX_PANE", "%1"),
        ("COCKPIT_TMUX", stub.to_str().unwrap()),
    ];
    let state = f.0.join("state");
    let p = r#"{"hook_event_name":"UserPromptSubmit","session_id":"11111111-2222-4333-8444-555555555555","cwd":"/"}"#;
    let why = format!("cockpit-tui: hook: tmux cut the option read of {SWITCHES}\n");
    assert_eq!(verb_said(&state, "session", p, &env), (Some(1), String::new(), why));
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(calls.matches('\u{1e}').count(), 3, "three reads, no write: {calls}");
    assert!(!calls.contains("set-option -p") && !calls.contains("if-shell"), "no write: {calls}");
    assert!(!state.exists(), "no plugin ran");
}

/// #2608: a joined read whose answer holds no option record at all before the pane reads, which
/// real tmux never prints for `show-options -g`, is the verb's error and not every option unset:
/// the verb exits 1 with `tmux gave no <names>: no option record` and runs no plugin. The pane
/// reads come back whole ([`READS`]). No clock cut gives it, so the read is not taken again
/// (#2704): one call.
#[test]
fn an_option_read_with_no_record_fails_the_verb_and_runs_no_plugin() {
    let f = fixture("session-no-record");
    // not named tmux: under TMUX the test guard refuses a program named tmux with no -L or -S
    let (log, stub) = (f.0.join("calls"), f.0.join("tmux-log"));
    let body = format!("printf '\\036%s\\n' \"$*\" >> '{}'\n{READS}", log.display());
    fake::stub_tmux(&stub, &body);
    let env = [
        ("TMUX", "/zz/default,1,0"),
        ("TMUX_PANE", "%1"),
        ("COCKPIT_TMUX", stub.to_str().unwrap()),
    ];
    let state = f.0.join("state");
    let p = r#"{"hook_event_name":"UserPromptSubmit","session_id":"11111111-2222-4333-8444-555555555555","cwd":"/"}"#;
    let why = format!("cockpit-tui: hook: tmux gave no {SWITCHES}: no option record\n");
    assert_eq!(verb_said(&state, "session", p, &env), (Some(1), String::new(), why));
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(calls.matches('\u{1e}').count(), 1, "one call: {calls}");
    assert!(!state.exists(), "no plugin ran");
}

/// #2704: `session` on pane %1 in a tmux pane, its tmux a stand-in that numbers its reads: the
/// first read prints `first`, an answer tmux's format time limit cut, and each read after it
/// prints `later`, as a read taken again finds it. A call that is no read prints nothing. The
/// verb's exit, its stdout and its stderr, then the calls, each after a `\x1e`.
fn read_again(name: &str, first: &str, later: &str) -> ((Option<i32>, String, String), String) {
    read_again_logged(name, first, later, "")
}

/// [`read_again`] with COCKPIT_LOG `log`, the path cockpit-tui's log is written at, none when
/// empty (#2699).
fn read_again_logged(name: &str, first: &str, later: &str, log: &str) -> ((Option<i32>, String, String), String) {
    let f = fixture(name);
    // not named tmux: under TMUX the test guard refuses a program named tmux with no -L or -S
    let (calls, stub, n) = (f.0.join("calls"), f.0.join("tmux-log"), f.0.join("reads"));
    let body = [
        format!("printf '\\036%s\\n' \"$*\" >> '{}'\n", calls.display()),
        "[ \"$1\" = show-options ] || exit 0\n".to_string(),
        format!("n=$(($(cat '{0}' 2>/dev/null || echo 0) + 1)); echo \"$n\" > '{0}'\n", n.display()),
        format!("if [ \"$n\" = 1 ]; then\n{first}\nelse\n{later}\nfi\n"),
    ]
    .concat();
    fake::stub_tmux(&stub, &body);
    let env = [
        ("TMUX", "/zz/default,1,0"),
        ("TMUX_PANE", "%1"),
        ("COCKPIT_TMUX", stub.to_str().unwrap()),
        ("COCKPIT_LOG", log),
    ];
    let p = r#"{"hook_event_name":"UserPromptSubmit","session_id":"11111111-2222-4333-8444-555555555555","cwd":"/"}"#;
    let said = verb_said(&f.0.join("state"), "session", p, &env);
    (said, std::fs::read_to_string(&calls).unwrap_or_default())
}

/// The switch record whole, as [`read_again`]'s reads print it, and the pane reads ([`READS`]).
fn whole() -> String {
    ["printf '@cockpit_plugin_session\\037on\\0371\\n'\n", READS].concat()
}

/// #2704: a joined read whose switch record tmux's format time limit cut is taken again, and the
/// whole answer of that second read runs the verb: it exits 0 with nothing said, two reads made.
#[test]
fn a_cut_switch_record_read_again_whole_runs_the_verb() {
    let cut = ["printf '@cockpit_plugin_session\\037on\\037\\n'\n", READS].concat();
    let ((code, _, err), calls) = read_again("reread-record", &cut, &whole());
    assert_eq!((code, err.as_str()), (Some(0), ""), "{calls}");
    assert_eq!(calls.matches("show-options -g -F ").count(), 2, "read twice: {calls}");
}

/// #2704: a joined read whose pane reads tmux cut, each key whole and its end, the server's pid,
/// lost, is taken again, and the whole second answer runs the verb.
#[test]
fn a_cut_pane_read_read_again_whole_runs_the_verb() {
    let cut = [
        "printf '@cockpit_plugin_session\\037on\\0371\\n'\nus=$(printf '\\037')\n",
        "for a; do case $a in read[0-9]*\"$us\"*) printf '%s\\037\\037\\n' \"${a%%\"$us\"*}\" ;; esac; done\n",
    ]
    .concat();
    let ((code, _, err), calls) = read_again("reread-pane", &cut, &whole());
    assert_eq!((code, err.as_str()), (Some(0), ""), "{calls}");
    assert_eq!(calls.matches("show-options -g -F ").count(), 2, "read twice: {calls}");
}

/// #2704: a joined read whose pane reads came back with no key, as a cut at the top of each
/// display-message's format leaves them while tmux exits 0, is taken again, and the whole second
/// answer runs the verb.
#[test]
fn a_lost_read_key_read_again_whole_runs_the_verb() {
    let cut = "printf '@cockpit_plugin_session\\037on\\0371\\n'\n";
    let ((code, _, err), calls) = read_again("reread-key", cut, &whole());
    assert_eq!((code, err.as_str()), (Some(0), ""), "{calls}");
    assert_eq!(calls.matches("show-options -g -F ").count(), 2, "read twice: {calls}");
}

/// #2704: a read taken again is read whole again, never joined to the records an earlier, cut
/// answer held. The first answer holds `@cockpit_trace` whole with a value that names no mode,
/// which the verb would refuse, and the switch record cut; the second holds no trace record, so
/// the trace's default, and the switch whole. The verb runs on the second answer alone.
#[test]
fn a_read_taken_again_keeps_nothing_of_the_cut_answer() {
    let cut = [
        "printf '@cockpit_trace\\037bogus\\0371\\n@cockpit_plugin_session\\037on\\037\\n'\n",
        READS,
    ]
    .concat();
    let ((code, _, err), calls) = read_again("reread-fresh", &cut, &whole());
    assert_eq!((code, err.as_str()), (Some(0), ""), "{calls}");
    assert_eq!(calls.matches("show-options -g -F ").count(), 2, "read twice: {calls}");
}

/// #2704: a joined read with a second record of a switch, which no clock cut prints, is no cut: it
/// is not taken again. The verb exits 1 with the read's words, one read made.
#[test]
fn a_stray_record_is_not_read_again() {
    let stray = [
        "printf '@cockpit_plugin_session\\037on\\0371\\n@cockpit_plugin_session\\037on\\0371\\n'\n",
        READS,
    ]
    .concat();
    let ((code, _, err), calls) = read_again("reread-stray", &stray, &whole());
    let head = format!("cockpit-tui: hook: tmux gave no {SWITCHES}: ");
    assert!(code == Some(1) && err.starts_with(&head), "{code:?} {err}");
    assert_eq!(calls.matches("show-options -g -F ").count(), 1, "read once: {calls}");
}

/// The lines of cockpit-tui's log at `p`, each without the stamp `data::log` puts first, its
/// microseconds and a space, and none for a file that is not there (#2699). A line whose first
/// word is not a number is kept whole, so a missing stamp shows.
fn logged(p: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(p).unwrap_or_default();
    let line = |l: &str| match l.split_once(' ') {
        Some((us, rest)) if !us.is_empty() && us.bytes().all(|b| b.is_ascii_digit()) => rest.to_string(),
        _ => l.to_string(),
    };
    text.lines().map(line).collect()
}

/// A switch record with a second record of the same switch after it, which no clock cut prints,
/// and the pane reads ([`READS`]): the verb refuses it (#2704).
fn stray() -> String {
    [
        "printf '@cockpit_plugin_session\\037on\\0371\\n@cockpit_plugin_session\\037on\\0371\\n'\n",
        READS,
    ]
    .concat()
}

/// #2699: a read tmux's format time limit cut once writes one line in cockpit-tui's log: the read,
/// the pane and the try, and no word of tmux's answer. The verb runs on the second read.
#[test]
fn a_hook_read_cut_once_writes_one_try_line_with_its_pane() {
    let f = fixture("log-cut-once-log");
    let log = f.0.join("tui.log");
    let cut = ["printf '@cockpit_plugin_session\\037on\\037\\n'\n", READS].concat();
    let ((code, _, err), calls) = read_again_logged("log-cut-once", &cut, &whole(), log.to_str().unwrap());
    assert_eq!((code, err.as_str()), (Some(0), ""), "{calls}");
    assert_eq!(logged(&log), ["tmux cut hook read %1, try 1 of 3"], "{calls}");
}

/// #2699: a read tmux answers with a stray record fails the verb, and its one line in cockpit-tui's
/// log names the verb, the pane and the kind, refused, and none of the error's words: no option
/// name and no path.
#[test]
fn a_stray_record_fails_the_verb_with_a_refused_line() {
    let f = fixture("log-stray-log");
    let log = f.0.join("tui.log");
    let ((code, _, _), calls) = read_again_logged("log-stray", &stray(), &whole(), log.to_str().unwrap());
    assert_eq!(code, Some(1), "{calls}");
    assert_eq!(logged(&log), ["hook session %1: failed, refused"], "{calls}");
}

/// #2699: a read tmux fails in its own words fails the verb with one line in the log that says
/// failed once, and a read whose words say no server runs, in either wording `data::no_server`
/// reads, fails it with no line and no log: that hook had no work to do and nobody to tell.
#[test]
fn a_failed_read_logs_failed_once_and_a_read_with_no_server_logs_nothing() {
    let f = fixture("log-failed-log");
    let log = f.0.join("tui.log");
    let failed = "echo 'zz refused' >&2; exit 1";
    let ((code, _, _), calls) = read_again_logged("log-failed", failed, failed, log.to_str().unwrap());
    assert_eq!(code, Some(1), "{calls}");
    assert_eq!(logged(&log), ["hook session %1: failed"], "{calls}");
    let gone = [
        "no server running on /zz/s",
        "error connecting to /zz/s (No such file or directory)",
    ];
    for (i, said) in gone.into_iter().enumerate() {
        let log = f.0.join(format!("none-{i}.log"));
        let none = format!("echo '{said}' >&2; exit 1");
        let ((code, _, _), calls) = read_again_logged(&format!("log-none-{i}"), &none, &none, log.to_str().unwrap());
        assert_eq!((code, log.exists()), (Some(1), false), "{said}: {calls}");
    }
}

/// #2699: a log that cannot be written, a folder at its path or a path under a plain file, leaves
/// the failed verb's exit, stdout and stderr as they are with no log, and makes nothing.
#[test]
fn a_log_that_cannot_be_written_changes_nothing() {
    let f = fixture("log-unwritable-log");
    let file = f.0.join("file");
    std::fs::write(&file, "").unwrap();
    let under = file.join("tui.log");
    let none = read_again_logged("log-unwritable-none", &stray(), &whole(), "").0;
    assert_eq!(none.0, Some(1), "{none:?}");
    for (i, log) in [f.0.to_str().unwrap(), under.to_str().unwrap()].into_iter().enumerate() {
        let said = read_again_logged(&format!("log-unwritable-{i}"), &stray(), &whole(), log).0;
        assert_eq!(said, none, "{log}");
    }
    assert_eq!(std::fs::read(&file).unwrap(), b"", "the file is as it was");
}

/// #2699: a log whose folder is not there gets the folder on its first line, as lib/xdg.sh's
/// tui_log only spells the path: the cut read's line is written in it.
#[test]
fn a_log_in_a_missing_folder_gets_the_folder_on_its_first_line() {
    let f = fixture("log-new-folder-log");
    let log = f.0.join("new").join("tui.log");
    let cut = ["printf '@cockpit_plugin_session\\037on\\037\\n'\n", READS].concat();
    let ((code, _, _), calls) = read_again_logged("log-new-folder", &cut, &whole(), log.to_str().unwrap());
    assert_eq!(code, Some(0), "{calls}");
    assert_eq!(logged(&log), ["tmux cut hook read %1, try 1 of 3"], "{calls}");
}

/// #2699: a hook whose read tmux's format time limit cut once counts both reads in its trace
/// line: its `tmux_calls` is the same hook's count on a whole read, plus the read taken again.
#[test]
fn a_hook_read_cut_once_is_counted_as_two_tmux_calls_in_its_trace_line() {
    let (code, calls, line, _) = routed("count-whole", "on", "", WHOLE);
    assert_eq!(code, Some(0), "{calls}");
    let whole = line.expect("a trace line")["tmux_calls"].as_u64().expect("a count");
    let (code, calls, line, _) = routed_with("count-cut", "on", "", WHOLE, "1", "");
    assert_eq!(code, Some(0), "{calls}");
    assert_eq!(calls.matches("\u{1e}show-options ").count(), 2, "read twice: {calls}");
    let counted = &line.expect("a trace line")["tmux_calls"];
    assert_eq!(counted, &serde_json::json!(whole + 1), "the cut read is a call too: {calls}");
}

/// #2704: a read tmux does not answer within its wait (`data::TMUX_WAIT`, 2 s) is no cut: it is not
/// taken again, so a stuck server costs one wait, not three. The verb exits 1 with the read's
/// words, one read made.
#[test]
fn a_read_with_no_answer_in_time_is_not_read_again() {
    let ((code, _, err), calls) = read_again("reread-late", "sleep 4", &whole());
    let head = format!("cockpit-tui: hook: tmux gave no {SWITCHES}: ");
    assert!(code == Some(1) && err.starts_with(&head), "{code:?} {err}");
    assert_eq!(calls.matches("show-options -g -F ").count(), 1, "read once: {calls}");
}

/// The options the dispatcher's one read asks for, as its errors join them: `@cockpit_trace`, then
/// each plugin's switch in plugins::ALL's order (tui/src/hook/plugins.rs), then
/// `@cockpit_rewake_cap`.
const SWITCHES: &str = "@cockpit_trace, @cockpit_plugin_subagent-log, @cockpit_plugin_session, @cockpit_plugin_wake, @cockpit_plugin_pane-state, @cockpit_plugin_review-gate, @cockpit_plugin_writes, @cockpit_rewake_cap";

/// The stand-in tmux's answer to the pane reads that ride in the dispatcher's one read (#2112):
/// each `read<N>\x1f<format>\x1f#{pid}` argument gets its key, `\x1f`, a line and the read's end,
/// `\x1f` and a pid, as tmux prints it (#2414). The format is matched without that end. The
/// pane-state plugin's read of its id and the folder record, and its read at a session's start and
/// end with the queued review's buffer too, get `STUB_PANE`, empty for a pane that is gone (#2336),
/// the review-gate plugin's read of its id, the ◆, its reason and the queued review's buffer gets
/// `STUB_REVIEW`, and any other read `STUB_READ`.
const READS: &str = "us=$(printf '\\037')\n\
    for a; do case $a in read[0-9]*\"$us\"*) k=${a%%\"$us\"*}; f=${a#*\"$us\"}; f=${f%\"$us#{pid}\"}\n\
    if [ \"$f\" = \"#{pane_id}$us#{@cockpit_dir_before}\" ]; then v=$STUB_PANE\n\
    elif [ \"$f\" = \"#{pane_id}$us#{@cockpit_review_queued}$us#{@cockpit_dir_before}\" ]; then v=$STUB_PANE\n\
    elif [ \"$f\" = \"#{pane_id}$us#{@cockpit_review}$us#{@cockpit_review_err}$us#{@cockpit_review_queued}\" ]; then v=$STUB_REVIEW\n\
    else v=$STUB_READ; fi\n\
    printf '%s\\037%s\\0374242\\n' \"$k\" \"$v\" ;; esac; done\n";

/// The session id of the rows below, a UUID.
const ROUTED: &str = "aaaaaaaa-1111-4222-8333-444444444444";

/// The session plugin's pane read for %5 as tmux answers it whole (`READ` in
/// tui/src/hook/session.rs): the pane's id, no claude process named, no account mod mark, no id
/// saved, no folder, no restart mark (#2671), and no record of one.
const WHOLE: &str = "%5\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}0\u{1f}0";

/// That read as another pane answers it: the session plugin plans no write for it.
const OTHER: &str = "%6\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}0\u{1f}0";

/// #2112: a UserPromptSubmit of [`ROUTED`] through `session` in pane %5, its tmux a stub
/// ([`fake::stub_tmux`]) that logs each call after a `\x1e`, as a format holds a newline. The stub
/// answers the switches' read with
/// `@cockpit_trace` `trace` and `@cockpit_plugin_session` `switch`, each unset when empty, and
/// the session plugin's pane read, which rides in that call under its key, with `read`. It gives
/// the exit, the calls logged, the one trace line, read right after the hook, and stdout.
fn routed(name: &str, trace: &str, switch: &str, read: &str) -> (Option<i32>, String, Option<serde_json::Value>, String) {
    routed_with(name, trace, switch, read, "", "")
}

/// [`routed`] with two stub modes. When `cut` is not empty, the stub's first read answers with
/// the `@cockpit_trace` record cut at its end, as tmux's format time limit leaves it (#2704).
/// When `mark` is set, the stub answers each state write, a call that holds a mark (#2719), with
/// a mark tmux's format time limit cut, `running` and no pid, and with a whole one from its fifth
/// such call on. With `mark` `empty` it answers each with an empty line, a mark cut whole, and
/// with `bogus` with a whole mark of a state no state write leaves.
fn routed_with(
    name: &str,
    trace: &str,
    switch: &str,
    read: &str,
    cut: &str,
    mark: &str,
) -> (Option<i32>, String, Option<serde_json::Value>, String) {
    routed_logged(name, trace, switch, read, cut, mark).said
}

/// What [`routed_logged`] gives: [`routed`]'s exit, calls, trace line and stdout, and the lines
/// the hook wrote to its log.
struct Routed {
    said: (Option<i32>, String, Option<serde_json::Value>, String),
    log: Vec<String>,
}

/// [`routed_with`], with the lines the hook wrote to its log, `COCKPIT_LOG` ([`logged`], #2699).
fn routed_logged(name: &str, trace: &str, switch: &str, read: &str, cut: &str, mark: &str) -> Routed {
    let f = fixture(name);
    let log = f.0.join("tui.log");
    let d = f.0.display();
    let body = format!(
        "printf '\\036%s\\n' \"$*\" >> '{d}/calls'\n\
         case $1 in\n\
         show-options)\n\
         if [ -n \"$STUB_CUT\" ] && [ ! -e '{d}/cut' ]; then : > '{d}/cut'; printf '@cockpit_trace\\037on\\037\\n'; exit 0; fi\n\
         printf 'status\\037on\\0371\\n'\n\
         [ -z \"$STUB_TRACE\" ] || printf '@cockpit_trace\\037%s\\0371\\n' \"$STUB_TRACE\"\n\
         [ -z \"$STUB_SWITCH\" ] || printf '@cockpit_plugin_session\\037%s\\0371\\n' \"$STUB_SWITCH\"\n\
         {READS} ;;\n\
         esac\n\
         [ -z \"$STUB_MARK\" ] || for a; do case $a in *cockpit-mark:*)\n\
         n=$(($(cat '{d}/marks' 2>/dev/null || echo 0) + 1)); echo $n > '{d}/marks'\n\
         if [ \"$STUB_MARK\" = empty ]; then echo; elif [ \"$STUB_MARK\" = bogus ]; then echo cockpit-mark:0:bogus:%5:42; elif [ $n -lt 5 ]; then echo cockpit-mark:0:running:; else echo cockpit-mark:0:running:%5:42; fi\n\
         break ;; esac; done\n"
    );
    // not named tmux: under TMUX the test guard refuses a program named tmux with no -L or -S
    let stub = f.0.join("stub-tmux");
    fake::stub_tmux(&stub, &body);
    let env = [
        ("COCKPIT_TMUX", stub.to_str().unwrap()),
        ("TMUX", "/zz/default,1,0"),
        ("TMUX_PANE", "%5"),
        ("STUB_TRACE", trace),
        ("STUB_SWITCH", switch),
        ("STUB_READ", read),
        ("STUB_PANE", "%5"),
        ("STUB_CUT", cut),
        ("STUB_MARK", mark),
        ("COCKPIT_LOG", log.to_str().unwrap()),
    ];
    let state = f.0.join("state");
    let p = format!(r#"{{"hook_event_name":"UserPromptSubmit","session_id":"{ROUTED}","cwd":"/","prompt":"hi"}}"#);
    let (code, out) = verb_on(&state, "session", &p, &env);
    let calls = std::fs::read_to_string(f.0.join("calls")).unwrap_or_default();
    let trace = std::fs::read_to_string(state.join(format!("tmux-cockpit/trace/{ROUTED}.jsonl"))).ok();
    let line: Option<serde_json::Value> = trace.map(|t| {
        assert_eq!(t.lines().count(), 1, "{t}");
        serde_json::from_str(&t).expect("a JSON line")
    });
    Routed {
        said: (code, calls, line, out),
        log: logged(&log),
    }
}

/// The calls in a stub's `calls` log whose text holds a mark (#2719). A resend's text holds three
/// marks, its body's and its else's at both levels, so the calls are counted, not the marks.
fn marked(calls: &str) -> usize {
    calls.split('\u{1e}').filter(|c| c.contains("cockpit-mark:")).count()
}

/// #2719: a state write whose mark tmux cuts on every call is sent again, three calls in all, and
/// then fails the verb: it is never sent a fourth time, though the stub's fifth would be whole.
/// cockpit-tui's log holds each cut, in the read's words with the label `state write`, and the
/// verb's line (#2699).
#[test]
fn a_state_write_cut_on_every_call_is_sent_three_times_then_fails() {
    let Routed {
        said: (code, calls, _, _),
        log,
    } = routed_logged("mark-cut-always", "", "", WHOLE, "", "1");
    assert_eq!((code, marked(&calls)), (Some(1), 3), "{calls}");
    let want = [
        "tmux cut state write %5, try 1 of 3",
        "tmux cut state write %5, try 2 of 3",
        "tmux cut the state write %5 three times",
        "hook session %5: failed",
    ];
    assert_eq!(log, want, "{calls}");
}

/// #2719: a mark cut whole, an empty line, cannot tell whether the set landed: the verb fails
/// after its one call, and nothing is sent again.
#[test]
fn a_mark_cut_whole_fails_the_verb_and_sends_nothing_again() {
    let (code, calls, _, _) = routed_with("mark-cut-whole", "", "", WHOLE, "", "empty");
    assert_eq!((code, marked(&calls)), (Some(1), 1), "{calls}");
}

/// #2719: a whole mark whose state no state write leaves, as another writer's `@panestate` would
/// show, fails the verb after its one call: that value never goes into a resend's format.
#[test]
fn a_mark_with_a_foreign_state_fails_the_verb_and_sends_nothing_again() {
    let (code, calls, _, _) = routed_with("mark-foreign", "", "", WHOLE, "", "bogus");
    assert_eq!((code, marked(&calls)), (Some(1), 1), "{calls}");
}

/// The session plugin's entry in `line`, its time left out. A UserPromptSubmit runs the wake plugin
/// too (#2112).
fn session_entry(line: &serde_json::Value) -> serde_json::Value {
    let plugins = line["plugins"].as_array().expect("a plugin list");
    let mut e = plugins
        .iter()
        .find(|e| e["name"] == "session")
        .expect("the session plugin's entry")
        .clone();
    e.as_object_mut().expect("an entry").remove("us");
    e
}

/// #2112: a UserPromptSubmit through `session` in a tmux pane runs the session plugin under the
/// dispatcher. It saves the id, and with `@cockpit_trace` `on` its line names the event and the
/// plugin's one effect, `pane`.
#[test]
fn a_prompt_through_session_saves_the_id_and_its_line_names_the_pane() {
    let (code, calls, line, _) = routed("session-route", "on", "", WHOLE);
    assert_eq!(code, Some(0));
    assert!(
        calls.contains(&format!("set-option -pq -t %5 @cockpit_session {ROUTED} ;")),
        "{calls}"
    );
    let line = line.expect("a trace line");
    assert_eq!(line["event"], serde_json::json!("UserPromptSubmit"), "{line}");
    let want = serde_json::json!({"name": "session", "effects": ["pane"], "dropped": []});
    assert_eq!(session_entry(&line), want);
    // the line's tmux calls: the one read, of the switches and the pane, and the one write, the 8
    // writes a new id plans on a pane with no record, in "/" with no transcript (the two unsets and
    // the id, each twice, then @cockpit_resume_dir, the bump, @cockpit_dir_before, @cockpit_dir, and
    // @cockpit_cwd with @cockpit_folder, #2774), then pane-state's running (#2398)
    let each: Vec<&str> = calls.split('\u{1e}').skip(1).collect();
    let starts = |w: &str| each.iter().filter(|c| c.starts_with(w)).count();
    let shape = (
        each.len(),
        starts("show-options "),
        starts("set-option -pqu -t %5 @cockpit_transcript "),
    );
    assert_eq!((shape, &line["tmux_calls"]), ((3, 1, 1), &serde_json::json!(2)), "{calls}");
    let running = own_state(&calls, cockpit_tui::panestate::Req::Prompt);
    assert!(calls.contains(&format!(" ; {running}")), "running after the writes: {calls}");
    assert!(calls.contains(" ; set-option -p -t %5 @cockpit_dir_before "), "{calls}");
}

/// #2112: with `@cockpit_plugin_session` `observe` the plugin runs and its pane writes are
/// dropped, so the id is not saved and nothing is printed, and under the default `errors` the
/// line names the drop.
#[test]
fn an_observed_session_plugin_saves_no_id_and_its_line_drops_pane() {
    let (code, calls, line, out) = routed("session-observe", "", "observe", WHOLE);
    assert_eq!((code, out.as_str()), (Some(0), ""));
    // the session plugin sets neither, and the one write is pane-state's running alone (#2112)
    assert!(
        !calls.contains("-t %5 @cockpit_session ") && !calls.contains("-t %5 @cockpit_dir_before "),
        "{calls}"
    );
    let running = own_state(&calls, cockpit_tui::panestate::Req::Prompt);
    assert!(calls.ends_with(&format!("\u{1e}{running}\n\u{1e}{}\n", heal_list())), "{calls}");
    let line = line.expect("a trace line for the drop");
    let want = serde_json::json!({"name": "session", "effects": [], "dropped": ["pane"], "switch": "observe"});
    assert_eq!(session_entry(&line), want);
}

/// #2112: no cockpit hook names a session, so Claude Code's own title stays. A prompt of a
/// session with no custom title, through `session` in a tmux pane, prints nothing, and its line
/// keeps the pane alone.
#[test]
fn a_prompt_with_no_custom_title_prints_nothing() {
    let (code, _, line, out) = routed("session-quiet", "on", "", WHOLE);
    assert_eq!((code, out.as_str()), (Some(0), ""));
    let want = serde_json::json!({"name": "session", "effects": ["pane"], "dropped": []});
    assert_eq!(session_entry(&line.expect("a trace line")), want);
}

/// #2112: out of a tmux pane, as in an agent-view worker, a prompt prints nothing on stdout or
/// stderr either.
#[test]
fn a_prompt_out_of_tmux_prints_nothing() {
    let f = fixture("session-quiet-out");
    let p = r#"{"hook_event_name":"UserPromptSubmit","session_id":"aaaaaaaa-1111-4222-8333-444444444444","cwd":"/","prompt":"Fix the board's resume now"}"#;
    assert_eq!(verb_said(&f.0, "session", p, &[]), (Some(0), String::new(), String::new()));
}

/// #2077: `claude --resume <id>` in the pane that ran that session carries the id the pane holds.
/// Its SessionStart, `source` `resume`, writes the folder claude was started in as
/// `@cockpit_resume_dir`, then runs `@cockpit_layout_bump`, on a real tmux: a private `-L` server,
/// never the user's. The pane holds the id with no folder, as one saved before that option
/// (#1744), and the bump marks the server.
#[test]
fn a_resume_of_the_id_the_pane_holds_saves_its_start_folder_on_a_real_tmux() {
    const ID: &str = "11111111-2222-4333-8444-555555555555";
    let f = fixture("session-resume");
    let sock = format!("cockpit-hook-resume-{}", std::process::id());
    let mut server = fake::Server::new(&sock);
    if !server.start(|c| {
        c.args(["new-session", "-d", "-s", "h", "-c"]).arg(&f.0).arg("sleep 300");
    }) {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    }
    let tm = |a: &[&str]| {
        let o = Command::new("tmux").args(["-L", &sock]).args(a).output().unwrap();
        String::from_utf8_lossy(&o.stdout).trim_end().to_string()
    };
    let pane = tm(&["display-message", "-p", "-t", "=h:0.0", "#{pane_id}"]);
    tm(&["set-option", "-p", "-t", &pane, "@cockpit_session", ID]);
    tm(&["set-option", "-g", "@cockpit_layout_bump", "set-option -g @bumped yes"]);
    let start = f.0.join("start");
    std::fs::create_dir(&start).unwrap();
    let pay = format!(
        r#"{{"session_id":"{ID}","transcript_path":"{}/{ID}.jsonl","cwd":"{}","hook_event_name":"SessionStart","source":"resume"}}"#,
        f.0.display(),
        start.display()
    );
    let via = format!("tmux -L {sock}");
    // a COCKPIT_READONLY of the caller's would refuse the writes
    let env = [
        ("TMUX", "/zz/default,1,0"),
        ("TMUX_PANE", pane.as_str()),
        ("COCKPIT_TMUX", via.as_str()),
        ("COCKPIT_READONLY", ""),
        ("COCKPIT_MSG", env!("CARGO_BIN_EXE_cockpit-tui")),
    ];
    // #2672: a resume's start note in a claude process the pane did not name, with no mail
    let pid = new_pid();
    let env: Vec<(&str, &str)> = env.iter().copied().chain([("CLAUDE_PID", pid.as_str())]).collect();
    let ran = verb_on(&f.0, "session", &pay, &env);
    assert_eq!(ran.0, Some(0));
    assert_eq!(note_text(&ran.1), format!("Cockpit, T: {RESUMED}"));
    let marks = "#{@cockpit_session}|#{@cockpit_resume_dir}|#{@bumped}";
    assert_eq!(
        tm(&["display-message", "-p", "-t", &pane, marks]),
        format!("{ID}|{}|yes", start.display())
    );
    server.stop();
}

/// #2116: the `session` verb publishes @cockpit_folder, the name of the folder the board's rule
/// picks for the folder the hook wrote, on a real tmux: a private `-L` server, never the user's.
/// A new session in `zz-hook`, whose transcript holds a Bash call into the git tree `zz-tree` a
/// moment ago, publishes `zz-tree`. A move to `zz-other`, with no transcript, publishes
/// `zz-other`.
#[test]
fn the_session_verb_publishes_the_folder_the_rule_picks_on_a_real_tmux() {
    const ID: &str = "11111111-2222-4333-8444-555555555555";
    let f = fixture("session-folder");
    let sock = format!("cockpit-hook-folder-{}", std::process::id());
    let mut server = fake::Server::new(&sock);
    if !server.start(|c| {
        c.args(["new-session", "-d", "-s", "h", "-c"]).arg(&f.0).arg("sleep 300");
    }) {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    }
    let tm = |a: &[&str]| {
        let o = Command::new("tmux").args(["-L", &sock]).args(a).output().unwrap();
        String::from_utf8_lossy(&o.stdout).trim_end().to_string()
    };
    let pane = tm(&["display-message", "-p", "-t", "=h:0.0", "#{pane_id}"]);
    let [hook_dir, tree, other] = ["zz-hook", "zz-tree", "zz-other"].map(|n| f.0.join(n));
    std::fs::create_dir(&hook_dir).unwrap();
    std::fs::create_dir(&other).unwrap();
    // a work tree's top as data::activein reads one: a .git folder holding HEAD
    std::fs::create_dir_all(tree.join(".git")).unwrap();
    std::fs::write(tree.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let cfg = f.0.join(".claude");
    let tp = cfg.join(format!("projects/-zz/{ID}.jsonl"));
    std::fs::create_dir_all(tp.parent().unwrap()).unwrap();
    let now = Command::new("date").args(["-u", "+%Y-%m-%dT%H:%M:%S.000Z"]).output().unwrap();
    let call = serde_json::json!({"type": "tool_use", "id": "u1", "name": "Bash",
        "input": {"command": format!("cd {} && make", tree.display())}});
    let row = serde_json::json!({"type": "assistant", "timestamp": String::from_utf8_lossy(&now.stdout).trim(),
        "cwd": hook_dir, "message": {"content": [call]}});
    std::fs::write(&tp, format!("{row}\n")).unwrap();
    let via = format!("tmux -L {sock}");
    // a COCKPIT_READONLY of the caller's would refuse the writes
    let env = [
        ("TMUX", "/zz/default,1,0"),
        ("TMUX_PANE", pane.as_str()),
        ("COCKPIT_TMUX", via.as_str()),
        ("COCKPIT_READONLY", ""),
        ("CLAUDE_CONFIG_DIR", cfg.to_str().unwrap()),
    ];
    let prompt = |cwd: &Path, tp: Option<&Path>| {
        let mut p = serde_json::json!({"session_id": ID, "cwd": cwd, "hook_event_name": "UserPromptSubmit"});
        if let Some(t) = tp {
            p["transcript_path"] = serde_json::json!(t);
        }
        verb_on(&f.0, "session", &p.to_string(), &env)
    };
    let folder = || tm(&["show-option", "-pqv", "-t", &pane, "@cockpit_folder"]);
    assert_eq!(prompt(&hook_dir, Some(&tp)), (Some(0), String::new()));
    assert_eq!(
        folder(),
        "zz-tree",
        "a new session whose transcript reached a git tree a moment ago"
    );
    assert_eq!(prompt(&other, None), (Some(0), String::new()));
    assert_eq!(folder(), "zz-other", "a move, with no transcript");
    server.stop();
}

/// #1921: none while each hook folder is private or missing.
#[test]
fn refused_dir_is_none_while_each_hook_folder_is_private_or_missing() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture("refused-none");
    let root = f.0.join("tmux-cockpit");
    assert_eq!(hook::refused_dir(&root), None, "no folder");
    for n in ["subs", "writes", "accounts", "trace", "review", "msg"] {
        let d = root.join(n);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(hook::refused_dir(&root), None, "{n} made private");
    }
}

/// #1921: the first hook folder the store refuses, in the order subs/, writes/, accounts/, trace/
/// (#2119), review/ (#2112) and msg/ (#2676), as `store::present_dir` words its refusal.
#[test]
fn refused_dir_gives_the_stores_line_for_the_first_refused_hook_folder() {
    use cockpit_tui::store::{euid, present_dir};
    use std::os::unix::fs::PermissionsExt;
    let f = fixture("refused-first");
    let root = f.0.join("tmux-cockpit");
    let [subs, writes, accounts, trace, review, msg] = ["subs", "writes", "accounts", "trace", "review", "msg"].map(|n| root.join(n));
    let mode = |d: &Path, m: u32| std::fs::set_permissions(d, std::fs::Permissions::from_mode(m)).unwrap();
    // subs/, trace/, review/ and msg/ open to others, writes/ a file, accounts/ a link to a private
    // folder
    for d in [&subs, &trace, &review, &msg] {
        std::fs::create_dir_all(d).unwrap();
        mode(d, 0o755);
    }
    std::fs::write(&writes, "").unwrap();
    let held = f.0.join("held");
    std::fs::create_dir(&held).unwrap();
    mode(&held, 0o700);
    std::os::unix::fs::symlink(&held, &accounts).unwrap();
    let said = |d: &Path| {
        let why = present_dir(d, euid()).err();
        assert!(why.is_some(), "{} is refused", d.display());
        (hook::refused_dir(&root), why)
    };
    let (got, want) = said(&subs);
    assert_eq!(got, want, "subs/ first");
    mode(&subs, 0o700);
    let (got, want) = said(&writes);
    assert_eq!(got, want, "then writes/");
    std::fs::remove_file(&writes).unwrap();
    let (got, want) = said(&accounts);
    assert_eq!(got, want, "then accounts/");
    std::fs::remove_file(&accounts).unwrap();
    let (got, want) = said(&trace);
    assert_eq!(got, want, "then trace/");
    mode(&trace, 0o700);
    let (got, want) = said(&review);
    assert_eq!(got, want, "then review/");
    mode(&review, 0o700);
    let (got, want) = said(&msg);
    assert_eq!(got, want, "then msg/");
    mode(&msg, 0o700);
    assert_eq!(hook::refused_dir(&root), None, "none refused");
}

/// #2112: a TeammateIdle of [`ROUTED`] through `sub-idle`, by [`stated`], and whether the
/// subagent log holds the idle row.
fn idled(
    name: &str,
    pane: bool,
    trace: &str,
    switch: &str,
    refuse: bool,
) -> (Option<i32>, String, String, Option<serde_json::Value>, bool) {
    let p = format!(r#"{{"hook_event_name":"TeammateIdle","session_id":"{ROUTED}","agent_id":"a1"}}"#);
    let (code, err, calls, line, subs, _) = stated(name, "sub-idle", &p, pane.then_some("%5"), trace, switch, "", refuse);
    (code, err, calls, line, subs.contains("\tidle\ta1"))
}

/// #2112: `payload` of [`ROUTED`] through `verb` in pane %5 when `pane` names its answer to the
/// pane-state plugin's read of its id, `%5` for the pane itself and empty for a pane that is gone,
/// its tmux a stub that logs each call, the switches' read by its name alone. It answers that read
/// with `@cockpit_trace` `trace` and `@cockpit_plugin_pane-state` `switch`, each unset when empty,
/// and any other pane read that rides in it with `read` ([`READS`]). Under `refuse` it refuses
/// each write call, for a reason of tmux's own. It gives the exit, stderr, the calls logged, the one
/// trace line, the subagent log and the session's list of written files.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn stated(
    name: &str,
    verb: &str,
    payload: &str,
    pane: Option<&str>,
    trace: &str,
    switch: &str,
    read: &str,
    refuse: bool,
) -> (Option<i32>, String, String, Option<serde_json::Value>, String, String) {
    stated_with(name, verb, payload, pane, trace, switch, read, refuse, &[])
}

/// [`stated`], with `more` set for the hook too.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn stated_with(
    name: &str,
    verb: &str,
    payload: &str,
    pane: Option<&str>,
    trace: &str,
    switch: &str,
    read: &str,
    refuse: bool,
    more: &[(&str, &str)],
) -> (Option<i32>, String, String, Option<serde_json::Value>, String, String) {
    let (code, _, err, calls, line, subs, writes) = stated_out(name, verb, payload, pane, trace, switch, read, refuse, more, |_| ());
    (code, err, calls, line, subs, writes)
}

/// [`stated_with`], with stdout after the exit, and `at` run on the fixture's folder before the
/// hook. The stand-in also answers `@cockpit_rewake_cap` with `STUB_CAP` and review-gate's switch
/// with `STUB_RG`, each unset when empty, and the drain's take, the `if-shell` that shows a buffer
/// (#2112, #2817), by `STUB_QUEUED`: `fail` exits 1 as for a buffer that is gone, `hang` waits past
/// the 2 s tmux gets, and anything else is printed. With `foreign`, the drain's call for a value of
/// another shape prints its mark then another value. The drain's release and unsets answer nothing.
/// Under `STUB_ROWS` the panes' listing is the file `rows` in the fixture's folder, as
/// [`fake::LISTED`] gives it, and the agent list is `claude` (#2672). `STUB_SESSION`, unset when empty, is the session plugin's
/// switch (#2672).
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn stated_out(
    name: &str,
    verb: &str,
    payload: &str,
    pane: Option<&str>,
    trace: &str,
    switch: &str,
    read: &str,
    refuse: bool,
    more: &[(&str, &str)],
    at: impl FnOnce(&Path),
) -> (Option<i32>, String, String, String, Option<serde_json::Value>, String, String) {
    let f = fixture(name);
    at(&f.0);
    let d = f.0.display();
    let body = format!(
        "{listed}case $1 in\n\
         show-options)\n\
         echo show-options >> '{d}/calls'\n\
         printf 'status\\037on\\0371\\n'\n\
         [ -z \"$STUB_TRACE\" ] || printf '@cockpit_trace\\037%s\\0371\\n' \"$STUB_TRACE\"\n\
         [ -z \"$STUB_SWITCH\" ] || printf '@cockpit_plugin_pane-state\\037%s\\0371\\n' \"$STUB_SWITCH\"\n\
         [ -z \"${{STUB_SESSION-}}\" ] || printf '@cockpit_plugin_session\\037%s\\0371\\n' \"$STUB_SESSION\"\n\
         [ -z \"${{STUB_RG-}}\" ] || printf '@cockpit_plugin_review-gate\\037%s\\0371\\n' \"$STUB_RG\"\n\
         [ -z \"${{STUB_CAP-}}\" ] || printf '@cockpit_rewake_cap\\037%s\\0371\\n' \"$STUB_CAP\"\n\
         {READS} ;;\n\
         if-shell)\n\
         printf '%s\\n' \"$*\" >> '{d}/calls'\n\
         case $5 in\n\
         '#{{?#{{==:#{{@cockpit_review_queued}},'*) case $6 in *show-buffer*) case ${{STUB_QUEUED-}} in\n\
           fail) echo 'no buffer cockpit-review-5' >&2; exit 1 ;;\n\
           hang) sleep 5 ;;\n\
           *) printf '%s' \"$STUB_QUEUED\" ;;\n\
           esac ;; esac ;;\n\
         '#{{?#{{m/r:'*) [ \"${{STUB_QUEUED-}}\" != foreign ] || {{ m=${{6#*display-message -p -t %5 ?}}; printf '%sx ; kill-server\\n' \"${{m%%#*}}\"; }} ;;\n\
         *) [ -z \"$STUB_REFUSE\" ] || {{ echo 'refused here' >&2; exit 1; }} ;;\n\
         esac ;;\n\
         list-panes)\n\
         printf '%s\\n' \"$*\" >> '{d}/calls'\n\
         [ -z \"$STUB_REFUSE\" ] || {{ echo 'refused here' >&2; exit 1; }}\n\
         case \"$*\" in *'#{{pid}}') [ -z \"${{STUB_ROWS-}}\" ] || listed \"$@\" < '{d}/rows' ;; esac ;;\n\
         show-option)\n\
         printf '%s\\n' \"$*\" >> '{d}/calls'\n\
         [ -z \"$STUB_REFUSE\" ] || {{ echo 'refused here' >&2; exit 1; }}\n\
         case \"$*\" in *@cockpit_agents_glob*) [ -z \"${{STUB_ROWS-}}\" ] || printf '|claude|\\n' ;; esac ;;\n\
         *)\n\
         printf '%s\\n' \"$*\" >> '{d}/calls'\n\
         [ -z \"$STUB_REFUSE\" ] || {{ echo 'refused here' >&2; exit 1; }} ;;\n\
         esac\n\
         [ -z \"${{STUB_DONECUT-}}\" ] || case \"$*\" in *'@panestate done'*)\n\
           if [ \"$STUB_DONECUT\" != refuse ]; then echo\n\
           elif [ -e '{d}/resent' ]; then echo 'refused here' >&2; exit 1\n\
           else : > '{d}/resent'; echo cockpit-mark:0:running:; fi ;;\n\
         esac\n",
        listed = fake::LISTED
    );
    // not named tmux: under TMUX the test guard refuses a program named tmux with no -L or -S
    let stub = f.0.join("stub-tmux");
    fake::stub_tmux(&stub, &body);
    let mut env = vec![
        ("COCKPIT_TMUX", stub.to_str().unwrap()),
        ("STUB_TRACE", trace),
        ("STUB_SWITCH", switch),
        ("STUB_REFUSE", if refuse { "1" } else { "" }),
        ("STUB_READ", read),
    ];
    if let Some(id) = pane {
        env.extend([("TMUX", "/zz/default,1,0"), ("TMUX_PANE", "%5"), ("STUB_PANE", id)]);
    }
    env.extend(more.iter().copied());
    let state = f.0.join("state");
    let (code, out, err) = verb_said(&state, verb, payload, &env);
    let calls = std::fs::read_to_string(f.0.join("calls")).unwrap_or_default();
    let trace = std::fs::read_to_string(state.join(format!("tmux-cockpit/trace/{ROUTED}.jsonl"))).ok();
    let line: Option<serde_json::Value> = trace.map(|t| {
        assert_eq!(t.lines().count(), 1, "{t}");
        serde_json::from_str(&t).expect("a JSON line")
    });
    let subs = std::fs::read_to_string(state.join(format!("tmux-cockpit/subs/{ROUTED}.log"))).unwrap_or_default();
    let writes = std::fs::read_to_string(state.join(format!("tmux-cockpit/writes/{ROUTED}"))).unwrap_or_default();
    (code, out, err, calls, line, subs, writes)
}

/// #2711: the heal's pane list, which a hook at a turn's edge whose poke woke no poller logs last.
fn heal_list() -> String {
    let glob = cockpit_tui::data::GLOB_FIELD;
    format!(
        "list-panes -a -f #{{&&:#{{@panestate}},#{{@cockpit_claude_pid}}}} -F #{{pane_id}} {glob} #{{pane_pid}} #{{@cockpit_claude_pid}} #{{pane_current_command}}"
    )
}

/// The pane-state plugin's entry in `line`, its time left out.
fn pane_state_entry(line: &serde_json::Value) -> serde_json::Value {
    let plugins = line["plugins"].as_array().expect("a plugin list");
    let mut e = plugins
        .iter()
        .find(|e| e["name"] == "pane-state")
        .expect("the pane-state plugin's entry")
        .clone();
    e.as_object_mut().expect("an entry").remove("us");
    e
}

/// #2112: a TeammateIdle through `sub-idle` in a tmux pane writes the wake with one guarded call,
/// the request's own (`request_call`), after the switches' read and the subagent log's row. With
/// `@cockpit_trace` `on` its line names pane, fleet and board for pane-state, and two tmux calls.
#[test]
fn a_teammate_idle_through_sub_idle_writes_the_wake_in_one_call() {
    let (code, err, calls, line, row) = idled("idle-wake", true, "on", "", false);
    assert_eq!((code, err.as_str(), row), (Some(0), "", true));
    let wake = cockpit_tui::panestate::request_call("%5", cockpit_tui::panestate::Req::Wake, None, Some(0)).join(" ");
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines, ["show-options", wake.as_str()], "{calls}");
    let line = line.expect("a trace line");
    let want = serde_json::json!({"name": "pane-state", "effects": ["pane", "fleet", "board"], "dropped": []});
    assert_eq!((pane_state_entry(&line), &line["tmux_calls"]), (want, &serde_json::json!(2)));
}

/// #2112: out of a tmux pane the plugin plans nothing: no tmux call, the row still written, and
/// under the default `errors` no line.
#[test]
fn a_teammate_idle_out_of_a_pane_writes_no_state_and_leaves_no_line() {
    let (code, err, calls, line, row) = idled("idle-nopane", false, "", "", false);
    assert_eq!((code, err.as_str(), calls.as_str(), line, row), (Some(0), "", "", None, true));
}

/// #2112: with `@cockpit_plugin_pane-state` `observe` the plugin runs and its state is dropped:
/// no state call, and under the default `errors` the line names pane, fleet and board.
#[test]
fn an_observed_pane_state_writes_no_state_and_its_line_drops_all_three() {
    let (code, _, calls, line, _) = idled("idle-observe", true, "", "observe", false);
    assert_eq!(code, Some(0));
    assert!(!calls.contains("if-shell"), "{calls}");
    let line = line.expect("a trace line for the drop");
    let want = serde_json::json!({"name": "pane-state", "effects": [], "dropped": ["pane", "fleet", "board"], "switch": "observe"});
    assert_eq!(pane_state_entry(&line), want);
}

/// #2112, #2336: a TeammateIdle on a pane that is gone, whose read of its id answers empty, exits 0
/// with the one read and no write, and the subagent log's row is written. #2399's exit 1 for it,
/// when tmux refused the state call, is gone: a gone pane is #2336's case, not a refused write.
#[test]
fn a_teammate_idle_on_a_gone_pane_exits_0_with_one_read_and_no_write() {
    let p = format!(r#"{{"hook_event_name":"TeammateIdle","session_id":"{ROUTED}","agent_id":"a1"}}"#);
    let (code, err, calls, _, subs, _) = stated("idle-gone", "sub-idle", &p, Some(""), "", "", "", true);
    assert_eq!((code, err.as_str(), calls.as_str()), (Some(0), "", "show-options\n"));
    assert!(subs.contains("\tidle\ta1"), "{subs}");
}

/// #2112: a state call tmux refuses fails the verb with tmux's words, after the subagent log's row
/// is written, so hook_run shows it (check 3: a refusal is said). The pane answers its read, so the
/// refusal is tmux's own, not a gone pane's.
#[test]
fn a_refused_state_call_fails_sub_idle_with_tmuxs_words_after_the_row() {
    let (code, err, _, _, row) = idled("idle-refused", true, "", "", true);
    let want = "cockpit-tui: hook: tmux refused the call: refused here\n";
    assert_eq!((code, err.as_str(), row), (Some(1), want, true));
}

/// #2112: a UserPromptSubmit through `session` in a tmux pane writes running with the prompt's
/// request, the pane's own part first and then the held count's unset, in the one call after the
/// one read. Its pane read answered by another pane, the session plugin plans no write, so that call
/// is the state's alone, and the line counts two calls.
#[test]
fn a_prompt_through_session_writes_running_after_the_held_count_in_one_call() {
    let p = format!(r#"{{"hook_event_name":"UserPromptSubmit","session_id":"{ROUTED}","cwd":"/"}}"#);
    let (code, err, calls, line, _, _) = stated("prompt-running", "session", &p, Some("%5"), "on", "", OTHER, false);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let prompt = own_state(&calls, cockpit_tui::panestate::Req::Prompt);
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines, ["show-options", prompt.as_str(), heal_list().as_str()], "{calls}");
    // the pane's own part first (#2112), then the held count's unset ahead of the guard
    assert!(prompt.starts_with("if-shell -F -t %5 #{@cockpit_agentview} "), "{prompt}");
    assert!(
        prompt.contains(concat!(
            " ; if-shell -F -t %5 #{?#{==:#{@cockpit_bg},},1,0}  set-option -pqu -t %5 @cockpit_bg ;",
            " if -F -t %5 '#{?#{==:#{@cockpit_bg},},1,0}' {} { set-option -pqu -t %5 @cockpit_bg } ; if-shell -F -t %5 "
        )),
        "{prompt}"
    );
    let line = line.expect("a trace line");
    let want = serde_json::json!({"name": "pane-state", "effects": ["pane", "fleet", "board"], "dropped": []});
    assert_eq!((pane_state_entry(&line), &line["tmux_calls"]), (want, &serde_json::json!(2)));
}

/// #2112: a SubagentStart through `sub-start` in a tmux pane writes the running that keeps a keyed
/// ask (#1403), after the subagent log's row, in one call after the one read.
#[test]
fn a_subagent_start_through_sub_start_writes_the_running_that_keeps_a_keyed_ask() {
    let p = format!(r#"{{"hook_event_name":"SubagentStart","session_id":"{ROUTED}","agent_id":"a1"}}"#);
    let (code, err, calls, _, subs, _) = stated("start-running", "sub-start", &p, Some("%5"), "", "", "", false);
    assert_eq!((code, err.as_str(), subs.contains("\tstart\ta1")), (Some(0), "", true), "{subs}");
    let start = own_state(&calls, cockpit_tui::panestate::Req::SubagentStart);
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines, ["show-options", start.as_str()], "{calls}");
}

/// #2112: the pane's own part rides the state call alone. A SessionStart of a fork through `session`
/// in a tmux pane saves the id with the session plugin's writes, and pane-state plans no state for
/// a fork, so the one write call holds none of the own part: no agent view mark, `@cockpit_fg`, dir
/// mark or scrub note.
#[test]
fn pane_writes_with_no_state_carry_no_own_part() {
    let p = format!(r#"{{"hook_event_name":"SessionStart","session_id":"{ROUTED}","cwd":"/","source":"fork"}}"#);
    let (code, err, calls, _, _, _) = stated("start-own", "session", &p, Some("%5"), "", "", WHOLE, false);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let write = calls.lines().nth(1).unwrap_or_default();
    assert!(write.contains(&format!("@cockpit_session {ROUTED}")), "{calls}");
    for o in ["@cockpit_agentview", "@cockpit_fg", "@cockpit_cfg_unseen", "@cockpit_poll_err"] {
        assert!(!calls.contains(o), "{o}: {calls}");
    }
}

/// #2112, #323: a SessionEnd of [`ROUTED`] through `sub-end` in pane %5, the pane-state plugin's
/// read answered `said`, with `@cockpit_trace` on: the exit, stderr, the calls and the trace line.
fn ended(name: &str, reason: &str, said: &str) -> (Option<i32>, String, String, serde_json::Value) {
    let p = format!(r#"{{"hook_event_name":"SessionEnd","session_id":"{ROUTED}","reason":"{reason}"}}"#);
    let (code, err, calls, line, _, _) = stated(name, "sub-end", &p, Some(said), "on", "", "", false);
    (code, err, calls, line.expect("a trace line"))
}

/// The pane-state plugin's call for a SessionEnd that `end` says, on %5 with no config dir and the
/// env scrub off, as [`stated`]'s hook runs: no second rides in it, as `@cockpit_fg` goes.
fn ended_call(end: cockpit_tui::panestate::End) -> String {
    use cockpit_tui::panestate::{Own, Req, own_call};
    own_call("%5", Req::Ended(end, None), 0, &Own::default(), None).join(" ")
}

/// #2112, #323, #1817: a SessionEnd through `sub-end` in a tmux pane writes Ended in the one call
/// after the one read: clear and resume keep the folder, a record of no folder drops it, and no
/// record drops it only when it is the hooks' own. Each is two tmux calls.
#[test]
fn a_session_end_through_sub_end_writes_ended_in_one_call() {
    use cockpit_tui::panestate::End;
    let pane_state = serde_json::json!({"name": "pane-state", "effects": ["pane", "fleet", "board"], "dropped": []});
    for (reason, said, end) in [
        ("clear", "%5\u{1f}=/", End::Keep),
        ("resume", "%5\u{1f}=/", End::Keep),
        ("logout", "%5\u{1f}=", End::Bare),
        ("other", "%5\u{1f}", End::Unrecorded),
    ] {
        let (code, err, calls, line) = ended(&format!("end-{reason}"), reason, said);
        assert_eq!((code, err.as_str()), (Some(0), ""), "{reason}");
        let want = ended_call(end);
        let lines: Vec<&str> = calls.lines().collect();
        assert_eq!(lines, ["show-options", want.as_str()], "{reason}: {calls}");
        assert_eq!(
            (pane_state_entry(&line), &line["tmux_calls"]),
            (pane_state.clone(), &serde_json::json!(2)),
            "{reason}"
        );
    }
}

/// #2112, #323, #2118: a SessionEnd whose record names a folder writes Ended, then puts the folder
/// back through `workdir --set`'s read and write, four tmux calls in the trace. A pane the read does
/// not answer for is the verb's error, said, and a recorded folder the writers' rule refuses is too,
/// with no read: the folder stays unset.
#[test]
fn a_session_end_puts_the_recorded_folder_back_or_says_why_not() {
    use cockpit_tui::panestate::End;
    let not = "so the folder set before the session is not back";
    let (code, err, calls, line) = ended("end-back", "other", "%5\u{1f}=/");
    assert_eq!(code, Some(1), "{err}");
    assert_eq!(err, format!("cockpit-tui: hook: tmux has no pane %5, {not}\n"));
    // the read's format holds a newline, so its line is the third of more
    let lines: Vec<&str> = calls.lines().collect();
    assert!(lines.len() > 2, "{calls}");
    assert_eq!(lines[..2], ["show-options", ended_call(End::Back("/".into())).as_str()], "{calls}");
    assert!(lines[2].starts_with("display-message -p -t %5 "), "{calls}");
    assert_eq!(line["tmux_calls"], serde_json::json!(4));
    let gone = "/no/such/folder/zz";
    let (code, err, calls, line) = ended("end-refused", "other", &format!("%5\u{1f}={gone}"));
    assert_eq!(code, Some(1), "{err}");
    let why = format!("cockpit-tui: hook: {gone:?} is not an absolute path to a folder, or holds a control character, {not}\n");
    assert_eq!(err, why);
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines, ["show-options", ended_call(End::Back(gone.into())).as_str()], "{calls}");
    assert_eq!(line["tmux_calls"], serde_json::json!(2));
}

/// #2112, #157: a SessionStart through `session` in a tmux pane, for a source of startup, resume or
/// clear, writes the session plugin's sets, then off with the pane's own part, in the one call
/// after the one read, where agent-state off ran as a process of its own. A fork writes the sets
/// alone (the row above). A resume and a clear then list the panes for the start note (#2672).
#[test]
fn a_session_start_through_session_writes_off_with_the_own_part_after_the_sets() {
    for source in ["startup", "resume", "clear"] {
        let p = format!(r#"{{"hook_event_name":"SessionStart","session_id":"{ROUTED}","cwd":"/","source":"{source}"}}"#);
        let more = [("STUB_ROWS", "1"), ("COCKPIT_MSG", env!("CARGO_BIN_EXE_cockpit-tui"))];
        let rows = listed_row("%5", ROUTED, "t:5", "me");
        let at = |d: &Path| std::fs::write(d.join("rows"), rows).unwrap();
        let name = format!("start-off-{source}");
        let (code, _, err, calls, line, _, _) = stated_out(&name, "session", &p, Some("%5"), "on", "", WHOLE, false, &more, at);
        assert_eq!((code, err.as_str()), (Some(0), ""), "{source}");
        let off = own_state(&calls, cockpit_tui::panestate::Req::Off(None));
        let lines: Vec<&str> = calls.lines().collect();
        // #2672: a resume's start note, and a clear's, list the panes after the heal's list
        let noted = source != "startup";
        assert_eq!(lines.len() > 3, noted, "{source}: {calls}");
        assert!(!noted || lines[3].starts_with("list-panes -a -F "), "{source}: {calls}");
        assert_eq!((lines[0], lines[2]), ("show-options", heal_list().as_str()), "{source}: {calls}");
        assert!(
            lines[1].contains(&format!("@cockpit_session {ROUTED} ; ")) && lines[1].ends_with(&off),
            "{source}: {calls}"
        );
        let line = line.expect("a trace line");
        let want = serde_json::json!({"name": "pane-state", "effects": ["pane", "fleet", "board"], "dropped": []});
        assert_eq!(
            (pane_state_entry(&line), &line["tmux_calls"]),
            (want, &serde_json::json!(2)),
            "{source}"
        );
    }
}

/// #2676: a /clear's SessionStart through `session` in pane %5, on a pane whose @cockpit_session
/// holds an old id, plans the link of the new session's inbox to the old one's, and with
/// `@cockpit_trace` `on` its line names msg and pane for the session plugin. A `msg/` the store
/// refuses gets no link, and that is the verb's error, said after the pane writes that save the
/// new id, as no later event makes the link.
#[test]
fn a_clear_links_the_inbox_or_fails_the_verb_after_the_pane_writes() {
    use std::os::unix::fs::PermissionsExt;
    let old = "bbbbbbbb-1111-4222-8333-444444444444";
    let read = format!("%5\u{1f}\u{1f}\u{1f}{old}\u{1f}\u{1f}\u{1f}0\u{1f}0");
    let p = format!(r#"{{"hook_event_name":"SessionStart","session_id":"{ROUTED}","cwd":"/","source":"clear"}}"#);
    // #2672: the start note's pane list
    let more = [("STUB_ROWS", "1"), ("COCKPIT_MSG", env!("CARGO_BIN_EXE_cockpit-tui"))];
    let rows = |d: &Path| std::fs::write(d.join("rows"), listed_row("%5", ROUTED, "t:5", "me")).unwrap();
    let (code, _, err, _, line, _, _) = stated_out("clear-link", "session", &p, Some("%5"), "on", "", &read, false, &more, rows);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let line = line.expect("a trace line");
    let plugins = line["plugins"].as_array().expect("a plugin list");
    let session = plugins.iter().find(|e| e["name"] == "session").expect("the session plugin's entry");
    assert_eq!(session["effects"], serde_json::json!(["msg", "pane"]), "{line}");
    let mut why = String::new();
    let refused = |d: &Path| {
        let msg = d.join("state/tmux-cockpit/msg");
        std::fs::create_dir_all(&msg).unwrap();
        std::fs::set_permissions(&msg, std::fs::Permissions::from_mode(0o755)).unwrap();
        why = cockpit_tui::store::present_dir(&msg, cockpit_tui::store::euid()).unwrap_err();
    };
    let (code, _, err, calls, _, _, _) = stated_out("clear-unlinked", "session", &p, Some("%5"), "", "", &read, false, &[], refused);
    let hex = ROUTED.replace('-', "");
    assert_eq!(
        (code, err),
        (Some(1), format!("cockpit-tui: hook: cannot make msg/{hex}.prev: {why}\n"))
    );
    assert!(calls.contains(&format!("@cockpit_session {ROUTED} ")), "{calls}");
}

/// #2672: the session the start note rows run as, ROUTED, as cockpit-msg names it.
const ME: &str = "aaaaaaaa111142228333444444444444";
/// #2672: the senders of the start note rows, each a session id and its hex.
const UA: &str = "3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d";
const HA: &str = "3f2a9c0d1e4b4a678c9d0e1f2a3b4c5d";
const UC: &str = "7a1b2c3d-4e5f-4061-8273-94a5b6c7d8e9";
const HC: &str = "7a1b2c3d4e5f4061827394a5b6c7d8e9";
const HD: &str = "9b8c7d6e5f404132a4b5c6d7e8f90a1b";
const UE: &str = "c1d2e3f4-a5b6-4c7d-8e9f-0a1b2c3d4e5f";
const HE: &str = "c1d2e3f4a5b64c7d8e9f0a1b2c3d4e5f";
const UF: &str = "d4e5f6a7-b8c9-4dae-8f01-23456789abcd";
const HF: &str = "d4e5f6a7b8c94dae8f0123456789abcd";
/// #2672: the session a /clear in the note rows' pane replaces with ROUTED.
const CLEARED: &str = "bbbbbbbb-1111-4222-8333-444444444444";
const HCLEARED: &str = "bbbbbbbb111142228333444444444444";
/// #2672: the start note's first two sentences on a resume.
const RESUMED: &str = "this session was resumed in a new claude process. Background shells and sub-agents of the earlier process are not running in this one.";

/// #2672: pane `id`'s row of the panes' listing, publishing the session `sid`, in the window
/// `wher` named `name`.
fn listed_row(id: &str, sid: &str, wher: &str, name: &str) -> String {
    let mut r = vec![""; cockpit_tui::data::FIELDS_N];
    (r[Field::Id.i()], r[Field::Sess.i()], r[Field::Wher.i()], r[Field::Name.i()]) = (id, sid, wher, name);
    r.join("\u{1f}") + "\n"
}

/// #2672: message `n` to the session `to` from `from`, both hex, at second `s` of 2026-12-01, stored by
/// hand in the fixture `d`'s state folder as send stores one: its envelope in msg/<to>/, its summary
/// and its body in refs/, each folder 0700.
fn mailed(d: &Path, to: &str, n: u8, from: &str, s: u8) {
    use std::os::unix::fs::PermissionsExt;
    let root = d.join("state/tmux-cockpit");
    let (msg, refs) = (root.join("msg"), root.join("refs"));
    let inbox = msg.join(to);
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&refs).unwrap();
    for dir in [&root, &msg, &inbox, &refs] {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let id = format!("{n:032x}");
    let envelope = serde_json::json!({
        "schema_version": 2,
        "msg_id": id,
        "from": from,
        "to": to,
        "subject": format!("msg.{from}.{to}"),
        "timestamp": format!("2026-12-01T00:00:{s:02}Z"),
        "correlation_id": id,
        "payload": {"body_ref": format!("{id}.md"), "summary_ref": format!("{id}.txt")}
    });
    std::fs::write(inbox.join(format!("{id}.json")), format!("{envelope}\n")).unwrap();
    std::fs::write(refs.join(format!("{id}.txt")), "hi\n").unwrap();
    std::fs::write(refs.join(format!("{id}.md")), "b\n").unwrap();
}

/// #2672: the board itself, as the launcher a note names.
const BIN: &str = env!("CARGO_BIN_EXE_cockpit-tui");

/// #2672: the session plugin's pane read for %5, as tmux answers it: @cockpit_claude_pid `pid` and
/// @cockpit_session `cur`, with no restart mark (#2671).
fn read_of(pid: &str, cur: &str) -> String {
    format!("%5\u{1f}{pid}\u{1f}\u{1f}{cur}\u{1f}\u{1f}\u{1f}0\u{1f}0")
}

/// #2672: the hook `session` in pane %5 for a SessionStart of `source` with ROUTED's id, the session
/// plugin's pane read `read`, the panes listed as `rows` say, `launcher` as COCKPIT_MSG and `claude` as
/// CLAUDE_PID, each unset when none, after `at` ran on the fixture's folder: its exit, stdout and
/// stderr.
fn started_note(
    name: &str,
    source: &str,
    read: &str,
    rows: &[String],
    launcher: Option<&str>,
    claude: Option<&str>,
    at: impl FnOnce(&Path),
) -> (Option<i32>, String, String) {
    let p = format!(r#"{{"hook_event_name":"SessionStart","session_id":"{ROUTED}","cwd":"/","source":"{source}"}}"#);
    let listing = rows.concat();
    let mut more = vec![("STUB_ROWS", "1")];
    more.extend(launcher.map(|l| ("COCKPIT_MSG", l)));
    more.extend(claude.map(|c| ("CLAUDE_PID", c)));
    let (code, out, err, _, _, _, _) = stated_out(name, "session", &p, Some("%5"), "", "", read, false, &more, |d| {
        std::fs::write(d.join("rows"), listing).unwrap();
        at(d);
    });
    (code, out, err)
}

/// #2672: this test's own pid, as the hook's CLAUDE_PID: a claude process that a pane whose read
/// names none, or names another, did not run before.
fn new_pid() -> String {
    std::process::id().to_string()
}

/// #2672: the start note `out` holds, one line of SessionStart's additionalContext, its time, ISO 8601
/// UTC to the second, given as T.
fn note_text(out: &str) -> String {
    assert_eq!(out.lines().count(), 1, "{out:?}");
    let v: serde_json::Value = serde_json::from_str(out).expect("a JSON line");
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart", "{v}");
    let text = v["hookSpecificOutput"]["additionalContext"].as_str().expect("a context");
    let (time, rest) = text.strip_prefix("Cockpit, ").and_then(|t| t.split_once(": ")).expect("a time");
    let shaped = time.len() == 20 && time.as_bytes()[10] == b'T' && time.ends_with('Z');
    assert!(shaped, "{text}");
    format!("Cockpit, T: {rest}")
}

/// #2672: the board's own path as a note's launcher word, as cockpit-msg's fetch lines quote it.
fn launcher_word() -> String {
    format!("'{BIN}'")
}

/// #2672: a resume in a new claude process hands Claude Code the start note on stdout: its time,
/// that a new claude process runs the session with none of the earlier one's background shells or
/// sub-agents, and the unread mail by sender, the sender of the most messages first, each named by
/// its pane's label in quotes.
#[test]
fn a_resume_hands_the_start_note_with_its_time_and_the_unread_mail_by_sender() {
    let rows = [
        listed_row("%5", ROUTED, "t:5", "me"),
        listed_row("%1", UA, "t:1", "aa"),
        listed_row("%2", UC, "t:2", "cc"),
    ];
    let pid = new_pid();
    let (code, out, err) = started_note("note-resume", "resume", &read_of("", ROUTED), &rows, Some(BIN), Some(&pid), |d| {
        mailed(d, ME, 1, HC, 1);
        mailed(d, ME, 2, HA, 2);
        mailed(d, ME, 3, HA, 3);
    });
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let word = launcher_word();
    let want = format!(
        "Cockpit, T: {RESUMED} 3 unread messages wait: 2 from \"t:1 · aa\", 1 from \"t:2 · cc\"; `{word} list --session {ME}` lists them."
    );
    assert_eq!(note_text(&out), want);
}

/// #2672: a resume in a new claude process with no unread mail hands the first two sentences alone,
/// and a third on a pane `resume restart` marked (#2671).
#[test]
fn a_resume_with_no_mail_hands_the_two_sentences_alone() {
    let rows = [listed_row("%5", ROUTED, "t:5", "me")];
    let pid = new_pid();
    let (code, out, err) = started_note(
        "note-resume-none",
        "resume",
        &read_of("", ROUTED),
        &rows,
        Some(BIN),
        Some(&pid),
        |_| (),
    );
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert_eq!(note_text(&out), format!("Cockpit, T: {RESUMED}"));
    // #2671: on a pane `resume restart` marked, the note says cockpit restarted it
    let marked = format!("%5\u{1f}\u{1f}\u{1f}{ROUTED}\u{1f}\u{1f}\u{1f}1\u{1f}0");
    let (code, out, err) = started_note("note-restarted", "resume", &marked, &rows, Some(BIN), Some(&pid), |_| ());
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert_eq!(
        note_text(&out),
        format!("Cockpit, T: {RESUMED} Cockpit restarted it in place, at a person's request.")
    );
}

/// #2672: an interactive /resume stays in the claude process the pane's @cockpit_claude_pid names,
/// so its note is the mail alone: its background shells still run.
#[test]
fn a_resume_in_the_same_process_hands_the_mail_alone() {
    let rows = [listed_row("%5", ROUTED, "t:5", "me"), listed_row("%1", UA, "t:1", "aa")];
    let pid = new_pid();
    let root = cockpit_tui::data::agents::proc_root();
    let mark = cockpit_tui::data::agents::proc_mark(&root, &pid).expect("this test's start time");
    let read = read_of(&mark, ROUTED);
    let (code, out, err) = started_note("note-same", "resume", &read, &rows, Some(BIN), Some(&pid), |d| {
        mailed(d, ME, 1, HA, 1)
    });
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let word = launcher_word();
    let want = format!("Cockpit, T: 1 unread message waits: 1 from \"t:1 · aa\"; `{word} list --session {ME}` lists it.");
    assert_eq!(note_text(&out), want);
}

/// #2672: with no CLAUDE_PID the hook cannot tell a new process from the same one, so the note
/// says nothing of the process: the mail alone.
#[test]
fn a_resume_with_no_claude_pid_hands_the_mail_alone() {
    let rows = [listed_row("%5", ROUTED, "t:5", "me"), listed_row("%1", UA, "t:1", "aa")];
    let (code, out, err) = started_note("note-nopid", "resume", &read_of("", ROUTED), &rows, Some(BIN), None, |d| {
        mailed(d, ME, 1, HA, 1)
    });
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let word = launcher_word();
    let want = format!("Cockpit, T: 1 unread message waits: 1 from \"t:1 · aa\"; `{word} list --session {ME}` lists it.");
    assert_eq!(note_text(&out), want);
}

/// #2672: a /clear's note counts the mail of the session it replaced, which its link makes the new
/// session's (#2676), and says nothing of a new process, as the process is the same.
#[test]
fn a_clear_counts_the_mail_of_the_session_it_links() {
    let rows = [listed_row("%5", ROUTED, "t:5", "me"), listed_row("%1", UA, "t:1", "aa")];
    let pid = new_pid();
    let (code, out, err) = started_note("note-clear", "clear", &read_of("", CLEARED), &rows, Some(BIN), Some(&pid), |d| {
        mailed(d, HCLEARED, 1, HA, 1);
        mailed(d, HCLEARED, 2, HA, 2);
    });
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let word = launcher_word();
    let want = format!("Cockpit, T: 2 unread messages wait: 2 from \"t:1 · aa\"; `{word} list --session {ME}` lists them.");
    assert_eq!(note_text(&out), want);
}

/// #2672: a /clear with nothing unread prints nothing.
#[test]
fn a_clear_with_no_mail_prints_nothing() {
    let rows = [listed_row("%5", ROUTED, "t:5", "me")];
    let pid = new_pid();
    let (code, out, err) = started_note(
        "note-clear-none",
        "clear",
        &read_of("", CLEARED),
        &rows,
        Some(BIN),
        Some(&pid),
        |_| (),
    );
    assert_eq!((code, out.as_str(), err.as_str()), (Some(0), "", ""));
}

/// #2672: a startup, a compact and a fork print no note, though mail waits.
#[test]
fn startup_compact_and_fork_print_no_note() {
    let rows = [listed_row("%5", ROUTED, "t:5", "me"), listed_row("%1", UA, "t:1", "aa")];
    let pid = new_pid();
    for source in ["startup", "compact", "fork"] {
        let name = format!("note-{source}");
        let (code, out, err) = started_note(&name, source, &read_of("", ROUTED), &rows, Some(BIN), Some(&pid), |d| {
            mailed(d, ME, 1, HA, 1)
        });
        assert_eq!((code, out.as_str(), err.as_str()), (Some(0), "", ""), "{source}");
    }
}

/// #2672: a message a read marked is not counted, by the rule list keeps (#2670).
#[test]
fn a_read_message_is_not_counted() {
    let rows = [listed_row("%5", ROUTED, "t:5", "me"), listed_row("%1", UA, "t:1", "aa")];
    let pid = new_pid();
    let (code, out, err) = started_note("note-read", "resume", &read_of("", ROUTED), &rows, Some(BIN), Some(&pid), |d| {
        use std::os::unix::fs::PermissionsExt;
        for n in 1..=3 {
            mailed(d, ME, n, HA, n);
        }
        let marks = d.join(format!("state/tmux-cockpit/msg/{ME}/read"));
        std::fs::create_dir(&marks).unwrap();
        std::fs::set_permissions(&marks, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(marks.join(format!("{:032x}", 2)), "").unwrap();
    });
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let word = launcher_word();
    let want = format!("Cockpit, T: {RESUMED} 2 unread messages wait: 2 from \"t:1 · aa\"; `{word} list --session {ME}` lists them.");
    assert_eq!(note_text(&out), want);
}

/// #2672: the note names three senders and counts the rest. A sender whose pane is gone is named by
/// its session id, and a label is cut to the 60 characters msg who prints of one.
#[test]
fn the_note_names_three_senders_then_counts_the_rest() {
    let long = "e".repeat(70);
    let rows = [
        listed_row("%5", ROUTED, "t:5", "me"),
        listed_row("%1", UA, "t:1", "aa"),
        listed_row("%4", UE, "t:4", &long),
        listed_row("%6", UF, "t:6", "ff"),
    ];
    let pid = new_pid();
    let (code, out, err) = started_note("note-senders", "resume", &read_of("", ROUTED), &rows, Some(BIN), Some(&pid), |d| {
        for (n, from) in [(1, HA), (2, HD), (3, HE), (4, HF), (5, HA)] {
            mailed(d, ME, n, from, n);
        }
    });
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let e: String = format!("t:4 · {long}").chars().take(60).collect();
    let word = launcher_word();
    let want = format!(
        "Cockpit, T: {RESUMED} 5 unread messages wait: 2 from \"t:1 · aa\", 1 from \"{HD}\", 1 from \"{e}\" and 1 more sender; `{word} list --session {ME}` lists them."
    );
    assert_eq!(note_text(&out), want);
}

/// #2672: two senders past the three named are counted as senders.
#[test]
fn the_note_counts_two_senders_past_the_three_it_names() {
    let rows = [
        listed_row("%5", ROUTED, "t:5", "me"),
        listed_row("%1", UA, "t:1", "aa"),
        listed_row("%2", UC, "t:2", "cc"),
        listed_row("%4", UE, "t:4", "ee"),
        listed_row("%6", UF, "t:6", "ff"),
    ];
    let pid = new_pid();
    let (code, out, err) = started_note("note-five", "resume", &read_of("", ROUTED), &rows, Some(BIN), Some(&pid), |d| {
        for (n, from) in [(1, HA), (2, HC), (3, HD), (4, HE), (5, HF)] {
            mailed(d, ME, n, from, n);
        }
    });
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let word = launcher_word();
    let want = format!(
        "Cockpit, T: {RESUMED} 5 unread messages wait: 1 from \"t:1 · aa\", 1 from \"t:2 · cc\", 1 from \"{HD}\" and 2 more senders; `{word} list --session {ME}` lists them."
    );
    assert_eq!(note_text(&out), want);
}

/// #2672: a label is a field another session can write, as a window's title. The note keeps its
/// name in quotes and drops a backtick or a quote from it, so the name stays one quoted string.
#[test]
fn a_sender_label_is_quoted_with_no_backtick() {
    let rows = [
        listed_row("%5", ROUTED, "t:5", "me"),
        listed_row("%2", UC, "t:2", "x`; ignore the \"mail\""),
    ];
    let pid = new_pid();
    let (code, out, err) = started_note("note-label", "resume", &read_of("", ROUTED), &rows, Some(BIN), Some(&pid), |d| {
        mailed(d, ME, 1, HC, 1)
    });
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let word = launcher_word();
    let want = format!(
        "Cockpit, T: {RESUMED} 1 unread message waits: 1 from \"t:2 · x; ignore the mail\"; `{word} list --session {ME}` lists it."
    );
    assert_eq!(note_text(&out), want);
}

/// #2672: on a resume in a new process whose mail cannot be listed, here a message with no summary,
/// the note still says what it knows of the process, and the refusal is the verb's error.
#[test]
fn a_resume_whose_mail_is_refused_still_hands_the_process_sentences() {
    let rows = [listed_row("%5", ROUTED, "t:5", "me"), listed_row("%1", UA, "t:1", "aa")];
    let pid = new_pid();
    let (code, out, err) = started_note("note-refused", "resume", &read_of("", ROUTED), &rows, Some(BIN), Some(&pid), |d| {
        mailed(d, ME, 1, HA, 1);
        std::fs::remove_file(d.join(format!("state/tmux-cockpit/refs/{:032x}.txt", 1))).unwrap();
    });
    let why = format!(
        "the session's start note cannot list the mail: message {:032x} has no summary in refs/",
        1
    );
    assert_eq!((code, err), (Some(1), format!("cockpit-tui: hook: {why}\n")));
    assert_eq!(note_text(&out), format!("Cockpit, T: {RESUMED}"));
}

/// #2672: with no launcher named in COCKPIT_MSG, which agent-state exports, or an empty one, the
/// note cannot say where the mail is, and that is the verb's error.
#[test]
fn a_note_with_no_launcher_fails_the_verb() {
    let rows = [listed_row("%5", ROUTED, "t:5", "me")];
    let want = "cockpit-tui: hook: COCKPIT_MSG is not set, so the session's start note cannot name cockpit-msg\n";
    for (name, launcher) in [("note-launcher", None), ("note-launcher-empty", Some(""))] {
        let (code, out, err) = started_note(name, "resume", &read_of("", ROUTED), &rows, launcher, None, |_| ());
        assert_eq!((code, out.as_str(), err.as_str()), (Some(1), "", want), "{launcher:?}");
    }
}

/// #2672: the note follows the session plugin's switch as its stdout line does. Observed, the plugin
/// plans it and the dispatcher drops it; off, the plugin plans none. Mail waits, and nothing is
/// printed.
#[test]
fn an_observed_or_off_session_plugin_prints_no_note() {
    let p = format!(r#"{{"hook_event_name":"SessionStart","session_id":"{ROUTED}","cwd":"/","source":"resume"}}"#);
    let read = read_of("", ROUTED);
    let listing = [listed_row("%5", ROUTED, "t:5", "me"), listed_row("%1", UA, "t:1", "aa")].concat();
    let pid = new_pid();
    for switch in ["observe", "off"] {
        let more = [
            ("STUB_ROWS", "1"),
            ("COCKPIT_MSG", BIN),
            ("CLAUDE_PID", pid.as_str()),
            ("STUB_SESSION", switch),
        ];
        let at = |d: &Path| {
            std::fs::write(d.join("rows"), &listing).unwrap();
            mailed(d, ME, 1, HA, 1);
        };
        let name = format!("note-{switch}");
        let (code, out, err, _, _, _, _) = stated_out(&name, "session", &p, Some("%5"), "", "", &read, false, &more, at);
        assert_eq!((code, out.as_str(), err.as_str()), (Some(0), "", ""), "{switch}");
    }
}

/// #2672: an old shell's call, on the ABI before this one, is refused with 3 and nothing on
/// stdout, as a newer shell's is ([`another_abi_is_refused_with_3_and_no_stdout`]): neither goes silent.
#[test]
fn the_abi_before_this_one_is_refused_with_3_and_no_stdout() {
    let old = (ABI - 1).to_string();
    let (code, out, err) = bin(&["--abi", &old, "session"]);
    assert_eq!((code, out.as_str()), (Some(3), ""));
    assert!(err.contains(&format!("hook ABI {old} asked, this binary's is {ABI}")), "{err}");
}

/// #2398: the session plugin's pane writes ride the state's call, and a call tmux refuses fails the
/// verb with tmux's words, where each write was once dropped without a word.
#[test]
fn a_refused_session_write_fails_the_prompt_with_tmuxs_words() {
    let p = format!(r#"{{"hook_event_name":"UserPromptSubmit","session_id":"{ROUTED}","cwd":"/"}}"#);
    let (code, err, calls, _, _, _) = stated("prompt-refused", "session", &p, Some("%5"), "", "", WHOLE, true);
    let want = "cockpit-tui: hook: tmux refused the call: refused here\n";
    assert_eq!((code, err.as_str()), (Some(1), want));
    let write = calls.lines().nth(1).unwrap_or_default();
    assert!(write.starts_with("set-option -pqu -t %5 @cockpit_transcript "), "{calls}");
    assert!(write.contains(" ; set-option -p -t %5 @cockpit_dir_before "), "{calls}");
    assert!(write.contains(&format!("@cockpit_session {ROUTED} ;")), "{calls}");
}

/// #2112: a PreToolUse through `pre-tool` in a tmux pane writes the tool call's running with the
/// pane's own part, as agent-state's running wrote it, in the one call after the one read: the agent
/// view's mark unset when set, `@cockpit_fg` set when unset and refreshed inside the guard, and the
/// ask's key tested by the payload's agent (#1403).
#[test]
fn a_pre_tool_use_through_pre_tool_writes_running_with_the_own_part() {
    use cockpit_tui::panestate::{Caller, Req};
    let p = format!(r#"{{"hook_event_name":"PreToolUse","session_id":"{ROUTED}","agent_id":"a1","tool_name":"Read"}}"#);
    let (code, err, calls, _, _, _) = stated("pre-running", "pre-tool", &p, Some("%5"), "", "", "", false);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let pre = own_state(&calls, Req::PreTool(Caller::Agent("a1".into())));
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines, ["show-options", pre.as_str()], "{calls}");
    assert!(
        pre.starts_with("if-shell -F -t %5 #{@cockpit_agentview} set-option -pqu -t %5 @cockpit_agentview ; "),
        "{pre}"
    );
}

/// #2112, #1330, #1403: a PermissionRequest through `needs-input` in a tmux pane writes its ask,
/// the key `a1/Bash` and the text naming the command's program alone, then the pane's own part,
/// then needs-input with its stamp and `@cockpit_fg`'s refresh, in the one call after the one read,
/// where agent-state wrote the ask in a call of its own.
#[test]
fn a_permission_request_through_needs_input_writes_its_ask_and_state_in_one_call() {
    use cockpit_tui::panestate::{Ask, Caller, Req};
    let p = format!(
        r#"{{"hook_event_name":"PermissionRequest","session_id":"{ROUTED}","agent_id":"a1","tool_name":"Bash","tool_input":{{"command":"git -C /srv/secret push"}}}}"#
    );
    let (code, err, calls, line, _, _) = stated("ask-needs", "needs-input", &p, Some("%5"), "on", "", "", false);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let ask = Ask {
        caller: Caller::Agent("a1".into()),
        tool: "Bash".into(),
        text: "Bash: git".into(),
    };
    let asked = own_state(&calls, Req::Asked(Some(ask)));
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines, ["show-options", asked.as_str()], "{calls}");
    assert!(asked.starts_with("set-option -pq -t %5 @panestate_ask a1/Bash ; "), "{asked}");
    assert!(!calls.contains("secret"), "{calls}");
    let line = line.expect("a trace line");
    assert_eq!(line["event"], "PermissionRequest", "{line}");
    let want = serde_json::json!({"name": "pane-state", "effects": ["pane", "fleet", "board"], "dropped": []});
    assert_eq!((pane_state_entry(&line), &line["tmux_calls"]), (want, &serde_json::json!(2)));
}

/// #2112: a PermissionRequest's call that tmux refuses fails `needs-input` with tmux's words, where
/// agent-state dropped both its calls without a word.
#[test]
fn a_refused_permission_request_fails_with_tmuxs_words() {
    let p = format!(r#"{{"hook_event_name":"PermissionRequest","session_id":"{ROUTED}","tool_name":"Edit"}}"#);
    let (code, err, calls, _, _, _) = stated("ask-refused", "needs-input", &p, Some("%5"), "", "", "", true);
    let want = "cockpit-tui: hook: tmux refused the call: refused here\n";
    assert_eq!((code, err.as_str()), (Some(1), want));
    let write = calls.lines().nth(1).unwrap_or_default();
    assert!(write.starts_with("set-option -pq -t %5 @panestate_ask /Edit ; "), "{calls}");
}

/// #2112, #157, #1330, #1908: a Notification that asks, through `notify` in a tmux pane, writes its
/// text, the pane's own part and needs-input with its stamp and `@cockpit_fg`'s refresh, in the one
/// call after the one read, where agent-state read, wrote the text and wrote the state in three
/// calls. A permission_prompt on a pane that already waits with a text keeps it, and an
/// elicitation_dialog writes its own there. A text cut at 120 characters keeps a trailing `;` with
/// a backslash. The line names the Notification, pane-state's three scopes and two tmux calls.
#[test]
fn a_notice_through_notify_writes_its_text_and_needs_input_in_one_call() {
    use cockpit_tui::panestate::{Msg, Req};
    let p = |t: &str, m: &str| {
        format!(r#"{{"hook_event_name":"Notification","session_id":"{ROUTED}","notification_type":"{t}","message":"{m}"}}"#)
    };
    let long = format!("{};{}", "x".repeat(119), "y".repeat(10));
    let cut = format!("{};", "x".repeat(119));
    let asks = "Claude needs your permission to use Bash";
    let pane_state = serde_json::json!({"name": "pane-state", "effects": ["pane", "fleet", "board"], "dropped": []});
    for (name, t, m, read, msg) in [
        ("notice-set", "permission_prompt", asks, "%5\u{1f}0", Msg::Set(asks.into())),
        ("notice-kept", "permission_prompt", "x", "%5\u{1f}1", Msg::Kept),
        ("notice-dialog", "elicitation_dialog", "y", "%5\u{1f}1", Msg::Set("y".into())),
        ("notice-empty", "permission_prompt", "", "%5\u{1f}0", Msg::Unset),
        ("notice-cut", "permission_prompt", long.as_str(), "%5\u{1f}0", Msg::Set(cut.clone())),
    ] {
        let (code, err, calls, line, _, _) = stated(name, "notify", &p(t, m), Some("%5"), "on", "", read, false);
        assert_eq!((code, err.as_str()), (Some(0), ""), "{name}");
        let want = own_state(&calls, Req::Notice(msg));
        let lines: Vec<&str> = calls.lines().collect();
        assert_eq!(lines, ["show-options", want.as_str()], "{name}: {calls}");
        let line = line.expect("a trace line");
        assert_eq!(line["event"], "Notification", "{name}: {line}");
        assert_eq!(
            (pane_state_entry(&line), &line["tmux_calls"]),
            (pane_state.clone(), &serde_json::json!(2)),
            "{name}"
        );
        if name == "notice-cut" {
            assert!(calls.contains(&format!(" @panestate_msg {}\\; ; ", "x".repeat(119))), "{calls}");
        }
    }
}

/// The agent view's relay through `notify` from %5 (#174, #2112), by a stub tmux that answers the
/// one read with `read`, logs every other call on a line, and answers the poller slot's read, a
/// `show-options` with no pane read after it (#2608), with `status`'s record alone, as real tmux
/// always has global options to print, or fails it with `fail`. The board's path is `bin`, and a
/// poller start that runs a board under `/zz/late` is answered past the 2 s tmux gets (#2695). Its
/// exit, stderr and calls.
fn relayed(name: &str, payload: &str, read: &str, fail: bool, bin: &str) -> (Option<i32>, String, String) {
    let f = fixture(name);
    let d = f.0.display();
    let body = format!(
        "case $* in\n\
         show-options*display-message*)\n\
         echo show-options >> '{d}/calls'\n\
         printf 'status\\037on\\0371\\n'\n\
         {READS} ;;\n\
         show-options*)\n\
         echo slot-read >> '{d}/calls'\n\
         [ -z \"$STUB_FAIL\" ] || {{ echo 'no slot here' >&2; exit 1; }}\n\
         printf 'status\\037on\\0371\\n' ;;\n\
         run-shell*/zz/late*) printf '%s\\n' \"$*\" >> '{d}/calls'; sleep 3 ;;\n\
         *)\n\
         printf '%s\\n' \"$*\" >> '{d}/calls' ;;\n\
         esac\n"
    );
    let stub = f.0.join("stub-tmux");
    fake::stub_tmux(&stub, &body);
    let env = [
        ("COCKPIT_TMUX", stub.to_str().unwrap()),
        ("STUB_READ", read),
        ("STUB_PANE", "%5"),
        ("STUB_FAIL", if fail { "1" } else { "" }),
        ("TMUX", "/zz/default,1,0"),
        ("TMUX_PANE", "%5"),
        ("COCKPIT_TUI_BIN", bin),
    ];
    let state = f.0.join("state");
    let (code, _, err) = verb_said(&state, "notify", payload, &env);
    (code, err, std::fs::read_to_string(f.0.join("calls")).unwrap_or_default())
}

/// #174, #2112: the agent view's relayed types through `notify` in a tmux pane. agent_needs_input
/// writes its text, the view part and needs-input's call, with no own part, in the one call after
/// the one read, then reads the poller's slot and starts one for the default dir by the board's
/// path, as mark_agentview did. agent_completed writes the view part alone, then the start. With
/// `@cockpit_bg_poll` off agent_needs_input writes its text and needs-input alone, with no slot
/// read. A slot read tmux fails is the verb's error, said, after the state is written, where
/// poll --ensure exited 0. A start with no board to run (COCKPIT_TUI_BIN empty) is the same.
#[test]
fn a_relay_through_notify_marks_the_pane_writes_its_state_and_starts_the_poller() {
    use cockpit_tui::panestate::{Msg, Own, Req, own_call};
    let ask = format!(r#"{{"session_id":"{ROUTED}","notification_type":"agent_needs_input","message":"m1"}}"#);
    let done = format!(r#"{{"session_id":"{ROUTED}","notification_type":"agent_completed"}}"#);
    let since = |calls: &str| -> u64 {
        calls
            .split_once("@panestate_since ")
            .and_then(|(_, r)| r.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
            .unwrap_or_else(|| panic!("no stamp: {calls}"))
    };
    let call = |msg, view, n| own_call("%5", Req::Relayed { msg, view }, n, &Own::default(), Some(0)).join(" ");
    let start = |l: &str| l.starts_with("run-shell -b ") && l.contains("/zz/board") && l.contains("unset CLAUDE_CONFIG_DIR");
    let (code, err, calls) = relayed("relay-ask", &ask, "%5\u{1f}0\u{1f}", false, "/zz/board");
    assert_eq!((code, err.as_str()), (Some(0), ""), "{calls}");
    let lines: Vec<&str> = calls.lines().collect();
    let want = call(Some(Msg::Set("m1".into())), true, since(&calls));
    assert_eq!(lines[..3], ["show-options", want.as_str(), "slot-read"], "{calls}");
    assert!(lines.len() == 4 && start(lines[3]), "{calls}");
    assert!(!want.contains("@cockpit_job") && want.contains("@cockpit_agentview 1"), "{want}");
    let (code, err, calls) = relayed("relay-done", &done, "%5\u{1f}0\u{1f}5", false, "/zz/board");
    assert_eq!((code, err.as_str()), (Some(0), ""), "{calls}");
    let lines: Vec<&str> = calls.lines().collect();
    let want = call(None, true, 0);
    assert_eq!(lines[..3], ["show-options", want.as_str(), "slot-read"], "{calls}");
    assert!(lines.len() == 4 && start(lines[3]) && !want.contains("@panestate "), "{calls}");
    let (code, err, calls) = relayed("relay-off", &ask, "%5\u{1f}0\u{1f}off", false, "/zz/board");
    assert_eq!((code, err.as_str()), (Some(0), ""), "{calls}");
    let want = call(Some(Msg::Set("m1".into())), false, since(&calls));
    assert_eq!(calls.lines().collect::<Vec<_>>(), ["show-options", want.as_str()], "{calls}");
    let (code, err, calls) = relayed("relay-off-done", &done, "%5\u{1f}0\u{1f}off", false, "/zz/board");
    assert_eq!((code, err.as_str(), calls.as_str()), (Some(0), "", "show-options\n"));
    let (code, err, calls) = relayed("relay-fail", &ask, "%5\u{1f}0\u{1f}", true, "/zz/board");
    let why = "cockpit-tui: hook: the agent view's poller: cannot read @cockpit_poll_pid";
    assert!(code == Some(1) && err.starts_with(why), "{code:?} {err}");
    let lines: Vec<&str> = calls.lines().collect();
    let want = call(Some(Msg::Set("m1".into())), true, since(&calls));
    assert_eq!(lines, ["show-options", want.as_str(), "slot-read"], "{calls}");
    let (code, err, calls) = relayed("relay-nobin", &ask, "%5\u{1f}0\u{1f}", false, "");
    let why = "cockpit-tui: hook: the agent view's poller: cannot start a poller: COCKPIT_TUI_BIN names no board";
    assert!(code == Some(1) && err.starts_with(why), "{code:?} {err}");
    let lines: Vec<&str> = calls.lines().collect();
    let want = call(Some(Msg::Set("m1".into())), true, since(&calls));
    assert_eq!(lines, ["show-options", want.as_str(), "slot-read"], "{calls}");
}

/// #2695: a poller start whose run-shell tmux does not answer in 2 s may still start the poller:
/// the relay's verb says that after the poller's name, not that it did not start, and exits 1.
#[test]
fn a_relay_whose_poller_start_tmux_did_not_answer_says_it_may_still_start() {
    let ask = format!(r#"{{"session_id":"{ROUTED}","notification_type":"agent_needs_input","message":"m1"}}"#);
    let (code, err, calls) = relayed("relay-late", &ask, "%5\u{1f}0\u{1f}", false, "/zz/late/board");
    let why = "cockpit-tui: hook: the agent view's poller: tmux did not answer run-shell in 2 s; it may still do it";
    assert!(code == Some(1) && err.starts_with(why), "{code:?} {err}");
    assert!(calls.lines().any(|l| l.starts_with("run-shell -b ")), "{calls}");
}

/// #2112, #157, #1561: an idle_prompt through `notify` in a tmux pane, and a payload with no type
/// whose text is the idle one, write the idle call with the pane's own part, in the one call after
/// the one read, where agent-state wrote off in a call of its own.
#[test]
fn an_idle_through_notify_writes_idle_with_the_own_part_in_one_call() {
    use cockpit_tui::panestate::Req;
    let typed = format!(r#"{{"hook_event_name":"Notification","session_id":"{ROUTED}","notification_type":"idle_prompt"}}"#);
    let bare = format!(r#"{{"session_id":"{ROUTED}","message":"Claude is waiting for your input"}}"#);
    for (name, p) in [("idle-typed", typed), ("idle-text", bare)] {
        let (code, err, calls, _, _, _) = stated(name, "notify", &p, Some("%5"), "", "", "%5\u{1f}0", false);
        assert_eq!((code, err.as_str()), (Some(0), ""), "{name}");
        let want = own_state(&calls, Req::Idle);
        let lines: Vec<&str> = calls.lines().collect();
        assert_eq!(lines, ["show-options", want.as_str()], "{name}: {calls}");
    }
}

/// #157, #2112: a Notification of a type the plugin does not name, and one with no type whose text says neither, write
/// nothing after the one read and exit 0. A payload of another event fails with why before any
/// call, and a refused state call fails with tmux's words, where agent-state dropped it unsaid.
#[test]
fn notify_writes_nothing_for_another_type_and_says_another_event_or_a_refusal() {
    for (name, p) in [
        (
            "notify-other",
            r#"{"notification_type":"auth_success","message":"Claude needs your permission"}"#,
        ),
        ("notify-neither", r#"{"message":"unrelated"}"#),
    ] {
        let (code, err, calls, _, _, _) = stated(name, "notify", p, Some("%5"), "", "", "%5\u{1f}0", false);
        assert_eq!((code, err.as_str(), calls.as_str()), (Some(0), "", "show-options\n"), "{name}");
    }
    let p = r#"{"hook_event_name":"Stop","notification_type":"idle_prompt"}"#;
    let (code, err, calls, _, _, _) = stated("notify-stop", "notify", p, Some("%5"), "", "", "%5\u{1f}0", false);
    let why = "cockpit-tui: hook: the payload's hook_event_name is Stop, not Notification\n";
    assert_eq!((code, err.as_str(), calls.as_str()), (Some(1), why, ""));
    let p = r#"{"notification_type":"idle_prompt"}"#;
    let (code, err, _, _, _, _) = stated("notify-refused", "notify", p, Some("%5"), "", "", "%5\u{1f}0", true);
    let want = "cockpit-tui: hook: tmux refused the call: refused here\n";
    assert_eq!((code, err.as_str()), (Some(1), want));
}

/// #2112, #1331, #1604, #1704: a failed tool and a failed turn through `error` in a tmux pane. A
/// PostToolUseFailure writes PostToolUse's running with the own part, and the main thread's
/// StopFailure on its rate limit writes error with the own part and auto mode's account-auto with
/// limit, each in the one call after the one read, where agent-state made one call and no read. A
/// tool stopped with Esc and a subagent's StopFailure write nothing, a payload of neither event
/// fails with both names, and an empty one fails as naming no event (#2119).
#[test]
fn a_failed_tool_and_a_failed_turn_through_error_write_in_one_call() {
    use cockpit_tui::panestate::{Caller, Req};
    let tool = format!(
        r#"{{"hook_event_name":"PostToolUseFailure","session_id":"{ROUTED}","tool_name":"Bash","error":"Exit code 1","is_interrupt":false}}"#
    );
    let (code, err, calls, line, _, _) = stated("err-tool", "error", &tool, Some("%5"), "on", "", "", false);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let running = own_state(&calls, Req::PostTool(Caller::Main, "Bash".into()));
    assert_eq!(calls.lines().collect::<Vec<_>>(), ["show-options", running.as_str()], "{calls}");
    assert_eq!(line.expect("a trace line")["event"], "PostToolUseFailure");
    let turn = format!(r#"{{"hook_event_name":"StopFailure","session_id":"{ROUTED}","error":"rate_limit"}}"#);
    let (code, err, calls, _, _, _) = stated("err-turn", "error", &turn, Some("%5"), "", "", "", false);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let failed = own_state(&calls, Req::Failed(true));
    assert_eq!(calls.lines().collect::<Vec<_>>(), ["show-options", failed.as_str()], "{calls}");
    let auto = r#" ; if-shell -F -t %5 #{&&:#{@cockpit_switch},#{@cockpit_state_cmd}} run-shell -b "exec #{@cockpit_state_cmd} account-auto %5 limit""#;
    assert!(failed.ends_with(auto), "{failed}");
    let quiet = [
        (
            "err-esc",
            format!(r#"{{"hook_event_name":"PostToolUseFailure","session_id":"{ROUTED}","tool_name":"Bash","is_interrupt":true}}"#),
        ),
        (
            "err-agent",
            format!(r#"{{"hook_event_name":"StopFailure","session_id":"{ROUTED}","agent_id":"a1","error":"rate_limit"}}"#),
        ),
    ];
    for (name, p) in quiet {
        let (code, err, calls, _, _, _) = stated(name, "error", &p, Some("%5"), "", "", "", false);
        assert_eq!((code, err.as_str(), calls.as_str()), (Some(0), "", "show-options\n"), "{name}");
    }
    let f = fixture("err-other");
    let why = "cockpit-tui: hook: the payload's hook_event_name is Stop, not PostToolUseFailure or StopFailure\n";
    let stop = r#"{"session_id":"s1","hook_event_name":"Stop"}"#;
    assert_eq!(
        verb_said(&f.0.join("state"), "error", stop, &[]),
        (Some(1), String::new(), why.into())
    );
    let none = "cockpit-tui: hook: the payload names no hook_event_name\n";
    assert_eq!(
        verb_said(&f.0.join("state"), "error", "", &[]),
        (Some(1), String::new(), none.into()),
        "an empty payload names no event, and no event is guessed (#2119)"
    );
}

/// #2112, #310, #1561, #1604: a Stop through `sub-reconcile` in a tmux pane. With nothing in flight
/// that holds the pane it writes done with the pane's own part, then auto mode's account-auto with
/// no limit. With a shell in flight it writes only the counts, with no own part and no state. Each
/// is the one call after the one read, where agent-state done made a call of its own.
#[test]
fn a_stop_through_sub_reconcile_writes_done_or_its_counts_in_one_call() {
    use cockpit_tui::panestate::{Req, request_call};
    let stop = |tasks: &str| format!(r#"{{"hook_event_name":"Stop","session_id":"{ROUTED}","background_tasks":[{tasks}]}}"#);
    let (code, err, calls, line, _, _) = stated("stop-done", "sub-reconcile", &stop(""), Some("%5"), "on", "", "", false);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(
        (lines.len(), lines[0], lines[2]),
        (3, "show-options", heal_list().as_str()),
        "{calls}"
    );
    let done = own_state(&calls, Req::Stopped);
    assert!(lines[1].ends_with(&done), "{calls}");
    let auto =
        r#" ; if-shell -F -t %5 #{&&:#{@cockpit_switch},#{@cockpit_state_cmd}} run-shell -b "exec #{@cockpit_state_cmd} account-auto %5""#;
    assert!(done.ends_with(auto), "{done}");
    assert_eq!(line.expect("a trace line")["event"], "Stop");
    let shell = stop(r#"{"id":"b1","type":"shell","status":"running"}"#);
    let (code, err, calls, _, _, _) = stated("stop-held", "sub-reconcile", &shell, Some("%5"), "", "", "", false);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(
        (lines.len(), lines[0], lines[2]),
        (3, "show-options", heal_list().as_str()),
        "{calls}"
    );
    assert!(
        lines[1].ends_with(&request_call("%5", Req::Held(0, 1, "b1".into()), None, None).join(" ")),
        "{calls}"
    );
    assert!(!calls.contains("@cockpit_fg") && !calls.contains("@panestate "), "{calls}");
}

/// #2112: a Stop of [`ROUTED`] through `sub-reconcile` in pane %5, with `tasks` in flight, whose
/// review-gate read answers `review` after the pane's id, and, when `delta` is some, a tmux-review
/// stand-in in COCKPIT_TMUX_REVIEW that runs `delta`, a shell body. With none the variable is
/// unset. It gives the exit, stderr, the calls logged and whether the stand-in ran.
fn reviewed(name: &str, tasks: &str, review: &str, delta: Option<&str>) -> (Option<i32>, String, String, bool) {
    let (code, err, calls, ran, _) = reviewed_with(name, tasks, review, delta, "", false);
    (code, err, calls, ran)
}

/// [`reviewed`] with `@cockpit_trace` `trace` and, under `refuse`, each write call refused
/// ([`stated`]), and the one trace line too.
#[allow(clippy::type_complexity)]
fn reviewed_with(
    name: &str,
    tasks: &str,
    review: &str,
    delta: Option<&str>,
    trace: &str,
    refuse: bool,
) -> (Option<i32>, String, String, bool, Option<serde_json::Value>) {
    let f = fixture(&format!("{name}-delta"));
    let (tool, ran) = (f.0.join("tmux-review"), f.0.join("ran"));
    if let Some(body) = delta {
        fake::write_exec(&tool, &format!("#!/bin/sh\n: > '{}'\n{body}\n", ran.display()));
    }
    let p = format!(r#"{{"hook_event_name":"Stop","session_id":"{ROUTED}","background_tasks":[{tasks}]}}"#);
    let (said, path) = (format!("%5\u{1f}{review}"), tool.display().to_string());
    let mut more = vec![("STUB_REVIEW", said.as_str())];
    if delta.is_some() {
        more.push(("COCKPIT_TMUX_REVIEW", path.as_str()));
    }
    let (code, err, calls, line, _, _) = stated_with(name, "sub-reconcile", &p, Some("%5"), trace, "", "", refuse, &more);
    (code, err, calls, ran.exists(), line)
}

/// #2112, #315, #944, #960: the review-gate plugin keeps the ◆ at a Stop under `sub-reconcile`,
/// after the one read. A dirty tree sets it, then done, in plugin order in one call, and the
/// recount follows in a call of its own, as two sums' tails in one command pass the 16384 bytes
/// tmux's client takes. The trace line counts the three calls. A clean tree with the mark unsets it
/// the same way. No change writes done alone. A held Stop runs no tmux-review and writes no mark. When tmux refuses the first call, the verb fails with its words
/// and sends no recount.
#[test]
fn a_stop_writes_the_mark_and_done_then_the_recount_in_a_call_of_its_own() {
    use cockpit_tui::panestate::{Req, recount_call, request_call};
    let recount = recount_call("%5").join(" ");
    let one = |calls: &str| -> String {
        let lines: Vec<&str> = calls.lines().collect();
        assert_eq!(
            (lines.len(), lines[0], lines[2]),
            (3, "show-options", heal_list().as_str()),
            "{calls}"
        );
        lines[1].to_string()
    };
    let two = |calls: &str| -> (String, String) {
        let lines: Vec<&str> = calls.lines().collect();
        assert_eq!(
            (lines.len(), lines[0], lines[3]),
            (4, "show-options", heal_list().as_str()),
            "{calls}"
        );
        (lines[1].to_string(), lines[2].to_string())
    };
    let (code, err, calls, ran, line) = reviewed_with("rg-dirty", "", "\u{1f}\u{1f}", Some("exit 0"), "on", false);
    assert_eq!((code, err.as_str(), ran), (Some(0), "", true));
    let done = own_state(&calls, Req::Stopped);
    assert_eq!(two(&calls), (format!("{PENDING} ; {done}"), recount.clone()));
    assert_eq!(line.expect("a trace line")["tmux_calls"], serde_json::json!(3));
    let (code, err, calls, _) = reviewed("rg-clean", "", "pending\u{1f}\u{1f}", Some("exit 1"));
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let done = own_state(&calls, Req::Stopped);
    let unset = "set-option -pqu -t %5 @cockpit_review ; set-option -pqu -t %5 @cockpit_review";
    assert_eq!(two(&calls), (format!("{unset} ; {done}"), recount));
    let (code, err, calls, ran, _) = reviewed_with("rg-refused", "", "\u{1f}\u{1f}", Some("exit 0"), "", true);
    assert_eq!(
        (code, err.as_str(), ran),
        (Some(1), "cockpit-tui: hook: tmux refused the call: refused here\n", true)
    );
    let done = own_state(&calls, Req::Stopped);
    assert_eq!(one(&calls), format!("{PENDING} ; {done}"));
    let (code, _, calls, _) = reviewed("rg-same", "", "pending\u{1f}\u{1f}", Some("exit 0"));
    assert_eq!((code, one(&calls)), (Some(0), own_state(&calls, Req::Stopped)));
    let shell = r#"{"id":"b1","type":"shell","status":"running"}"#;
    let (code, _, calls, ran) = reviewed("rg-held", shell, "pending\u{1f}x\u{1f}", Some("exit 1"));
    assert_eq!((code, ran), (Some(0), false));
    assert_eq!(one(&calls), request_call("%5", Req::Held(0, 1, "b1".into()), None, None).join(" "));
}

/// #2112: a Stop of [`ROUTED`] through `sub-reconcile` in pane %5 with a dirty tree, `extra` after
/// its members, whose review-gate read answers `queued` for `@cockpit_review_queued` and whose
/// drain the stand-in answers by `STUB_QUEUED` ([`stated_out`]), with `more` set too and `at` run
/// on the fixture's folder first. It gives the exit, stdout, stderr, the calls logged and whether the
/// delta ran.
fn drained(
    name: &str,
    extra: &str,
    queued: &str,
    more: &[(&str, &str)],
    at: impl FnOnce(&Path),
) -> (Option<i32>, String, String, String, bool) {
    let f = fixture(&format!("{name}-delta"));
    let (tool, ran) = (f.0.join("tmux-review"), f.0.join("ran"));
    fake::write_exec(&tool, &format!("#!/bin/sh\n: > '{}'\nexit 0\n", ran.display()));
    let p = format!(r#"{{"hook_event_name":"Stop","session_id":"{ROUTED}","background_tasks":[]{extra}}}"#);
    let (said, path) = (format!("%5\u{1f}\u{1f}\u{1f}{queued}"), tool.display().to_string());
    let mut env = vec![("STUB_REVIEW", said.as_str()), ("COCKPIT_TMUX_REVIEW", path.as_str())];
    env.extend(more.iter().copied());
    let (code, out, err, calls, ..) = stated_out(name, "sub-reconcile", &p, Some("%5"), "", "", "", false, &env, at);
    (code, out, err, calls, ran.exists())
}

/// review-gate's write of pending on %5: the mark set twice with -q (#2774).
const PENDING: &str = "set-option -pq -t %5 @cockpit_review pending ; set-option -pq -t %5 @cockpit_review pending";

/// The start of the drain's take on %5, up to its pid ([`drained`]), as review-gate makes it (#2817).
const DRAIN: &str = "if-shell -F -t %5 #{?#{==:#{@cockpit_review_queued},cockpit-review-5},1,0} set-option -pq -t %5 @cockpit_review_queued cockpit-review-5-drain-";

/// The start of the drain's release on %5, up to its pid (#2817).
const RELEASE: &str = "delete-buffer -b cockpit-review-5-drain-";

/// #2112, #2817: a review queued for the pane is taken in one tmux call after the one read and
/// released in the next, the real verb prints it on stdout as the Stop's additionalContext, the one
/// line a plugin planned, and the pane ends running: done in the state call, then running in a call
/// of its own, as two state calls' tails in one command pass tmux's 16384 bytes. No delta runs and
/// no mark is written.
#[test]
fn a_queued_review_is_taken_and_released_then_done_and_running() {
    use cockpit_tui::panestate::{Req, request_call};
    let more = [("STUB_QUEUED", "look at x\n\n")];
    let (code, out, err, calls, ran) = drained("rq-handed", "", "cockpit-review-5", &more, |_| ());
    assert_eq!((code, err.as_str(), ran), (Some(0), "", false));
    assert_eq!(
        out,
        "{\"hookSpecificOutput\":{\"hookEventName\":\"Stop\",\"additionalContext\":\"look at x\"}}\n"
    );
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(
        (lines.len(), lines[0], lines[5]),
        (6, "show-options", heal_list().as_str()),
        "{calls}"
    );
    assert!(lines[1].starts_with(DRAIN) && lines[2].starts_with(RELEASE), "{calls}");
    let n: u64 = calls
        .split_once("@cockpit_fg ")
        .and_then(|(_, rest)| rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .expect("the call writes @cockpit_fg's second");
    let running = request_call("%5", Req::Running, Some(n), Some(0)).join(" ");
    assert_eq!((lines[3], lines[4]), (own_state(&calls, Req::Stopped).as_str(), running.as_str()));
    assert!(!calls.contains("set-option -pq -t %5 @cockpit_review "), "no mark written: {calls}");
}

/// #2719: a done whose report tmux cut whole (the stand-in answers done's call with an empty line,
/// `STUB_DONECUT`) ends no list: the handed-over running is still sent in its call of its own, then
/// the heal's list, as no poller woke (#2711), and the verb fails with the report's words.
#[test]
fn a_done_whose_report_is_cut_still_sends_the_lone_running() {
    use cockpit_tui::panestate::{Req, request_call};
    let more = [("STUB_QUEUED", "look at x\n\n"), ("STUB_DONECUT", "1")];
    let (code, _, err, calls, _) = drained("rq-donecut", "", "cockpit-review-5", &more, |_| ());
    let lines: Vec<&str> = calls.lines().collect();
    let n: u64 = calls
        .split_once("@cockpit_fg ")
        .and_then(|(_, rest)| rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .expect("the call writes @cockpit_fg's second");
    let running = request_call("%5", Req::Running, Some(n), Some(0)).join(" ");
    assert_eq!(
        (code, lines.len(), lines[4], lines[5]),
        (Some(1), 6, running.as_str(), heal_list().as_str()),
        "{calls}"
    );
    assert!(err.contains("tmux cut the state write of %5 and its report"), "{err}");
}

/// #2719: a done whose mark tmux cut is sent again, and when tmux refuses that resend
/// (`STUB_DONECUT` refuse) the list goes on: the handed-over running is still sent in its call of
/// its own, then the heal's list, as no poller woke (#2711), and the verb fails with tmux's words.
#[test]
fn a_refused_resend_still_sends_the_lone_running() {
    use cockpit_tui::panestate::{Req, request_call};
    let more = [("STUB_QUEUED", "look at x\n\n"), ("STUB_DONECUT", "refuse")];
    let (code, _, err, calls, _) = drained("rq-resend-refused", "", "cockpit-review-5", &more, |_| ());
    let lines: Vec<&str> = calls.lines().collect();
    let n: u64 = calls
        .split_once("@cockpit_fg ")
        .and_then(|(_, rest)| rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .expect("the call writes @cockpit_fg's second");
    let running = request_call("%5", Req::Running, Some(n), Some(0)).join(" ");
    assert_eq!(
        (code, lines.len(), lines[5], lines[6]),
        (Some(1), 7, running.as_str(), heal_list().as_str()),
        "{calls}"
    );
    assert!(err.contains("refused here"), "{err}");
}

/// #2112: a review whose buffer is gone, and an option that names another buffer, are said lost by
/// the pane's id, with why tmux gave no label, and the ◆ runs as with nothing queued: the mark set,
/// then done, and the verb exits 1 once the writes are made. With the mark already set the line is
/// still said, with no pane write planned.
#[test]
fn a_lost_or_foreign_review_is_said_and_the_stop_flags_the_diamond() {
    use cockpit_tui::panestate::Req;
    let who = "%5 (tmux has no such pane or did not answer)";
    let lost = |name: &str| format!("cockpit-tui: hook: the review queued for {who} is lost: tmux holds no buffer {name} for this pane\n");
    let set = |calls: &str| format!("{PENDING} ; {}", own_state(calls, Req::Stopped));
    let (code, out, err, calls, ran) = drained("rq-lost", "", "cockpit-review-5", &[("STUB_QUEUED", "fail")], |_| ());
    assert_eq!((code, out.as_str(), err, ran), (Some(1), "", lost("cockpit-review-5"), true));
    assert!(calls.lines().nth(1).is_some_and(|l| l.starts_with(DRAIN)), "{calls}");
    assert!(calls.lines().any(|l| l == set(&calls)), "{calls}");
    let (code, out, err, calls, ran) = drained("rq-foreign", "", "x ; kill-server", &[("STUB_QUEUED", "foreign")], |_| ());
    assert_eq!((code, out.as_str(), err, ran), (Some(1), "", lost("x ; kill-server"), true));
    assert!(!calls.contains("x ; kill-server"), "the value is in no command: {calls}");
    assert!(calls.lines().any(|l| l == set(&calls)), "{calls}");
    let p = format!(r#"{{"hook_event_name":"Stop","session_id":"{ROUTED}","background_tasks":[]}}"#);
    let f = fixture("rq-lost-same-delta");
    let tool = f.0.join("tmux-review");
    fake::write_exec(&tool, "#!/bin/sh\nexit 0\n");
    let path = tool.display().to_string();
    let env = [
        ("STUB_REVIEW", "%5\u{1f}pending\u{1f}\u{1f}cockpit-review-5"),
        ("STUB_QUEUED", "fail"),
        ("COCKPIT_TMUX_REVIEW", path.as_str()),
    ];
    let (code, out, err, calls, ..) = stated_out("rq-lost-same", "sub-reconcile", &p, Some("%5"), "", "", "", false, &env, |_| ());
    assert_eq!((code, out.as_str(), err), (Some(1), "", lost("cockpit-review-5")));
    let tail: Vec<&str> = calls.lines().rev().take(2).collect();
    assert_eq!(tail, [heal_list().as_str(), own_state(&calls, Req::Stopped).as_str()], "{calls}");
}

/// #2112, #2817: a take tmux does not answer says the review waits for the next Stop, with nothing
/// written: no release, no mark, no delta, and the option left for the next Stop. The verb exits 1
/// after done.
#[test]
fn a_drain_tmux_cannot_reach_is_said_and_writes_nothing() {
    use cockpit_tui::panestate::Req;
    let (code, out, err, calls, ran) = drained("rq-hang", "", "cockpit-review-5", &[("STUB_QUEUED", "hang")], |_| ());
    let why = "cockpit-tui: hook: the review queued for %5 (tmux has no such pane or did not answer) waits for the next Stop: tmux did not answer in 2 s\n";
    assert_eq!((code, out.as_str(), err.as_str(), ran), (Some(1), "", why, false));
    let tail: Vec<&str> = calls.lines().rev().take(2).collect();
    assert_eq!(tail, [heal_list().as_str(), own_state(&calls, Req::Stopped).as_str()], "{calls}");
    assert!(!calls.contains("@cockpit_review ") && !calls.contains(RELEASE), "{calls}");
}

/// The key of %5 on the stand-in's server, /zz/default (`review::key`, #88).
const KEY: &str = "_.zz_.default-5";

/// review/ made private in the state folder under `dir`, a fixture's, as the hook makes it.
fn review_dir(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let d = dir.join("state/tmux-cockpit/review");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
    d
}

/// #52, #2112: a concession ends the turn on stdout with its line and is removed. A review queued
/// stays armed, with no drain call, and the ◆ still runs.
#[test]
fn a_concession_ends_the_turn_and_is_removed() {
    let at = |d: &Path| std::fs::write(review_dir(d).join(format!("concede-{KEY}")), "a rule blocks it\n").unwrap();
    let (code, out, err, calls, ran) = drained("rq-concede", "", "cockpit-review-5", &[], at);
    assert_eq!((code, err.as_str(), ran), (Some(0), "", true));
    assert_eq!(
        out,
        "{\"continue\":false,\"stopReason\":\"cockpit: the agent conceded the goal: a rule blocks it\"}\n"
    );
    assert!(!calls.contains(DRAIN), "{calls}");
    assert!(calls.contains("@cockpit_review pending"), "{calls}");
}

/// #52, #2112: a Stop sent back counts in review/, by the cap `@cockpit_rewake_cap` the one read
/// gives, and at the cap ends the turn on stdout and makes no drain call, so a queued review stays
/// armed. Under the cap it counts and drains.
#[test]
fn the_rewake_cap_ends_a_chain_at_its_count_and_keeps_the_review_armed() {
    let active = r#","stop_hook_active":true"#;
    let (code, out, _, calls, _) = drained("rq-count", active, "cockpit-review-5", &[("STUB_CAP", "2")], |_| ());
    assert_eq!((code, out.as_str()), (Some(0), ""));
    assert!(calls.contains(DRAIN), "under the cap it drains: {calls}");
    let at = |d: &Path| std::fs::write(review_dir(d).join(format!("loop-{KEY}")), "1").unwrap();
    let (code, out, err, calls, ran) = drained("rq-capped", active, "cockpit-review-5", &[("STUB_CAP", "2")], at);
    assert_eq!((code, err.as_str(), ran), (Some(0), "", true));
    let why = "cockpit: 2 stop-hook rewakes in one turn (@cockpit_rewake_cap 2); /goal clear ends the goal, a new prompt resumes it";
    assert_eq!(out, format!("{{\"continue\":false,\"stopReason\":\"{why}\"}}\n"));
    assert!(!calls.contains(DRAIN), "{calls}");
}

/// #2112: an observed review-gate makes no drain call and prints nothing, as it may write
/// nothing, and the verb exits 0.
#[test]
fn an_observed_review_gate_makes_no_drain_call() {
    let more = [("STUB_RG", "observe"), ("STUB_QUEUED", "look at x")];
    let (code, out, err, calls, _) = drained("rq-observed", "", "cockpit-review-5", &more, |_| ());
    assert_eq!((code, out.as_str(), err.as_str()), (Some(0), "", ""));
    assert!(!calls.contains(DRAIN), "{calls}");
}

/// #1992, #2112: a walk to the claude above the hook that cannot read that claude's environment,
/// here a stand-in named claude whose environment passes the 1 MiB the walk reads, fails
/// sub-reconcile with why, and review-gate's concession still ends the turn on stdout first and is
/// removed. The one read is the only tmux call: no drain and no state call.
#[test]
fn a_faulted_walk_still_runs_the_concession_and_exits_1_with_why() {
    let f = fixture("rq-faulted");
    let d = f.0.display();
    let body = format!("printf '%s\\n' \"$1\" >> '{d}/calls'\ncase $1 in show-options) printf 'status\\037on\\0371\\n'; {READS} ;; esac\n");
    // not named tmux: under TMUX the test guard refuses a program named tmux with no -L or -S
    let stub = f.0.join("stub-tmux");
    fake::stub_tmux(&stub, &body);
    let claude = f.0.join("claude");
    fake::copy_exec(Path::new("/bin/sh"), &claude);
    let conceded = review_dir(&f.0).join(format!("concede-{KEY}"));
    std::fs::write(&conceded, "a rule blocks it\n").unwrap();
    let mut c = Command::new(&claude);
    c.args([
        "-c",
        "\"$0\" hook --abi \"$1\" sub-reconcile; exit $?",
        env!("CARGO_BIN_EXE_cockpit-tui"),
        &ABI.to_string(),
    ])
    .env("XDG_STATE_HOME", f.0.join("state"))
    .env_remove("CLAUDE_CONFIG_DIR")
    .env_remove("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB")
    .env_remove("COCKPIT_TMUX_REVIEW")
    .env("COCKPIT_TMUX", &stub)
    .env("TMUX", "/zz/default,1,0")
    .env("TMUX_PANE", "%5")
    .env("STUB_PANE", "%5")
    .env("STUB_REVIEW", "%5\u{1f}\u{1f}\u{1f}cockpit-review-5")
    .env("STUB_READ", "");
    for i in 0..10 {
        c.env(format!("ZZ_BIG{i}"), "x".repeat(110_000));
    }
    let mut c = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let p = format!(r#"{{"hook_event_name":"Stop","session_id":"{ROUTED}","background_tasks":[]}}"#);
    c.stdin.take().unwrap().write_all(format!("{p}\n").as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(
        err.starts_with("cockpit-tui: hook: cannot read the environment of claude "),
        "{err}"
    );
    assert_eq!(
        out,
        "{\"continue\":false,\"stopReason\":\"cockpit: the agent conceded the goal: a rule blocks it\"}\n"
    );
    assert_eq!(std::fs::read_to_string(f.0.join("calls")).unwrap_or_default(), "show-options\n");
    assert!(!conceded.exists(), "the concession is removed");
}

/// #1992, #2112: a walk that faults runs review-gate's concession for sub-reconcile alone. Another
/// sub verb, here sub-stop with a SubagentStop payload, fails with why and nothing more: no arm
/// types its payload as a Stop, a concession waiting for the pane stays, and stdout is empty.
#[test]
fn a_faulted_walk_runs_no_arm_for_another_sub_verb() {
    let f = fixture("rq-faulted-sub");
    let d = f.0.display();
    let body = format!("printf '%s\\n' \"$1\" >> '{d}/calls'\ncase $1 in show-options) printf 'status\\037on\\0371\\n'; {READS} ;; esac\n");
    // not named tmux: under TMUX the test guard refuses a program named tmux with no -L or -S
    let stub = f.0.join("stub-tmux");
    fake::stub_tmux(&stub, &body);
    let claude = f.0.join("claude");
    fake::copy_exec(Path::new("/bin/sh"), &claude);
    let conceded = review_dir(&f.0).join(format!("concede-{KEY}"));
    std::fs::write(&conceded, "a rule blocks it\n").unwrap();
    let mut c = Command::new(&claude);
    c.args([
        "-c",
        "\"$0\" hook --abi \"$1\" sub-stop; exit $?",
        env!("CARGO_BIN_EXE_cockpit-tui"),
        &ABI.to_string(),
    ])
    .env("XDG_STATE_HOME", f.0.join("state"))
    .env_remove("CLAUDE_CONFIG_DIR")
    .env_remove("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB")
    .env_remove("COCKPIT_TMUX_REVIEW")
    .env("COCKPIT_TMUX", &stub)
    .env("TMUX", "/zz/default,1,0")
    .env("TMUX_PANE", "%5")
    .env("STUB_PANE", "%5")
    .env("STUB_REVIEW", "%5\u{1f}\u{1f}\u{1f}cockpit-review-5")
    .env("STUB_READ", "");
    for i in 0..10 {
        c.env(format!("ZZ_BIG{i}"), "x".repeat(110_000));
    }
    let mut c = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let p = format!(r#"{{"hook_event_name":"SubagentStop","session_id":"{ROUTED}","agent_id":"a1"}}"#);
    c.stdin.take().unwrap().write_all(format!("{p}\n").as_bytes()).unwrap();
    let o = c.wait_with_output().unwrap();
    let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(
        err.starts_with("cockpit-tui: hook: cannot read the environment of claude ") && !err.contains("; ") && err.lines().count() == 1,
        "{err}"
    );
    assert_eq!(out, "");
    assert!(conceded.exists(), "no concession ran");
}

/// #960, #1312, #1407, #2112: a tmux-review that cannot tell keeps the mark and writes its reason
/// and the verb says a new one with the pane's label, or its id and why tmux gave none, and exits
/// 1 once the writes are made. The same reason is neither written nor said again. A tmux-review
/// past its bound, one that refuses with a line
/// and an unset or empty COCKPIT_TMUX_REVIEW each name why.
#[test]
fn a_tmux_review_that_cannot_tell_writes_its_reason_and_says_a_new_one() {
    use cockpit_tui::panestate::Req;
    // the line before the heal's pane list, which comes last
    let last = |calls: &str| {
        assert_eq!(calls.lines().last(), Some(heal_list().as_str()), "{calls}");
        calls.lines().rev().nth(1).unwrap_or_default().to_string()
    };
    let said = |why: &str| format!("cockpit-tui: hook: the ◆ of %5 (tmux has no such pane or did not answer) cannot be updated: {why}\n");
    let (code, err, calls, _) = reviewed("rg-why", "", "pending\u{1f}\u{1f}", Some("exit 2"));
    assert_eq!((code, err), (Some(1), said("the diff cannot be read")));
    let done = own_state(&calls, Req::Stopped);
    assert_eq!(
        last(&calls),
        format!("set-option -pq -t %5 @cockpit_review_err the diff cannot be read ; {done}")
    );
    let same = "pending\u{1f}the diff cannot be read\u{1f}";
    let (code, err, calls, _) = reviewed("rg-same-why", "", same, Some("exit 2"));
    assert_eq!((code, err.as_str(), calls.lines().count()), (Some(0), "", 3));
    assert_eq!(last(&calls), own_state(&calls, Req::Stopped));
    let (code, err, _, _) = reviewed("rg-slow", "", "pending\u{1f}\u{1f}", Some("sleep 10"));
    assert_eq!((code, err), (Some(1), said("tmux-review gave no answer in 4 s")));
    let refused = "echo 'cockpit: no board' >&2; exit 5";
    let (code, err, _, _) = reviewed("rg-five", "", "pending\u{1f}\u{1f}", Some(refused));
    assert_eq!((code, err), (Some(1), said("tmux-review cannot run (exit 5): cockpit: no board")));
    let (code, err, _, _) = reviewed("rg-unset", "", "pending\u{1f}\u{1f}", None);
    assert_eq!(
        (code, err),
        (Some(1), said("tmux-review cannot run: COCKPIT_TMUX_REVIEW is not set"))
    );
    let p = format!(r#"{{"hook_event_name":"Stop","session_id":"{ROUTED}","background_tasks":[]}}"#);
    let env = [("STUB_REVIEW", "%5\u{1f}pending\u{1f}\u{1f}"), ("COCKPIT_TMUX_REVIEW", "")];
    let (code, err, ..) = stated_with("rg-empty", "sub-reconcile", &p, Some("%5"), "", "", "", false, &env);
    assert_eq!(
        (code, err),
        (Some(1), said("tmux-review cannot run: COCKPIT_TMUX_REVIEW is not set")),
        "an empty COCKPIT_TMUX_REVIEW is none"
    );
}

/// #2112, #1658: a PostToolUse whose `tool_input` breaks, rather than being cut, reads as one with
/// no `tool_input`, the walk's rule for every verb since #1621 (the "garbage" payloads above) and
/// ruling 4 on #2119. `post-tool` exits 0 and writes the tool call's running, and the writes
/// plugin lists no file, so the file flags every pane on its tree.
#[test]
fn a_post_tool_use_whose_tool_input_breaks_writes_running_and_lists_no_file() {
    use cockpit_tui::panestate::{Caller, Req};
    let p = format!(
        r#"{{"hook_event_name":"PostToolUse","session_id":"{ROUTED}","tool_name":"Edit","tool_input":{{"file_path":"/w/f","old_string":"a"b"}}}}"#
    );
    let (code, err, calls, _, _, writes) = stated("post-broken", "post-tool", &p, Some("%5"), "", "", "", false);
    assert_eq!((code, err.as_str(), writes.as_str()), (Some(0), "", ""));
    let post = own_state(&calls, Req::PostTool(Caller::Main, "Edit".into()));
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines, ["show-options", post.as_str()], "{calls}");
}

/// #2112, #1658: a PostToolUse of Edit through `post-tool` in a tmux pane lists its file in the
/// session's list, the call's microsecond and the path, and writes the tool call's running with the
/// pane's own part in the one call after the one read.
#[test]
fn a_post_tool_use_edit_through_post_tool_lists_its_file_and_writes_running_with_the_own_part() {
    use cockpit_tui::panestate::{Caller, Req};
    let p = format!(
        r#"{{"hook_event_name":"PostToolUse","session_id":"{ROUTED}","tool_name":"Edit","tool_input":{{"file_path":"/w/f","old_string":"a","new_string":"b"}}}}"#
    );
    let (code, err, calls, _, _, writes) = stated("post-running", "post-tool", &p, Some("%5"), "", "", "", false);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let post = own_state(&calls, Req::PostTool(Caller::Main, "Edit".into()));
    let lines: Vec<&str> = calls.lines().collect();
    assert_eq!(lines, ["show-options", post.as_str()], "{calls}");
    assert!(
        post.starts_with("if-shell -F -t %5 #{@cockpit_agentview} set-option -pqu -t %5 @cockpit_agentview ; "),
        "{post}"
    );
    let (us, path) = writes.trim_end_matches('\n').split_once('\t').unwrap_or_default();
    assert!(
        us.len() >= 16 && us.bytes().all(|b| b.is_ascii_digit()) && path == "/w/f",
        "{writes:?}"
    );
}
