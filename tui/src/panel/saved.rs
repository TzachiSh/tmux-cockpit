//! Saved prompts (#3193): one list of the templates [`super::shelf`] has and of the earlier prompts
//! [`super::history`] keeps, under one search. This project's come first in each.
use super::history::{Entry, Kept};
use super::project::{Names, Project};
use super::shelf::Saved;
use super::template::Id;
use crate::pick::{self, clean};
use crate::theme::Theme;
use crossterm::event::KeyCode;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use std::cmp::Reverse;
use unicode_width::UnicodeWidthStr;

/// The most columns of a name, a project's or a template's, and the least for the text after it.
pub const NAME_MAX: usize = 24;
const REST_MIN: usize = 12;
/// The most characters of an entry's first line that a row keeps, more than a screen is wide.
const LINE_MAX: usize = 500;

/// The label of a prompt.
pub const PROMPT: &str = "Your prompt";

/// What a row stands for.
#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    Template(Id),
    /// Its file's name.
    Entry(String),
}

pub enum Item {
    Template(Saved),
    Entry(Kept),
}

/// What Delete asks about, as it was then: nothing else is deleted by the yes.
#[derive(Clone, Debug, PartialEq)]
pub struct Doomed {
    pub key: Key,
    /// What a template's file held.
    pub seen: String,
    /// It whole, to read before the answer.
    pub text: String,
}

struct Row {
    item: Item,
    /// Its first columns, then what gets the rest of the line.
    cells: Vec<String>,
    rest: String,
    /// Esc left a form of it.
    unfinished: bool,
}

pub struct List {
    /// The templates, then the earlier prompts.
    rows: Vec<Row>,
    /// What the search reads of each row.
    texts: Vec<pick::Row>,
    /// What stands under each of the two headings before its rows: why some are not there.
    notes: [String; 2],
    find: String,
    cur: usize,
    /// The rows the search leaves, and the picked one of them.
    shown: Vec<usize>,
    pub sel: usize,
    /// It was read before git told the pane's project, so it is read again once git has.
    pub waits: bool,
}

fn of(e: &Entry) -> Project<'_> {
    let repo = e.repo.as_deref();
    Project { dir: &e.dir, repo }
}

/// `n` of `what`.
pub fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn places(n: usize) -> String {
    if n == 0 { "no places".into() } else { count(n, "place") }
}

/// An entry whole: the request, each question with its answer, then the text.
fn whole(e: &Entry) -> String {
    let mut s = format!("you asked:\n{}\n", e.request);
    for (q, a) in &e.answers {
        s.push_str(&format!("\n{q}\nyour answer: {a}\n"));
    }
    s.push_str(&format!("\n{}:\n{}", e.label, e.text));
    s
}

impl Item {
    pub fn key(&self) -> Key {
        match self {
            Item::Template(s) => Key::Template(s.id.clone()),
            Item::Entry(k) => Key::Entry(k.name.clone()),
        }
    }

    /// What Delete asks about, or why this one can't be deleted here.
    pub fn doomed(&self) -> Result<Doomed, String> {
        let (seen, text) = match self {
            Item::Template(s) => {
                let seen = s.seen.clone()?;
                let text = s.form.as_ref().map_or_else(|_| seen.clone(), |f| f.whole_text());
                (seen, text)
            }
            Item::Entry(k) => {
                let text = k
                    .entry
                    .as_ref()
                    .map_or_else(|why| format!("{} cannot be read: {why}", k.name), |e| e.text.clone());
                (String::new(), text)
            }
        };
        Ok(Doomed {
            key: self.key(),
            seen,
            text,
        })
    }

