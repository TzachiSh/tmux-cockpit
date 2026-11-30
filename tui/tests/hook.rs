//! `cockpit-tui hook` (epic #1618): `--abi` and the closed exit set (#1620), and the `sub-*`
//! verbs read back by the board's reader (#1621). A hook's exit 2 blocks Claude Code on
//! PreToolUse, UserPromptSubmit and Stop, so no outcome may map to it. The `sub-*` rows touch no
//! tmux. The `acct-note` and `accounts` rows (#1603) run a stub tmux. Each row writes only under a
//! fixture dir of its own.
mod fake;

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
    verb_on(state, v, payload, &[])
}

/// [`verb`], with `env` set for the binary too.
fn verb_on(state: &Path, v: &str, payload: &str, env: &[(&str, &str)]) -> (Option<i32>, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["hook", "--abi", &ABI.to_string(), v])
        .env("XDG_STATE_HOME", state)
        .envs(env.iter().copied())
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

/// #1603: a home with the account dir `.claude-2` and a stub tmux, not named tmux so no guard takes
/// it for the caller's: `display-message` prints pane %5's FIELDS row, marked by the hooks, its
/// `@cockpit_cfg` that dir and its `@cockpit_cfg_unseen` `unseen`, and `show-option` prints
/// `@cockpit_accounts` as `p2=<that dir>`. The env for the binary: `COCKPIT_TMUX` and `HOME`.
fn acct_rig(f: &Fix, unseen: &str) -> [(&'static str, String); 2] {
    let dir = f.0.join(".claude-2");
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = dir.display().to_string();
    let mut row = vec![""; cockpit_tui::data::FIELDS_N];
    (row[0], row[4], row[22], row[23]) = ("%5", "idle", cfg.as_str(), unseen);
    std::fs::write(f.0.join("row"), row.join("\u{1f}") + "\n").unwrap();
    std::fs::write(f.0.join("accounts"), format!("p2={cfg}\n")).unwrap();
    let d = f.0.display();
    let body = format!("case \"$1\" in\ndisplay-message) cat '{d}/row' ;;\nshow-option) cat '{d}/accounts' ;;\nesac\n");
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
    let kept = std::fs::read_to_string(state.join("tmux-cockpit/accounts/p2"));
    assert_eq!(kept.ok(), Some(format!("{r}\n")));
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .arg("accounts")
        .env("XDG_STATE_HOME", &state)
        .envs(env.iter().copied())
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.starts_with("p2  5h 60% ") && out.contains(" · 7d 88% "), "{out}");
}

