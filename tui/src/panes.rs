//! `cockpit-tui panes <name>[,<name>...]` (#2718): the one pane listing, [`data::pane_listing`],
//! for the scripts. Cockpit's own popups are left out, and a listing tmux's format time limit cut
//! is read again, so a script never takes a cut listing for fewer panes. Each name is a field the verb
//! knows, never a tmux format. tmux-jump asks `id,state,review`, lib/writes.sh's writes_elsewhere
//! `id,session,agent`, the board's kill `id`, the board's resume `id,made` and agent-state's
//! account-mod held `id,bill_mod,bill,bill_file,bill_said`, to read its write back (#2774), and the
//! verb knows no other name until a caller needs one.
use crate::data::{self, SEP};
use std::io::{self, Write};

const USAGE: &str =
    "usage: cockpit-tui panes <name>[,<name>...], each once, from id state review session agent made bill_mod bill bill_file bill_said";

/// The names a caller may ask.
const NAMES: [&str; 10] = [
    "id",
    "state",
    "review",
    "session",
    "agent",
    "made",
    "bill_mod",
    "bill",
    "bill_file",
    "bill_said",
];

/// How many fields each row of [`listing`] has.
const FIELDS_N: usize = 11;

/// One row per pane: its id, [`data::GLOB_FIELD`], `@panestate`, `@cockpit_review`,
/// `@cockpit_session`, `@cockpit_made` (the token the board's resume sets on the pane it makes,
/// #2746), the account mod's mark `@cockpit_bill_mod`, `@cockpit_bill`, `@cockpit_bill_file` and
/// `@cockpit_bill_said` (#2774), then its command last, the glob flag and the command for the
/// board's agent rule. Each option goes through `data::clean_option!`, so no value splits a row or
/// a field. tmux 3.8 keeps none in a command (`clean_name` in tmux.c).
fn listing() -> String {
    [
        "#{pane_id}",
        data::GLOB_FIELD,
        data::clean_option!("@panestate"),
        data::clean_option!("@cockpit_review"),
        data::clean_option!("@cockpit_session"),
        data::clean_option!("@cockpit_made"),
        data::clean_option!("@cockpit_bill_mod"),
        data::clean_option!("@cockpit_bill"),
        data::clean_option!("@cockpit_bill_file"),
        data::clean_option!("@cockpit_bill_said"),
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

/// The rows of [`main`]. With state, review or agent asked, the agent list is read first and an
/// unread or empty list refuses ([`data::agents_read`], [`data::agents_named`]), as resume does:
/// those fields would say no pane runs an agent, tmux-jump would say no agent needs you, and
/// writes_elsewhere would read no session as live.
fn listed(asked: &[usize]) -> Result<String, String> {
    if asked.iter().any(|&at| matches!(NAMES[at], "state" | "review" | "agent")) {
        data::agents_read()?;
        data::agents_named()?;
    }
    let rows = data::pane_listing("panes listing", &listing(), SEP).map_err(data::listing_why)?;
    let mut text = String::new();
    for row in &rows {
        text.push_str(&shaped(row, asked)?);
        text.push('\n');
    }
    Ok(text)
}

/// One row of [`listing`] as the fields `asked`. agent is 1 when the pane runs an agent by
/// [`data::runs_agent`], the board's rule, and 0 otherwise. state and review are the pane's only
/// when it runs one, and empty otherwise, so a mark left on a pane whose agent ended is not read.
/// session, made and the bill's four are the pane's either way: what is written there is what a
/// caller checks.
fn shaped(row: &str, asked: &[usize]) -> Result<String, String> {
    let f: Vec<&str> = row.splitn(FIELDS_N, SEP).collect();
    let [
        id,
        glob,
        state,
        review,
        session,
        made,
        bill_mod,
        bill,
        bill_file,
        bill_said,
        command,
    ] = f[..]
    else {
        return Err(format!("tmux gave a pane row of {} fields, not {FIELDS_N}", f.len()));
    };
    let agent = data::runs_agent(glob, command);
    let field = |at: usize| match NAMES[at] {
        "id" => id,
        "state" if agent => state,
        "review" if agent => review,
        "session" => session,
        "agent" if agent => "1",
        "agent" => "0",
        "made" => made,
        "bill_mod" => bill_mod,
        "bill" => bill,
        "bill_file" => bill_file,
        "bill_said" => bill_said,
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
            data::clean_option!("@panestate"),
            data::clean_option!("@cockpit_review"),
            data::clean_option!("@cockpit_session"),
            data::clean_option!("@cockpit_made"),
            data::clean_option!("@cockpit_bill_mod"),
            data::clean_option!("@cockpit_bill"),
            data::clean_option!("@cockpit_bill_file"),
            data::clean_option!("@cockpit_bill_said"),
        ] {
            assert!(l.contains(&format!("\u{1f}{clean}\u{1f}")), "{clean} is not in {l:?}");
        }
        assert!(l.ends_with("\u{1f}#{pane_current_command}"), "{l:?}");
    }

    #[test]
    fn names_are_known_once_each_and_kept_in_the_order_asked() {
        assert_eq!(asked("review,id"), Some(vec![2, 0]));
        assert_eq!(asked("id,state,review"), Some(vec![0, 1, 2]));
        assert_eq!(asked("id,session,agent"), Some(vec![0, 3, 4]));
        assert_eq!(asked("id,made"), Some(vec![0, 5]));
        assert_eq!(asked("id,bill_mod,bill,bill_file,bill_said"), Some(vec![0, 6, 7, 8, 9]));
        assert_eq!(asked("bill,bill"), None);
        assert_eq!(asked(""), None);
        assert_eq!(asked("command"), None);
        assert_eq!(asked("id,glob"), None);
        assert_eq!(asked("id,,state"), None);
        assert_eq!(asked("id,pane_pid"), None);
        assert_eq!(asked("id,id"), None);
        assert_eq!(names(&[]), None);
        assert_eq!(names(&["id".to_string(), "state".to_string()]), None);
    }

    #[test]
    fn state_and_review_are_read_only_on_a_pane_that_runs_an_agent() {
        let all = asked("id,state,review").unwrap();
        let row = |r: &[&str]| r.join("\u{1f}");
        // the glob names it
        let claude = row(&["%1", "1", "needs-input", "sent", "s1", "", "", "", "", "", "claude"]);
        assert_eq!(shaped(&claude, &all), Ok(row(&["%1", "needs-input", "sent"])));
        // version-shaped, as a live claude renames itself
        let renamed = row(&["%2", "0", "running", "pending", "s2", "", "", "", "", "", "2.1.3"]);
        assert_eq!(shaped(&renamed, &all), Ok(row(&["%2", "running", "pending"])));
        // a mark left on a shell
        let shell = row(&["%3", "0", "needs-input", "sent", "s3", "b1t2n3", "", "", "", "", "bash"]);
        assert_eq!(shaped(&shell, &all), Ok(row(&["%3", "", ""])));
        // made is read on any pane
        assert_eq!(shaped(&shell, &asked("id,made").unwrap()), Ok(row(&["%3", "b1t2n3"])));
        assert_eq!(shaped(&claude, &asked("review,id").unwrap()), Ok(row(&["sent", "%1"])));
        assert_eq!(shaped("%4", &all), Err("tmux gave a pane row of 1 fields, not 11".to_string()));
    }

    /// #2718: agent says the board's rule as 1 or 0, and session is the pane's whether it runs an
    /// agent or not, as writes_elsewhere needs its own pane's session and every live one.
    #[test]
    fn agent_is_the_boards_rule_and_session_is_every_panes() {
        let sa = asked("id,session,agent").unwrap();
        let row = |r: &[&str]| r.join("\u{1f}");
        let claude = row(&["%1", "1", "", "", "s1", "", "", "", "", "", "claude"]);
        assert_eq!(shaped(&claude, &sa), Ok(row(&["%1", "s1", "1"])));
        let renamed = row(&["%2", "0", "", "", "s2", "", "", "", "", "", "2.1.3"]);
        assert_eq!(shaped(&renamed, &sa), Ok(row(&["%2", "s2", "1"])));
        let shell = row(&["%3", "0", "", "", "s3", "", "", "", "", "", "bash"]);
        assert_eq!(shaped(&shell, &sa), Ok(row(&["%3", "s3", "0"])));
    }

    /// #2774: the bill's four fields are the pane's whatever it runs, each in its own place, as
    /// agent-state's account-mod held reads its write back with them.
    #[test]
    fn the_bill_fields_are_the_panes_own_in_the_order_asked() {
        let bill = asked("id,bill_mod,bill,bill_file,bill_said").unwrap();
        let row = |r: &[&str]| r.join("\u{1f}");
        let shell = row(&["%5", "0", "", "", "", "", "held", "2", "/t/2", "on 2", "bash"]);
        assert_eq!(shaped(&shell, &bill), Ok(row(&["%5", "held", "2", "/t/2", "on 2"])));
        assert_eq!(shaped(&shell, &asked("bill_said,bill_file").unwrap()), Ok(row(&["on 2", "/t/2"])));
    }
}
