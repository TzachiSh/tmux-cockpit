//! A saved template filled in for this pane (#2923): every question on one screen, each with its
//! default. The places named folder, project and branch start with this pane's own. No model is
//! called, and nothing here writes a file.
use super::action::{Obj, num, sanitize, text, tuple};
use super::again::About;
use super::app::{boundary, edit};
use super::template::{Act, FILE_MAX, Form, Id, Row};
use crate::board::read_small;
use crossterm::event::{KeyCode, KeyEvent};
use serde_json::{Value, json};
use std::path::Path;

/// One question's box.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub text: String,
    pub cur: usize,
    /// Enter was pressed on it while it was empty, so the next one leaves it so.
    asked: bool,
}

impl Answer {
    fn new(text: String) -> Self {
        let cur = text.len();
        Self { text, cur, asked: false }
    }
}

pub struct Fill {
    form: Form,
    /// The template, and its file as it was opened.
    from: (Id, String),
    /// One for each place of the text, in the order of [`Fill::rows`].
    pub answers: Vec<Answer>,
    pub sel: usize,
    /// Something was typed.
    pub touched: bool,
    /// The words of a question name the button to tap.
    pub tablet: bool,
    /// The text the history has from these answers: Enter on the same ones adds no second entry.
    pub kept: Option<String>,
}

/// What the window has for a place named `folder`, `project` or `branch`. Empty when not known.
#[derive(Clone, Debug, Default)]
pub struct Here {
    pub folder: String,
    pub project: String,
    pub branch: String,
}

impl Here {
    /// Its value for the place that stands for `own` ([`Form::own`]).
    pub fn get(&self, own: &str) -> &str {
        self.all().into_iter().find(|(k, _)| *k == own).map_or("", |(_, v)| v)
    }

    pub fn all(&self) -> [(&'static str, &str); 3] {
        [("folder", &self.folder), ("project", &self.project), ("branch", &self.branch)]
    }
}

impl Fill {
    /// The template `id`, whose file holds `file`, in the window `here`. What it does not know
    /// leaves its box empty: the template's own is another project's.
    pub fn new(id: &Id, file: String, here: &Here) -> Result<Self, String> {
        let form = Form::edit(id, file.clone())?;
        let first = |r: &Row| match form.own(r) {
            Some(own) => sanitize(here.get(own)).replace('\n', " "),
            None => r.default.clone(),
        };
        let answers = form.rows.iter().map(first).map(Answer::new).collect();
        Ok(Self {
            form,
            from: (id.clone(), file),
            answers,
            sel: 0,
            touched: false,
            tablet: false,
            kept: None,
        })
    }

    pub fn id(&self) -> &Id {
        &self.from.0
    }

    pub fn about(&self) -> &str {
        &self.form.about
    }

    /// The template when it has no places (#3164): it opens on its text, as there is nothing to fill in.
    pub fn fixed(&self) -> Option<&Form> {
        self.form.rows.is_empty().then_some(&self.form)
    }

    /// Its file as it was opened.
    pub fn file(&self) -> &str {
        &self.from.1
    }

    /// Each place, all of them in the text: [`Form::edit`] refuses a file with one that is not.
    pub fn rows(&self) -> &[Row] {
        &self.form.rows
    }

    /// Where the answer `i` comes from, for the person to see which are another project's.
    /// `no_folder` is why the pane has none.
    pub fn source(&self, i: usize, here: &Here, no_folder: Option<&str>) -> String {
        let (r, a) = (&self.rows()[i], &self.answers[i].text);
        match (self.form.own(r), no_folder) {
            (Some(own), _) if !a.is_empty() && a == here.get(own) => "from this window".into(),
            (Some("folder"), Some(why)) if a.is_empty() => why.into(),
            _ if a.is_empty() => "empty".into(),
            _ if *a == r.default => "the template's default".into(),
            _ => "typed".into(),
        }
    }

    /// The template's text with each answer in its place, once: an answer is never read as a place.
    pub fn text(&self) -> String {
        let rows = self.rows();
        let answer = |r: &Row| rows.iter().position(|q| q.name == r.name).map(|i| self.answers[i].text.clone());
        self.form.filled(|r| answer(r).unwrap_or_default())
    }