    /// `project` is the name of an entry's.
    fn row(self, project: Option<String>, now: u64) -> Row {
        let (cells, rest) = match &self {
            Item::Template(s) => {
                let (n, rest) = match &s.form {
                    Ok(f) => (places(f.rows().len()), clean(&f.about)),
                    Err(why) => ("cannot be read".into(), why.clone()),
                };
                (vec![clean(&s.id.name), n, s.id.owner.whom()], rest)
            }
            Item::Entry(k) => {
                let age = crate::data::fmt_age(now.saturating_sub(k.ms / 1000));
                match &k.entry {
                    Ok(e) => {
                        let first = e.text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
                        let first: String = first.trim().chars().take(LINE_MAX).collect();
                        let first = clean(&first);
                        let kind = e.label.strip_prefix("Your ").unwrap_or(&e.label);
                        let rest = if kind == "prompt" {
                            first
                        } else {
                            format!("{}: {first}", clean(kind))
                        };
                        (vec![age, project.unwrap_or_default()], rest)
                    }
                    Err(why) => (vec![age, "cannot be read".into()], why.clone()),
                }
            }
        };
        Row {
            item: self,
            cells,
            rest,
            unfinished: false,
        }
    }
}

impl Row {
    /// The search has the names on the row and all that the file holds.
    fn searched(&self) -> pick::Row {
        let text = match &self.item {
            Item::Template(s) => match &s.form {
                Ok(f) => format!("{}\n{}", s.id.name, f.whole_text()),
                Err(_) => format!("{}\n{}\n{}", s.id.name, self.cells[1], self.rest),
            },
            Item::Entry(Kept { entry: Ok(e), .. }) => {
                // none of the panel's own labels, which are in every entry
                let mut s = vec![self.cells[1].clone(), clean(&e.window), e.request.clone(), e.text.clone()];
                s.extend(e.answers.iter().flat_map(|(q, a)| [q.clone(), a.clone()]));
                s.join("\n")
            }
            Item::Entry(k) => format!("{}\n{}\n{}", k.name, self.cells[1], self.rest),
        };
        pick::Row { key: vec![], text }
    }
}

impl List {
    /// The list for a pane in the project `here`. A folder that can't be read is said in its part, before
    /// `unlisted`, why this project's own templates are not there.
    pub fn new(
        templates: Result<Vec<Saved>, String>,
        kept: Result<Vec<Kept>, String>,
        here: Project,
        unlisted: Option<String>,
        now: u64,
    ) -> Self {
        fn cannot<T>(why: String) -> (Vec<T>, String) {
            (vec![], format!("cannot be read: {why}"))
        }
        let note = |none: bool, said: &str| if none { said.into() } else { String::new() };
        let (templates, first) = templates.map_or_else(cannot, |all| {
            let none = note(
                all.is_empty() && unlisted.is_none(),
                "none yet: \"Reuse it\" on a written prompt makes one",
            );
            (all, none)
        });
        let first = [first]
            .into_iter()
            .filter(|n| !n.is_empty())
            .chain(unlisted)
            .collect::<Vec<_>>()
            .join("\n");
        let (mut kept, second) = kept.map_or_else(cannot, |all| {
            let none = note(all.is_empty(), "none yet: each text the panel writes is kept here");
            (all, none)
        });
        // one that cannot be read is nobody's, so it is never far down
        let ours = |k: &Kept| k.entry.as_ref().map_or(true, |e| of(e).same(here));
        kept.sort_by_cached_key(|k| (!ours(k), Reverse(k.ms)));
        let projects: Vec<_> = {
            let names = Names::new(here, kept.iter().filter_map(|k| k.entry.as_ref().ok()).map(of));
            let named = |k: &Kept| k.entry.as_ref().ok().map(|e| names.of(of(e)));
            kept.iter().map(named).collect()
        };
        let templates = templates.into_iter().map(|s| Item::Template(s).row(None, now));
        let kept = kept.into_iter().zip(projects);
        let rows: Vec<Row> = templates.chain(kept.map(|(k, p)| Item::Entry(k).row(p, now))).collect();
        let mut l = Self {
            texts: rows.iter().map(Row::searched).collect(),
            rows,
            notes: [first, second],
            find: String::new(),
            cur: 0,
            shown: vec![],
            sel: 0,
            waits: false,
        };
        l.filter();
        l
    }

