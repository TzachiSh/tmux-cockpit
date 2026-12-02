//! The rules of resuming a Claude Code session in a new pane (#1691 task 2): whether the session
//! runs already, which sessions run, and the command that resumes one. The board's `o`
//! (scripts/cockpit-board `resume)`) calls `running` and `command` through `cockpit-tui resume`,
//! and keeps its own checks on the pane, the split and the notes. `live` is the list that
//! `scripts/lib/writes.sh`'s `writes_elsewhere` moves onto once a release has it, so "a session
//! runs" is one rule (#1719). [`in_folder`] is what a pane runs to start a program in a folder
//! (#1796).
use crate::data::{self, SEP};
use std::io::{self, Write};

const USAGE: &str = "usage: cockpit-tui resume running <session-id> | resume live | resume command <session-id> [<folder>]";
/// One row per pane: its id, `@cockpit_session` and command, the command last as the free-form
/// field.
const PANES: &str = "#{pane_id}\u{1f}#{@cockpit_session}\u{1f}#{pane_current_command}";

/// `cockpit-tui resume running|command <id>`, `resume command <id> <folder>` and `resume live`:
/// exit 0 done, 1 refused with one line on stderr, 2 usage, which an id that is no session id is
/// too, and a folder that is not absolute ([`in_folder`] says why).
pub fn main(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let said = match a[..] {
        ["running", id] if crate::board::is_session_id(id) => running(id).map(|p| p.map(|p| format!("{p}\n"))),
        ["live"] => live().map(|ids| Some(ids.iter().map(|i| format!("{i}\n")).collect())),
        // the board's `o` runs this line as the pane's command, with its own `exec` (#895), until
        // it moves to the form below (#1796)
        ["command", id] => match command(id, "claude", &[]) {
            Some(c) => Ok(Some(format!("exec {c}\n"))),
            None => return usage(),
        },
        ["command", id, folder] if std::path::Path::new(folder).is_absolute() => match command(id, "claude", &[]) {
            Some(c) => {
                let why = format!("cockpit: not resumed: {folder} is gone or can't be entered");
                Ok(Some(format!("{}\n", in_folder(folder, &why, &c))))
            }
            None => return usage(),
        },
        _ => return usage(),
    };
    let printed = match said {
        Ok(line) => io::stdout().write_all(line.unwrap_or_default().as_bytes()),
        Err(why) => {
            eprintln!("cockpit-tui: resume: {why}");
            return 1;
        }
    };
    match printed {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("cockpit-tui: resume: cannot print: {e}");
            1
        }
    }
}

fn usage() -> i32 {
    eprintln!("{USAGE}");
    2
}

/// The pane that runs session `id` now, or `None`. `Err` when tmux or the agent list cannot be
/// read, as no answer is no "not running".
pub(crate) fn running(id: &str) -> Result<Option<String>, &'static str> {
    Ok(running_in(&panes()?, id))
}

/// Every session that runs now, each id once, in the order of its first pane: the list #1719
/// moves `writes_elsewhere` onto. `Err` as for [`running`].
pub(crate) fn live() -> Result<Vec<String>, &'static str> {
    Ok(live_in(&panes()?))
}

/// One `list-panes -a`, then the agent list's read: while that is unread, [`data::agentish`]
/// names no command an agent's.
fn panes() -> Result<String, &'static str> {
    let out = data::tmux(&["list-panes", "-a", "-F", PANES]).ok_or("tmux is not reachable")?;
    data::agents_read()?;
    Ok(out)
}

/// The one rule of "a session runs", off list-panes' `out`: each pane that holds a session id
/// in `@cockpit_session` and whose command is an agent's by the board's own test,
/// [`data::agentish`], as (pane, id). Not @panestate: SessionStart and idle run `agent-state
/// off`, so a live claude (the one `o` just opened, too) often has none. The command only, not
/// the process tree the board reads: a live agent under a foreground editor is not seen here.
fn live_rows(out: &str) -> impl Iterator<Item = (&str, &str)> {
    // split, not lines: lines would take a command's trailing \r off with the newline
    out.split('\n').filter_map(|l| {
        let mut f = l.splitn(3, SEP);
        let (pane, session, cmd) = (f.next()?, f.next()?, f.next()?);
        (crate::board::is_session_id(session) && data::agentish(cmd)).then_some((pane, session))
    })
}

