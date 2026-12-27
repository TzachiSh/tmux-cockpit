//! #2978: `cockpit-tui kill-menu`, the question and the kill of the menu's Kill pane, Close window
//! and Kill session rows. The question names every agent the kill ends, in the board's words for a
//! pane and the sessions popup's for a session. tmux's own confirm asks it on the client's status
//! line, and its `y` comes back here with the [`fnv`] of what the question said: the kill goes only
//! while that still holds, and asks again when it does not. The target is the id the menu was
//! opened on, whatever the client shows by then.
use crate::board::SHOWN_AFTER;
use crate::data::{self, sessions};
use crate::panel::prompts::fnv;
use crate::pick;
use std::sync::mpsc;

const USAGE: &str = "cockpit-tui: kill-menu: usage: cockpit-tui kill-menu pane %N|session $N <client> [<seen>]";
const YN: &str = " (y/n)";
/// The fewest cells a long session name is cut to, so the agents after it keep their room.
const NAME_MIN: usize = 8;

/// What a kill would end now.
struct Ask {
    /// The question before the session's name, the name, and the rest of it.
    head: String,
    name: String,
    tail: String,
    /// What the yes is about: the kill goes only while this is the same.
    seen: String,
}

/// The question on one status line of `w` cells: a long name is cut first, then the end, so the
/// count of the agents stays.
fn fitted(a: &Ask, again: bool, w: usize) -> String {
    use unicode_width::UnicodeWidthStr;
    let g = crate::theme::Theme::load().g;
    let head = format!("{}{}", if again { "This changed: " } else { "" }, a.head);
    let room = w.saturating_sub(YN.len());
    let name = g.trunc(&a.name, room.saturating_sub(head.width() + a.tail.width()).max(NAME_MIN));
    g.trunc(&format!("{head}{name}{}", a.tail), room) + YN
}

/// tmux expands a prompt as a format and then as a time: a doubled `#` and `%` stay themselves.
fn literal(s: &str) -> String {
    s.replace('#', "##").replace('%', "%%")
}

/// The question about `id`, or `None` when it is gone.
fn read(pane: bool, id: &str) -> Option<Ask> {
    if pane {
        const F: &str = "#{window_panes} #{pane_index} #{window_index} #{pane_current_command}";
        let l = data::tmux(&["display-message", "-p", "-t", id, F])?;
        let mut f = l.trim_end().splitn(4, ' ');
        let (panes, pane, win) = (f.next()?, f.next()?, f.next()?);
        // a pane that is gone gives a line with no field in it
        if panes.is_empty() {
            return None;
        }
        let words = crate::board::kill_words(id, f.next().unwrap_or(""));
        let head = match panes {
            "1" => format!("Close window {win}"),
            _ => format!("Kill pane {pane}"),
        };
        let seen = format!("{head}{words}");
        return Some(Ask {
            head,
            name: String::new(),
            tail: words,
            seen,
        });
    }
    let ask = |name: String, tail: String| Ask {
        head: "kill session ".into(),
        name,
        seen: tail.clone(),
        tail,
    };
    let Ok(all) = sessions::fetch() else {
        return Some(ask(id.into(), format!("? {}", crate::board::CANNOT_TELL)));
    };
    let s = all.into_iter().find(|s| s.id == id)?;
    let e = sessions::ends_of(&s);
    let mut a = ask(pick::clean(&s.name), format!("? {}", crate::sessions::agent_words(s.waiting(), &e)));
    // as in the popup, a pane that starts to wait does not change what the kill ends
    a.seen = format!("{e:?}");
    Some(a)
}

/// Exit 0 when it asked, killed, or said why not on the client; 2 for a bad argument.
pub fn main(args: &[String]) -> i32 {
    let (pane, id, client, seen) = match args {
        [w, id, client, seen @ ..] if w == "pane" && crate::board::is_pane_id(id) && seen.len() < 2 => (true, id, client, seen.first()),
        [w, id, client, seen @ ..] if w == "session" && is_session(id) && seen.len() < 2 => (false, id, client, seen.first()),
        _ => {
            crate::out::err_line(USAGE);
            return 2;
        }
    };
    let say = |t: &str| data::tmux_set(&["display-message", "-c", client, "-l", &pick::clean(t)]);
    let what = if pane { "pane" } else { "session" };
    let (tx, rx) = mpsc::channel();
    let of = id.clone();
    std::thread::spawn(move || {
        let _ = tx.send(read(pane, &of));
    });
    let found = rx.recv_timeout(SHOWN_AFTER).or_else(|_| {
        say(&format!("cockpit: checking what runs in the {what} ..."));
        rx.recv()
    });
    let Ok(Some(ask)) = found else {
        say(&format!("cockpit: that {what} is gone, nothing killed"));
        return 0;
    };
    let now = format!("{:016x}", fnv(&ask.seen));
    if seen == Some(&now) {
        let verb = if pane { "kill-pane" } else { "kill-session" };
        if let Err(why) = data::tmux_write_said(&[verb, "-t", id]) {
            say(&format!("cockpit: the {what} was not killed: {why}"));
        }
        return 0;
    }
    let width = data::tmux(&["display-message", "-p", "-c", client, "#{client_width}"]);
    let width = width.and_then(|w| w.trim().parse().ok()).unwrap_or(80);
    let prompt = literal(&fitted(&ask, seen.is_some(), width));
    // run-shell expands both formats when y is pressed, the client being the one that pressed it
    let yes = format!("run-shell -b \"#{{@cockpit_tui_cmd}} kill-menu {what} '{id}' '#{{client_name}}' {now}\"");
    if let Err(why) = data::tmux_said(&["confirm-before", "-b", "-t", client, "-p", &prompt, &yes]) {
        say(&format!(
            "cockpit: the {what} was not killed: the question could not be asked: {why}"
        ));
    }
    0
}

fn is_session(id: &str) -> bool {
    id.strip_prefix('$').is_some_and(data::agents::all_digits)
}
