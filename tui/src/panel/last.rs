//! The pane's last lines in the panel (#3238): one row over the text, which opens them, makes them
//! larger and hides them. Each panel opens with them hidden.
use super::redact::redact_rows;
use super::view::wrap;
use crate::theme::Theme;
use ansi_to_tui::IntoText;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::cell::{Cell, RefCell};
use unicode_width::UnicodeWidthStr;

/// How many lines show when they are open.
pub const LINES: usize = 6;
/// The columns of the line at their left.
const EDGE: usize = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Size {
    #[default]
    Closed,
    Open,
    /// All that fit.
    Large,
    /// On a screen of their own, for a finger: beside them its boxes had no room.
    Alone,
}

#[derive(Default)]
pub struct Last {
    size: Size,
    /// They were opened since the last frame, so where they have no room they take the screen. Open ones that lose
    /// their room are hidden instead: what you work on stays.
    fresh: bool,
    /// What a frame made of the size, for want of room or with new room. [`Last::turned`] keeps it.
    turn: Cell<Option<Size>>,
    /// The lit word of the row, while the keys are on it.
    pub lit: Option<usize>,
    /// How many rows it is scrolled up from the last one.
    up: usize,
    /// The width and the screen that the rows were made from, once and not at each frame.
    rows: RefCell<(usize, String, Vec<String>)>,
    /// Where the last frame drew it. Empty: it did not.
    pub at: Cell<Rect>,
    /// How many rows of the pane it drew.
    shown: Cell<usize>,
}

impl Last {
    /// Reads the pane's `screen` for the width `w`, and says how many rows it has. `claude`: Claude Code draws it.
    pub fn read(&self, screen: &str, claude: bool, w: usize) -> usize {
        let mut kept = self.rows.borrow_mut();
        if (kept.0, kept.1.as_str()) != (w, screen) {
            *kept = (w, screen.into(), rows(screen, claude, w.saturating_sub(EDGE)));
        }
        kept.2.len()
    }

    pub fn size(&self) -> Size {
        self.turn.get().unwrap_or(self.size)
    }

    /// For a panel with boxes: `fits` says whether they all stay with the open lines of [`Last::opened`] beside them.
    pub fn beside(&self, fits: bool) {
        self.turn.set(match self.size {
            Size::Open | Size::Large if !fits => Some(if self.fresh { Size::Alone } else { Size::Closed }),
            Size::Alone if fits => Some(Size::Open),
            _ => None,
        });
    }

    /// The frame has no room for the row: the lines are hidden, and the light goes back to the box or the answer.
    pub fn gone(&self) {
        self.turn.set(Some(Size::Closed));
    }

    /// Keeps what the last frame made of the size. True: it is another one, and the next frame has no lit word.
    pub fn turned(&mut self) -> bool {
        self.fresh = false;
        let Some(size) = self.turn.take().filter(|s| *s != self.size) else {
            return false;
        };
        self.size = size;
        self.lit.take().is_some()
    }

    /// Whether they have the screen for themselves, or may get it with the next frame.
    pub fn covers(&self) -> bool {
        self.size == Size::Alone || self.fresh
    }

    pub fn close(&mut self) {
        (self.size, self.lit, self.fresh) = (Size::Closed, None, false);
    }

    pub fn total(&self) -> usize {
        self.rows.borrow().2.len()
    }

    /// The rows it takes with room for all: its own, the pane's, and an empty one.
    pub fn wants(&self) -> usize {
        match (self.total(), self.size()) {
            (0, _) => 0,
            (_, Size::Closed) => 2,
            (_, Size::Open | Size::Alone) => self.opened(),
            (n, Size::Large) => 2 + n,
        }
    }

    /// The rows it takes when it is open.
    pub fn opened(&self) -> usize {
        2 + self.total().min(LINES)
    }

    /// The fewest rows it takes.
    pub fn least(&self) -> usize {
        if self.size() == Size::Closed { 1 } else { 2 }
    }