    /// The earlier prompts alone.
    pub fn earlier(kept: Result<Vec<Kept>, String>, here: Project, now: u64) -> Self {
        let mut l = Self::new(Ok(vec![]), kept, here, None, now);
        l.notes[0].clear();
        l
    }

    /// The newest prompt that the panel wrote in the project `here`. An answer's has the same label. An error for a
    /// newer entry that cannot be read, as it may be that prompt.
    pub fn last(&self, here: Project) -> Result<Option<Key>, String> {
        let wrote = |e: &Entry| of(e).same(here) && e.flow == "write" && e.label == PROMPT;
        for r in &self.rows {
            match &r.item {
                Item::Entry(Kept { entry: Err(why), .. }) => {
                    return Err(format!("An earlier prompt cannot be read: {why}. /history lists the others."));
                }
                Item::Entry(Kept { entry: Ok(e), .. }) if wrote(e) => return Ok(Some(r.item.key())),
                _ => {}
            }
        }
        Ok(None)
    }

    /// Looks for `words`, and keeps the picked row while they are the same.
    pub fn search(&mut self, words: &str) {
        if self.find != words {
            self.find = words.into();
            self.filter();
        }
    }

    /// The rows that the search leaves.
    pub fn found(&self) -> &[usize] {
        &self.shown
    }

    fn filter(&mut self) {
        self.shown = pick::filter(&self.texts, self.find.trim());
        self.sel = 0;
    }

    /// The search and the picked row of `was`, the same list as it was read before. A picked one that is
    /// gone leaves its place to the next.
    pub fn like(&mut self, was: &Self) {
        self.find.clone_from(&was.find);
        self.cur = was.cur;
        self.filter();
        let there = was.selected().and_then(|i| self.at(&i.key()));
        self.sel = there.unwrap_or(was.sel.min(self.shown.len().saturating_sub(1)));
    }

    /// The rows that `on` is true for say that they are not finished.
    pub fn mark(&mut self, on: impl Fn(&Item) -> bool) {
        self.rows.iter_mut().for_each(|r| r.unfinished = on(&r.item));
    }

    pub fn any(&self, is: impl Fn(&Item) -> bool) -> bool {
        self.rows.iter().any(|r| is(&r.item))
    }

    fn at(&self, key: &Key) -> Option<usize> {
        self.shown.iter().position(|&i| self.rows[i].item.key() == *key)
    }

    /// Picks `key`, and drops a search that hides it.
    pub fn pick(&mut self, key: &Key) {
        if self.at(key).is_none() {
            self.find.clear();
            self.cur = 0;
            self.filter();
        }
        self.sel = self.at(key).unwrap_or(self.sel);
    }

