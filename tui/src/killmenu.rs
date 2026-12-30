//! #2978: `cockpit-tui kill-menu`, the question and the kill of the menu's Kill pane, Close window
//! and Kill session rows. The question names every agent the kill ends, in the board's words for a
//! pane and the sessions popup's for a session. [`choose`] asks it in a popup, with a row for each
//! answer (#3238). Where the client has no room for that, tmux's own confirm asks on its status line,
//! and its `y` comes back here with the [`fnv`] of what the question said. The kill goes only while
//! what was asked still holds, and asks again when it does not. The target is the id the menu was
//! opened on, whatever the client shows by then.
//!
//! #3011: `kill-menu close` is the `[x]` on a pane's border. It asks the same question, but for a
//! floating pane with an idle shell, or whose program has ended ([`data::programs`]), which it
//! kills at once.
use crate::board::SHOWN_AFTER;
use crate::data::{self, sessions};
use crate::panel::prompts::fnv;
use crate::{choose, chrome, fit, pick};
use ratatui::layout::Rect;
use std::sync::mpsc;

const USAGE: &str = "cockpit-tui: kill-menu: usage: cockpit-tui kill-menu pane %N|session $N <client> [<seen>] | close %N <client>";
const YN: &str = " (y/n)";
/// The fewest cells a long session name is cut to, so the agents after it keep their room.
const NAME_MIN: usize = 8;

