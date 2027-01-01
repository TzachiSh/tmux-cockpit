//! #2978: `cockpit-tui kill-menu`, the question and the kill of the menu's Kill pane, Kill window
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
use crate::kill::{self, Ask};
use crate::panel::prompts::fnv;
use crate::{choose, chrome, fit, pick};
use ratatui::layout::Rect;
use std::sync::mpsc;
use unicode_width::UnicodeWidthStr;

const USAGE: &str = "cockpit-tui: kill-menu: usage: cockpit-tui kill-menu pane %N|session $N <client> [<seen>] | close %N <client>";
const YN: &str = " (y/n)";
/// The fewest cells a long session name is cut to, so the agents after it keep their room.
const NAME_MIN: usize = 8;

/// What the popup runs, as the words of `sh -c`. Each value comes in by its environment, so no shell reads one. tmux
/// gives the popup's status: [`YES`], [`BROKE`], or anything else for a no.
const ASKS: &str = "a=$(\"$ASK_BIN\" choose \"$ASK_TITLE\" name \"$ASK_FACT\" \"$ASK_SAY\" \"$ASK_LOST\" back n \"No, go back\" \"\" y \"$ASK_YES\" \"\") || exit 11; [ \"$a\" = y ] && exit 10; exit 0";
const YES: i32 = 10;
const BROKE: i32 = 11;
/// scripts/popup-ask's status when no popup opened.
const REFUSED: i32 = 12;
/// The cells of a popup's border, both sides.
const BORDER: u16 = 2;

/// The columns and rows of the popup that shows all of `say`, `lost` and its two rows, by [`fit::fit`]. `None` when `c` has
/// no room for them.
fn room(say: &str, lost: &str, c: &Client) -> Result<Option<(u16, u16)>, String> {
    let g = crate::theme::Theme::load().g;
    let sized = |rows: u16| {
        let (w, h) = fit::fit("kill", (c.w.into(), c.free.into()), (&c.most.0, &c.most.1), (0, rows.into()))?;
        Ok::<_, String>((w as u16, h as u16))
    };
    let shows = |(w, h): (u16, u16)| {
        choose::fits(
            &g,
            say,
            lost,
            2,
            Rect::new(0, 0, w.saturating_sub(BORDER), h.saturating_sub(BORDER)),
        )
    };
    let (w, _) = sized(0)?;
    let Some(rows) = (1..=c.free).find(|h| shows((w, *h))) else {
        return Ok(None);
    };
    let at = sized(rows - BORDER)?;
    Ok(shows(at).then_some(at))
}

/// Whether the person says yes in a popup of `size` on `client`. scripts/popup-ask opens it, by the opener of every
/// cockpit popup (`popup_open`), found by the plugin's folder that cockpit.tmux puts in TMUX_COCKPIT_DIR.
/// The script's status alone says what came of it: [`REFUSED`] has why as the last line on its stderr, where bash
/// may write lines of its own.
fn asked(a: &Ask, say: &str, id: &str, client: &str, (w, h): (u16, u16)) -> Result<bool, String> {
    let plugin = std::env::var_os("TMUX_COCKPIT_DIR")
        .filter(|v| !v.is_empty())
        .ok_or("TMUX_COCKPIT_DIR is not set, so the popup's script is not found")?;
    let bin = std::env::current_exe().map_err(|e| e.to_string())?;
    let env = [
        format!("ASK_BIN={}", bin.display()),
        format!("ASK_TITLE={}", a.title()),
        format!("ASK_FACT={}", a.fact),
        format!("ASK_SAY={say}"),
        format!("ASK_LOST={}", a.lost),
        format!("ASK_YES={}", a.yes),
    ];
    let (name, fact) = chrome::title_parts(
        &crate::theme::Theme::load().g,
        usize::from(w).saturating_sub(6),
        &a.title(),
        chrome::Fact::Name(&a.fact),
    );
    let (w, h) = (w.to_string(), h.to_string());
    let ran = std::process::Command::new(std::path::Path::new(&plugin).join("scripts/popup-ask"))
        .args([client, id, &w, &h, &name, &fact])
        .args(&env)
        .args(["--", "sh", "-c", ASKS])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("scripts/popup-ask did not start: {e}"))?;
    match ran.status.code() {
        Some(REFUSED) => {
            let said = String::from_utf8_lossy(&ran.stderr);
            Err(said
                .lines()
                .rfind(|l| !l.trim().is_empty())
                .unwrap_or("scripts/popup-ask did not say why")
                .trim()
                .into())
        }
        Some(BROKE) => Err("cockpit-tui choose failed in the popup".into()),
        code => Ok(code == Some(YES)),
    }
}

