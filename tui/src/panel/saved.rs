//! Saved prompts (#3193): the list of the templates [`super::shelf`] has, under a search.
use super::shelf::Saved;
use super::template::Id;
use crate::pick::{self, clean};
use crate::theme::Theme;
use crossterm::event::KeyCode;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

/// The most columns of a name, a project's or a template's, and the least for the text after it.
const NAME_MAX: usize = 24;
const REST_MIN: usize = 10;

/// What Delete asks about, as it was then: nothing else is deleted by the yes.
#[derive(Clone, Debug, PartialEq)]
pub struct Doomed {
    pub id: Id,
    /// What its file held.
    pub seen: String,
    /// It whole, to read before the answer.
    pub text: String,
}

struct Row {
    item: Saved,
    /// Its first columns, then what gets the rest of the line.
    cells: Vec<String>,
    rest: String,
}

pub struct List {
    rows: Vec<Row>,
    /// What the search reads of each row.
    texts: Vec<pick::Row>,
    /// What stands before the rows: why some are not there.
    note: String,
    find: String,
    /// The rows the search leaves, and the picked one of them.
    shown: Vec<usize>,
    pub sel: usize,
    /// It was read before git told the pane's project, so it is read again once git has.
    pub waits: bool,
}

/// `n` of `what`.
pub fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn places(n: usize) -> String {
    if n == 0 { "no places".into() } else { count(n, "place") }
}

impl Saved {
    /// What Delete asks about, or why this one can't be deleted here.
    pub fn doomed(&self) -> Result<Doomed, String> {
        let seen = self.seen.clone()?;
        let text = self.form.as_ref().map_or_else(|_| seen.clone(), |f| f.whole_text());
        Ok(Doomed {
            id: self.id.clone(),
            seen,
            text,
        })
    }

    fn row(self) -> Row {
        let (n, rest) = match &self.form {
            Ok(f) => (places(f.rows().len()), clean(&f.about)),
            Err(why) => ("cannot be read".into(), why.clone()),
        };
        let cells = vec![clean(&self.id.name), n, self.id.owner.whom()];
        Row { item: self, cells, rest }
    }
}

impl Row {
    /// The search has the name and all that the file holds.
    fn searched(&self) -> pick::Row {
        let name = &self.item.id.name;
        let text = match &self.item.form {
            Ok(f) => format!("{name}\n{}", f.whole_text()),
            Err(_) => format!("{name}\n{}\n{}", self.cells[1], self.rest),
        };
        pick::Row { key: vec![], text }
    }
}

impl List {
    /// A folder that can't be read is said in the list, before `unlisted`, why this project's own are not there.
    pub fn new(templates: Result<Vec<Saved>, String>, unlisted: Option<String>) -> Self {
        let (all, unread) = match templates {
            Ok(all) => (all, None),
            Err(why) => (vec![], Some(format!("the templates cannot be read: {why}"))),
        };
        let mut note: Vec<String> = unread.into_iter().chain(unlisted).collect();
        if all.is_empty() && note.is_empty() {
            note.push("none yet: \"Reuse it\" on a written prompt makes one".into());
        }
        let rows: Vec<Row> = all.into_iter().map(Saved::row).collect();
        let mut l = Self {
            texts: rows.iter().map(Row::searched).collect(),
            rows,
            note: note.join("\n"),
            find: String::new(),
            shown: vec![],
            sel: 0,
            waits: false,
        };
        l.filter();
        l
    }

    fn filter(&mut self) {
        self.shown = pick::filter(&self.texts, self.find.trim());
        self.sel = 0;
    }

    /// The search and the picked row of `was`, the same list as it was read before. A picked one that is
    /// gone leaves its place to the next.
    pub fn like(&mut self, was: &Self) {
        self.find.clone_from(&was.find);
        self.filter();
        let there = was.selected().and_then(|i| self.at(&i.id));
        self.sel = there.unwrap_or(was.sel.min(self.shown.len().saturating_sub(1)));
    }

    fn at(&self, id: &Id) -> Option<usize> {
        self.shown.iter().position(|&i| self.rows[i].item.id == *id)
    }