    /// Runs `f` on the search and its cursor. Blanks around the words find
    /// nothing else, so they leave the picked row: the Enter of a paste with no marks is one.
    pub fn typed(&mut self, f: impl FnOnce(&mut String, &mut usize) -> usize) -> usize {
        let was = self.find.trim().to_string();
        let left_out = f(&mut self.find, &mut self.cur);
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

    pub fn find(&self) -> (&str, usize) {
        (&self.find, self.cur)
    }

    pub fn selected(&self) -> Option<&Item> {
        Some(&self.rows[*self.shown.get(self.sel)?].item)
    }

    /// The picked earlier prompt, also while its text is on the screen.
    pub fn entry(&self) -> Option<&Entry> {
        match self.selected()? {
            Item::Entry(k) => k.entry.as_ref().ok(),
            Item::Template(_) => None,
        }
    }

    /// The name on the picked entry's row of the project it is from.
    pub fn project(&self) -> Option<String> {
        self.entry().map(|_| self.rows[self.shown[self.sel]].cells[1].clone())
    }

    /// The picked entry whole, to read: where it is from, then its text.
    pub fn reading(&self) -> Option<(String, String)> {
        let (e, row) = (self.entry()?, &self.rows[self.shown[self.sel]]);
        let window = if e.window.is_empty() {
            String::new()
        } else {
            format!(", {}", clean(&e.window))
        };
        Some((format!("{}{window}, {} ago", row.cells[1], row.cells[0]), whole(e)))
    }

    /// The rows of the list at `w` columns, and for each of them which of the found ones it is.
    pub fn lines(&self, w: usize, th: &Theme) -> Vec<(Line<'static>, Option<usize>)> {
        let mut out = vec![];
        let meta = Style::new().fg(th.meta);
        for (part, (head, note)) in ["Templates", "Earlier prompts"].iter().zip(&self.notes).enumerate() {
            let mine = |i: usize| matches!(self.rows[i].item, Item::Entry(_)) == (part == 1);
            let all: Vec<(usize, &Row)> = self
                .shown
                .iter()
                .enumerate()
                .filter(|x| mine(*x.1))
                .map(|(n, &i)| (n, &self.rows[i]))
                .collect();
            if all.is_empty() && (note.is_empty() || !self.find.trim().is_empty()) {
                continue;
            }
            if !out.is_empty() {
                out.push((Line::default(), None));
            }
            out.push((Line::styled(head.to_string(), Style::new().fg(th.label)), None));
            if !note.is_empty() {
                out.extend(super::view::many(note, w, "  ", meta).into_iter().map(|l| (l, None)));
            }
            let cols = columns(&all, w.saturating_sub(2));
            out.extend(all.iter().map(|(n, r)| (r.line(*n == self.sel, &cols, w, th), Some(*n))));
        }
        if self.shown.is_empty() && !self.find.trim().is_empty() {
            let none = format!("Nothing has \"{}\" in it.", clean(self.find.trim()));
            out.extend(super::view::many(&none, w, "", meta).into_iter().map(|l| (l, None)));
        }
        out
    }
}

/// How wide each first column is that has room in `w` beside [`REST_MIN`] of the text. The project of an
/// earlier prompt is always there: its text may be meant for no other.
fn columns(all: &[(usize, &Row)], mut w: usize) -> Vec<usize> {
    let mut cols = vec![];
    for c in 0..all.first().map_or(0, |x| x.1.cells.len()) {
        let widest = all.iter().map(|x| x.1.cells[c].width()).max().unwrap_or(0);
        let n = widest.min(NAME_MAX.min(w / 2));
        if c > 0 && w < n + 2 + REST_MIN && matches!(all[0].1.item, Item::Template(_)) {
            break;
        }
        w = w.saturating_sub(n + 2);
        cols.push(n);
    }
    cols
}

impl Row {
    fn line(&self, sel: bool, cols: &[usize], w: usize, th: &Theme) -> Line<'static> {
        let meta = Style::new().fg(th.meta);
        // what a person looks for: a template's name, and the text of an earlier prompt
        let (name, rest) = match self.item {
            Item::Template(_) => (crate::chrome::name(th, sel), meta),
            Item::Entry(_) => (meta, crate::chrome::name(th, sel)),
        };
        let mark = if sel { th.g.active } else { " " };
        let mut l = Line::from(vec![Span::styled(format!("{mark} "), Style::new().fg(th.accent))]);
        for (i, (cell, &n)) in self.cells.iter().zip(cols).enumerate() {
            let cell = th.g.trunc(cell, n);
            let pad = " ".repeat(n - cell.width() + 2);
            l.push_span(Span::styled(format!("{cell}{pad}"), if i == 0 { name } else { meta }));
        }
        if self.unfinished {
            let gap = if self.rest.is_empty() { "" } else { "  " };
            l.push_span(Span::styled(format!("not finished{gap}"), Style::new().fg(th.value)));
        }
        let room = w.saturating_sub(l.width());
        l.push_span(Span::styled(th.g.trunc(&self.rest, room), rest));
        l
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::app::{App, Do, View};
    use crate::panel::capture::Capture;
    use crossterm::event::KeyEvent;

