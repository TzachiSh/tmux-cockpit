//! The panel's History view (#2921): the entries [`super::history`] keeps, on `pick`'s list and
//! filter. Pins come first, then this project's, newest first. Tab reads a whole entry, and Enter
//! opens it in the Result or Steps view, whose keys insert, send and copy it.
use super::history::{Entry, Kept};
use super::view::wrap;
use crate::pick::{self, Look, Opts, Pick, clean};
use crate::theme::{Glyphs, Theme};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::cmp::Reverse;
use std::path::Path;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// The columns of the row for one name. A project and its window share the room of two.
const NAME_MAX: usize = 20;
/// The most of an entry's first line a question about it names.
const TITLE_MAX: usize = 40;

pub struct Past {
    /// Pins, then this project's entries, then the others, each newest first.
    kept: Vec<Kept>,
    /// The first of `kept` that is another project's.
    others: usize,
    /// Every project's entries are listed.
    pub all: bool,
    pub pick: Pick,
    /// The list's last drawn area, for paging and the scroll window.
    pub area: Rect,
    /// The pane's work folder and its repo's common git folder, as last sorted by.
    here: (String, Option<String>),
    /// Unix seconds at the read.
    now: u64,
}

/// The name of the project `e` was written in: its repo's folder, else its own.
fn project(e: &Entry) -> String {
    let own = |p: &Path| clean(&p.file_name().unwrap_or(p.as_os_str()).to_string_lossy());
    match e.repo.as_deref().map(Path::new) {
        Some(r) if r.file_name().is_some_and(|n| n == ".git") => own(r.parent().unwrap_or(r)),
        Some(r) => own(r),
        None => own(Path::new(&e.dir)),
    }
}

/// The project and the window `e` was written in, in at most `max` columns: each gets half, and
/// what the other leaves. The project alone when `e` holds no window.
fn origin(e: &Entry, g: &Glyphs, max: usize) -> String {
    let (project, window) = (project(e), clean(&e.window));
    if window.is_empty() {
        return g.trunc(&project, max);
    }
    let dot = format!(" {} ", g.dot);
    let room = max.saturating_sub(dot.width());
    let project = g.trunc(&project, (room / 2).max(room.saturating_sub(window.width())));
    let window = g.trunc(&window, room.saturating_sub(project.width()));
    format!("{project}{dot}{window}")
}

/// The first line of `e`'s text that is not blank.
fn first_line(e: &Entry) -> String {
    let first = e.text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
    clean(first.trim())
}

/// An entry whole: the request, each question with its answer, then the text.
fn whole(k: &Kept) -> String {
    let e = match &k.entry {
        Ok(e) => e,
        Err(why) => return format!("{}\ncannot be read: {why}", k.name),
    };
    let mut s = format!("you asked:\n{}\n", e.request);
    for (q, a) in &e.answers {
        s.push_str(&format!("\n{q}\nyour answer: {a}\n"));
    }
    s.push_str(&format!("\n{}:\n{}", e.label, e.text));
    s
}

/// What the filter searches: the names of the project and the window and what the entry holds, none
/// of the panel's own labels. One that cannot be read is found by the words its row and its preview
/// show.
fn searched(k: &Kept) -> String {
    let Ok(e) = &k.entry else { return whole(k) };
    let mut s = vec![project(e), clean(&e.window), e.request.clone(), e.text.clone()];
    s.extend(e.answers.iter().flat_map(|(q, a)| [q.clone(), a.clone()]));
    s.join("\n")
}

impl Past {
    pub fn new(kept: Vec<Kept>, dir: &str, repo: Option<&str>, now: u64) -> Self {
        let o = Opts {
            prompt: "history".into(),
            header: String::new(),
            preview: None,
            copy: false,
        };
        let mut p = Self {
            kept,
            others: 0,
            all: false,
            pick: Pick::new(vec![], &o, Some(String::new())),
            area: Rect::new(0, 0, 80, 24),
            here: (dir.into(), repo.map(String::from)),
            now,
        };
        p.pick.list_pct = 50;
        p.sort();
        p
    }

    /// The pane's folder and repo now: git may answer after the view opened.
    pub fn here(&mut self, dir: &str, repo: Option<&str>) {
        if (self.here.0.as_str(), self.here.1.as_deref()) != (dir, repo) {
            self.here = (dir.into(), repo.map(String::from));
            self.sort();
        }
    }

    /// The repo's common git folder it is sorted by.
    pub fn repo(&self) -> Option<&str> {
        self.here.1.as_deref()
    }

    /// Written in this pane's project: its repo, by the git folder all its worktrees share, or its
    /// folder when either has no repo. An entry that cannot be read is nobody's, so it is listed
    /// here too and never hidden.
    fn ours(&self, k: &Kept) -> bool {
        let Ok(e) = &k.entry else { return true };
        match (&e.repo, &self.here.1) {
            (Some(a), Some(b)) => a == b,
            _ => e.dir == self.here.0,
        }
    }

