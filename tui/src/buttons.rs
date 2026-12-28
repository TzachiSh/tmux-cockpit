//! The button row (#3117): one button lit, and under the row a line that says what the lit one
//! does, what it sends and what it costs. A screen brings its buttons and keeps which one is lit.
use crate::panel::view::many;
use crate::theme::Theme;
use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

/// So long a new screen takes no Enter: one pressed on the screen before never acts or spends here.
const HOLD_MS: u64 = 500;

pub struct Button<A> {
    pub act: A,
    pub name: &'static str,
    pub line: String,
    /// A tap on it while it is not lit only lights it, so its line is read first.
    pub paid: bool,
}

/// Whether `code` is an Enter that comes too soon on a screen first drawn at `since`.
pub fn too_soon(code: KeyCode, since: u64, now: u64) -> bool {
    code == KeyCode::Enter && now.saturating_sub(since) < HOLD_MS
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
/// rows the line is cut first, then the buttons away from the lit one.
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
    let first = (lit_row + 1).saturating_sub(most);
    rows = rows.into_iter().skip(first).take(most).collect();
    at.retain(|(r, _)| (first..first + rows.len()).contains(&(r.y as usize)));
    at.iter_mut().for_each(|(r, _)| r.y -= first as u16);
    let mut said = all.get(lit).map_or(vec![], |b| many(&b.line, w, "", Style::new().fg(th.meta)));
    let room = most - rows.len();
    if said.len() > room {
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