#[test]
fn acct_note_keeps_no_older_reading_over_a_fuller_one() {
    let f = fixture("acct-older");
    let state = f.0.join("state");
    let env = acct_rig(&f, "");
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let (full, older) = (reading_at(now, 100), reading_at(now, 40));
    let kept = state.join("tmux-cockpit/accounts/p2");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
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

#[test]
fn accounts_says_why_when_it_lists_none() {
    let f = fixture("acct-none");
    let env = acct_rig(&f, "");
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let listed = std::fs::read_to_string(f.0.join("accounts")).unwrap();
    let state = f.0.join("state");
    // `list` in the option, None for a show-option that fails; no `state`: no state folder at all
    let run = |list: Option<&str>, args: &[&str], state: Option<&Path>| {
        match list {
            Some(l) => std::fs::write(f.0.join("accounts"), l).unwrap(),
            None => std::fs::remove_file(f.0.join("accounts")).unwrap(),
        }
        let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
        c.arg("accounts").args(args).envs(env.iter().copied());
        match state {
            Some(s) => c.env("XDG_STATE_HOME", s),
            None => c.env_remove("XDG_STATE_HOME").env("HOME", "rel"),
        };
        let o = c.output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        (o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned() + &err)
    };
    let said = |list: Option<&str>, args: &[&str], state: Option<&Path>, code: i32, why: &str| {
        let (c, out) = run(list, args, state);
        assert!(
            c == Some(code) && out.starts_with("cockpit-tui: accounts") && out.contains(why),
            "{c:?} {out}"
        );
    };
    let state = Some(state.as_path());
    said(Some(""), &[], state, 1, "@cockpit_accounts lists no account");
    said(
        Some("p2=relative"),
        &[],
        state,
        1,
        "@cockpit_accounts refused: \"relative\": a dir is absolute",
    );
    said(None, &[], state, 1, "@cockpit_accounts could not be read");
    said(
        Some(listed.as_str()),
        &[],
        None,
        1,
        "no state folder: neither XDG_STATE_HOME nor HOME is an absolute path",
    );
    said(
        Some(listed.as_str()),
        &["x"],
        state,
        2,
        "usage: cockpit-tui accounts [menu %N <client> | start <name> %N]",
    );
}

/// #1724: a stub tmux. It answers `%5`'s window and folder, and `%7` with nothing, as tmux does
/// for a pane that is gone; the board's FIELDS read with `row` when that file is there; and the
/// option with `p1`, the default `~/.claude`, and `p2`. Each display-menu and new-window it gets
/// goes to a file named for it, one argument a line, and fails under `STUB_FAIL`.
fn start_rig(f: &Fix) -> Vec<(&'static str, String)> {
    let (p1, p2) = (f.0.join(".claude"), f.0.join(".claude-2"));
    for d in [&p1, &p2] {
        std::fs::create_dir_all(d).unwrap();
    }
    let canon = |d: &Path| std::fs::canonicalize(d).unwrap().display().to_string();
    std::fs::write(f.0.join("accounts"), format!("p1={} p2={}\n", canon(&p1), canon(&p2))).unwrap();
    let d = f.0.display();
    let body = format!(
        "case \"$1\" in\n\
         display-message) case \"$*\" in\n\
           *'-t %7 '*) printf '\\n' ;;\n\
           *' #{{window_id}}'*) printf '@3\\037/w/a b\\047c\\n' ;;\n\
           *) cat '{d}/row' 2>/dev/null ;;\n\
         esac ;;\n\
         show-option) cat '{d}/accounts' ;;\n\
         display-menu|new-window) printf '%s\\n' \"$@\" > '{d}/'\"$1\"; [ -z \"$STUB_FAIL\" ] ;;\n\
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

/// `cockpit-tui accounts <a>` on `env`: its exit status, and stdout then stderr.
fn accounts_on(a: &[&str], env: &[(&str, String)]) -> (Option<i32>, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .arg("accounts")
        .args(a)
        .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr),
    )
}

#[test]
fn accounts_start_opens_the_accounts_window_after_the_panes_in_its_folder() {
    let f = fixture("acct-start");
    let mut env = start_rig(&f);
    let p2 = std::fs::canonicalize(f.0.join(".claude-2")).unwrap();
    let nw = f.0.join("new-window");
    let opened = || std::fs::read_to_string(&nw).ok();
    assert_eq!(accounts_on(&["start", "p2", "%5"], &env), (Some(0), String::new()));
    let set = format!("env 'CLAUDE_CONFIG_DIR={}' '/o p/zz-claude'", p2.display());
    assert_eq!(opened(), Some(format!("new-window\n-a\n-t\n@3\n-c\n/w/a b'c\n{set}\n")));
    // the default dir runs with the variable unset, as the board names it for a pane with none
    assert_eq!(accounts_on(&["start", "p1", "%5"], &env), (Some(0), String::new()));
    let unset = "env -u CLAUDE_CONFIG_DIR '/o p/zz-claude'";
    assert_eq!(opened(), Some(format!("new-window\n-a\n-t\n@3\n-c\n/w/a b'c\n{unset}\n")));
    let said = |a: &[&str], env: &[(&str, String)], why: &str| {
        let (code, out) = accounts_on(a, env);
        assert!(code == Some(1) && out.contains(why), "{a:?}: {code:?} {out}");
    };
    said(&["start", "p9", "%5"], &env, "\"p9\" is not in @cockpit_accounts");
    said(&["start", "p2", "%7"], &env, "%7 is not there");
    env.push(("STUB_FAIL", "1".into()));
    said(&["start", "p2", "%5"], &env, "tmux opened no window for p2");
}

#[test]
fn accounts_start_takes_the_folder_the_board_shows_for_an_agents_pane() {
    let f = fixture("acct-start-dir");
    let env = start_rig(&f);
    let tree = f.0.join("tree b");
    std::fs::create_dir_all(&tree).unwrap();
    let tree = std::fs::canonicalize(&tree).unwrap().display().to_string();
    // an idle agent whose @cockpit_dir (13) names another tree than tmux's folder
    let mut row = vec![""; cockpit_tui::data::FIELDS_N];
    (row[0], row[4], row[13]) = ("%5", "idle", tree.as_str());
    std::fs::write(f.0.join("row"), row.join("\u{1f}") + "\n").unwrap();
    assert_eq!(accounts_on(&["start", "p2", "%5"], &env), (Some(0), String::new()));
    let got = std::fs::read_to_string(f.0.join("new-window")).unwrap_or_default();
    assert_eq!(got.lines().nth(5), Some(tree.as_str()), "{got}");
}

#[test]
fn accounts_menu_shows_each_accounts_line_on_the_client_over_the_pane() {
    let f = fixture("acct-menu");
    let mut env = start_rig(&f);
    assert_eq!(accounts_on(&["menu", "%5", "/dev/pts/9"], &env), (Some(0), String::new()));
    let row = |n: &str, k: &str, line: &str| format!(" {line}\n{k}\nrun-shell -b -E \"##{{@cockpit_tui_cmd}} accounts start {n} %5\"\n");
    let want = "display-menu\n-c\n/dev/pts/9\n-t\n%5\n-T\n#[align=centre] start claude as \n-x\nC\n-y\nC\n".to_string()
        + &row("p1", "1", "p1  no reading")
        + &row("p2", "2", "p2  no reading");
    assert_eq!(std::fs::read_to_string(f.0.join("display-menu")).ok(), Some(want));
    for client in ["", "a\u{7}b"] {
        assert_eq!(accounts_on(&["menu", "%5", client], &env).0, Some(2), "client {client:?}");
    }
    assert_eq!(accounts_on(&["menu", "5", "/dev/pts/9"], &env).0, Some(2), "not a pane");
    env.push(("STUB_FAIL", "1".into()));
    let (code, out) = accounts_on(&["menu", "%5", "/dev/pts/9"], &env);
    assert!(code == Some(1) && out.contains("tmux showed no menu"), "{code:?} {out}");
}

#[test]
fn accounts_start_refuses_a_claude_path_that_holds_an_equals_sign() {
    let f = fixture("acct-start-eq");
    let mut env = start_rig(&f);
    // env would take the path for a setting and run no claude at all
    env.retain(|(k, _)| *k != "COCKPIT_CLAUDE");
    env.push(("COCKPIT_CLAUDE", "/o=p/zz-claude".into()));
    let (code, out) = accounts_on(&["start", "p2", "%5"], &env);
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
    let (code, out) = accounts_on(&["start", "p1", "%5"], &env);
    assert!(code == Some(1) && out.contains("\"-zz/claude\" starts with -"), "{code:?} {out}");
    assert!(!f.0.join("new-window").exists(), "no window opens");
}
