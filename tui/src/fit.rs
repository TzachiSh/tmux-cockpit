//! The one size rule of cockpit's popups (#3238): `cockpit-tui popup-size SCREEN TARGET W H [ROWS]` prints
//! the columns and the rows of SCREEN's popup, its border counted, on a client of W by H, the rows that are free there, and cockpit-tui's version. The status bar of
//! TARGET's session is left out. ROWS is the sessions that the sessions screen lists, or the rows a kill's question takes.
//! `@cockpit_popup_width`, `_height` and the board's agents are read here, in one tmux call. A popup keeps its size from the opening, so
//! this is asked once before it, by `popup_fit` in scripts/lib/tui.sh.

use crate::fleet::{self, accounts_pick};
use crate::{board, data, info, out, pick};

/// Under it a popup has the whole width: a strip of a few columns beside it shows only cut letters.
const WIDE_FROM: u32 = 100;
const WIDTH: u32 = 92;
/// From this width on the settings show the list and a setting side by side.
const TWO_PARTS_FROM: u32 = 160;
const TWO_PARTS: (u32, u32) = (152, 24);
/// From this height the window's own rows show over and under a popup. A window under it is a low one.
pub const ROOM_FROM: u32 = 30;
const ROOM: u32 = 4;
/// tmux opens no popup under this, either way, and says nothing (tmux 3.8 popup.c:585-586).
const LEAST: u32 = 3;
const BORDER: u32 = 2;
/// The columns inside that popup of two parts. The settings stand side by side from there on.
pub const TWO_PARTS_INSIDE: u16 = (TWO_PARTS.0 - BORDER) as u16;
/// The rows of the sessions screen beside its list: the prompt, the header, the key line and the border.
const AROUND: u32 = 5;

/// What the user's option gives on `whole` cells, read as tmux reads a popup's `-w`: `N%` is a share, rounded
/// down, and `N` is N. None for a value tmux refuses, and for one that opens no popup on any client: under
/// 3, or over 100% (#3119).
pub fn cells(v: &str, whole: u32) -> Option<u32> {
    let n = v.strip_suffix('%').unwrap_or(v);
    let n = crate::data::agents::all_digits(n).then(|| n.parse::<u64>().ok())??;
    if n < u64::from(LEAST) || (v.ends_with('%') && n > 100) {
        return None;
    }
    let cells = if v.ends_with('%') { n * u64::from(whole) / 100 } else { n };
    Some(u32::try_from(cells).unwrap_or(u32::MAX))
}

/// The width from [`WIDE_FROM`] on, the height, and the least that the screen works in, with no border: under it
/// the screen draws its "too small" card. 1 by 1 for a program that has no card. `most` is the width the user allows.
fn asked(screen: &str, w: u32, h: u32, most: u32, (cols, rows): (u32, u32)) -> Option<(u32, u32, (u16, u16))> {
    let (part_w, part_h) = (w * 70 / 100, (h * 70 / 100).max(20));
    let list = pick::LEAST;
    Some(match screen {
        "board" => (w.saturating_sub(8), board::height(rows), board::LEAST),
        // a diff, and the viewer that opens in the files' popup, are wider than a list
        "review" => (part_w.max(WIDTH), part_h, (1, 1)),
        "files" => (part_w.max(WIDTH), 26, list),
        "settings" if w >= TWO_PARTS_FROM && most >= TWO_PARTS.0 => (TWO_PARTS.0, TWO_PARTS.1, list),
        "settings" => (WIDTH, 34, list),
        "branch" | "layouts" | "paths" | "used" => (WIDTH, 26, list),
        "info" => (WIDTH, 20, (info::MIN_W, info::MIN_H)),
        "sessions" => (WIDTH, rows.saturating_add(AROUND), list),
        "accounts" => (WIDTH.max(cols), rows, accounts_pick::LEAST),
        // a question cut would hide what a yes loses
        "kill" => (WIDTH, 0, (list.0, list.1.max(rows.try_into().unwrap_or(u16::MAX - BORDER as u16)))),
        _ => return None,
    })
}