    /// What became of the template's file since it was opened: this goes on with the text it had.
    pub fn stale(&self, templates: Option<&Path>) -> Option<String> {
        let what = match read_small(&self.id().file(templates?), FILE_MAX) {
            Ok(now) if now == self.from.1 => return None,
            Ok(_) => "changed",
            Err(_) => "was deleted or cannot be read",
        };
        Some(format!(
            "the template {} {what} meanwhile: this is the text it had",
            self.id().title()
        ))
    }

    /// Enter: `None` when every box is answered. Else it goes to an empty one, and names it.
    pub fn enter(&mut self) -> Option<String> {
        let i = self.answers.iter().position(|a| a.text.is_empty() && !a.asked)?;
        self.answers[i].asked = true;
        self.sel = i;
        let how = if self.tablet { "tap fill again, or Enter," } else { "Enter again" };
        Some(format!("{} is empty: type it, or {how} to leave it so", self.rows()[i].name))
    }

    /// How many empty boxes Enter has named, each of which the next Enter leaves so.
    pub fn gaps(&self) -> usize {
        self.answers.iter().filter(|a| a.asked).count()
    }

    /// Any key but Enter. Gives how many characters the box had no room for.
    pub fn key(&mut self, k: KeyEvent, ctrl: bool) -> Result<usize, Act> {
        let n = self.answers.len();
        match k.code {
            KeyCode::Esc if self.touched => {
                let how = if self.tablet {
                    "tap that button again, or esc, to drop them, anything else stays"
                } else {
                    "esc again drops them, any other key stays"
                };
                return Err(Act::Ask(About::FormLeave, format!("your answers are not used yet: {how}")));
            }
            KeyCode::Esc => return Err(Act::Leave(None)),
            KeyCode::Tab | KeyCode::Down if n > 0 => self.sel = (self.sel + 1) % n,
            KeyCode::BackTab | KeyCode::Up if n > 0 => self.sel = (self.sel + n - 1) % n,
            _ => return Ok(self.typed(|text, cur| edit(text, cur, k, ctrl, false))),
        }
        Ok(0)
    }

    /// Runs `f` on the selected box and its cursor.
    pub fn typed(&mut self, f: impl FnOnce(&mut String, &mut usize) -> usize) -> usize {
        let Some(a) = self.answers.get_mut(self.sel) else { return 0 };
        let was = a.text.clone();
        let left_out = f(&mut a.text, &mut a.cur);
        if a.text != was {
            (self.touched, a.asked) = (true, false);
        }
        left_out
    }

    /// The answers as text a person can read, for a tmux buffer.
    pub fn plain(&self) -> String {
        let one = |(r, a): (&Row, &Answer)| format!("{}: {}", r.name, a.text);
        let all: Vec<String> = self.rows().iter().zip(&self.answers).map(one).collect();
        format!(
            "Answers for the template {}\n{}\n\nThe text:\n{}",
            self.id().title(),
            all.join("\n"),
            self.text()
        )
    }

    /// For a hidden panel's state, which [`Fill::restore`] reads.
    pub fn state(&self) -> Value {
        let one = |a: &Answer| json!([a.text, a.cur]);
        json!({
            "template": [self.from.0.state(), self.from.1],
            "answers": self.answers.iter().map(one).collect::<Vec<_>>(),
            "sel": self.sel,
            "touched": self.touched,
        })
    }

    /// A [`Fill::state`] read back, on the template's text it holds: the file may be another by now.
    pub fn restore(v: Value) -> Result<Self, String> {
        let mut o = Obj::of(v)?;
        let [id, file] = tuple(o.take("template")?)?;
        let mut f = Self::new(&Id::restore(id)?, text(file)?, &Here::default())?;
        let answers = o.list("answers")?;
        (f.sel, f.touched) = (o.num("sel")?, o.flag("touched")?);
        o.done()?;
        if answers.len() != f.answers.len() || f.sel >= answers.len().max(1) {
            return Err("answers that do not fit the template".into());
        }
        for (a, v) in f.answers.iter_mut().zip(answers) {
            let [t, cur] = tuple(v)?;
            a.text = sanitize(&text(t)?);
            // a template's own default may be longer than a box takes
            a.cur = boundary(&a.text, num(cur)?);
        }
        Ok(f)
    }
}
