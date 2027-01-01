//! `cockpit-tui hook` (epic #1618): `--abi` and the closed exit set (#1620), and the `sub-*`
//! verbs read back by the board's reader (#1621). A hook's exit 2 blocks Claude Code on
//! PreToolUse, UserPromptSubmit and Stop, so no outcome may map to it. The `sub-*` rows touch no
//! tmux but the trace's, which run a stub tmux in pane %5 (#2119). The `accounts`
//! rows (#1603) and the `session` row (#1624) run a stub tmux. Each row writes only under a
//! fixture dir of its own.
mod fake;

use cockpit_tui::data::Field;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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

/// #1814: the account folder `.claude-<name>` under `home`. Its path.
fn claude_dir(home: &Path, name: &str) -> PathBuf {
    let d = home.join(format!(".claude-{name}"));
    std::fs::create_dir_all(&d).unwrap();
    d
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

/// #1815: a folder Add account made that holds sessions and history but no login, as one used with an API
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
    std::fs::write(seven.join(".cockpit-made"), "").unwrap();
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
