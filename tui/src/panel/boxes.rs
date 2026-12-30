//! One-line boxes above a row of buttons (#3162). Tab goes through the boxes and then the buttons.
//! The first button is lit while a box has the cursor, so Enter there does the screen's main thing.
use super::action::{Obj, sanitize, text};
use super::app::{Cleared, edit};
use crossterm::event::{KeyCode, KeyEvent};
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub label: String,
    /// Shown while it is empty.
    pub hint: &'static str,
    pub text: String,
    pub cur: usize,
    /// The text it opened with.
    was: String,
    pub cleared: Cleared,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Boxes {
    pub all: Vec<Line>,
    /// A box, or past them the buttons after the first.
    at: usize,
}

impl Boxes {
    /// A box for each label, hint and text.
    pub fn new(all: &[(&str, &'static str, &str)]) -> Self {
        let one = |&(label, hint, text): &(&str, &'static str, &str)| Line {
            label: label.into(),
            hint,
            text: text.into(),
            cur: text.len(),
            was: text.into(),
            cleared: vec![],
        };
        Self {
            all: all.iter().map(one).collect(),
            at: 0,
        }
    }

    /// The box with the cursor.
    pub fn on(&self) -> Option<usize> {
        (self.at < self.all.len()).then_some(self.at)
    }

    /// Where the cursor or the light is, for [`Self::pick`].
    pub fn at(&self) -> usize {
        self.at
    }

    pub fn pick(&mut self, i: usize) {
        self.at = i;
    }

    /// The button that is lit.
    pub fn lit(&self) -> usize {
        (self.at + 1).saturating_sub(self.all.len())
    }

    /// Whether `code` moved to another box, or to another of the `n` buttons.
    pub fn moved(&mut self, code: KeyCode, n: usize) -> bool {
        let all = self.all.len() + n.saturating_sub(1);
        let on = self.on().is_some();
        self.at = match code {
            KeyCode::Tab | KeyCode::Down => (self.at + 1) % all,
            KeyCode::BackTab | KeyCode::Up => (self.at + all - 1) % all,
            KeyCode::Right if !on => (self.at + 1) % all,
            KeyCode::Left if !on => (self.at + all - 1) % all,
            _ => return false,
        };
        true
    }

    /// Runs `f` on the box with the cursor. Gives how many characters it had no room for.
    pub fn with(&mut self, f: impl FnOnce(&mut Line) -> usize) -> usize {
        self.all.get_mut(self.at).map_or(0, f)
    }

    pub fn key(&mut self, k: KeyEvent, ctrl: bool) -> usize {
        self.with(|l| edit(&mut l.text, &mut l.cur, k, ctrl, false))
    }

    /// Something was typed.
    pub fn touched(&self) -> bool {
        self.all.iter().any(|l| l.text != l.was)
    }

    /// For a person to read, when nobody kept it.
    pub fn plain(&self) -> String {
        self.all
            .iter()
            .map(|l| format!("\nnot kept yet, {}: {}", l.label, l.text))
            .collect()
    }

    /// The text of the box `i`, without the blanks around it. Empty when there is no such box.
    pub fn text(&self, i: usize) -> &str {
        self.all.get(i).map_or("", |l| l.text.trim())
    }

    /// For a hidden panel's state, which [`Boxes::restore`] reads.
    pub fn state(&self) -> Value {
        json!({"texts": self.all.iter().map(|l| &l.text).collect::<Vec<_>>(), "at": self.on().unwrap_or(0)})
    }

    /// Puts the texts of a [`Boxes::state`] in these boxes.
    pub fn restore(&mut self, v: Value) -> Result<(), String> {
        let mut o = Obj::of(v)?;
        let (texts, at) = (o.list("texts")?, o.num("at")?);
        o.done()?;
        if texts.len() != self.all.len() || at >= texts.len().max(1) {
            return Err("boxes that do not fit their screen".into());
        }
        self.at = at;
        for (l, v) in self.all.iter_mut().zip(texts) {
            l.text = sanitize(&text(v)?);
            l.cur = l.text.len();
        }
        Ok(())
    }
}
