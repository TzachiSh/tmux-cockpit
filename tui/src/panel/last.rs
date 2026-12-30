//! The pane's last lines in the panel (#3238): one row over the text, which opens them, makes them
//! larger and hides them. Each panel opens with them hidden.
use super::redact::redact_clean;
use super::view::wrap;
use crate::theme::Theme;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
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
}

#[derive(Default)]
pub struct Last {
    pub size: Size,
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
    /// The rows to start from gave their room to the open lines, so they are no buttons now.
    pub hides: Cell<bool>,
    /// The last frame had no room for the open lines, so it drew them hidden.
    tight: Cell<bool>,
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

    fn total(&self) -> usize {
        self.rows.borrow().2.len()
    }

    /// The rows it takes with room for all: its own, the pane's, and an empty one.
    pub fn wants(&self) -> usize {
        match (self.total(), self.size) {
            (0, _) => 0,
            (_, Size::Closed) => 2,
            (n, Size::Open) => 2 + n.min(LINES),
            (n, Size::Large) => 2 + n,
        }
    }

    /// The fewest rows it takes.
    pub fn least(&self) -> usize {
        if self.size == Size::Closed { 1 } else { 2 }
    }

    pub fn words(&self) -> &'static [&'static str] {
        match self.size {
            Size::Closed => &[],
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
        self.size = match (self.size, self.words().get(i)) {
            (Size::Closed, _) | (_, Some(&"Smaller")) => Size::Open,
            (_, Some(&"Larger")) => Size::Large,
            _ => Size::Closed,
        };
        self.up = 0;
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

    /// Hides the lines that the last frame had no room for, so the row stays and can be pressed. True: it did.
    pub fn shut(&mut self) -> bool {
        let tight = self.tight.take() && self.size != Size::Closed;
        if tight {
            (self.size, self.lit) = (Size::Closed, None);
        }
        tight
    }

    /// Its rows for the pane `of`, `room` of them at most, and the columns of what a click presses in the first:
    /// all of it while the lines are hidden, else each word. With no room for a line of the pane they are hidden.
    pub fn draw(&self, th: &Theme, of: &str, w: usize, room: usize) -> (Vec<Line<'static>>, Vec<(u16, u16)>) {
        self.shown.set(0);
        if self.total() == 0 || room == 0 {
            return (vec![], vec![]);
        }
        self.tight.set(room < self.least());
        let size = if self.tight.get() { Size::Closed } else { self.size };
        let rows = &self.rows.borrow().2;
        let (row, at) = self.row(th, of, w, size);
        let gap = usize::from(room > self.least());
        let mut lines = vec![row];
        if size != Size::Closed {
            let n = (self.wants() - 2).min(room - 1 - gap);
            let end = rows.len() - self.up.min(rows.len() - n);
            let dim = Style::new().fg(th.meta);
            let edge = Span::styled(format!("{} ", th.g.round.vertical_left), Style::new().fg(th.faint));
            let line = |l: &String| Line::from(vec![edge.clone(), Span::styled(l.clone(), dim)]);
            lines.extend(rows[end - n..end].iter().map(line));
            self.shown.set(n);
        }
        lines.resize(lines.len() + gap, Line::default());
        (lines, at)
    }

    fn row(&self, th: &Theme, of: &str, w: usize, size: Size) -> (Line<'static>, Vec<(u16, u16)>) {
        let value = Style::new().fg(th.value);
        let name = |mark: &str, room: usize| {
            let lead = format!("{mark} Last lines of ");
            let of = th.g.trunc(of, room.saturating_sub(lead.width()));
            format!("{lead}{of}")
        };
        if size == Size::Closed {
            return (Line::styled(name(th.g.lit, w), value), vec![(0, w as u16)]);
        }
        // with no colour a word that is not lit has brackets
        let bare = th.faint == Color::Reset;
        let words: Vec<(String, Style)> = (self.words().iter().enumerate())
            .map(|(i, word)| match (self.lit == Some(i), bare) {
                (true, _) => (format!("{}{word} ", th.lit_mark()), th.lit()),
                (false, true) => (format!("[{word}]"), value),
                (false, false) => (format!(" {word} "), value),
            })
            .collect();
        let right = words.iter().map(|(t, _)| t.width()).sum::<usize>() + words.len() - 1;
        let name = name(th.g.opens, w.saturating_sub(right + 1));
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

/// The rows of a `screen`: its secrets hidden, with no empty line and without the box Claude Code is typed into.
fn rows(screen: &str, claude: bool, w: usize) -> Vec<String> {
    let clean = redact_clean(screen).0;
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

/// The lines over Claude Code's box: a line drawn across, the prompt after `❯` or `>`, a line across, and the
/// hints under it.
fn without_box<'a, 'b>(lines: &'b [&'a str]) -> &'b [&'a str] {
    let across = |l: &&str| l.chars().count() > 9 && l.starts_with('─') && l.ends_with('─');
    let Some(low) = lines.iter().rposition(across) else {
        return lines;
    };
    let Some(top) = lines[..low].iter().rposition(across) else {
        return lines;
    };
    if lines[top + 1..low].first().is_some_and(|l| l.starts_with(['❯', '>'])) {
        &lines[..top]
    } else {
        lines
    }
}
