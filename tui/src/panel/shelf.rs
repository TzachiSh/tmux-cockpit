//! The panel's Templates view (#2922): the saved templates on `pick`'s list and filter, this
//! project's first, then the global ones (#3030), each by name.
//! `^E` opens one to edit it, `^X` deletes it, Tab reads it whole.
use super::past::draw_list;
use super::template::{FILE_MAX, Form, Id, Owner};
use crate::board::read_small;
use crate::pick::{self, Opts, Pick, clean};
use crate::store::{remove_names, shown};
use crate::theme::Theme;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::path::Path;
use unicode_width::UnicodeWidthStr;

/// One template's file.
#[derive(Clone)]
pub struct Saved {
    /// Its name is the file's with no `.json`.
    pub id: Id,
    /// What the file held when it was listed, or why it cannot be read. A link and a folder cannot.
    pub seen: Result<String, String>,
    /// The form on it, or why there is none.
    pub form: Result<Form, String>,
}

/// The templates of `project`, when it is known, then the global ones.
pub fn list(templates: &Path, project: Option<&str>) -> Result<Vec<Saved>, String> {
    let mut all = match project {
        Some(path) => of(templates, &Owner::Only(path.into()))?,
        None => vec![],
    };
    all.extend(of(templates, &Owner::Every)?);
    Ok(all)
}

/// How many templates [`list`] has, with none of them read.
pub fn count(templates: &Path, project: Option<&str>) -> Result<usize, String> {
    let own = project.map(|p| names(templates, &Owner::Only(p.into()))).transpose()?;
    Ok(own.map_or(0, |all| all.len()) + names(templates, &Owner::Every)?.len())
}

/// The name of every template of `owner`. No folder yet is no templates.
fn names(templates: &Path, owner: &Owner) -> Result<Vec<String>, String> {
    let Some(dir) = &owner.present(templates)? else { return Ok(vec![]) };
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
        all.push(name.into());
    }
    Ok(all)
}

/// Every template of `owner`, by name.
fn of(templates: &Path, owner: &Owner) -> Result<Vec<Saved>, String> {
    let mut all = vec![];
    for name in names(templates, owner)? {
        let id = Id {
            owner: owner.clone(),
            name,
        };
        let seen = read_small(&id.file(templates), FILE_MAX);
        let form = seen.clone().and_then(|s| Form::read(&id, &s));
        all.push(Saved { id, seen, form });
    }
    all.sort_by(|a, b| a.id.name.cmp(&b.id.name));
    Ok(all)
}

/// Deletes the template `id` while its file still holds `seen`, so one that was changed since it
/// was listed, and a link or a folder of that name, are left as they are.
pub fn delete(templates: &Path, id: &Id, seen: &str) -> Result<(), String> {
    if !read_small(&id.file(templates), FILE_MAX).is_ok_and(|now| now == seen) {
        return Err("it was changed or deleted meanwhile, see the list".into());
    }
    remove_names(&id.owner.dir(templates), &[&format!("{}.json", id.name)]).map(|_| ())
}

/// A template whole: what it is for, the text with its places, then each place.
fn whole(s: &Saved) -> String {
    match &s.form {
        Ok(f) => f.whole_text(),
        Err(why) => format!("cannot be read: {why}"),
    }
}

/// A row's key: its mark and its name, as one of each owner can have that name. The filter searches
/// the row's text, which has no mark: `al` is in every `global`.
fn key(id: &Id) -> String {
    format!("{} {}", id.owner.mark(), id.name)
}

fn rows(saved: &[Saved]) -> Vec<pick::Row> {
    let row = |s: &Saved| pick::Row {
        key: key(&s.id).into_bytes(),
        text: format!("{}\n{}", s.id.name, whole(s)),
    };
    saved.iter().map(row).collect()
}

pub struct Shelf {
    saved: Vec<Saved>,
    pub pick: Pick,
    /// The list's last drawn area, for paging and the scroll window.
    pub area: Rect,
    /// It was listed before git told the pane's project, so it is read again once git has.
    pub waits: bool,
}

impl Shelf {
    /// The list, on the template `select` when it is there.
    pub fn new(saved: Vec<Saved>, select: Option<&Id>, waits: bool) -> Self {
        let o = Opts {
            prompt: "templates".into(),
            header: String::new(),
            preview: None,
            copy: false,
        };
        let mut pick = Pick::new(rows(&saved), &o, Some(String::new()));
        pick.list_pct = 50;
        pick.sel = saved.iter().position(|s| Some(&s.id) == select).unwrap_or(0);
        let area = Rect::new(0, 0, 80, 24);
        pick.clamp(area);
        Self { saved, pick, area, waits }
    }

    /// The templates read again under the filter that is typed.
    pub fn reload(&mut self, saved: Vec<Saved>, waits: bool) {
        self.waits = waits;
        self.pick.set_rows(rows(&saved), self.area);
        self.saved = saved;
    }

    fn of(&self, r: &pick::Row) -> Option<&Saved> {
        self.saved.iter().find(|s| key(&s.id).as_bytes() == r.key)
    }

    pub fn selected(&self) -> Option<&Saved> {
        self.of(&self.pick.rows[*self.pick.shown.get(self.pick.sel)?])
    }

    /// The selected template for the whole view: its heading and its text.
    pub fn reading(&self) -> Option<(String, String)> {
        self.selected()
            .map(|s| (format!("template: {}", s.id.title()), self.text().to_string()))
    }

    /// The selected template whole, as its row holds it: under its name, for the filter.
    fn text(&self) -> &str {
        let row = self.pick.shown.get(self.pick.sel).map(|&i| &self.pick.rows[i]);
        let name = self.selected().map_or(0, |s| s.id.name.len());
        row.and_then(|r| r.text.get(name + 1..)).unwrap_or_default()
    }

    fn line(&self, r: &pick::Row, sel: bool, w: usize, th: &Theme) -> Line<'static> {
        let Some(s) = self.of(r) else { return Line::default() };
        let (value, meta) = (Style::new().fg(th.value), Style::new().fg(th.meta));
        let (about, places) = match &s.form {
            Ok(f) => match f.rows().len() {
                0 => (f.about.clone(), "no places".to_string()),
                1 => (f.about.clone(), "1 place".into()),
                n => (f.about.clone(), format!("{n} places")),
            },
            Err(why) => (why.clone(), "cannot be read".into()),
        };
        // `project` is the longer mark
        let mark = format!("{:<7}  ", s.id.owner.mark());
        let left = w.saturating_sub(2 + mark.width() + places.width());
        let name = th.g.trunc(&clean(&s.id.name), left);
        let about = match left.saturating_sub(name.width() + 2) {
            0 => String::new(),
            n => format!("  {}", th.g.trunc(&clean(&about), n)),
        };
        let pad = " ".repeat(left.saturating_sub(name.width() + about.width()) + 1);
        Line::from(vec![
            Span::styled(if sel { th.g.active } else { " " }, Style::new().fg(th.accent)),
            Span::styled(mark, meta),
            Span::styled(name, if sel { value.add_modifier(Modifier::BOLD) } else { value }),
            Span::styled(about, meta),
            Span::raw(pad),
            Span::styled(places, meta),
        ])
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, th: &Theme) {
        let empty = if self.saved.is_empty() {
            "nothing yet: \"Reuse it\" on a written prompt makes one".into()
        } else {
            format!("no match for \"{}\"", self.pick.query)
        };
        draw_list(f, area, th, (&self.pick, "templates"), self.text(), empty, &|r, sel, w| {
            self.line(r, sel, w, th)
        });
    }
}
