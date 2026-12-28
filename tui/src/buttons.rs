//! The button row (#3117): one button lit, and under the row a line that says what the lit one
//! does, what it sends and what it costs. A screen brings its buttons and keeps which one is lit.
use crate::panel::view::many;
use crate::theme::Theme;
use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

/// An Enter is a new press only after this long without one. A held key first repeats after 660 ms
/// under X11's default, and tmux tells a repeat from a press by nothing else.
const QUIET_MS: u64 = 750;

/// The last words of a paid button's line.
pub const COST: &str = "One paid call.";

pub struct Button<A> {
    pub act: A,
    pub name: &'static str,
    pub line: String,
    /// A tap on it while it is not lit only lights it, so its line is read first.
    pub paid: bool,
}

/// How long until an Enter is a new press, `since` being the last one or the frame that first drew
/// the screen. A screen takes no Enter before that, and a panel that an Enter closed stays so long,
/// or the next one would land in the pane, behind the text.
pub fn quiet_in(since: u64, now: u64) -> u64 {
    QUIET_MS.saturating_sub(now.saturating_sub(since))
}

/// The lit one of `n` after a Tab or a Shift+Tab, or `None` for any other key.
pub fn moved(code: KeyCode, lit: usize, n: usize) -> Option<usize> {
    match code {
        KeyCode::Tab => Some((lit + 1) % n),
        KeyCode::BackTab => Some((lit + n - 1) % n),
        _ => None,
    }
}

/// The row wrapped to `w` and its line, in at most `most` rows, with where each button is. Short of
/// rows the line is cut first, then the buttons away from the lit one. A paid button's line comes
/// before the other buttons, and keeps its last words, the cost.
pub fn draw<A>(th: &Theme, all: &[Button<A>], lit: usize, w: usize, most: usize) -> (Vec<Line<'static>>, Vec<(Rect, usize)>) {
    let (mut rows, mut at): (Vec<Line<'static>>, Vec<(Rect, usize)>) = (vec![Line::default()], vec![]);
    let mut lit_row = 0;
    for (i, b) in all.iter().enumerate() {
        let on = i == lit;
        let mark = if on { th.g.lit } else { " " };
        let text = th.g.trunc(&format!("[{mark} {} ]", b.name), w);
        let st = if on {
            Style::new().fg(th.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(th.value)
        };
        let x = rows.last().map_or(0, Line::width);
        if x > 0 && x + 1 + text.width() > w {
            rows.push(Line::default());
        }
        let y = rows.len() - 1;
        if rows[y].width() > 0 {
            rows[y].spans.push(Span::raw(" "));
        }
        let x = rows[y].width();
        at.push((Rect::new(x as u16, y as u16, text.width() as u16, 1), i));
        rows[y].spans.push(Span::styled(text, st));
        if on {
            lit_row = y;
        }
    }
    let mut said = all.get(lit).map_or(vec![], |b| many(&b.line, w, "", Style::new().fg(th.meta)));
    let paid = all.get(lit).is_some_and(|b| b.paid);
    let most_rows = if paid { most.saturating_sub(said.len()).max(1) } else { most };
    let first = (lit_row + 1).saturating_sub(most_rows);
    rows = rows.into_iter().skip(first).take(most_rows).collect();
    at.retain(|(r, _)| (first..first + rows.len()).contains(&(r.y as usize)));
    at.iter_mut().for_each(|(r, _)| r.y -= first as u16);
    let room = most - rows.len();
    if paid && said.len() > room && room > 1 {
        said.truncate(room - 1);
        said.push(Line::styled(format!("{} {COST}", th.g.ellipsis), Style::new().fg(th.meta)));
    } else if said.len() > room {
        said.truncate(room);
        if let Some(l) = said.last_mut() {
            l.spans.push(Span::raw(th.g.ellipsis));
            let t: String = l.spans.iter().map(|s| s.content.as_ref()).collect();
            *l = Line::styled(th.g.trunc(&t, w), l.spans[0].style);
        }
    }
    rows.extend(said);
    (rows, at)
}
