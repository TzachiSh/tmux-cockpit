//! The button row (#3117): one button lit, and under the row a line that says what the lit one
//! does, what it sends and what it costs. A screen brings its buttons and keeps which one is lit.
use crate::panel::view::many;
use crate::theme::Theme;
use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

/// The columns between two buttons.
const GAP: usize = 2;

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
    /// It opens a list, which a mark after its name says.
    pub opens: bool,
}

/// Two halves of a double tap come within this long.
pub const TAP_GUARD_MS: u64 = 300;

/// When a loop's screens take an Enter or a tap, all times in the loop's milliseconds. None takes one
/// that came too soon after the screen was drawn: it was pressed for the screen before. `S` is what a
/// screen shows that an Enter must not answer unread. A loop
/// - calls [`Wait::frame`] with the time straight after each draw, before anything slow,
/// - asks `backend::wake_unread` before each poll, polls for [`Wait::looks_for`], and calls
///   [`Wait::no_input`] when the poll found nothing,
/// - asks [`Wait::takes_enter`] before an Enter and [`Wait::takes_tap`] before a tap, and
/// - calls [`Wait::typed`] after text went into a box on screen, and after nothing else.
///
/// A loop that leaves out `frame`, `takes_enter` or `takes_tap` has no protection, and nothing shows it.
pub struct Wait<S> {
    /// What the last frame showed.
    seen: Option<S>,
    /// Since when there was no Enter: from the frame that first drew this screen, or the last Enter
    /// that came too soon. `None` once the wait is over, or text went into the box on screen.
    since: Option<u64>,
    /// The screen after text went into its box: a frame that shows it starts no wait.
    typed_in: Option<S>,
    /// When the tap guard ends. `None` once it is over.
    taps_at: Option<u64>,
}

impl<S> Default for Wait<S> {
    fn default() -> Self {
        Self {
            seen: None,
            since: None,
            typed_in: None,
            taps_at: None,
        }
    }
}

impl<S: PartialEq> Wait<S> {
    /// A frame drawn at `now` that shows `shown`. The first one of all guards taps for `first` ms.
    pub fn frame(&mut self, shown: S, now: u64, first: u64) {
        let shown = Some(shown);
        if shown != self.seen {
            let guard = if self.seen.is_none() { first } else { TAP_GUARD_MS };
            self.since = (shown != self.typed_in).then_some(now);
            (self.seen, self.taps_at) = (shown, Some(now + guard));
        }
        self.typed_in = None;
    }

    /// Whether an Enter at `now` is a new press. One held down keeps coming, so each that is not
    /// starts the wait again.
    pub fn takes_enter(&mut self, now: u64) -> bool {
        self.since = self.since.map(|_| now);
        self.since.is_none()
    }

    pub fn takes_tap(&self) -> bool {
        self.taps_at.is_none()
    }

    /// Text went into the box on screen, which now shows `shown`: its Enter is meant for it.
    pub fn typed(&mut self, shown: S) {
        (self.since, self.typed_in) = (None, Some(shown));
    }

    /// No Enter is a new press for a while from `now` on.
    pub fn start(&mut self, now: u64) {
        self.since = Some(now);
    }

    /// The next Enter is a new press.
    pub fn end(&mut self) {
        self.since = None;
    }

    /// Whether an Enter would be a new press.
    pub fn over(&self) -> bool {
        self.since.is_none()
    }

    /// The second half of a double tap at `now` is not taken.
    pub fn guard_taps(&mut self, now: u64) {
        self.taps_at = Some(now + TAP_GUARD_MS);
    }

    /// How long the loop still looks for input before the next wait can end. `None`: none runs.
    pub fn looks_for(&self, now: u64) -> Option<u64> {
        let enter = self.since.map(|at| quiet_in(at, now));
        let tap = self.taps_at.map(|at| at.saturating_sub(now));
        enter.into_iter().chain(tap).min()
    }

    /// The loop looked at `now` and found no input. Only this ends a wait by time: what came too soon
    /// may be read late, by a loop that was stopped or on a slow disk. `unread`: there is some all the
    /// same, which may be an Enter or a tap, so both waits start again.
    pub fn no_input(&mut self, now: u64, unread: bool) {
        if unread {
            (self.since, self.taps_at) = (Some(now), Some(now + TAP_GUARD_MS));
        }
        self.since = self.since.filter(|&at| quiet_in(at, now) > 0);
        self.taps_at = self.taps_at.filter(|&at| at > now);
    }
}

/// How long until an Enter is a new press, `since` being when the wait began.
fn quiet_in(since: u64, now: u64) -> u64 {
    QUIET_MS.saturating_sub(now.saturating_sub(since))
}

/// The lit one of `n` after a Tab or `→`, or a Shift+Tab or `←`, or `None` for any other key.
pub fn moved(code: KeyCode, lit: usize, n: usize) -> Option<usize> {
    match code {
        KeyCode::Tab | KeyCode::Right => Some((lit + 1) % n),
        KeyCode::BackTab | KeyCode::Left => Some((lit + n - 1) % n),
        _ => None,
    }
}

/// The row wrapped to `w` and its line, in at most `most` rows, with where each button is. Short of
/// rows the line is cut first, then the buttons away from the lit one: the lit one and a row of its
/// line stay from two rows on. A paid button's line comes before the other buttons, and keeps its last
/// words, the cost.
pub fn draw<A>(th: &Theme, all: &[Button<A>], lit: usize, w: usize, most: usize) -> (Vec<Line<'static>>, Vec<(Rect, usize)>) {
    let (mut rows, mut at): (Vec<Line<'static>>, Vec<(Rect, usize)>) = (vec![Line::default()], vec![]);
    let mut lit_row = 0;
    for (i, b) in all.iter().enumerate() {
        let on = i == lit;
        let opens = if b.opens { format!(" {}", th.g.opens) } else { String::new() };
        // the mark has its column in each, so no name moves with the light
        let (l, r) = match on {
            true => (th.g.lit, " "),
            false if th.sel == Color::Reset => ("[", "]"),
            false => (" ", " "),
        };
        let text = th.g.trunc(&format!("{l} {}{opens} {r}", b.name), w);
        let st = if on { th.lit() } else { th.unlit() };
        let x = rows.last().map_or(0, Line::width);
        if x > 0 && x + GAP + text.width() > w {
            rows.push(Line::default());
        }
        let y = rows.len() - 1;
        if rows[y].width() > 0 {
            rows[y].spans.push(Span::raw(" ".repeat(GAP)));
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
    let words = if paid { said.len() } else { 1 };
    let most_rows = most.saturating_sub(words).max(1);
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
