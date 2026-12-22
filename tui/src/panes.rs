//! `cockpit-tui panes <name>[,<name>...]` (#2718): the one pane listing, [`data::pane_listing`],
//! for the scripts. Cockpit's own popups are left out, and a listing tmux's format time limit cut
//! is read again, so a script never takes a cut listing for fewer panes. Each name is a field the verb
//! knows, never a tmux format. tmux-jump asks `id,state,review`.
use crate::data::{self, SEP};
use std::io::{self, Write};

const USAGE: &str = "usage: cockpit-tui panes <name>[,<name>...], each once, from id session agent command state review";

/// The names a caller may ask, in the order of [`listing`]'s fields.
const NAMES: [&str; 6] = ["id", "session", "agent", "command", "state", "review"];

/// One row per pane: its id, `@cockpit_session`, [`data::GLOB_FIELD`], `@panestate`,
/// `@cockpit_review`, then its command last. Each option goes through `data::clean_option!`, so
/// no value splits a row or a field. tmux 3.8 keeps none in a command (`clean_name` in tmux.c).
fn listing() -> String {
    [
        "#{pane_id}",
        data::clean_option!("@cockpit_session"),
        data::GLOB_FIELD,
        data::clean_option!("@panestate"),
        data::clean_option!("@cockpit_review"),
        "#{pane_current_command}",
    ]
    .join("\u{1f}")
}

/// `cockpit-tui panes <names>`: one line per pane in tmux's order, the fields asked joined by
/// `\x1f`, in the order asked. Exit 0, with no pane too; 1 with one line on stderr when there is
/// no listing, or when a field that needs the agent list is asked and that list is unread or empty;
/// 2 for usage: no names, a name the verb does not know, or one asked twice.
pub fn main(args: &[String]) -> i32 {
    let Some(asked) = names(args) else {
        crate::out::err_line(USAGE);
        return 2;
    };
    let printed = match listed(&asked) {
        Ok(text) => io::stdout().write_all(text.as_bytes()),
        Err(why) => {
            crate::out::err_line(format_args!("cockpit-tui: panes: {why}"));
            return 1;
        }
    };
    match printed {
        Ok(()) => 0,
        Err(e) => {
            crate::out::err_line(format_args!("cockpit-tui: panes: cannot print: {e}"));
            1
        }
    }
}

/// The names asked, as places in [`NAMES`], in the order asked. `None` for no names, a name not
/// in [`NAMES`] or one asked twice.
fn names(args: &[String]) -> Option<Vec<usize>> {
    let [list] = args else { return None };
    let mut asked = Vec::new();
    for name in list.split(',') {
        let at = NAMES.iter().position(|n| *n == name)?;
        if asked.contains(&at) {
            return None;
        }
        asked.push(at);
    }
    Some(asked)
}

/// The rows of [`main`]. With agent, state or review asked, the agent list is read first and an
/// unread or empty list refuses ([`data::agents_read`], [`data::agents_named`]), as resume does:
/// those fields would say no pane runs an agent, and tmux-jump would say no agent needs you.
fn listed(asked: &[usize]) -> Result<String, String> {
    if asked.iter().any(|&at| matches!(NAMES[at], "agent" | "state" | "review")) {
        data::agents_read()?;
        data::agents_named()?;
    }
    let rows = data::pane_listing(&listing(), SEP).map_err(data::listing_why)?;
    let mut text = String::new();
    for row in &rows {
        text.push_str(&shaped(row, asked)?);
        text.push('\n');
    }
    Ok(text)
}

/// One row of [`listing`] as the fields `asked`. agent is 1 when the pane runs an agent by
/// [`data::runs_agent`], the board's rule, else 0. state and review are the pane's only when it
/// runs one, and empty otherwise, so a mark left on a pane whose agent ended is not read.
fn shaped(row: &str, asked: &[usize]) -> Result<String, String> {
    let f: Vec<&str> = row.splitn(NAMES.len(), SEP).collect();
    let [id, session, glob, state, review, command] = f[..] else {
        return Err(format!("tmux gave a pane row of {} fields, not {}", f.len(), NAMES.len()));
    };
    let agent = data::runs_agent(glob, command);
    let flag = if agent { "1" } else { "0" };
    let field = |at: usize| match NAMES[at] {
        "id" => id,
        "session" => session,
        "agent" => flag,
        "command" => command,
        "state" if agent => state,
        "review" if agent => review,
        _ => "",
    };
    Ok(asked.iter().map(|&at| field(at)).collect::<Vec<_>>().join("\u{1f}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(list: &str) -> Option<Vec<usize>> {
        names(&[list.to_string()])
    }

    #[test]
    fn the_listing_cleans_each_option_and_ends_with_the_command() {
        let l = listing();
        for clean in [
            data::clean_option!("@cockpit_session"),
            data::clean_option!("@panestate"),
            data::clean_option!("@cockpit_review"),
        ] {
            assert!(l.contains(&format!("\u{1f}{clean}\u{1f}")), "{clean} is not in {l:?}");
        }
        assert!(l.ends_with("\u{1f}#{pane_current_command}"), "{l:?}");
    }

    #[test]
    fn names_are_known_once_each_and_kept_in_the_order_asked() {
        assert_eq!(asked("review,id"), Some(vec![5, 0]));
        assert_eq!(asked("id,session,agent,command,state,review"), Some(vec![0, 1, 2, 3, 4, 5]));
        assert_eq!(asked(""), None);
        assert_eq!(asked("id,,state"), None);
        assert_eq!(asked("id,pane_pid"), None);
        assert_eq!(asked("id,id"), None);
        assert_eq!(names(&[]), None);
        assert_eq!(names(&["id".to_string(), "state".to_string()]), None);
    }

    #[test]
    fn state_and_review_are_read_only_on_a_pane_that_runs_an_agent() {
        let all = asked("id,session,agent,command,state,review").unwrap();
        let row = |r: &[&str]| r.join("\u{1f}");
        // the glob names it
        let claude = row(&["%1", "s1", "1", "needs-input", "sent", "claude"]);
        assert_eq!(shaped(&claude, &all), Ok(row(&["%1", "s1", "1", "claude", "needs-input", "sent"])));
        // version-shaped, as a live claude renames itself
        let renamed = row(&["%2", "", "0", "running", "pending", "2.1.3"]);
        assert_eq!(shaped(&renamed, &all), Ok(row(&["%2", "", "1", "2.1.3", "running", "pending"])));
        // a mark left on a shell
        let shell = row(&["%3", "s3", "0", "needs-input", "sent", "bash"]);
        assert_eq!(shaped(&shell, &all), Ok(row(&["%3", "s3", "0", "bash", "", ""])));
        assert_eq!(shaped(&shell, &asked("command,id").unwrap()), Ok(row(&["bash", "%3"])));
        assert_eq!(shaped("%4", &all), Err("tmux gave a pane row of 1 fields, not 6".to_string()));
    }
}