    fn sort(&mut self) {
        let mut kept = std::mem::take(&mut self.kept);
        let rank = |k: &Kept| if k.pinned { 0 } else { 2 - u8::from(self.ours(k)) };
        kept.sort_by_key(|k| (rank(k), Reverse(k.ms)));
        self.others = kept.iter().take_while(|k| rank(k) < 2).count();
        self.kept = kept;
        self.fill();
    }

    /// The list's rows. A row's text is what the filter searches ([`searched`]).
    fn fill(&mut self) {
        let n = if self.all { self.kept.len() } else { self.others };
        let row = |k: &Kept| pick::Row {
            key: k.name.clone().into_bytes(),
            text: searched(k),
        };
        self.pick.set_rows(self.kept[..n].iter().map(row).collect(), self.area);
    }

    /// The folder's entries read again, the one named `select` selected, else the row that was.
    pub fn reload(&mut self, kept: Vec<Kept>, select: &str) {
        self.kept = kept;
        self.sort();
        if let Some(i) = self.pick.shown.iter().position(|&r| self.pick.rows[r].key == select.as_bytes()) {
            self.pick.sel = i;
            self.pick.clamp(self.area);
        }
    }

    pub fn widen(&mut self) {
        self.all = !self.all;
        self.fill();
    }

    fn of(&self, r: &pick::Row) -> Option<&Kept> {
        self.kept.iter().find(|k| k.name.as_bytes() == r.key)
    }

    pub fn selected(&self) -> Option<&Kept> {
        self.of(&self.pick.rows[*self.pick.shown.get(self.pick.sel)?])
    }

    /// The entry under the selection for the whole view: its heading and its text.
    pub fn reading(&self, g: &Glyphs) -> Option<(String, String)> {
        let k = self.selected()?;
        let from = k.entry.as_ref().map(|e| format!("{} {} ", origin(e, g, usize::MAX), g.dot));
        let from = from.unwrap_or_default();
        Some((format!("{from}{} ago", self.age(k)), whole(k)))
    }

    /// `k` in the words of its row, for a question about it.
    pub fn title(k: &Kept) -> String {
        match &k.entry {
            Ok(e) => first_line(e).chars().take(TITLE_MAX).collect(),
            Err(_) => k.name.clone(),
        }
    }

    fn age(&self, k: &Kept) -> String {
        crate::layout::age(self.now.saturating_sub(k.ms / 1000))
    }

    fn line(&self, r: &pick::Row, sel: bool, w: usize, th: &Theme) -> Line<'static> {
        let Some(k) = self.of(r) else { return Line::default() };
        let (value, meta, accent) = (Style::new().fg(th.value), Style::new().fg(th.meta), Style::new().fg(th.accent));
        let lead = format!("{:>4} ", self.age(k));
        // a list of one project names no window, also on a pin of another: the text gets the room
        let from = |e: &Entry| match self.all {
            true => origin(e, &th.g, (2 * NAME_MAX + 3).min(w * 2 / 5)),
            false => th.g.trunc(&project(e), NAME_MAX.min(w / 3)),
        };
        let (what, from) = match &k.entry {
            Ok(e) => (first_line(e), from(e)),
            Err(_) => ("cannot be read".into(), String::new()),
        };
        let mark = if k.pinned { th.g.star } else { " " };
        let used = 1 + mark.width() + lead.width() + 1 + from.width();
        let what = th.g.trunc(&what, w.saturating_sub(used));
        let pad = " ".repeat(w.saturating_sub(used + what.width()) + 1);
        Line::from(vec![
            if sel { Span::styled(th.g.active, accent) } else { Span::raw(" ") },
            Span::styled(mark, accent),
            Span::styled(lead, meta),
            Span::styled(what, if sel { value.add_modifier(Modifier::BOLD) } else { value }),
            Span::raw(pad),
            Span::styled(from, meta),
        ])
    }

    fn empty(&self) -> String {
        match (self.kept.len(), self.pick.query.is_empty()) {
            (0, _) => "nothing yet: each text the panel writes is kept here".into(),
            // with no repo, or none git gave in time, only the folder was compared
            (n, true) if self.here.1.is_none() => format!("nothing from this folder yet: ^E shows all {n}"),
            (n, true) => format!("nothing from this project yet: ^E shows all {n}"),
            (_, false) => format!("no match for \"{}\"", self.pick.query),
        }
    }

    /// The list, and beside it, with the room, the first lines of the selected entry.
    pub fn draw(&self, f: &mut Frame, area: Rect, th: &Theme) {
        let text = self.selected().map(whole).unwrap_or_default();
        let row = |r: &pick::Row, sel: bool, w: usize| self.line(r, sel, w, th);
        draw_list(f, area, th, (&self.pick, "history"), &text, self.empty(), &row);
    }
}

