//! The two rules of resuming a Claude Code session in a new pane (#1691 task 2): whether the
//! session runs already, and the command that resumes it. The board's `o` (scripts/cockpit-board
//! `resume)`) calls them through `cockpit-tui resume`, and keeps its own checks on the pane, the
//! split and the notes.
use crate::data::{self, SEP};
use std::io::{self, Write};

const USAGE: &str = "usage: cockpit-tui resume running <session-id> | resume command <session-id>";
/// One row per pane: its id, `@cockpit_session` and command, the command last as the free-form
/// field.
const PANES: &str = "#{pane_id}\u{1f}#{@cockpit_session}\u{1f}#{pane_current_command}";

/// `cockpit-tui resume running|command <id>`: exit 0 done, 1 refused with one line on stderr,
/// 2 usage, which an id that is no session id is too.
pub fn main(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let said = match a[..] {
        ["running", id] if crate::board::is_session_id(id) => running(id).map(|p| p.map(|p| format!("{p}\n"))),
        ["command", id] => match command(id) {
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

/// The pane that runs session `id` now, or `None`. One `list-panes -a`; `Err` when tmux or the
/// agent list cannot be read, as no answer is no "not running".
pub(crate) fn running(id: &str) -> Result<Option<String>, &'static str> {
    let out = data::tmux(&["list-panes", "-a", "-F", PANES]).ok_or("tmux is not reachable")?;
    data::agents_read()?;
    Ok(running_in(&out, id))
}

/// [`running`]'s pick off list-panes' `out`: the first pane that holds `id` in
/// `@cockpit_session` and whose command is an agent's by the board's own test,
/// [`data::agentish`]. Not @panestate: SessionStart and idle run `agent-state off`, so a live
/// claude (the one `o` just opened, too) often has none. The command only, not the process
/// tree the board reads: a live agent under a foreground editor is not seen here.
fn running_in(out: &str, id: &str) -> Option<String> {
    // split, not lines: lines would take a command's trailing \r off with the newline
    out.split('\n').find_map(|l| {
        let mut f = l.splitn(3, SEP);
        let (pane, session, cmd) = (f.next()?, f.next()?, f.next()?);
        (session == id && data::agentish(cmd)).then(|| pane.to_string())
    })
}

/// What a new pane runs to resume session `id`; `None` for anything but a session id
/// ([`crate::board::is_session_id`]), as it goes on a command line. `exec`: tmux runs it as
/// `<default-shell> -c`, and a shell that forks its last command (dash) would stay the pane's
/// process, so the pane would read sh, no agent to [`running`] (#895). The id is hex and
/// dashes, quoted anyway.
pub(crate) fn command(id: &str) -> Option<String> {
    crate::board::is_session_id(id).then(|| format!("exec claude --resume {}", crate::msg::sh_quote(id)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";

    #[test]
    fn the_command_resumes_a_session_id_and_nothing_else() {
        assert_eq!(
            command(ID).as_deref(),
            Some("exec claude --resume '0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c'")
        );
        for bad in [
            "",
            "x",
            "0B5E7C1A-3F2D-4E8B-9A6C-1D2E3F4A5B6C",
            "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c; rm",
        ] {
            assert_eq!(command(bad), None, "{bad:?}");
        }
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
}