    /// Picks `id`, and drops a search that hides it.
    pub fn pick(&mut self, id: &Id) {
        if self.at(id).is_none() {
            self.find.clear();
            self.filter();
        }
        self.sel = self.at(id).unwrap_or(self.sel);
    }

    /// Runs `f` on the search and its cursor, which is always at the end. Blanks around the words find
    /// nothing else, so they leave the picked row: the Enter of a paste with no marks is one.
    pub fn typed(&mut self, f: impl FnOnce(&mut String, &mut usize) -> usize) -> usize {
        let was = self.find.trim().to_string();
        let mut end = self.find.len();
        let left_out = f(&mut self.find, &mut end);
        if self.find.trim() != was {
            self.filter();
        }
        left_out
    }

    /// Whether `code` is a key that moves over the rows, `page` of them on the screen.
    pub fn moved(&mut self, code: KeyCode, page: usize) -> bool {
        let last = self.shown.len().saturating_sub(1);
        let to = match code {
            KeyCode::Home => Some(0),
            KeyCode::End => Some(last),
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => crate::chrome::scroll(code, self.sel, last, page.max(1)),
            _ => None,
        };
        self.sel = to.unwrap_or(self.sel);
        to.is_some()
    }

    pub fn find(&self) -> &str {
        &self.find
    }

    pub fn selected(&self) -> Option<&Saved> {
        Some(&self.rows[*self.shown.get(self.sel)?].item)
    }

    /// The rows of the list at `w` columns, and for each of them which of the found ones it is.
    pub fn lines(&self, w: usize, th: &Theme) -> Vec<(Line<'static>, Option<usize>)> {
        let mut out = vec![];
        let meta = Style::new().fg(th.meta);
        let none = self.shown.is_empty() && !self.find.trim().is_empty();
        if !self.note.is_empty() && !none {
            out.extend(super::view::many(&self.note, w, "  ", meta).into_iter().map(|l| (l, None)));
        }
        let all: Vec<&Row> = self.shown.iter().map(|&i| &self.rows[i]).collect();
        let cols = columns(&all, w.saturating_sub(2));
        out.extend(all.iter().enumerate().map(|(n, r)| (r.line(n == self.sel, &cols, w, th), Some(n))));
        if none {
            let none = format!("Nothing has \"{}\" in it.", clean(self.find.trim()));
            out.extend(super::view::many(&none, w, "", meta).into_iter().map(|l| (l, None)));
        }
        out
    }
}

/// How wide each first column is that has room in `w` beside [`REST_MIN`] of the text.
fn columns(all: &[&Row], mut w: usize) -> Vec<usize> {
    let mut cols = vec![];
    for c in 0..all.first().map_or(0, |x| x.cells.len()) {
        let widest = all.iter().map(|x| x.cells[c].width()).max().unwrap_or(0);
        let n = widest.min(NAME_MAX.min(w / 2));
        if c > 0 && w < n + 2 + REST_MIN {
            break;
        }
        w = w.saturating_sub(n + 2);
        cols.push(n);
    }
    cols
}

impl Row {
    fn line(&self, sel: bool, cols: &[usize], w: usize, th: &Theme) -> Line<'static> {
        let (value, meta) = (Style::new().fg(th.value), Style::new().fg(th.meta));
        let bold = |st: Style| if sel { st.add_modifier(Modifier::BOLD) } else { st };
        let mark = if sel { th.g.active } else { " " };
        let mut l = Line::from(vec![Span::styled(format!("{mark} "), Style::new().fg(th.accent))]);
        for (i, (cell, &n)) in self.cells.iter().zip(cols).enumerate() {
            let cell = th.g.trunc(cell, n);
            let pad = " ".repeat(n - cell.width() + 2);
            l.push_span(Span::styled(format!("{cell}{pad}"), if i == 0 { bold(value) } else { meta }));
        }
        let room = w.saturating_sub(l.width());
        l.push_span(Span::styled(th.g.trunc(&self.rest, room), meta));
        l
    }
}