    pub fn words(&self) -> &'static [&'static str] {
        match self.size() {
            Size::Closed | Size::Alone => &[],
            Size::Open if self.total() <= LINES => &["Hide"],
            Size::Open => &["Larger", "Hide"],
            Size::Large => &["Smaller", "Hide"],
        }
    }

    pub fn lit_word(&self) -> Option<&'static str> {
        self.words().get(self.lit?).copied()
    }

    /// What the lit word does, for the line under the buttons.
    pub fn line(&self) -> Option<&'static str> {
        Some(match self.lit_word()? {
            "Larger" => "Shows all the lines that fit.",
            "Smaller" => "Shows the last 6 lines.",
            _ => "Hides the lines.",
        })
    }

    /// Word `i` is pressed, or the row while the lines are hidden.
    pub fn press(&mut self, i: usize) {
        let was = self.size;
        self.size = match (was, self.words().get(i)) {
            (Size::Closed, _) | (_, Some(&"Smaller")) => Size::Open,
            (_, Some(&"Larger")) => Size::Large,
            _ => Size::Closed,
        };
        self.up = 0;
        self.fresh = self.size == Size::Open && was == Size::Closed;
        self.lit = self.lit.filter(|_| self.size != Size::Closed).map(|_| 0);
    }

    /// Opens the lines, or hides them.
    pub fn flip(&mut self) {
        self.press(self.words().len().saturating_sub(1));
    }

    pub fn page(&self) -> usize {
        self.shown.get().saturating_sub(1).max(1)
    }

    pub fn scroll(&mut self, up: bool, by: usize) {
        let most = self.total().saturating_sub(self.shown.get());
        self.up = if up { (self.up + by).min(most) } else { self.up.saturating_sub(by) };
    }

    /// Its rows for the pane `of`, `room` of them at most, and the columns of what a click presses in the first:
    /// all of it while the lines are hidden, else each word. With no room for a line of the pane they are hidden.
    pub fn draw(&self, th: &Theme, of: &str, w: usize, room: usize) -> (Vec<Line<'static>>, Vec<(u16, u16)>) {
        self.shown.set(0);
        if self.total() == 0 || room == 0 {
            return (vec![], vec![]);
        }
        if room < self.least() {
            self.turn.set(Some(Size::Closed));
        }
        let (row, at) = self.row(th, of, w);
        let gap = usize::from(room > self.least());
        let mut lines = vec![row];
        if self.size() != Size::Closed {
            lines.extend(self.lines(th, (self.wants() - 2).min(room - 1 - gap)));
        }
        lines.resize(lines.len() + gap, Line::default());
        (lines, at)
    }

    /// The row and the lines alone, in `room` rows.
    pub fn alone(&self, th: &Theme, of: &str, w: usize, room: usize) -> Vec<Line<'static>> {
        let mut lines = vec![Line::styled(name(th, th.g.opens, of, w), Style::new().fg(th.value))];
        lines.extend(self.lines(th, room.saturating_sub(1).min(self.total())));
        lines
    }

    /// `n` rows of the pane, from where it is scrolled to.
    fn lines(&self, th: &Theme, n: usize) -> Vec<Line<'static>> {
        let rows = &self.rows.borrow().2;
        let end = rows.len() - self.up.min(rows.len() - n);
        let dim = Style::new().fg(th.meta);
        let edge = Span::styled(format!("{} ", th.g.round.vertical_left), Style::new().fg(th.faint));
        let line = |l: &String| Line::from(vec![edge.clone(), Span::styled(l.clone(), dim)]);
        self.shown.set(n);
        rows[end - n..end].iter().map(line).collect()
    }

    fn row(&self, th: &Theme, of: &str, w: usize) -> (Line<'static>, Vec<(u16, u16)>) {
        let value = Style::new().fg(th.value);
        if self.size() == Size::Closed {
            return (Line::styled(name(th, th.g.lit, of, w), value), vec![(0, w as u16)]);
        }
        // with no colour a word that is not lit has brackets
        let bare = th.faint == Color::Reset;
        let words: Vec<(String, Style)> = (self.words().iter().enumerate())
            .map(|(i, word)| match (self.lit == Some(i), bare) {
                (true, _) => (format!("{}{word} ", th.lit_mark()), th.lit()),
                (false, true) => (format!("[{word}]"), value),
                (false, false) => (format!(" {word} "), Style::new().fg(th.accent)),
            })
            .collect();
        let right = words.iter().map(|(t, _)| t.width()).sum::<usize>() + words.len() - 1;
        let name = name(th, th.g.opens, of, w.saturating_sub(right + 1));
        let mut x = w.saturating_sub(right).max(name.width() + 1);
        let mut row = vec![Span::raw(" ".repeat(x - name.width()))];
        row.insert(0, Span::styled(name, value));
        let mut at = vec![];
        for (i, (text, st)) in words.into_iter().enumerate() {
            if i > 0 {
                row.push(Span::raw(" "));
                x += 1;
            }
            at.push((x as u16, text.width() as u16));
            x += text.width();
            row.push(Span::styled(text, st));
        }
        (Line::from(row), at)
    }
}

/// The row's words at its left, in `room` columns.
fn name(th: &Theme, mark: &str, of: &str, room: usize) -> String {
    let lead = format!("{mark} Last lines of ");
    let of = th.g.trunc(of, room.saturating_sub(lead.width()));
    format!("{lead}{of}")
}

