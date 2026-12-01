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

/// #1814: `.claude-<name>` under `home`, logged in: it holds a `.credentials.json`, which cockpit
/// only checks is there. Its path.
fn logged_in(home: &Path, name: &str) -> PathBuf {
    let d = home.join(format!(".claude-{name}"));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join(".credentials.json"), "").unwrap();
    d
}

/// #1603: a home whose one account is the folder `.claude-2` (#1814), and a stub tmux, not named
/// tmux so no guard takes it for the caller's: `display-message` prints pane %5's FIELDS row,
/// marked by the hooks, its `@cockpit_cfg` that folder and its `@cockpit_cfg_unseen` `unseen`.
/// The env for the binary: `COCKPIT_TMUX` and `HOME`.
fn acct_rig(f: &Fix, unseen: &str) -> [(&'static str, String); 2] {
    let cfg = logged_in(&f.0, "2").display().to_string();
    let mut row = vec![""; cockpit_tui::data::FIELDS_N];
    (row[0], row[4], row[22], row[23]) = ("%5", "idle", cfg.as_str(), unseen);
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

#[test]
fn acct_note_keeps_no_older_reading_over_a_fuller_one() {
    let f = fixture("acct-older");
    let state = f.0.join("state");
    let env = acct_rig(&f, "");
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let (full, older) = (reading_at(now, 100), reading_at(now, 40));
    let kept = state.join("tmux-cockpit/accounts/2");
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
    // #1814: a home with no `.claude` and only a folder that holds no login lists none
    let bare = f.0.join("bare");
    std::fs::create_dir_all(bare.join(".claude-3")).unwrap();
    let bare = bare.display().to_string();
    said(
        Some(bare.as_str()),
        &[],
        1,
        "no account: no ~/.claude folder, and no ~/.claude-<name> holding a login",
    );
    said(Some("rel"), &[], 1, "no account: HOME is not an absolute path");
    said(None, &["x"], 2, "usage: cockpit-tui accounts [menu %N <client> | start <name> %N]");
}

/// #1814: the accounts are the config folders: `.claude` named `main`, then each logged-in
/// `.claude-<name>` named by its suffix, all-digit names by number; a folder with no login, a
/// name outside the rule, one named `main` and a link to a folder listed already are none. Each
/// line names its folder. The skipped go to stderr, as `accounts_says_which_folders_it_skips_and_why`
/// reads them.
#[test]
fn accounts_lists_the_config_folders_each_with_its_folder() {
    let f = fixture("acct-find");
    let env = acct_rig(&f, "");
    std::fs::create_dir_all(f.0.join(".claude")).unwrap();
    for n in ["10", "b", "a.b", "main"] {
        logged_in(&f.0, n);
    }
    std::fs::create_dir_all(f.0.join(".claude-3")).unwrap();
    std::os::unix::fs::symlink(f.0.join(".claude-2"), f.0.join(".claude-l")).unwrap();
    let env: Vec<(&str, String)> = env
        .into_iter()
        .chain([("XDG_STATE_HOME", f.0.join("state").display().to_string())])
        .collect();
    let (code, out, _) = accounts_out(&[], &env);
    let real = |d: &str| std::fs::canonicalize(f.0.join(d)).unwrap().display().to_string();
    let dw = real(".claude-10").len();
    let want: String = [("main", ".claude"), ("2", ".claude-2"), ("10", ".claude-10"), ("b", ".claude-b")]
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
    std::fs::create_dir_all(f.0.join(".claude-3")).unwrap();
    for n in ["a.b", "main"] {
        logged_in(&f.0, n);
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
    let no_login = "no login, it holds no .credentials.json";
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
                    (".claude-3", no_login),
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
    std::fs::create_dir_all(bare.join(".claude-3")).unwrap();
    logged_in(&bare, "work.old");
    env.retain(|(k, _)| *k != "HOME");
    env.push(("HOME", bare.display().to_string()));
    let none = "cockpit-tui: accounts: no account: no ~/.claude folder, and no ~/.claude-<name> holding a login\n";
    assert_eq!(
        accounts_out(&[], &env),
        (
            Some(1),
            String::new(),
            said(&bare, &[(".claude-3", no_login), (".claude-work.old", bad)]) + none
        )
    );
}

/// #1814: what `accounts` may not look in says so with the OS error, never nothing or "no login"
/// in its place: a HOME it may not list is an error, and a `.claude` it may not look at or a
/// folder it may not look in for the login is skipped.
#[test]
fn accounts_says_why_it_cannot_look_in_home_or_a_folder() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture("acct-shut");
    let home = f.0.join("home");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    let s = logged_in(&home, "s");
    let mode = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    mode(&s, 0o000);
    let root = std::fs::metadata(s.join(".credentials.json")).is_ok();
    mode(&s, 0o755);
    if root {
        return; // root looks in every folder
    }
    let env = [
        ("HOME", home.display().to_string()),
        ("XDG_STATE_HOME", f.0.join("state").display().to_string()),
    ];
    // `accounts` with HOME at mode `h` and `.claude-s` at `m`, both given back before an assert
    let run = |h: u32, m: u32| {
        mode(&s, m);
        mode(&home, h);
        let o = accounts_out(&[], &env);
        mode(&home, 0o755);
        mode(&s, 0o755);
        o
    };
    let denied = "Permission denied (os error 13)";
    let at = |e: &str| home.join(e).display().to_string();
    let none = "cockpit-tui: accounts: no account: no ~/.claude folder, and no ~/.claude-<name> holding a login\n";
    let unread = format!("cockpit-tui: accounts: HOME {} cannot be read, {denied}\n", home.display());
    assert_eq!(run(0o300, 0o755), (Some(1), String::new(), unread), "a HOME it may not list");
    let unresolved = |e: &str| format!("cockpit-tui: accounts: skipped {}: cannot be resolved, {denied}\n", at(e));
    assert_eq!(
        run(0o600, 0o755),
        (Some(1), String::new(), unresolved(".claude") + &unresolved(".claude-s") + none),
        "a HOME it may not look in"
    );
    let main = std::fs::canonicalize(home.join(".claude")).unwrap();
    assert_eq!(
        run(0o755, 0o000),
        (
            Some(0),
            format!("main  {}  no reading\n", main.display()),
            format!(
                "cockpit-tui: accounts: skipped {}: cannot look for .credentials.json, {denied}\n",
                at(".claude-s")
            )
        ),
        "a folder it may not look in for the login"
    );
}

/// #1724: a home with the accounts `main`, the default `~/.claude`, and `2` (#1814), and a stub
/// tmux. It answers `%5`'s window and folder, and `%7` with nothing, as tmux does for a pane that
/// is gone; and the board's FIELDS read with `row` when that file is there. Each display-menu and
/// new-window it gets goes to a file named for it, one argument a line, and fails under
/// `STUB_FAIL`.
fn start_rig(f: &Fix) -> Vec<(&'static str, String)> {
    std::fs::create_dir_all(f.0.join(".claude")).unwrap();
    logged_in(&f.0, "2");
    let d = f.0.display();
    let body = format!(
        "case \"$1\" in\n\
         display-message) case \"$*\" in\n\
           *'-t %7 '*) printf '\\n' ;;\n\
           *' #{{window_id}}'*) printf '@3\\037/w/a b\\047c\\n' ;;\n\
           *) cat '{d}/row' 2>/dev/null ;;\n\
         esac ;;\n\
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

#[test]
fn accounts_start_opens_the_accounts_window_after_the_panes_in_its_folder() {
    let f = fixture("acct-start");
    let mut env = start_rig(&f);
    let p2 = std::fs::canonicalize(f.0.join(".claude-2")).unwrap();
    let nw = f.0.join("new-window");
    let opened = || std::fs::read_to_string(&nw).ok();
    assert_eq!(accounts_on(&["start", "2", "%5"], &env), (Some(0), String::new()));
    let set = format!("env 'CLAUDE_CONFIG_DIR={}' '/o p/zz-claude'", p2.display());
    assert_eq!(opened(), Some(format!("new-window\n-a\n-t\n@3\n-c\n/w/a b'c\n{set}\n")));
    // the default dir runs with the variable unset, as the board names it for a pane with none
    assert_eq!(accounts_on(&["start", "main", "%5"], &env), (Some(0), String::new()));
    let unset = "env -u CLAUDE_CONFIG_DIR '/o p/zz-claude'";
    assert_eq!(opened(), Some(format!("new-window\n-a\n-t\n@3\n-c\n/w/a b'c\n{unset}\n")));
    let said = |a: &[&str], env: &[(&str, String)], why: &str| {
        let (code, out) = accounts_on(a, env);
        assert!(code == Some(1) && out.contains(why), "{a:?}: {code:?} {out}");
    };
    said(&["start", "p9", "%5"], &env, "\"p9\" is not an account");
    said(&["start", "2", "%7"], &env, "%7 is not there");
    env.push(("STUB_FAIL", "1".into()));
    said(&["start", "2", "%5"], &env, "tmux opened no window for 2");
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
    assert_eq!(accounts_on(&["start", "2", "%5"], &env), (Some(0), String::new()));
    let got = std::fs::read_to_string(f.0.join("new-window")).unwrap_or_default();
    assert_eq!(got.lines().nth(5), Some(tree.as_str()), "{got}");
}

#[test]
fn accounts_menu_shows_each_accounts_line_on_the_client_over_the_pane() {
    let f = fixture("acct-menu");
    let mut env = start_rig(&f);
    assert_eq!(accounts_on(&["menu", "%5", "/dev/pts/9"], &env), (Some(0), String::new()));
    let row = |n: &str, k: &str, line: &str| format!(" {line}\n{k}\nrun-shell -b -E \"##{{@cockpit_tui_cmd}} accounts start {n} %5\"\n");
    let real = |d: &str| std::fs::canonicalize(f.0.join(d)).unwrap().display().to_string();
    let (main, two) = (real(".claude"), real(".claude-2"));
    let w = two.len();
    let want = "display-menu\n-c\n/dev/pts/9\n-t\n%5\n-T\n#[align=centre] start claude as \n-x\nC\n-y\nC\n".to_string()
        + &row("main", "1", &format!("main  {main:<w$}  no reading"))
        + &row("2", "2", &format!("2     {two:<w$}  no reading"));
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
