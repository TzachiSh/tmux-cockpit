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

/// The `accounts` verbs as `cockpit-tui accounts` and `cockpit-tui -h` both give them.
const VERBS: &str = "accounts [pick | start <name> %N | switch %N [--seen <account>] [--yes[=text|=background]] | auto %N [limit] | auto-all <name> | add %N | login <dir> [<dev>:<ino>] | dirs | token <name> | kept <file> | claude]";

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

/// #1815: a main `~/.claude.json` under `home` that trusts one folder, and the account folder
/// `dir`'s own `.claude.json`, which trusts none: that file's path and text.
fn untrusted(home: &Path, dir: &Path) -> (PathBuf, &'static str) {
    let main = r#"{"projects":{"/p/a":{"hasTrustDialogAccepted":true}}}"#;
    std::fs::write(home.join(".claude.json"), main).unwrap();
    let own = r#"{"projects":{}}"#;
    std::fs::write(dir.join(".claude.json"), own).unwrap();
    (dir.join(".claude.json"), own)
}

/// The text of `f`, or `None` when it cannot be read.
fn text_of(f: &Path) -> Option<String> {
    std::fs::read_to_string(f).ok()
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

/// #2696: how the switch says to log in to the one account it passed over as not logged in.
const LOG_IN_ONE: &str = "start a claude under it from the accounts picker and run /login";

/// #2696: [`switch_rig`]'s claude puts `row`, with `field` set to `value`, in place of %5's row
/// the first time it answers `auth status`: the pane as it is once the login check is done.
fn flip_at_check(f: &Fix, row: &[String], field: Field, value: &str) {
    let mut r = row.to_vec();
    r[field.i()] = value.into();
    std::fs::write(f.0.join("flip"), r.join("\u{1f}") + "\n").unwrap();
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

/// #2671: the session id of a claude with no state from its hooks, as its SessionStart wrote it:
/// with @panestate unset, the account read names the pane's account only for a claude whose
/// session runs (`data::session_runs`).
const SESSION: &str = "11111111-2222-4333-8444-555555555555";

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

/// #1984: the refusal for a claude whose subagent files the switch cannot all read, before the
/// reader's words.
const SUBS_UNREAD: &str = "%5 was not restarted, as the switch cannot tell whether its background subagents still run";

/// #2026: `accounts switch %5` refused for its subagent's `file`, which is there and cannot be
/// used: `why`, in the reader's words.
fn switch_refused_on(f: &Fix, env: &[(&str, String)], file: &Path, why: &str) {
    switch_refused(
        f,
        env,
        &format!("{SUBS_UNREAD}: cannot read {}: {why}", cockpit_tui::store::shown(file)),
    );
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
/// saved, no folder, and no record of one.
const WHOLE: &str = "%5\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}0";

/// That read as another pane answers it: the session plugin plans no write for it.
const OTHER: &str = "%6\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}0";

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
/// @cockpit_session `cur`.
fn read_of(pid: &str, cur: &str) -> String {
    format!("%5\u{1f}{pid}\u{1f}\u{1f}{cur}\u{1f}\u{1f}\u{1f}0")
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
