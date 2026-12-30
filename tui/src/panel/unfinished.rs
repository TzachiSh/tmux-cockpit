//! The one form that Esc left with something in it that no file has (#3238): the answers to a template, or
//! the changes that make a text reusable. Its row in the saved prompts says so and opens it again.
use super::action::{text, tuple};
use super::app::View;
use super::fill::{Fill, became};
use super::history::Entry;
use super::reuse::{Reuse, shown};
use super::saved::Item;
use super::template::Id;
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone)]
pub enum Unfinished {
    Answers(Fill),
    Changes(Reuse),
}

impl Unfinished {
    /// The saved template it is for, and its file as it was read. None for the changes to a text.
    fn template(&self) -> Option<(&Id, &str)> {
        match self {
            Self::Answers(f) => Some((f.id(), f.file())),
            Self::Changes(r) => r.from.as_ref().map(|(id, file)| (id, file.as_str())),
        }
    }

    /// Its template has another text by now, or none, so nothing opens it.
    pub fn over(&self, templates: Option<&Path>) -> bool {
        let is = |(id, file)| became(id, file, templates).is_some();
        self.template().is_some_and(is)
    }

    /// The changes to a text, which only a row of the saved prompts still has.
    pub fn of_no_file(&self) -> bool {
        self.template().is_none()
    }

    /// The answers to the template `id`.
    pub fn answers(&self, id: &Id) -> bool {
        matches!(self, Self::Answers(f) if f.id() == id)
    }

    /// The changes to the saved template `id`.
    pub fn changes(&self, id: &Id) -> bool {
        matches!(self, Self::Changes(Reuse { from: Some((of, _)), .. }) if of == id)
    }

    /// The changes that make `text` reusable.
    pub fn of_text(&self, text: &str) -> bool {
        matches!(self, Self::Changes(r) if r.from.is_none() && r.text == shown(text))
    }

    /// Whether it is opened from the row of `item`.
    pub fn on(&self, item: &Item) -> bool {
        match item {
            Item::Template(s) => {
                let whole = s.form.as_ref().ok().filter(|f| f.rows().is_empty());
                self.answers(&s.id) || self.changes(&s.id) || whole.is_some_and(|f| self.of_text(&f.whole_text()))
            }
            Item::Entry(k) => matches!(&k.entry, Ok(Entry { text, .. }) if self.of_text(text)),
        }
    }

    /// Its name among what a panel holds.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Answers(_) => "filled template",
            Self::Changes(r) if r.from.is_some() => "changed template",
            Self::Changes(_) => "reusable text",
        }
    }

    /// It as text a person can read, for a tmux buffer.
    pub fn plain(&self) -> String {
        match self {
            Self::Answers(f) => f.plain(),
            Self::Changes(r) => r.plain(),
        }
    }

    /// For a hidden panel's state, `back` giving the view under the changes. [`Unfinished::restore`] reads it.
    pub fn state(&self, back: impl Fn(&View) -> Option<Value>) -> Option<Value> {
        Some(match self {
            Self::Answers(f) => json!(["answers", f.state()]),
            Self::Changes(r) => json!(["changes", r.state(back(&r.back)?)?]),
        })
    }

    pub fn restore(v: Value, view: impl Fn(Value) -> Result<View, String>) -> Result<Self, String> {
        let [what, v] = tuple(v)?;
        let form = match text(what)?.as_str() {
            "answers" => Self::Answers(Fill::restore(v)?),
            "changes" => Self::Changes(Reuse::restore(v, view)?),
            _ => return Err("a form of no known kind".into()),
        };
        match &form {
            Self::Changes(Reuse { one: Some(_), .. }) => Err("a change that is open on no screen".into()),
            Self::Answers(f) if f.fixed().is_some() => Err("answers to a template with no places".into()),
            _ => Ok(form),
        }
    }
}