/// [`running`]'s pick: the first of [`live_rows`] that holds `id`.
fn running_in(out: &str, id: &str) -> Option<String> {
    live_rows(out).find(|&(_, s)| s == id).map(|(p, _)| p.to_string())
}

/// [`live`]'s ids off [`live_rows`]: each once, in the order of its first pane.
fn live_in(out: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for (_, s) in live_rows(out) {
        if !ids.iter().any(|i| i == s) {
            ids.push(s.to_string());
        }
    }
    ids
}

/// The words that resume session `id`: `run`, its `flags`, then `--resume` and the id, with no
/// `exec`: [`in_folder`] adds it, and so does `resume command <id>`. `None` for anything but a
/// session id ([`crate::board::is_session_id`]), as they go on a command line. The id is hex and
/// dashes, quoted anyway. `run` is the words that run claude: `claude` in the pane's own
/// environment (`resume command`, the board's `o`), or
/// [`run_under`](crate::data::accounts::run_under) an account (a layout restore, #1691), whose
/// `env` execs claude in turn. `flags` are claude's own flags to pass again (a layout restore;
/// none for `o`), each one quoted word, before `--resume`, which ends a flag's list of values.
pub(crate) fn command(id: &str, run: &str, flags: &[String]) -> Option<String> {
    let q = crate::msg::sh_quote;
    let flags: String = flags.iter().map(|f| format!(" {}", q(f))).collect();
    crate::board::is_session_id(id).then(|| format!("{run}{flags} --resume {}", q(id)))
}

/// What a pane runs to start the program `words` in `folder` (#1796): `/bin/sh` enters the
/// folder, then execs the program. tmux's `-c` alone can start a pane elsewhere and say nothing:
/// in HOME for a folder it can't enter, and in tmux 3.8 in the server's own folder, when that was
/// deleted, whatever `-c` says. When the `cd` fails, the program never runs and the pane closes.
/// A `message` that is not empty is then drawn on each attached client until a key is pressed,
/// by `tmux display-message -d 0 -l`. That needs `tmux` on the pane's PATH, and TMUX, which tmux
/// sets in every pane, so it reaches the pane's own server. `-l` still draws `##` as `#`, so each
/// `#` is doubled, and a control character is dropped, as [`crate::store::shown`] drops it
/// ([`crate::pick::clean`]). A message must not start with `-`, which tmux reads as a flag.
///
/// `exec` twice: tmux runs the line as `<default-shell> -c`, and a shell that forks its last
/// command (dash) would stay the pane's process, so the pane would read sh, no agent to
/// [`running`] (#895). `/bin/sh` by its path, as the guard is POSIX sh whatever the default shell
/// is. The guard holds no `'` and no `\`, so fish, dash, bash and zsh read the line alike.
/// `folder` and `message` are each one [`crate::msg::sh_quote`] word, and `words` are shell
/// words already, each value quoted. `folder` is absolute: `cd` finds a relative one from where
/// tmux started the shell, takes `-` for OLDPWD, and in dash takes an empty one for `.`.
pub(crate) fn in_folder(folder: &str, message: &str, words: &str) -> String {
    let q = crate::msg::sh_quote;
    let message = crate::pick::clean(message).replace('#', "##");
    format!("exec /bin/sh -c {} sh {} {} {words}", q(GUARD), q(folder), q(&message))
}

