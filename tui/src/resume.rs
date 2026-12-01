//! The rules of resuming a Claude Code session in a new pane (#1691 task 2): whether the session
//! runs already, which sessions run, and the command that resumes one. The board's `o`
//! (scripts/cockpit-board `resume)`) calls `running` and `command` through `cockpit-tui resume`,
//! and keeps its own checks on the pane, the split and the notes. `live` is the list that
//! `scripts/lib/writes.sh`'s `writes_elsewhere` moves onto once a release has it, so "a session
//! runs" is one rule (#1719).
use crate::data::{self, SEP};
use std::io::{self, Write};

const USAGE: &str = "usage: cockpit-tui resume running <session-id> | resume live | resume command <session-id>";
/// One row per pane: its id, `@cockpit_session` and command, the command last as the free-form
/// field.
const PANES: &str = "#{pane_id}\u{1f}#{@cockpit_session}\u{1f}#{pane_current_command}";

/// `cockpit-tui resume running|command <id>` and `resume live`: exit 0 done, 1 refused with one
/// line on stderr, 2 usage, which an id that is no session id is too.
pub fn main(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let said = match a[..] {
        ["running", id] if crate::board::is_session_id(id) => running(id).map(|p| p.map(|p| format!("{p}\n"))),
        ["live"] => live().map(|ids| Some(ids.iter().map(|i| format!("{i}\n")).collect())),
        ["command", id] => match command(id, "claude", &[]) {
            Some(c) => Ok(Some(format!("{c}\n"))),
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

/// What a new pane runs to resume session `id`; `None` for anything but a session id
/// ([`crate::board::is_session_id`]), as it goes on a command line. `exec`: tmux runs it as
/// `<default-shell> -c`, and a shell that forks its last command (dash) would stay the pane's
/// process, so the pane would read sh, no agent to [`running`] (#895). The id is hex and
/// dashes, quoted anyway. `run` is the words that run claude: `claude` in the pane's own
/// environment (`resume command`, the board's `o`), or
/// [`run_under`](crate::data::accounts::run_under) an account (a layout restore, #1691), whose
/// `env` execs claude in turn. `flags` are claude's own flags to pass again (a layout restore;
/// none for `o`), each one quoted word, before `--resume`, which ends a flag's list of values.
pub(crate) fn command(id: &str, run: &str, flags: &[String]) -> Option<String> {
    let q = crate::msg::sh_quote;
    let flags: String = flags.iter().map(|f| format!(" {}", q(f))).collect();
    crate::board::is_session_id(id).then(|| format!("exec {run}{flags} --resume {}", q(id)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";

    #[test]
    fn the_command_resumes_a_session_id_and_nothing_else() {
        assert_eq!(
            command(ID, "claude", &[]).as_deref(),
            Some("exec claude --resume '0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c'")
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
            Some("exec env -u CLAUDE_CONFIG_DIR 'claude' --resume '0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c'")
        );
    }

    /// Each flag a restore passes again is one quoted word, after the run words and before
    /// `--resume`, so no flag's list of values takes it or the id.
    #[test]
    fn the_resume_command_quotes_each_flag_before_resume() {
        let flags = ["--add-dir", "/a b", "/it's", "--tools", ""].map(String::from);
        assert_eq!(
            command(ID, "claude", &flags).as_deref(),
            Some(r"exec claude '--add-dir' '/a b' '/it'\''s' '--tools' '' --resume '0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c'")
        );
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