/// The rows of a `screen`: its secrets hidden, with no empty line and without the box Claude Code is typed into.
fn rows(screen: &str, claude: bool, w: usize) -> Vec<String> {
    let clean = redact_rows(screen).0;
    let lines: Vec<&str> = clean.split('\n').map(str::trim_end).filter(|l| !l.is_empty()).collect();
    let lines = if claude { without_box(&lines) } else { &lines };
    lines.iter().flat_map(|l| wrapped(l, w)).collect()
}

/// One line in rows, the later ones as far in as its text.
fn wrapped(line: &str, w: usize) -> Vec<String> {
    let line = line.replace('\t', "    ");
    let text = line.trim_start();
    let deep = |more: usize| (line.width() - text.width() + more).min(w / 3);
    let (first, rest) = (deep(0), deep(if text.starts_with(['●', '⏺']) { 2 } else { 0 }));
    let rows = wrap(text, w - rest).into_iter().enumerate();
    rows.map(|(i, row)| " ".repeat(if i == 0 { first } else { rest }) + &row).collect()
}

/// Whether a row is a line that Claude Code draws across its screen.
fn across(l: &str) -> bool {
    l.chars().count() > 9 && l.starts_with('─') && l.ends_with('─')
}

/// Where Claude Code's box is: the rows of the line drawn across over its prompt and of the one under it. The hints
/// come after that.
fn box_at(lines: &[&str]) -> Option<(usize, usize)> {
    let low = lines.iter().rposition(|l| across(l))?;
    let top = lines[..low].iter().rposition(|l| across(l))?;
    let prompt = lines[top + 1..low].first()?;
    prompt.starts_with(['❯', '>', '!']).then_some((top, low))
}

/// The lines over Claude Code's box.
fn without_box<'a, 'b>(lines: &'b [&'a str]) -> &'b [&'a str] {
    box_at(lines).map_or(lines, |(top, _)| &lines[..top])
}

/// Where Claude Code's box is on a `screen` with its color codes ([`box_at`]), and whether it holds words that nobody sent.
/// Claude's own suggestion there is dim, but for its first letter where Claude draws the cursor on it, as one reversed cell.
fn boxed(screen: &str) -> Option<(usize, bool)> {
    let screen = screen.as_bytes().into_text().unwrap_or_default();
    let text = |dim: bool| -> Vec<String> {
        let has = |s: &Span, m: Modifier| s.style.add_modifier.contains(m);
        let grey = |all: &[Span], i: usize| {
            let cursor = has(&all[i], Modifier::REVERSED) && all[i].content.chars().count() == 1;
            has(&all[i], Modifier::DIM) || cursor && all.get(i + 1).is_some_and(|s| has(s, Modifier::DIM))
        };
        let spans = |l: &Line| -> String {
            let shown = (0..l.spans.len()).filter(|i| dim || !grey(&l.spans, *i));
            shown.map(|i| l.spans[i].content.as_ref()).collect()
        };
        screen.lines.iter().map(|l| spans(l).trim_end().to_string()).collect()
    };
    let (all, own) = (text(true), text(false));
    let (top, low) = box_at(&all.iter().map(String::as_str).collect::<Vec<_>>())?;
    let first = own[top + 1].trim_start_matches(['❯', '>']);
    let words = std::iter::once(first).chain(own[top + 2..low].iter().map(String::as_str));
    Some((top, words.into_iter().any(|l| !l.trim().is_empty())))
}

/// Whether Claude Code's box holds words that nobody sent.
pub fn typed(screen: &str) -> bool {
    boxed(screen).is_some_and(|(_, typed)| typed)
}

/// A `screen` with its color codes without Claude Code's box and the hints under it, where that box holds no words that
/// somebody typed.
pub fn without_empty_box(screen: &str) -> &str {
    match boxed(screen) {
        Some((top, false)) => first_rows(screen, top),
        _ => screen,
    }
}

/// A `screen` with its color codes without the dialog that Claude Code draws at its end for one of `questions`: a line
/// across, a title, and then the question. The whole of it while no such dialog is there.
pub fn without_question<'a>(screen: &'a str, questions: &[String]) -> &'a str {
    let text = screen.as_bytes().into_text().unwrap_or_default();
    let rows: Vec<String> = text.lines.iter().map(|l| l.to_string().trim().to_string()).collect();
    // a long question goes on in the next rows, so its first row is its beginning
    let asks = |l: &String| !l.is_empty() && questions.iter().any(|q| q.trim_start().starts_with(l.as_str()));
    let top = rows
        .iter()
        .rposition(|l| across(l))
        .filter(|top| rows[top + 1..].iter().take(4).any(asks));
    top.map_or(screen, |top| first_rows(screen, top))
}

fn first_rows(screen: &str, n: usize) -> &str {
    match n {
        0 => "",
        _ => screen.match_indices('\n').nth(n - 1).map_or(screen, |(at, _)| &screen[..at]),
    }
}