/// The popup's columns and rows where `w` by `h` are free. The user's options are its most, but never less than the screen
/// works in, so none of them leaves a phone with the "too small" card alone.
pub fn fit(screen: &str, (w, h): (u32, u32), most: (&str, &str), need: (u32, u32)) -> Result<(u32, u32), String> {
    let Some((wide, high, least)) = asked(screen, w, h, cells(most.0, w).unwrap_or(w), need) else {
        return Err(format!("popup-size knows no screen {screen}"));
    };
    if w < LEAST || h < LEAST {
        return Err(format!(
            "the terminal is {w} by {h}, and it needs {LEAST} by {LEAST}. Make it larger"
        ));
    }
    let least = (u32::from(least.0) + BORDER, u32::from(least.1) + BORDER);
    let side = |size: u32, option: &str, v: &str, whole: u32, least: u32| {
        let most = match v {
            "" => whole,
            v => cells(v, whole).ok_or(format!("{option} is [{v}]. Correct it in the settings"))?,
        };
        Ok::<_, String>(size.max(least).min(most.max(least)).min(whole))
    };
    let wide = if w < WIDE_FROM { w } else { wide };
    let high = high.min(if h < ROOM_FROM { h } else { h - ROOM });
    Ok((
        side(wide, "@cockpit_popup_width", most.0, w, least.0)?,
        side(high, "@cockpit_popup_height", most.1, h, least.1)?,
    ))
}

pub fn main(args: &[String]) -> i32 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (screen, target, w, h, rows) = match args[..] {
        [screen, target, w, h] => (screen, target, w, h, "0"),
        [screen, target, w, h, rows] => (screen, target, w, h, rows),
        _ => {
            out::err_line("usage: cockpit-tui popup-size <screen> <target> <columns> <rows> [<sessions>]");
            return 2;
        }
    };
    let n = |v: &str| v.parse::<u16>().map(u32::from).ok();
    let (Some(w), Some(h), Some(rows)) = (n(w), n(h), n(rows)) else {
        out::err_line(format_args!(
            "popup-size takes the columns, the rows and a count, not {w}, {h} and {rows}"
        ));
        return 1;
    };
    // the board is as high as what it lists, which no launcher knows
    let fields = (screen == "board").then_some(board::listed_fields());
    let size = data::popup_read(target, fields.as_deref()).and_then(|read| {
        let rows = if fields.is_some() {
            board::listed(&read.panes, target)
        } else {
            rows
        };
        let bar = match read.status.as_str() {
            "off" => 0,
            n => n.parse().unwrap_or(1),
        };
        let free = h.saturating_sub(bar);
        let need = if screen == "accounts" { fleet::picker_wants(w) } else { (0, rows) };
        fit(screen, (w, free), (&read.width, &read.height), need).map(|size| (size, free))
    });
    match size {
        Ok(((w, h), free)) => {
            out::line(format_args!("{w} {h} {free} {}", env!("CARGO_PKG_VERSION")));
            0
        }
        Err(why) => {
            out::err_line(why);
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_popup_fits_its_screen_and_the_users_size_is_its_most() {
        let at = |screen, size, most, rows| fit(screen, size, most, (0, rows)).unwrap();
        for (screen, wide, high) in [
            ("board", (201, 16), (98, 16)),
            ("review", (146, 34), (92, 35)),
            ("files", (146, 26), (92, 26)),
            ("settings", (152, 24), (92, 34)),
            ("branch", (92, 26), (92, 26)),
            ("info", (92, 20), (92, 20)),
            ("sessions", (92, 14), (92, 14)),
        ] {
            assert_eq!(at(screen, (209, 49), ("", ""), 3), wide, "{screen}");
            assert_eq!(at(screen, (106, 50), ("", ""), 3), high, "{screen}");
        }
        assert_eq!(at("sessions", (209, 49), ("", ""), 90), (92, 45));
        // a phone: the whole width, and a share of 70% leaves the board and info enough to show their rows
        assert_eq!(at("board", (44, 26), ("", ""), 9), (44, 22));
        assert_eq!(at("board", (44, 26), ("70%", "70%"), 9), (42, 18));
        assert_eq!(at("info", (44, 26), ("70%", "30%"), 0), (42, 10));
        assert_eq!(at("info", (30, 8), ("", ""), 0), (30, 8));
        assert_eq!(at("files", (209, 49), ("60", "50%"), 0), (60, 24));
        for bad in ["2", "0", "2%", "101%", "%", "7a", "70%%", "-5", "7 0", "5.5"] {
            assert!(
                fit("info", (209, 49), (bad, ""), (0, 0))
                    .unwrap_err()
                    .contains("@cockpit_popup_width is"),
                "{bad}"
            );
        }
        assert!(fit("info", (2, 49), ("", ""), (0, 0)).is_err());
    }
}
