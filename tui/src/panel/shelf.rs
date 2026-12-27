//! The panel's Templates view (#2922): the saved templates on `pick`'s list and filter, by name.
//! `^E` opens one in the form, `^X` deletes it, Tab reads it whole.
use super::action::read_small;
use super::past::draw_list;
use super::template::{FILE_MAX, Form};
use crate::pick::{self, Opts, Pick, clean};
use crate::store::{euid, present_dir, remove_names, shown};
use crate::theme::Theme;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::path::Path;
use unicode_width::UnicodeWidthStr;

/// One file of the templates' folder.
#[derive(Clone)]
pub struct Saved {
    /// The file's name with no `.json`.
    pub name: String,
    /// What the file held when it was listed, or why it cannot be read. A link and a folder cannot.
    pub seen: Result<String, String>,
    /// The form on it, or why there is none.
    pub form: Result<Form, String>,
}

/// Every template in `dir`, by name. No folder yet is no templates.
pub fn list(dir: &Path) -> Result<Vec<Saved>, String> {
    if !present_dir(dir, euid())? {
        return Ok(vec![]);
    }
    let cannot = |e| format!("cannot read {}: {e}", shown(dir));
    let mut all = vec![];
    for f in std::fs::read_dir(dir).map_err(cannot)? {
        let Ok(file) = f.map_err(cannot)?.file_name().into_string() else {
            continue;
        };
        // a hidden one is a write another panel has not finished
        let Some(name) = file.strip_suffix(".json").filter(|n| !n.starts_with('.')) else {
            continue;
        };
        let seen = read_small(&dir.join(&file), FILE_MAX);
        let form = seen.clone().and_then(|s| Form::edit(name, s));
        all.push(Saved {
            name: name.into(),
            seen,
            form,
        });
    }
    all.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(all)
}

/// Deletes the template `name` while its file still holds `seen`, so one that was changed since it
/// was listed, and a link or a folder of that name, are left as they are.
pub fn delete(dir: &Path, name: &str, seen: &str) -> Result<(), String> {
    let file = format!("{name}.json");
    if !read_small(&dir.join(&file), FILE_MAX).is_ok_and(|now| now == seen) {
        return Err("it was changed or deleted meanwhile, see the list".into());
    }
    remove_names(dir, &[&file]).map(|_| ())
}

/// A template whole: what it is for, the text with its places, then each place.
fn whole(s: &Saved) -> String {
    match &s.form {
        Ok(f) => f.whole_text(),
        Err(why) => format!("cannot be read: {why}"),
    }
}

fn rows(saved: &[Saved]) -> Vec<pick::Row> {
    let row = |s: &Saved| pick::Row {
        key: s.name.clone().into_bytes(),
        text: format!("{}\n{}", s.name, whole(s)),
    };
    saved.iter().map(row).collect()
}

pub struct Shelf {
    saved: Vec<Saved>,
    pub pick: Pick,
    /// The list's last drawn area, for paging and the scroll window.
    pub area: Rect,
}

impl Shelf {
    /// The list, on the template named `select` when it is there.
    pub fn new(saved: Vec<Saved>, select: Option<&str>) -> Self {
        let o = Opts {
            prompt: "templates".into(),
            header: String::new(),
            preview: None,
            copy: false,
        };
        let mut pick = Pick::new(rows(&saved), &o, Some(String::new()));
        pick.list_pct = 50;
        pick.sel = saved.iter().position(|s| Some(s.name.as_str()) == select).unwrap_or(0);
        let area = Rect::new(0, 0, 80, 24);
        pick.clamp(area);
        Self { saved, pick, area }
    }

    /// The folder's templates read again under the filter that is typed.
    pub fn reload(&mut self, saved: Vec<Saved>) {
        self.pick.set_rows(rows(&saved), self.area);
        self.saved = saved;
    }

    fn of(&self, r: &pick::Row) -> Option<&Saved> {
        self.saved.iter().find(|s| s.name.as_bytes() == r.key)
    }

    pub fn selected(&self) -> Option<&Saved> {
        self.of(&self.pick.rows[*self.pick.shown.get(self.pick.sel)?])
    }

    /// The selected template for the whole view: its heading and its text.
    pub fn reading(&self) -> Option<(String, String)> {
        self.selected()
            .map(|s| (format!("template: {}", clean(&s.name)), self.text().to_string()))
    }

    /// The selected template whole, as its row holds it: under its name, for the filter.
    fn text(&self) -> &str {
        let row = self.pick.shown.get(self.pick.sel).map(|&i| &self.pick.rows[i]);
        row.and_then(|r| r.text.get(r.key.len() + 1..)).unwrap_or_default()
    }

    fn line(&self, r: &pick::Row, sel: bool, w: usize, th: &Theme) -> Line<'static> {
        let Some(s) = self.of(r) else { return Line::default() };
        let (value, meta) = (Style::new().fg(th.value), Style::new().fg(th.meta));
        let (about, places) = match &s.form {
            Ok(f) => match f.rows.len() {
                1 => (f.about.clone(), "1 place".to_string()),
                n => (f.about.clone(), format!("{n} places")),
            },
            Err(why) => (why.clone(), "cannot be read".into()),
        };
        let left = w.saturating_sub(2 + places.width());
        let name = th.g.trunc(&clean(&s.name), left);
        let about = match left.saturating_sub(name.width() + 2) {
            0 => String::new(),
            n => format!("  {}", th.g.trunc(&clean(&about), n)),
        };
        let pad = " ".repeat(left.saturating_sub(name.width() + about.width()) + 1);
        Line::from(vec![
            Span::styled(if sel { th.g.active } else { " " }, Style::new().fg(th.accent)),
            Span::styled(name, if sel { value.add_modifier(Modifier::BOLD) } else { value }),
            Span::styled(about, meta),
            Span::raw(pad),
            Span::styled(places, meta),
        ])
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, th: &Theme) {
        let empty = if self.saved.is_empty() {
            "nothing yet: ^T on an entry of the History makes one".into()
        } else {
            format!("no match for \"{}\"", self.pick.query)
        };
        draw_list(f, area, th, (&self.pick, "templates"), self.text(), empty, &|r, sel, w| {
            self.line(r, sel, w, th)
        });
    }
}