/// The start of `text` that fills more than `rows` rows of `w` columns once wrapped, or all of it:
/// a text may be megabytes, and each frame wraps this. [`wrap`] draws an indent to half the width.
fn top(text: &str, w: usize, rows: usize) -> &str {
    let w = w.max(4);
    let (mut cells, mut lines, mut indent) = ((rows + 1) * (w + 1), 0, Some(0));
    for (i, g) in text.grapheme_indices(true) {
        let wide = match (g, indent) {
            ("\n", _) => {
                (lines, indent) = (lines + 1, Some(0));
                0
            }
            (" " | "\t", Some(was)) => {
                let now = (was + if g == " " { 1 } else { 4 }).min(w / 2);
                indent = Some(now);
                now - was
            }
            ("\t", None) => 4,
            _ => {
                indent = None;
                g.width()
            }
        };
        if lines > rows || wide > cells {
            return &text[..i];
        }
        cells -= wide;
    }
    text
}

/// A list of the panel under its title, and beside it, with the room, the first lines of `text`,
/// the selected row's.
pub fn draw_list(
    f: &mut Frame,
    area: Rect,
    th: &Theme,
    (pick, title): (&Pick, &str),
    text: &str,
    empty: String,
    row: &dyn Fn(&pick::Row, bool, usize) -> Line<'static>,
) {
    let preview = |w: usize, rows: usize| {
        let mut l = wrap(&top(text, w, rows).replace('\t', "    "), w);
        if l.len() > rows {
            l.truncate(rows.saturating_sub(1));
            l.push(format!("{} more: {} reads it all", th.g.ellipsis, th.g.key_tab));
        }
        l.join("\n")
    };
    let look = Look {
        title: Some(title),
        hints: Some(vec![]),
        row: Some(row),
        preview: Some(&preview),
        empty: Some(empty),
        ..Look::default()
    };
    pick::render_with(f, area, pick, th, &look);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::app::{App, Tile, View};
    use crate::panel::capture::Capture;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// `^X` deletes only on its second press, and only the entry it named: any other key keeps it, and
    /// one that another panel pinned meanwhile is never said to be deleted (#2921).
    #[test]
    fn a_delete_in_the_history_needs_its_second_key() {
        let d = std::env::temp_dir().join(format!("cockpit-past-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        crate::store::own_leaf(&d, crate::store::euid()).unwrap();
        let (new, old) = (d.join("1000000000002-7.json"), d.join("1000000000001-7.json"));
        [&new, &old].iter().for_each(|f| std::fs::write(f, "").unwrap());
        let mut a = App::new("%0", Capture::default());
        (a.history, a.view, a.size) = (Some(Ok(d.clone())), View::Home { sel: 0 }, Some((80, 24)));
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        let tile = a.tiles().iter().position(|t| t.0 == Tile::History).unwrap();
        a.key(KeyEvent::from(KeyCode::Char((b'1' + tile as u8) as char)));
        let there = || (new.exists(), old.exists());
        let mut seen = vec![];
        let no = [KeyCode::F(1), KeyCode::Down].map(KeyEvent::from);
        for k in [ctrl('x'), no[0], ctrl('x'), no[1], ctrl('x'), ctrl('x')] {
            a.key(k);
            seen.push(there());
        }
        // another panel pins the other one between the two keys: its text is still on disk
        a.key(ctrl('x'));
        std::fs::rename(&old, d.join("1000000000001-7.pin.json")).unwrap();
        a.key(ctrl('x'));
        let said = a.note.as_ref().map(|n| n.text.clone()).unwrap_or_default();
        std::fs::remove_dir_all(&d).unwrap();
        assert!(said.starts_with("not done"), "{said}");
        let both = (true, true);
        assert_eq!(seen, [both, both, both, both, both, (false, true)]);
    }

    /// Pins first, then this project's by its repo, newest first. An entry nobody can read is
    /// listed, and another project's only after the widen key (#2921).
    #[test]
    fn this_projects_entries_come_first_and_an_unreadable_one_is_listed() {
        let kept = |name: &str, ms, repo: Option<&str>| Kept {
            name: name.into(),
            ms,
            pinned: name == "pin",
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
            kept("broken", 2, None),
            kept("pin", 0, there),
            kept("new", 3, here),
        ];
        let mut p = Past::new(all, "/here/lane", here, 9);
        let names = |p: &Past| {
            p.pick
                .rows
                .iter()
                .map(|r| String::from_utf8_lossy(&r.key).into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&p), ["pin", "new", "broken", "old"]);
        p.widen();
        assert_eq!(names(&p), ["pin", "new", "broken", "old", "other"]);
    }
}