    /// Delete asks on a screen of its own with "No, go back" lit, and the yes takes only the earlier
    /// prompt it asked about. One that another panel deleted meanwhile is said to be gone (#2921).
    #[test]
    fn a_delete_in_the_saved_prompts_asks_and_takes_only_what_it_named() {
        let d = std::env::temp_dir().join(format!("cockpit-saved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        crate::store::own_leaf(&d, crate::store::euid()).unwrap();
        let (new, old) = (d.join("1000000000002-7.json"), d.join("1000000000001-7.json"));
        [&new, &old].iter().for_each(|f| std::fs::write(f, "").unwrap());
        let mut a = App::new("%0", Capture::default());
        (a.history, a.view) = (Some(Ok(d.clone())), View::Compose);
        let press = |a: &mut App, act: Do| {
            a.lit = a.buttons(&a.view).iter().position(|b| b.act == act).unwrap();
            a.key(KeyEvent::from(KeyCode::Enter));
        };
        // the first row of More
        press(&mut a, Do::More);
        a.key(KeyEvent::from(KeyCode::Enter));
        let there = || (new.exists(), old.exists());
        press(&mut a, Do::Delete);
        assert!(matches!(a.view, View::Delete { .. }) && a.lit == 0, "{:?}", a.view);
        // the lit one is the no, and Esc is one too
        a.key(KeyEvent::from(KeyCode::Enter));
        assert_eq!((there(), &a.view), ((true, true), &View::Saved));
        press(&mut a, Do::Delete);
        a.key(KeyEvent::from(KeyCode::Esc));
        assert_eq!((there(), &a.view), ((true, true), &View::Saved));
        press(&mut a, Do::Delete);
        press(&mut a, Do::Gone);
        assert_eq!((there(), &a.view), ((false, true), &View::Saved));
        press(&mut a, Do::Delete);
        std::fs::remove_file(&old).unwrap();
        press(&mut a, Do::Gone);
        let said = a.note.as_ref().map(|n| n.text.clone()).unwrap_or_default();
        std::fs::remove_dir_all(&d).unwrap();
        assert!(said.starts_with("not deleted"), "{said}");
    }

    /// This project's earlier prompts come first, by its repo, newest first. One nobody can read is among
    /// them, so it is never hidden (#2921).
    #[test]
    fn this_projects_entries_come_first_and_an_unreadable_one_is_listed() {
        let kept = |name: &str, ms, repo: Option<&str>| Kept {
            name: name.into(),
            ms,
            entry: repo.map_or(Err("broken".into()), |r| {
                Ok(Entry {
                    dir: "/gone".into(),
                    repo: Some(r.into()),
                    ..Entry::default()
                })
            }),
        };
        let (here, there) = (Some("/here/.git"), Some("/there/.git"));
        let all = vec![
            kept("old", 1, here),
            kept("other", 9, there),
            kept("namesake", 8, Some("/up/here/.git")),
            kept("one", 7, Some("/acme/x/api/.git")),
            kept("two", 6, Some("/beta/x/api/.git")),
            kept("root", 5, Some("/api")),
            kept("broken", 2, None),
            kept("new", 3, here),
        ];
        let pane = Project {
            dir: "/here/lane",
            repo: here,
        };
        let l = List::new(Ok(vec![]), Ok(all), pane, None, 9);
        let names: Vec<_> = l.rows.iter().map(|r| r.item.key()).collect();
        assert_eq!(
            names,
            ["new", "broken", "old", "other", "namesake", "one", "two", "root"].map(|n| Key::Entry(n.into()))
        );
        let projects: Vec<_> = l.rows.iter().map(|r| r.cells[1].as_str()).collect();
        let named = [
            "here",
            "cannot be read",
            "here",
            "there",
            "up/here",
            "acme/x/api",
            "beta/x/api",
            "/api",
        ];
        assert_eq!(projects, named, "no two projects look the same");
    }
}
