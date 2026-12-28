//! Picking the words of a text that become a place (#3164): one word is lit, and more next to it can be
//! taken. Words that an edit has already are drawn as it left them and can't be picked.
use super::reuse::{Part, Plan, spaced};
use super::view::width;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// A word that can be picked.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    /// Where it is in the plan's text.
    pub at: Range<usize>,
    /// Where it is in the text as [`Picks::shown`] has it.
    show: Range<usize>,
    /// The piece of the text it is in: no pick goes over an edit.
    piece: usize,
}

/// The text with its edits, and the words left to pick.
pub struct Picks {
    pub shown: String,
    pub words: Vec<Word>,
}

/// Where a word was drawn: its row, and its first and last column.
pub type Cell = (usize, usize, usize);

impl Picks {
    pub fn new(plan: &Plan, marks: [&str; 2]) -> Self {
        let mut p = Self {
            shown: String::new(),
            words: vec![],
        };
        for (piece, (from, part)) in plan.pieces().into_iter().enumerate() {
            match part {
                Part::New(e) if e.is_place() => p.shown.push_str(&format!("{}{}{}", marks[0], spaced(&e.new), marks[1])),
                Part::New(e) => p.shown.push_str(&e.new),
                Part::Back(e) => p.shown.push_str(&e.first),
                Part::Kept(text) => {
                    let base = p.shown.len();
                    let one = |w: Range<usize>| Word {
                        at: from + w.start..from + w.end,
                        show: base + w.start..base + w.end,
                        piece,
                    };
                    p.words.extend(split(text).into_iter().map(one));
                    p.shown.push_str(text);
                }
            }
        }
        p
    }

    /// The words from `a` to `b`, in either order, as one range of the plan's text.
    pub fn at(&self, a: usize, b: usize) -> Option<Range<usize>> {
        Some(self.words.get(a.min(b))?.at.start..self.words.get(a.max(b))?.at.end)
    }

    /// Whether a pick can go from `a` to `b`.
    pub fn joined(&self, a: usize, b: usize) -> bool {
        matches!((self.words.get(a), self.words.get(b)), (Some(a), Some(b)) if a.piece == b.piece)
    }

    /// The word where the text's `start` is, or the first one.
    pub fn find(&self, start: usize) -> usize {
        self.words.iter().position(|w| w.at.start == start).unwrap_or(0)
    }

    /// The rows `wrapped` from [`Picks::shown`] with the words `a` to `b` in `lit`, and where each word is.
    pub fn draw(&self, wrapped: &[Line<'static>], (a, b): (usize, usize), st: Style, lit: Style) -> (Vec<Line<'static>>, Vec<Cell>) {
        let on = match (self.words.get(a.min(b)), self.words.get(a.max(b))) {
            (Some(a), Some(b)) => a.show.start..b.show.end,
            _ => 0..0,
        };
        // wrapping moves blanks only, so the other characters are met in the same order
        let mut ink = self.shown.char_indices().filter(|(_, c)| !c.is_whitespace()).map(|(i, _)| i);
        let (mut cells, mut next) = (vec![], self.words.iter().peekable());
        let mut out = vec![];
        for (row, l) in wrapped.iter().enumerate() {
            let text: String = l.spans.iter().map(|s| s.content.as_ref()).collect();
            let (mut runs, mut col): (Vec<(String, bool)>, usize) = (vec![], 0);
            let (mut blanks, mut before) = (String::new(), false);
            for g in text.graphemes(true) {
                let wide = width(g);
                let n = g.chars().filter(|c| !c.is_whitespace()).count();
                if n == 0 {
                    blanks.push_str(g);
                    col += wide;
                    continue;
                }
                let Some(i) = ink.next() else { break };
                // the rest of what is drawn as one
                ink.by_ref().take(n - 1).for_each(drop);
                while next.next_if(|w| w.show.end <= i).is_some() {}
                if let Some(w) = next.peek()
                    && w.show.contains(&i)
                {
                    let at = self.words.len() - next.len();
                    match cells.len() {
                        k if k == at => cells.push((row, col, col + wide)),
                        _ => {
                            if let Some(cell) = cells.last_mut().filter(|c: &&mut Cell| c.0 == row) {
                                cell.2 = col + wide;
                            }
                        }
                    }
                }
                let here = on.contains(&i);
                let mut push = |s: &str, on: bool| match runs.last_mut() {
                    Some(r) if r.1 == on => r.0.push_str(s),
                    _ => runs.push((s.into(), on)),
                };
                push(&std::mem::take(&mut blanks), here && before);
                push(g, here);
                before = here;
                col += wide;
            }
            out.push(Line::from(
                runs.into_iter()
                    .map(|(s, on)| Span::styled(s, if on { lit } else { st }))
                    .collect::<Vec<_>>(),
            ));
        }
        (out, cells)
    }
}

/// The words of `text`, without the marks around them.
fn split(text: &str) -> Vec<Range<usize>> {
    let (open, close) = (
        ['(', '[', '{', '"', '\'', '`', '*'],
        [')', ']', '}', '"', '\'', '`', '*', '.', ',', ';', ':', '!', '?', '…'],
    );
    let mut out = vec![];
    let mut from = 0;
    for piece in text.split_inclusive(char::is_whitespace) {
        let word = piece.trim();
        let start = from + piece.len() - piece.trim_start().len();
        from += piece.len();
        let bare = word.trim_start_matches(open);
        let kept = bare.trim_end_matches(close);
        if !kept.is_empty() {
            let start = start + word.len() - bare.len();
            out.push(start..start + kept.len());
        }
    }
    out
}

/// The word of `cells` in the row next to `i`'s, up or down, whose column is nearest.
pub fn beside(cells: &[Cell], i: usize, down: bool) -> Option<usize> {
    let (row, col, _) = *cells.get(i)?;
    let rows = cells.iter().map(|c| c.0);
    let to = if down {
        rows.filter(|r| *r > row).min()
    } else {
        rows.filter(|r| *r < row).max()
    }?;
    let near = |c: &Cell| {
        if col < c.1 {
            c.1 - col
        } else {
            col.saturating_sub(c.2.saturating_sub(1))
        }
    };
    (0..cells.len()).filter(|j| cells[*j].0 == to).min_by_key(|j| near(&cells[*j]))
}