/// The question on one status line of `w` cells: it says the most that has room beside a name cut to
/// [`NAME_MIN`], and with no room for the least of it the end is cut.
fn fitted(a: &Ask, again: bool, w: usize) -> String {
    let g = crate::theme::Theme::load().g;
    let head = format!("{}{}", if again { kill::CHANGED } else { "" }, a.verb);
    let room = w.saturating_sub(YN.len());
    let least = head.width() + a.name.width().min(NAME_MIN);
    let [all, less, min] = a.briefs().map(|b| format!("? {b}"));
    let tail = [all, less].into_iter().find(|t| least + t.width() <= room).unwrap_or(min);
    let tail = tail.trim_end();
    let name = g.trunc(&a.name, room.saturating_sub(head.width() + tail.width()).max(NAME_MIN));
    g.trunc(&format!("{head}{name}{tail}"), room) + YN
}

/// tmux expands a prompt as a format and then as a time: a doubled `#` and `%` stay themselves.
fn literal(s: &str) -> String {
    s.replace('#', "##").replace('%', "%%")
}

/// The question about `id`, and whether a click on `[x]` ends it with no question ([`kill::pane`]). `None` when it
/// is gone, or why tmux could not say.
fn read(pane: bool, id: &str) -> Result<Option<(Ask, bool)>, String> {
    if pane {
        return kill::pane(id);
    }
    let Ok(all) = sessions::fetch() else {
        return Err("tmux gave no list of the sessions".into());
    };
    let of = |s: sessions::Sess| (kill::session(&s, &sessions::ends_of(&s), false), false);
    Ok(all.into_iter().find(|s| s.id == id).map(of))
}

/// A client's columns, its rows less the status bar's, and the user's `@cockpit_popup_width` and `_height`.
struct Client {
    w: u16,
    free: u16,
    most: (String, String),
}

/// `client`, from its own row: a format read for a client can answer for another one.
fn size(client: &str) -> Result<Client, String> {
    let f = [
        "client_width",
        "client_height",
        "status",
        "@cockpit_popup_width",
        "@cockpit_popup_height",
        "client_name",
    ];
    let f = f.map(|f| format!("#{{{f}}}")).join("\u{1f}");
    let l = data::tmux_said(&["list-clients", "-F", &f]).map_err(|e| e.to_string())?;
    let own = l
        .lines()
        .map(|l| l.splitn(6, '\u{1f}').collect::<Vec<_>>())
        .find(|f| f.get(5) == Some(&client));
    own.and_then(|f| {
        let bar = match f[2] {
            "off" => 0,
            n => n.parse().unwrap_or(1),
        };
        Some(Client {
            w: f[0].parse().ok()?,
            free: f[1].parse::<u16>().ok()?.saturating_sub(bar),
            most: (f[3].into(), f[4].into()),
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
    let show = |t: &str| data::tmux_set(&["display-message", "-c", client, "-l", t]);
    let say = |t: &str| show(&pick::shown_error(t));
    let what = if pane { "pane" } else { "session" };
    let open = |why: &str| format!("cockpit: the {what} is still open: {why}. Try again");
    let find = || {
        let (tx, rx) = mpsc::channel();
        let of = id.clone();
        std::thread::spawn(move || {
            let _ = tx.send(read(pane, &of));
        });
        let found = rx.recv_timeout(SHOWN_AFTER).or_else(|_| {
            show(&pick::shown_text(&format!("cockpit: checking what runs in the {what} ...")));
            rx.recv()
        });
        match found {
            Ok(Ok(Some(ask))) => return Some(ask),
            Ok(Ok(None)) => say(&format!("cockpit: that {what} is closed already")),
            Ok(Err(why)) => say(&open(&why)),
            Err(_) => say(&open("tmux didn't answer")),
        }
        None
    };
    let mut seen = seen.cloned();
    while let Some((ask, idle)) = find() {
        let now = format!("{:016x}", fnv(&ask.seen));
        if seen.as_ref() == Some(&now) || (close && seen.is_none() && idle) {
            let verb = if pane { "kill-pane" } else { "kill-session" };
            if let Err(why) = data::tmux_write_said(&[verb, "-t", id]) {
                say(&match why {
                    data::WriteError::Late(_) => format!("cockpit: the {what} may still be open, tmux didn't answer. Look, then try again"),
                    data::WriteError::Refused(e) => open(&e),
                });
            }
            break;
        }
        let again = seen.is_some();
        let words = format!("{}{}", if again { kill::CHANGED } else { "" }, ask.say());
        let yes = size(client).and_then(|c| match room(&words, &ask.lost, &c)? {
            Some(fits) => asked(&ask, &words, id, client, fits),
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
                say(&open(&why));
                break;
            }
        }
    }
    0
}