/// [`in_folder`]'s guard: `$1` the folder, `$2` the message, then the program and its words.
const GUARD: &str = r#"cd -- "$1" 2>/dev/null || { [ -z "$2" ] || tmux display-message -d 0 -l "$2"; exit 1; }; shift 2; exec "$@""#;

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";

    #[test]
    fn the_command_resumes_a_session_id_and_nothing_else() {
        assert_eq!(
            command(ID, "claude", &[]).as_deref(),
            Some("claude --resume '0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c'")
        );
        for bad in [
            "",
            "x",
            "0B5E7C1A-3F2D-4E8B-9A6C-1D2E3F4A5B6C",
            "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c; rm",
        ] {
            assert_eq!(command(bad, "claude", &[]), None, "{bad:?}");
            assert_eq!(command(bad, "env -u CLAUDE_CONFIG_DIR 'claude'", &[]), None, "{bad:?}");
        }
    }

    /// A restore resumes through the words that run claude under the saved account
    /// ([`crate::data::accounts::run_under`]).
    #[test]
    fn the_resume_command_runs_the_words_it_is_given() {
        assert_eq!(
            command(ID, "env -u CLAUDE_CONFIG_DIR 'claude'", &[]).as_deref(),
            Some("env -u CLAUDE_CONFIG_DIR 'claude' --resume '0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c'")
        );
    }

    /// Each flag a restore passes again is one quoted word, after the run words and before
    /// `--resume`, so no flag's list of values takes it or the id.
    #[test]
    fn the_resume_command_quotes_each_flag_before_resume() {
        let flags = ["--add-dir", "/a b", "/it's", "--tools", ""].map(String::from);
        assert_eq!(
            command(ID, "claude", &flags).as_deref(),
            Some(r"claude '--add-dir' '/a b' '/it'\''s' '--tools' '' --resume '0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c'")
        );
    }

    /// #1796: the line for a plain folder and a message: the guard in single quotes, each value
    /// one quoted word, then the program's words as they are.
    #[test]
    fn the_line_enters_the_folder_then_execs_the_words() {
        assert_eq!(
            in_folder("/w/a", "cockpit: x", "claude --resume 'id'"),
            concat!(
                r#"exec /bin/sh -c 'cd -- "$1" 2>/dev/null || { [ -z "$2" ] || tmux display-message -d 0 -l "$2"; exit 1; }; shift 2; exec "$@"'"#,
                " sh '/w/a' 'cockpit: x' claude --resume 'id'"
            )
        );
    }

    /// A test's own folder, `bin/tmux` a stub that writes its arguments to `bin/tmux.log`, one a
    /// line. A folder named `shut` gets 0755 back as it goes, after a failed assert too, so that
    /// the folder can be removed.
    struct Rig(std::path::PathBuf);

    impl Rig {
        fn new(name: &str) -> Rig {
            use std::os::unix::fs::PermissionsExt;
            let t = std::env::temp_dir().join(format!("cockpit-resume-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&t);
            std::fs::create_dir_all(t.join("bin")).unwrap();
            let rig = Rig(std::fs::canonicalize(&t).unwrap());
            // a `cp` child writes the stub, so no fork of another test's thread holds it open for
            // writing when it runs
            let src = rig.0.join("tmux.src");
            std::fs::write(&src, "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.log\"\n").unwrap();
            let stub = rig.0.join("bin/tmux");
            assert!(std::process::Command::new("cp").arg(&src).arg(&stub).status().unwrap().success());
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
            rig
        }

        /// The line for `folder` and `message`, run from the rig's folder by `/bin/sh -c`, as tmux
        /// runs a pane's command, with the stub's folder the whole PATH. The program, `/bin/sh` by
        /// its path, prints the folder it runs in, then its words. The exit status and stdout.
        fn run(&self, folder: &str, message: &str) -> (Option<i32>, String) {
            let q = crate::msg::sh_quote;
            let words = ["/bin/sh", "-c", "pwd -P; printf '[%s]' \"$@\"", "prog", "a b", "it's"]
                .map(q)
                .join(" ");
            let out = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(in_folder(folder, message, &words))
                .current_dir(&self.0)
                .env_clear()
                .env("PATH", self.0.join("bin"))
                .output()
                .unwrap();
            (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
        }

        /// What the stub tmux was run with, or `None` when it was not run.
        fn tmux(&self) -> Option<String> {
            std::fs::read_to_string(self.0.join("bin/tmux.log")).ok()
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(self.0.join("shut"), std::fs::Permissions::from_mode(0o755));
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// #1796: the program runs in its folder with its words, for a name that holds a space, `'`,
    /// `$`, `#`, a leading `-` and a trailing newline, given by its full path and as one from the
    /// folder the shell starts in, which a `cd` without `--` would read as options. No tmux runs.
    #[test]
    fn the_program_runs_in_its_folder_with_its_words() {
        let rig = Rig::new("runs");
        let name = "-a b'c$d#e\n";
        let dir = rig.0.join(name);
        std::fs::create_dir(&dir).unwrap();
        let want = format!("{}\n[a b][it's]", dir.display());
        for folder in [dir.display().to_string(), name.to_string()] {
            assert_eq!(rig.run(&folder, "cockpit: x"), (Some(0), want.clone()), "{folder:?}");
        }
        assert_eq!(rig.tmux(), None);
    }

    /// #1796: for a folder that is gone, and one of mode 0000, the program does not run and the
    /// exit is 1. The message goes to tmux, each `#` doubled and the control character dropped;
    /// with none, no tmux runs.
    #[test]
    fn a_folder_the_shell_cannot_enter_runs_nothing_and_shows_the_message() {
        use std::os::unix::fs::PermissionsExt;
        let rig = Rig::new("shut");
        let shown = "display-message\n-d\n0\n-l\ncockpit: x##yz\n";
        let gone = rig.0.join("gone").display().to_string();
        assert_eq!(rig.run(&gone, ""), (Some(1), String::new()), "no message");
        assert_eq!(rig.tmux(), None, "no message, no tmux");
        assert_eq!(rig.run(&gone, "cockpit: x#y\u{7}z"), (Some(1), String::new()));
        assert_eq!(rig.tmux().as_deref(), Some(shown));
        let shut = rig.0.join("shut");
        std::fs::create_dir(&shut).unwrap();
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).unwrap();
        // SAFETY: a plain syscall.
        if unsafe { libc::geteuid() } == 0 {
            return; // root enters a mode 0000 folder
        }
        std::fs::remove_file(rig.0.join("bin/tmux.log")).unwrap();
        assert_eq!(rig.run(&shut.display().to_string(), "cockpit: x#y\u{7}z"), (Some(1), String::new()));
        assert_eq!(rig.tmux().as_deref(), Some(shown));
    }

    /// The board's test on the command alone: version-shaped counts with no agent list, and a
    /// pane that holds the id under a command that is no agent's, or another id, never does.
    #[test]
    fn running_is_the_first_pane_holding_the_id_whose_command_is_an_agents() {
        let row = |p: &str, s: &str, c: &str| format!("{p}\u{1f}{s}\u{1f}{c}");
        let other = "1b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";
        let out = [
            row("%1", ID, "bash"),
            row("%2", other, "2.1.318"),
            row("%3", ID, "/x/-2.1.318"),
            row("%4", ID, "2.1.9"),
        ]
        .join("\n");
        assert_eq!(running_in(&out, ID).as_deref(), Some("%3"));
        assert_eq!(running_in(&out, other).as_deref(), Some("%2"));
        assert_eq!(running_in(&row("%1", ID, "1.².1"), ID), None, "ASCII digits only (#830)");
        assert_eq!(running_in(&row("%1", ID, "sh"), ID), None);
        // a command holding the separator stays one field: the command is last
        assert_eq!(running_in(&row("%5", ID, "2.1.318\u{1f}x"), ID), None);
        assert_eq!(running_in("%6", ID), None, "a row with no session field");
        // a command's trailing \r stays its own, as the shell's `read -r` kept it
        assert_eq!(running_in(&format!("{}\r\n", row("%7", ID, "2.1.318")), ID), None);
    }

    /// `live` reads the same rows: each session id an agent's pane holds, once, in the order of
    /// its first pane, and no field that is no session id, as writes.sh makes a file name of it.
    #[test]
    fn live_is_each_session_id_an_agents_pane_holds_once() {
        let row = |p: &str, s: &str, c: &str| format!("{p}\u{1f}{s}\u{1f}{c}");
        let other = "1b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";
        let out = [
            row("%1", ID, "bash"),
            row("%2", other, "2.1.318"),
            row("%3", ID, "/x/-2.1.318"),
            row("%4", other, "2.1.9"),
            row("%5", "../x", "2.1.318"),
            row("%6", "", "2.1.318"),
        ]
        .join("\n");
        assert_eq!(live_in(&out), [other, ID]);
        assert!(live_in("").is_empty());
    }
}
