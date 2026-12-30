//! The pane's last lines in the panel (#3238): one row over the buttons, which opens them, makes them
//! larger and closes them. Each panel opens with them closed.
use super::redact::redact_clean;
use super::view::many;
use crate::theme::Theme;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::cell::{Cell, RefCell};
use unicode_width::UnicodeWidthStr;

/// How many lines show when they are open.
pub const LINES: usize = 6;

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
}

impl Last {
    /// Reads the pane's `screen` for the width `w`, and says how many rows it has. `claude`: Claude Code draws it.
    pub fn read(&self, screen: &str, claude: bool, w: usize) -> usize {
        let mut kept = self.rows.borrow_mut();
        if (kept.0, kept.1.as_str()) != (w, screen) {
            *kept = (w, screen.into(), rows(screen, claude, w));
        }
        kept.2.len()
    }

    fn total(&self) -> usize {
        self.rows.borrow().2.len()
    }

    /// The rows it takes with room for all: an empty one, its own, and the pane's.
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
            Size::Closed => &["Show"],
            Size::Open if self.total() <= LINES => &["Close"],
            Size::Open => &["Larger", "Close"],
            Size::Large => &["Smaller", "Close"],
        }
    }

    pub fn lit_word(&self) -> Option<&'static str> {
        self.words().get(self.lit?).copied()
    }

    /// What the lit word does, for the line under the buttons.
    pub fn line(&self) -> Option<&'static str> {
        Some(match self.lit_word()? {
            "Show" => "Shows the last lines of this pane here.",
            "Larger" => "Shows all the lines that fit.",
            "Smaller" => "Shows the last 6 lines.",
            _ => "Closes the lines.",
        })
    }

    /// Word `i` is pressed.
    pub fn press(&mut self, i: usize) {
        self.size = match self.words().get(i) {
            Some(&"Show" | &"Smaller") => Size::Open,
            Some(&"Larger") => Size::Large,
            _ => Size::Closed,
        };
        self.up = 0;
        self.lit = self.lit.map(|_| 0);
    }

    /// Goes on to the next size, and from the largest one to closed.
    pub fn next(&mut self) {
        let last = self.words().len() - 1;
        self.press(if self.size == Size::Large { last } else { 0 });
    }

    pub fn page(&self) -> usize {
        self.shown.get().saturating_sub(1).max(1)
    }

    pub fn scroll(&mut self, up: bool, by: usize) {
        let most = self.total().saturating_sub(self.shown.get());
        self.up = if up { (self.up + by).min(most) } else { self.up.saturating_sub(by) };
    }

    /// Its rows, `room` of them at most, and the columns of each word in the row that opens it. None where it
    /// does not fit, when open with one line of the pane.
    pub fn draw(&self, th: &Theme, w: usize, room: usize, key: bool) -> (Vec<Line<'static>>, Vec<(u16, u16)>) {
        self.shown.set(0);
        if self.total() == 0 || room < self.least() {
            return (vec![], vec![]);
        }
        let rows = &self.rows.borrow().2;
        let mut lines = vec![Line::default(); usize::from(room >= self.wants())];
        let (row, at) = self.row(th, w, key);
        lines.push(row);
        if self.size != Size::Closed {
            let n = (self.wants() - 2).min(room - lines.len());
            let end = rows.len() - self.up.min(rows.len() - n);
            let dim = Style::new().fg(th.meta);
            lines.extend(rows[end - n..end].iter().map(|l| Line::styled(l.clone(), dim)));
            self.shown.set(n);
        }
        (lines, at)
    }

    fn row(&self, th: &Theme, w: usize, key: bool) -> (Line<'static>, Vec<(u16, u16)>) {
        let (value, dim) = (Style::new().fg(th.value), Style::new().fg(th.meta));
        let (mark, name) = match (self.size, w > 60) {
            (Size::Closed, true) => (th.g.lit, "This pane's last lines"),
            (Size::Closed, false) => (th.g.lit, "Pane's last lines"),
            (_, true) => (th.g.opens, "This pane's last lines"),
            (_, false) => (th.g.opens, "Last lines"),
        };
        // with no colour a word that is not lit has brackets
        let bare = th.faint == Color::Reset;
        let words: Vec<(String, Style)> = (self.words().iter().enumerate())
            .map(|(i, word)| match (self.lit == Some(i), bare) {
                (true, true) => (format!("{}{word} ", th.g.lit), th.lit()),
                (true, false) => (format!(" {word} "), th.lit()),
                (false, true) => (format!("[{word}]"), value),
                (false, false) => (format!(" {word} "), value.add_modifier(Modifier::BOLD)),
            })
            .collect();
        let key = if key && w > 60 { "  F2" } else { "" };
        let right = words.iter().map(|(t, _)| t.width()).sum::<usize>() + words.len() - 1 + key.len();
        let name = format!("{mark} {name} ");
        let rule = w.saturating_sub(name.width() + right + 1);
        let mut x = name.width() + rule + 1;
        let line = th.g.round.horizontal_top.repeat(rule);
        let mut row = vec![
            Span::styled(name, value),
            Span::styled(line, Style::new().fg(th.faint)),
            Span::raw(" "),
        ];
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
        row.push(Span::styled(key, dim));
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
    let text = |rows: Vec<Line>| -> Vec<String> { rows.iter().map(ToString::to_string).collect() };
    let mut all = text(many(line, w, "", Style::new()));
    if all.len() > 1 {
        let deep = line.len() - line.trim_start().len() + if line.starts_with(['●', '⏺']) { 2 } else { 0 };
        let deep = " ".repeat(deep.min(w / 3));
        let first = all.swap_remove(0);
        let rest = line.replace('\t', "    ");
        let rest = rest.strip_prefix(first.as_str()).unwrap_or("").trim_start().to_string();
        if !rest.is_empty() {
            all = text(many(&rest, w, &deep, Style::new()));
            all.insert(0, first);
        }
    }
    all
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
