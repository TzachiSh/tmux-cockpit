//! `cockpit-tui panes <name>[,<name>...]` (#2718): the one pane listing, [`data::pane_listing`],
//! for the scripts. Cockpit's own panes are left out, and a listing tmux's format time limit cut
//! is read again, so a script never takes a cut listing for fewer panes. Each name is a field the verb
//! knows, never a tmux format. tmux-jump asks `id,state,review`, lib/writes.sh's writes_elsewhere
//! `id,session,runs`, the board's kill `id`, the board's resume `id,made` and agent-state's
//! account-mod held `id,bill_mod,bill,bill_file,bill_said`, to read its write back (#2774), and the
//! verb knows no other name until a caller needs one.
use crate::data::{self, SEP};
use std::io::{self, Write};

const USAGE: &str =
    "usage: cockpit-tui panes <name>[,<name>...], each once, from id state review session runs made bill_mod bill bill_file bill_said";

/// The names a caller may ask.
const NAMES: [&str; 10] = [
    "id",
    "state",
    "review",
    "session",
    "runs",
    "made",
    "bill_mod",
    "bill",
    "bill_file",
    "bill_said",
];

/// How many fields each row of [`listing`] has.
const FIELDS_N: usize = 12;

/// One row per pane: its id, [`data::GLOB_FIELD`], `@panestate`, the one the bar shows of it
/// (`@cockpit_pstate`, #3036, `unset` with no such format), `@cockpit_review`,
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
        "#{?#{@cockpit_pstate},#{E:@cockpit_pstate},unset}",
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
/// `\x1f`, in the order asked. A pane whose window is in more than one session, by a session group
/// or a link, is one line too (#3046). Exit 0, with no pane too; 1 with one line on stderr when there is
/// no listing, when a field that needs the agent list is asked and that list is unread or empty, or
/// when state is asked and `@cockpit_pstate`, the bar's format for it, is not set; 2 for usage: no
/// names, a name the verb does not know, or one asked twice.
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

/// The rows of [`main`]. With state, review or runs asked, the agent list is read first and an
/// unread or empty list refuses ([`data::agents_read`], [`data::agents_named`]), as resume does:
/// those fields would say no pane runs an agent, tmux-jump would say no agent is waiting for you, and
/// writes_elsewhere would read no session as live.
fn listed(asked: &[usize]) -> Result<String, String> {
    if asked.iter().any(|&at| matches!(NAMES[at], "state" | "review" | "runs")) {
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

/// One row of [`listing`] as the fields `asked`. runs is 1 when the claude session of the
/// pane's `@cockpit_session` runs in it, by [`data::session_runs`], the rule `cockpit-tui resume`
/// reads too (#1719), and 0 otherwise. This listing reads no process tree, so a claude tmux names by
/// its wrapper is 0 here. state is the one the bar shows, so tmux-jump finds each pane the bar counts, a
/// waiting claude's behind any program too (#3036). review is the pane's only when it runs an agent, by
/// [`data::runs_agent`], and empty otherwise, so a mark left on a pane whose agent ended is not read.
/// session, made and the bill's four are the pane's either way: what is written there is what a
/// caller checks.
fn shaped(row: &str, asked: &[usize]) -> Result<String, String> {
    let f: Vec<&str> = row.splitn(FIELDS_N, SEP).collect();
    let [
        id,
        glob,
        state,
        shown,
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
    if shown == "unset" && asked.iter().any(|&at| NAMES[at] == "state") {
        return Err("@cockpit_pstate is not set, so no pane's state can be read: load the plugin again".into());
    }
    let agent = data::runs_agent(glob, command);
    let field = |at: usize| match NAMES[at] {
        "id" => id,
        "state" => shown,
        "review" if agent => review,
        "session" => session,
        "runs" if data::session_runs(command, state, false, false, session) => "1",
        "runs" => "0",
        "made" => made,
        "bill_mod" => bill_mod,
        "bill" => bill,
        "bill_file" => bill_file,
        "bill_said" => bill_said,
        _ => "",
    };
    Ok(asked.iter().map(|&at| field(at)).collect::<Vec<_>>().join("\u{1f}"))
}