/// What a kill would end now.
struct Ask {
    /// The kill in the menu's words, and what it goes to.
    verb: &'static str,
    what: String,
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

impl Ask {
    fn head(&self, again: bool) -> String {
        format!("{}{}", if again { "This changed: " } else { "" }, self.head)
    }
}

/// What the popup runs. Each value comes in by its environment, so no shell reads one, and the mark in
/// front says that the popup is cockpit's own (`@cockpit_own`). tmux gives the popup's status: [`YES`],
/// [`BROKE`], or anything else for a no.
const POPUP: &str = "COCKPIT_POPUP=1 sh -c 'a=$(\"$ASK_BIN\" choose \"$ASK_TITLE\" \"\" \"$ASK_SAY\" back n \"No, go back\" \"\" y \"$ASK_YES\" \"\") || exit 11; [ \"$a\" = y ] && exit 10; exit 0'";
const YES: i32 = 10;
const BROKE: i32 = 11;
/// The cells of a popup's border, both sides.
const BORDER: u16 = 2;

/// The columns and rows of the popup that shows all of `say` and its two rows, by [`fit::fit`]. `None` when `c` has
/// no room for them.
fn room(say: &str, c: &Client) -> Result<Option<(u16, u16)>, String> {
    let g = crate::theme::Theme::load().g;
    let sized = |rows: u16| {
        let (w, h) = fit::fit("kill", (c.w.into(), c.free.into()), (&c.most.0, &c.most.1), rows.into())?;
        Ok::<_, String>((w as u16, h as u16))
    };
    let shows = |(w, h): (u16, u16)| choose::fits(&g, say, 2, Rect::new(0, 0, w.saturating_sub(BORDER), h.saturating_sub(BORDER)));
    let (w, _) = sized(0)?;
    let Some(rows) = (1..=c.free).find(|h| shows((w, *h))) else {
        return Ok(None);
    };
    let at = sized(rows - BORDER)?;
    Ok(shows(at).then_some(at))
}

/// Whether the person says yes in a popup of `size` on `client`.
fn asked(a: &Ask, say: &str, id: &str, client: &str, (w, h): (u16, u16), frame: &str) -> Result<bool, String> {
    let bin = std::env::current_exe().map_err(|e| e.to_string())?;
    let env = [
        format!("COCKPIT_POPUP_CLIENT={client}"),
        format!("ASK_BIN={}", bin.display()),
        format!("ASK_TITLE={}", a.verb),
        format!("ASK_SAY={say}"),
        format!("ASK_YES={} {}", a.verb, a.what),
    ];
    let title = chrome::title(&crate::theme::Theme::load().g, usize::from(w).saturating_sub(6), a.verb, "");
    let (w, h) = (w.to_string(), h.to_string());
    let mut args = vec!["display-popup", "-c", client, "-t", id, "-w", &w, "-h", &h, "-T", &title];
    args.extend(frame.split_whitespace());
    args.extend(env.iter().flat_map(|e| ["-e", e.as_str()]));
    args.extend(["-E", POPUP]);
    match data::tmux_waits(&args)? {
        BROKE => Err("cockpit-tui choose failed in the popup".into()),
        code => Ok(code == YES),
    }
}

/// The question on one status line of `w` cells: a long name is cut first, then the end, so the
/// agents stay.
fn fitted(a: &Ask, again: bool, w: usize) -> String {
    use unicode_width::UnicodeWidthStr;
    let g = crate::theme::Theme::load().g;
    let head = a.head(again);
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
        let (verb, what) = match panes {
            // [x] on the panel ends that pane alone (#3062)
            "own" => ("Close", "the panel"),
            "1" => ("Close window", win),
            _ => ("Kill pane", pane),
        };
        let mut head = format!("{verb} {what}");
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
            verb,
            what: what.into(),
            head,
            name,
            tail: words,
            seen,
            idle,
        }));
    }
    let ask = |name: String, tail: String| Ask {
        verb: "Kill session",
        what: name.clone(),
        head: "Kill session ".into(),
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

/// A client's columns, its rows less the status bar's, and the user's `@cockpit_popup_width` and `_height`, and
/// `@cockpit_popup_frame`.
struct Client {
    w: u16,
    free: u16,
    most: (String, String),
    frame: String,
}

/// `client`, from its own row: a format read for a client can answer for another one.
fn size(client: &str) -> Result<Client, String> {
    let f = [
        "client_width",
        "client_height",
        "status",
        "@cockpit_popup_width",
        "@cockpit_popup_height",
        "E:@cockpit_popup_frame",
        "client_name",
    ];
    let f = f.map(|f| format!("#{{{f}}}")).join("\u{1f}");
    let l = data::tmux_said(&["list-clients", "-F", &f]).map_err(|e| e.to_string())?;
    let own = l
        .lines()
        .map(|l| l.splitn(7, '\u{1f}').collect::<Vec<_>>())
        .find(|f| f.get(6) == Some(&client));
    own.and_then(|f| {
        let bar = match f[2] {
            "off" => 0,
            n => n.parse().unwrap_or(1),
        };
        Some(Client {
            w: f[0].parse().ok()?,
            free: f[1].parse::<u16>().ok()?.saturating_sub(bar),
            most: (f[3].into(), f[4].into()),
            frame: f[5].into(),
        })
    })
    .ok_or(format!("tmux gives no size of the client {client}"))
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
    let find = || {
        let (tx, rx) = mpsc::channel();
        let of = id.clone();
        std::thread::spawn(move || {
            let _ = tx.send(read(pane, &of));
        });
        let found = rx.recv_timeout(SHOWN_AFTER).or_else(|_| {
            say(&format!("cockpit: checking what runs in the {what} ..."));
            rx.recv()
        });
        match found {
            Ok(Ok(Some(ask))) => return Some(ask),
            Ok(Ok(None)) => say(&format!("cockpit: that {what} is gone, nothing killed")),
            Ok(Err(why)) => say(&format!("cockpit: nothing killed: {why}")),
            Err(_) => say(&format!("cockpit: nothing killed: the read of the {what} failed")),
        }
        None
    };
    let mut seen = seen.cloned();
    while let Some(ask) = find() {
        let now = format!("{:016x}", fnv(&ask.seen));
        if seen.as_ref() == Some(&now) || (close && seen.is_none() && ask.idle) {
            let verb = if pane { "kill-pane" } else { "kill-session" };
            if let Err(why) = data::tmux_write_said(&[verb, "-t", id]) {
                let said = why.named_as(&format!("the kill of the {what}"), |e| format!("the {what} was not killed: {e}"));
                say(&format!("cockpit: {said}"));
            }
            break;
        }
        let again = seen.is_some();
        let words = format!("{}{}{}", ask.head(again), ask.name, ask.tail);
        let yes = size(client).and_then(|c| match room(&words, &c)? {
            Some(fits) => asked(&ask, &words, id, client, fits, &c.frame),
            None => {
                let prompt = literal(&fitted(&ask, again, c.w.into()));
                // confirm-before expands its command once as it asks and parses the result, so ## keeps the
                // binary's path and the client's name for run-shell's own read at the y, which gives them to
                // sh as they are quoted
                let yes = format!("run-shell -b \"##{{@cockpit_tui_cmd}} kill-menu {what} '{id}' '##{{client_name}}' {now}\"");
                data::tmux_said(&["confirm-before", "-b", "-t", client, "-p", &prompt, &yes]).map_err(|e| e.to_string())?;
                Ok(false)
            }
        });
        match yes {
            Ok(true) => seen = Some(now),
            Ok(false) => break,
            Err(why) => {
                say(&format!(
                    "cockpit: the {what} was not killed: the question could not be asked: {why}"
                ));
                break;
            }
        }
    }
    0
}
