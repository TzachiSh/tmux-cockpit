//! A saved template filled in for this pane (#2923): every question on one screen, each with its
//! default, over the text they make (#3182). The places named folder, project and branch start with
//! this pane's own. No model is called, and nothing here writes a file.
use super::action::{Obj, of_in, of_out, sanitize, text, tuple};
use super::app::Of;
use super::boxes::{Boxes, Line};
use super::template::{FILE_MAX, Form, Id, Row};
use crate::board::read_small;
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone)]
pub struct Fill {
    form: Form,
    /// The template, and its file as it was opened.
    from: (Id, String),
    /// What the window had for its own places when it was opened.
    here: Here,
    /// The answers: one box for each place of the text, in the order of [`Fill::rows`].
    pub boxes: Boxes,
    /// Which of them were named as empty, so the next press leaves them so.
    named: Vec<bool>,
    /// The text the history has from these answers: using the same ones again adds no second entry.
    pub kept: Option<String>,
    /// The pane that the answers are for, once Esc or a closed panel left them. Before that they are for the panel's.
    pub of: Option<Of>,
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

/// What became of the file of the template `id` since it held `file`, none when it still does.
pub fn became(id: &Id, file: &str, templates: Option<&Path>) -> Option<&'static str> {
    match read_small(&id.file(templates?), FILE_MAX) {
        Ok(now) if now == file => None,
        Ok(_) => Some("changed"),
        Err(_) => Some("was deleted or cannot be read"),
    }
}

impl Fill {
    /// The template `id`, whose file holds `file`, in the window `here`. What it does not know
    /// leaves its box empty: the template's own is another project's.
    pub fn new(id: &Id, file: String, here: &Here) -> Result<Self, String> {
        let form = Form::read(id, &file)?;
        let first = |r: &Row| match form.own(r) {
            Some(own) => sanitize(here.get(own)).replace('\n', " "),
            None => r.default.clone(),
        };
        let firsts: Vec<_> = form.rows().iter().map(|r| (r.asks(), first(r))).collect();
        let all: Vec<_> = firsts.iter().map(|(asks, first)| (*asks, "", first.as_str())).collect();
        Ok(Self {
            boxes: Boxes::new(&all),
            named: vec![false; all.len()],
            from: (id.clone(), file),
            here: here.clone(),
            form,
            kept: None,
            of: None,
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
        self.form.rows().is_empty().then_some(&self.form)
    }

    /// Its file as it was opened.
    pub fn file(&self) -> &str {
        &self.from.1
    }

    /// Each place, all of them in the text: [`Form::read`] refuses a file with one that is not.
    pub fn rows(&self) -> &[Row] {
        self.form.rows()
    }

    /// Where the answer `i` comes from, for the person to see which may be another project's. `now` is what
    /// the window has now: the answers may be from before a switch of the branch.
    pub fn source(&self, i: usize, now: &Here) -> &'static str {
        let (r, a) = (&self.rows()[i], &self.boxes.all[i].text);
        match self.form.own(r) {
            _ if a.is_empty() => "empty",
            Some(own) if a == now.get(own) => "this pane",
            Some(own) if a == self.here.get(own) => "kept",
            None if *a == r.default => "the template's",
            _ => "typed",
        }
    }

    /// The answer `i` is empty as the pane gave no folder for it.
    pub fn no_folder(&self, i: usize) -> bool {
        self.boxes.all[i].text.is_empty() && self.form.own(&self.rows()[i]) == Some("folder")
    }

    /// The template's text with each answer in its place, once: an answer is never read as a place.
    pub fn text(&self) -> String {
        let rows = self.rows();
        let answer = |r: &Row| rows.iter().position(|q| q.name == r.name).map(|i| self.boxes.all[i].text.clone());
        self.form.filled(|r| answer(r).unwrap_or_default())
    }

    /// What became of the template's file since it was opened: this goes on with the text it had.
    pub fn stale(&self, templates: Option<&Path>) -> Option<String> {
        let what = became(self.id(), &self.from.1, templates)?;
        Some(format!(
            "the template {} {what} meanwhile: this is the text it had",
            self.id().title()
        ))
    }

    /// Before the text goes out by the button `name`, or by the first one with none: `None` when every box
    /// is answered. Else it goes to an empty one and names it.
    pub fn gap(&mut self, name: Option<&str>) -> Option<String> {
        for i in 0..self.named.len() {
            self.named[i] = self.left_empty(i);
        }
        let i = (0..self.named.len()).find(|&i| self.boxes.all[i].text.is_empty() && !self.named[i])?;
        self.named[i] = true;
        self.boxes.pick(i);
        let how = match name {
            Some(n) => format!("\"{n}\" again"),
            None => "press or click the button again".into(),
        };
        Some(format!("{} is empty: type it, or {how} to leave it so", self.rows()[i].name))
    }

    /// The answer `i` was named as empty and still is.
    fn left_empty(&self, i: usize) -> bool {
        self.named[i] && self.boxes.all[i].text.is_empty()
    }

    /// The answers as text a person can read, for a tmux buffer.
    pub fn plain(&self) -> String {
        let one = |(r, l): (&Row, &Line)| format!("{}: {}", r.name, l.text);
        let all: Vec<String> = self.rows().iter().zip(&self.boxes.all).map(one).collect();
        format!(
            "Answers for the template {}\n{}\n\nThe text:\n{}",
            self.id().title(),
            all.join("\n"),
            self.text()
        )
    }

    /// For a hidden panel's state, which [`Fill::restore`] reads.
    pub fn state(&self) -> Value {
        let mut j = json!({
            "template": [self.from.0.state(), self.from.1],
            "here": [self.here.folder, self.here.project, self.here.branch],
            "boxes": self.boxes.state(),
        });
        of_out(&mut j, self.of.as_ref());
        j
    }

    /// A [`Fill::state`] read back, on the template's text it holds: the file may be another by now.
    pub fn restore(v: Value) -> Result<Self, String> {
        let mut o = Obj::of(v)?;
        let [id, file] = tuple(o.take("template")?)?;
        let [folder, project, branch] = tuple(o.take("here")?)?;
        let here = Here {
            folder: text(folder)?,
            project: text(project)?,
            branch: text(branch)?,
        };
        let mut f = Self::new(&Id::restore(id)?, text(file)?, &here)?;
        f.boxes.restore(o.take("boxes")?)?;
        f.of = of_in(&mut o)?;
        o.done()?;
        Ok(f)
    }
}
