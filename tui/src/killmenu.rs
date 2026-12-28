//! #2978: `cockpit-tui kill-menu`, the question and the kill of the menu's Kill pane, Close window
//! and Kill session rows. The question names every agent the kill ends, in the board's words for a
//! pane and the sessions popup's for a session. tmux's own confirm asks it on the client's status
//! line, and its `y` comes back here with the [`fnv`] of what the question said: the kill goes only
//! while that still holds, and asks again when it does not. The target is the id the menu was
//! opened on, whatever the client shows by then.
//!
//! #3011: `kill-menu close` is the `[x]` on a pane's border. It asks the same question, but for a
//! floating pane with an idle shell, or whose program has ended ([`data::programs`]), which it
//! kills at once.
use crate::board::SHOWN_AFTER;
use crate::data::{self, sessions};
use crate::panel::prompts::fnv;
use crate::pick;
use std::sync::mpsc;

const USAGE: &str = "cockpit-tui: kill-menu: usage: cockpit-tui kill-menu pane %N|session $N <client> [<seen>] | close %N <client>";
const YN: &str = " (y/n)";
/// The fewest cells a long session name is cut to, so the agents after it keep their room.
const NAME_MIN: usize = 8;

/// What a kill would end now.
struct Ask {
    /// The question before the name, the name, and the rest of it: the session's name, or the
    /// pane's programs that are no agents.
    head: String,
    name: String,
    tail: String,
    /// What the yes is about: the kill goes only while this is the same.
    seen: String,
    /// A floating pane with an idle shell, or whose program has ended, which a click on its `[x]`
    /// ends with no question.
    idle: bool,
}

/// The question on one status line of `w` cells: a long name is cut first, then the end, so the
/// agents stay.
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

/// The question about `id`, `None` when it is gone, or why tmux could not say.
fn read(pane: bool, id: &str) -> Result<Option<Ask>, String> {
    if pane {
        let f = format!(
            "#{{?#{{E:@cockpit_own}},own,#{{E:@cockpit_panes}}}} #{{pane_index}} #{{window_index}} #{{pane_floating_flag}} {} #{{pane_tty}} #{{pane_current_command}}",
            data::PANE_PID
        );
        let l = data::tmux_said(&["display-message", "-p", "-t", id, &f]).map_err(|e| e.to_string())?;
        let f: Vec<&str> = l.trim_end_matches('\n').splitn(7, ' ').collect();
        let &[panes, pane, win, floating, pid, tty, cmd] = &f[..] else {
            return Err("tmux gave no whole answer about the pane".into());
        };
        // a pane that is gone gives a line whose fields are empty
        if pane.is_empty() {
            return Ok(None);
        }
        let (front, words) = crate::board::kill_words(id, cmd);
        // a tree that cannot be read names no program and is never idle, so the question comes
        let (programs, idle) = data::programs(pid, tty).unwrap_or_default();
        let idle = idle && floating == "1" && front.is_none() && words == "?";
        let mut head = match panes {
            // [x] on the panel ends that pane alone (#3062)
            "own" => "Close the panel".into(),
            "1" => format!("Close window {win}"),
            _ => format!("Kill pane {pane}"),
        };
        if front.is_some() || !programs.is_empty() {
            head += &format!(" {} ", crate::theme::Theme::load().g.dot);
        }
        if let Some(n) = &front {
            head += n;
            if !programs.is_empty() {
                head += ", ";
            }
        }
        let name = programs.join(", ");
        let seen = format!("{head}{name}{words}");
        return Ok(Some(Ask {
            head,
            name,
            tail: words,
            seen,
            idle,
        }));
    }
    let ask = |name: String, tail: String| Ask {
        head: "kill session ".into(),
        name,
        seen: tail.clone(),
        tail,
        idle: false,
    };
    let Ok(all) = sessions::fetch() else {
        return Ok(Some(ask(id.into(), format!("? {}", crate::board::CANNOT_TELL))));
    };
    let Some(s) = all.into_iter().find(|s| s.id == id) else {
        return Ok(None);
    };
    let e = sessions::ends_of(&s);
    let mut tail = format!("? {}", crate::sessions::agent_words(s.waiting_ends(), &e));
    if let Some(kept) = crate::sessions::kept_words(&e) {
        tail += &format!(" {} {kept}", crate::theme::Theme::load().g.dot);
    }
    let mut a = ask(pick::clean(&s.name), tail);
    // as in the popup, a pane that starts to wait does not change what the kill ends. This question
    // does not count the windows that end, so one more of them asks nothing new.
    a.seen = format!("{:?}", sessions::Ends { windows: 0, ..e });
    Ok(Some(a))
}

/// The width of `client`, from its own row: a format read for a client can answer for another one.
fn width(client: &str) -> Result<usize, String> {
    let l = data::tmux_said(&["list-clients", "-F", "#{client_width} #{client_name}"]).map_err(|e| e.to_string())?;
    let own = l.lines().filter_map(|l| l.split_once(' ')).find(|(_, name)| *name == client);
    own.and_then(|(w, _)| w.parse().ok())
        .ok_or(format!("tmux lists no client {client}"))
}

/// Exit 0 when it asked, killed, or said why not on the client; 2 for a bad argument.
pub fn main(args: &[String]) -> i32 {
    let close = matches!(args, [w, ..] if w == "close");
    let (pane, id, client, seen) = match args {
        [_, id, client] if close && crate::board::is_pane_id(id) => (true, id, client, None),
        [w, id, client, seen @ ..] if w == "pane" && crate::board::is_pane_id(id) && seen.len() < 2 => (true, id, client, seen.first()),
        [w, id, client, seen @ ..] if w == "session" && sessions::is_sid(id) && seen.len() < 2 => (false, id, client, seen.first()),
        _ => {
            crate::out::err_line(USAGE);
            return 2;
        }
    };
    let say = |t: &str| data::tmux_set(&["display-message", "-c", client, "-l", &pick::shown_text(t)]);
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
    let ask = match found {
        Ok(Ok(Some(ask))) => ask,
        Ok(Ok(None)) => {
            say(&format!("cockpit: that {what} is gone, nothing killed"));
            return 0;
        }
        Ok(Err(why)) => {
            say(&format!("cockpit: nothing killed: {why}"));
            return 0;
        }
        Err(_) => {
            say(&format!("cockpit: nothing killed: the read of the {what} failed"));
            return 0;
        }
    };
    let now = format!("{:016x}", fnv(&ask.seen));
    if seen == Some(&now) || (close && ask.idle) {
        let verb = if pane { "kill-pane" } else { "kill-session" };
        if let Err(why) = data::tmux_write_said(&[verb, "-t", id]) {
            let said = why.named_as(&format!("the kill of the {what}"), |e| format!("the {what} was not killed: {e}"));
            say(&format!("cockpit: {said}"));
        }
        return 0;
    }
    let asked = width(client).and_then(|w| {
        let prompt = literal(&fitted(&ask, seen.is_some(), w));
        // confirm-before expands its command once as it asks and parses the result, so ## keeps the
        // binary's path and the client's name for run-shell's own read at the y, which gives them to
        // sh as they are quoted
        let yes = format!("run-shell -b \"##{{@cockpit_tui_cmd}} kill-menu {what} '{id}' '##{{client_name}}' {now}\"");
        data::tmux_said(&["confirm-before", "-b", "-t", client, "-p", &prompt, &yes]).map_err(|e| e.to_string())
    });
    if let Err(why) = asked {
        say(&format!(
            "cockpit: the {what} was not killed: the question could not be asked: {why}"
        ));
    }
    0
}
