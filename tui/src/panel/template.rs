//! A template made from an entry of the panel's History (#2922, epic #2919): the entry's text with
//! named places, and a question and a default for each. The form picks the places, and [`save`]
//! writes one 0600 JSON file. docs/panel.md, "Templates", holds the format.
use super::action::read_small;
use super::app::{boundary, edit};
use super::{boundary_at, boundary_before, is_word, redact};
use crate::store::{create_file, euid, own_leaf, replace_if, shown, xdg_dir};
use crossterm::event::{KeyCode, KeyEvent};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The largest template file read back.
const FILE_MAX: u64 = 4 * 1024 * 1024;
/// The longest name of a template or of a place.
const NAME_MAX: usize = 64;

/// `$XDG_CONFIG_HOME/tmux-cockpit/templates`. `None` with no absolute config or home folder.
pub fn dir() -> Option<PathBuf> {
    let var = |k| std::env::var(k).ok();
    let root = xdg_dir(var("XDG_CONFIG_HOME").as_deref(), var("HOME").as_deref(), ".config")?;
    Some(root.join("tmux-cockpit/templates"))
}

/// A value of the text that may become a place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub on: bool,
    pub name: String,
    pub question: String,
    /// The text it stands for in the entry.
    pub value: String,
    pub default: String,
}

/// A piece of the text: as it is, or the place of a row.
enum Part<'a> {
    Text(&'a str),
    Place(&'a Row),
}

/// Whether `v` is at `i` as a whole word: `3` is not in `13`, `3.5` or `v-3`, nor `/a/b` in
/// `/x/a/b` or `/a/b-2`.
fn at(text: &str, i: usize, v: &str) -> bool {
    let joins = |c: Option<char>, next: Option<char>| matches!(c, Some('-' | '.')) && next.is_some_and(is_word);
    let (end, mut before) = (i + v.len(), text[..i].chars().rev());
    let mut after = text.get(end..).unwrap_or_default().chars();
    text[i..].starts_with(v)
        && (!v.starts_with(|c| is_word(c) || c == '/') || boundary_before(text, i) && !joins(before.next(), before.next()))
        && (!v.ends_with(is_word) || boundary_at(text, end) && !joins(after.next(), after.next()))
}

/// `text` with the values of `rows` cut out. At each place the longest value wins.
fn cut<'a>(text: &'a str, rows: &[&'a Row]) -> Vec<Part<'a>> {
    let (mut out, mut from, mut i) = (vec![], 0, 0);
    while let Some(c) = text[i..].chars().next() {
        let found = rows.iter().filter(|r| !r.value.is_empty() && at(text, i, &r.value));
        let Some(r) = found.max_by_key(|r| r.value.len()) else {
            i += c.len_utf8();
            continue;
        };
        if from < i {
            out.push(Part::Text(&text[from..i]));
        }
        out.push(Part::Place(r));
        i += r.value.len();
        from = i;
    }
    if from < text.len() {
        out.push(Part::Text(&text[from..]));
    }
    out
}

/// What a typed line is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Template,
    About,
    /// A value of the text, for a new row.
    Value,
    Name,
    Question,
    Default,
}

impl Field {
    pub fn label(self) -> &'static str {
        match self {
            Field::Template => "the template's name: letters, digits and dashes",
            Field::About => "what it is for, in one line",
            Field::Value => "a value from the text, as it is written there",
            Field::Name => "the place's name: letters, digits and _",
            Field::Question => "the question that asks for it",
            Field::Default => "the default answer",
        }
    }
}

/// What the last key asked. Only its own key goes on, and any other is spent on the no.
#[derive(Clone, Debug, PartialEq)]
enum Ask {
    Leave,
    /// ^C, which closes the panel.
    Close,
    Secret,
    /// The file of this name, as it was when asked about.
    Replace(String),
}

/// What a key did, for the panel to show.
pub enum Act {
    Stay,
    Warn(String),
    /// Back to the History, with what was saved.
    Leave(Option<String>),
}

/// What a tap on the form can meet, which each change of its buttons changes: how many questions were
/// asked, the field being typed, whether the whole text is shown, and how many rows there are.
pub type Shape = (usize, Option<Field>, bool, usize);

pub struct Form {
    text: String,
    /// The folder the entry was written in.
    folder: String,
    pub name: String,
    pub about: String,
    pub rows: Vec<Row>,
    pub sel: usize,
    /// The field being typed, its line and the cursor.
    pub typing: Option<(Field, String, usize)>,
    /// The whole text is shown, from this line.
    pub whole: Option<usize>,
    changed: bool,
    ask: Option<Ask>,
    /// How many questions were asked.
    asked: usize,
    /// The words of a question name the button to tap.
    pub tablet: bool,
}

impl Form {
    /// The form on an entry's `text`. The folder it was written in is proposed when the text has it.
    pub fn new(text: String, folder: String) -> Self {
        let mut f = Self {
            text,
            folder,
            name: String::new(),
            about: String::new(),
            rows: vec![],
            sel: 0,
            typing: None,
            whole: None,
            changed: false,
            ask: None,
            asked: 0,
            tablet: false,
        };
        let row = Row {
            on: true,
            name: "folder".into(),
            question: "Which folder?".into(),
            value: f.folder.clone(),
            default: f.folder.clone(),
        };
        // `/` alone would be every path's first letter
        if f.folder.len() > 1 && f.has(&row.value) {
            f.rows.push(row);
        }
        f
    }

    fn has(&self, value: &str) -> bool {
        self.text.char_indices().any(|(i, _)| at(&self.text, i, value))
    }

    /// A question is on screen that the next key answers.
    pub fn asks(&self) -> bool {
        self.ask.is_some()
    }

    pub fn shape(&self) -> Shape {
        (self.asked, self.typing.as_ref().map(|t| t.0), self.whole.is_some(), self.rows.len())
    }

    /// ^C: the question to ask first, or none when it was asked already or there is nothing to lose.
    pub fn close(&mut self) -> Option<&'static str> {
        let typed = self.typing.as_ref().is_some_and(|(f, line, _)| *line != self.held(*f));
        if self.closing() || !(self.changed || typed) {
            return None;
        }
        self.ask(Ask::Close);
        Some("not saved: ^C again closes the panel and loses it, anything else stays")
    }

    /// ^C was asked: the next one closes the panel.
    pub fn closing(&self) -> bool {
        self.ask == Some(Ask::Close)
    }

    /// Calls that question off, and says whether there was one.
    pub fn no(&mut self) -> bool {
        self.ask.take().is_some()
    }

    fn ask(&mut self, a: Ask) {
        self.ask = Some(a);
        self.asked += 1;
    }

    fn parts(&self) -> Vec<Part<'_>> {
        cut(&self.text, &self.rows.iter().filter(|r| r.on).collect::<Vec<_>>())
    }

    /// How many places each row has: none for one that is off, or whose places longer values took.
    pub fn places(&self) -> Vec<usize> {
        let parts = self.parts();
        let is = |p: &Part, r: &Row| matches!(p, Part::Place(q) if q.name == r.name);
        self.rows.iter().map(|r| parts.iter().filter(|p| is(p, r)).count()).collect()
    }

    /// The text with each place filled by `f`.
    fn filled(&self, f: impl Fn(&Row) -> String) -> String {
        let one = |p: &Part| match p {
            Part::Text(t) => t.to_string(),
            Part::Place(r) => f(r),
        };
        self.parts().iter().map(one).collect()
    }

    pub fn marked(&self) -> String {
        self.filled(|r| format!("<<{}>>", r.name))
    }

    /// The rows that have a place, which are the ones saved.
    fn used(&self) -> Vec<&Row> {
        let n = self.places();
        self.rows.iter().zip(n).filter(|(_, n)| *n > 0).map(|(r, _)| r).collect()
    }

    fn json(&self) -> Value {
        let part = |p: &Part| match p {
            Part::Text(t) => json!(t),
            Part::Place(r) => json!({"var": r.name}),
        };
        let var = |r: &&Row| json!({"name": r.name, "question": r.question, "default": r.default, "folder": r.value == self.folder});
        json!({
            "schema_version": 1,
            "name": self.name,
            "description": self.about,
            "body": self.parts().iter().map(part).collect::<Vec<_>>(),
            "vars": self.used().iter().map(var).collect::<Vec<_>>(),
        })
    }

    /// Each secret in what would be saved, by its kind and where it is, never the secret.
    fn secrets(&self) -> Vec<String> {
        let mut said = vec![
            ("the prompt".to_string(), self.filled(|r| r.default.clone())),
            ("the template's name".into(), self.name.clone()),
            ("the description".into(), self.about.clone()),
        ];
        for r in self.used() {
            said.push((format!("the question of {}", r.name), r.question.clone()));
            said.push((format!("the default of {}", r.name), r.default.clone()));
        }
        let one = |(at, text): &(String, String)| redact::kinds(text).iter().map(|k| format!("{k} in {at}")).collect::<Vec<_>>();
        said.iter().flat_map(one).collect()
    }

    /// What the field `f` holds now.
    fn held(&self, f: Field) -> String {
        let r = self.rows.get(self.sel);
        match f {
            Field::Template => self.name.clone(),
            Field::About => self.about.clone(),
            Field::Value => String::new(),
            Field::Name => r.map(|r| r.name.clone()).unwrap_or_default(),
            Field::Question => r.map(|r| r.question.clone()).unwrap_or_default(),
            Field::Default => r.map(|r| r.default.clone()).unwrap_or_default(),
        }
    }

    fn type_in(&mut self, f: Field) {
        let line = self.held(f);
        let cur = line.len();
        self.typing = Some((f, line, cur));
    }

    /// Takes the typed `line` as the field `f`, and gives the field Enter goes on to.
    fn take(&mut self, f: Field, line: &str) -> Result<Option<Field>, String> {
        let line = line.trim().to_string();
        let sel = self.sel;
        if matches!(f, Field::Name | Field::Question | Field::Default) && self.rows.get(sel).is_none() {
            return Ok(None);
        }
        let next = match f {
            Field::Template => {
                let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
                if line.is_empty() || line.len() > NAME_MAX || line.starts_with('-') || !line.bytes().all(ok) {
                    return Err(format!(
                        "a name is 1 to {NAME_MAX} letters, digits and dashes, and does not start with a dash"
                    ));
                }
                self.name = line;
                Some(Field::About)
            }
            Field::About => {
                self.about = line;
                None
            }
            Field::Value => {
                if line.is_empty() || !self.has(&line) {
                    return Err("the text does not hold that as a whole word".into());
                }
                if let Some(i) = self.rows.iter().position(|r| r.value == line) {
                    self.sel = i;
                    return Err("that value is in the list already".into());
                }
                let free = |n: &usize| self.rows.iter().all(|r| r.name != format!("value_{n}"));
                let n = (1..).find(free).unwrap_or_default();
                self.rows.push(Row {
                    on: true,
                    name: format!("value_{n}"),
                    question: format!("What is value_{n}?"),
                    default: line.clone(),
                    value: line,
                });
                self.sel = self.rows.len() - 1;
                Some(Field::Name)
            }
            Field::Name => {
                let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
                if line.len() > NAME_MAX || !line.starts_with(|c: char| c.is_ascii_alphabetic()) || !line.bytes().all(ok) {
                    return Err(format!("a name is 1 to {NAME_MAX} letters, digits and _, and starts with a letter"));
                }
                if self.rows.iter().enumerate().any(|(i, r)| i != sel && r.name == line) {
                    return Err(format!("{line} is the name of another place"));
                }
                let r = &mut self.rows[sel];
                // a question nobody wrote follows the name
                if r.question == format!("What is {}?", r.name) {
                    r.question = format!("What is {line}?");
                }
                r.name = line;
                Some(Field::Question)
            }
            Field::Question => {
                if line.is_empty() {
                    return Err("a place needs a question".into());
                }
                self.rows[sel].question = line;
                Some(Field::Default)
            }
            Field::Default => {
                self.rows[sel].default = line;
                None
            }
        };
        self.changed = true;
        Ok(next)
    }

    fn typed(&mut self, k: KeyEvent, ctrl: bool, f: Field, mut line: String, mut cur: usize) -> Act {
        match k.code {
            KeyCode::Esc => return Act::Stay,
            KeyCode::Enter => match self.take(f, &line) {
                Ok(next) => {
                    if let Some(f) = next {
                        self.type_in(f);
                    }
                    return Act::Stay;
                }
                Err(why) => {
                    self.typing = Some((f, line, cur));
                    return Act::Warn(why);
                }
            },
            _ => {
                edit(&mut line, &mut cur, k, ctrl, false);
                cur = boundary(&line, cur);
            }
        }
        self.typing = Some((f, line, cur));
        Act::Stay
    }

    /// A key on the form. `templates` is the folder [`dir`] gave.
    pub fn key(&mut self, k: KeyEvent, ctrl: bool, templates: Option<&Path>) -> Act {
        let save = ctrl && k.code == KeyCode::Char('s');
        match self.ask.take() {
            Some(Ask::Leave) if k.code == KeyCode::Esc => return Act::Leave(None),
            Some(Ask::Secret) if save => return self.save(templates, true, None),
            Some(Ask::Replace(seen)) if save => return self.save(templates, true, Some(&seen)),
            Some(_) => return Act::Stay,
            None => {}
        }
        if let Some((f, line, cur)) = self.typing.take() {
            return self.typed(k, ctrl, f, line, cur);
        }
        let last = self.rows.len().saturating_sub(1);
        match k.code {
            _ if save => return self.save(templates, false, None),
            KeyCode::Esc if self.changed => {
                self.ask(Ask::Leave);
                let how = if self.tablet {
                    "tap history again, or esc, to leave it, anything else stays"
                } else {
                    "esc again leaves it, any other key stays"
                };
                return Act::Warn(format!("not saved: {how}"));
            }
            KeyCode::Esc => return Act::Leave(None),
            _ if ctrl => {}
            KeyCode::Up => self.sel = self.sel.saturating_sub(1),
            KeyCode::Down => self.sel = (self.sel + 1).min(last),
            KeyCode::Tab => self.whole = Some(0),
            KeyCode::Char('n') => self.type_in(Field::Template),
            KeyCode::Char('a') => self.type_in(Field::Value),
            KeyCode::Enter if !self.rows.is_empty() => self.type_in(Field::Name),
            KeyCode::Char(' ') if !self.rows.is_empty() => {
                self.rows[self.sel].on ^= true;
                self.changed = true;
            }
            KeyCode::Char('d') | KeyCode::Delete if !self.rows.is_empty() => {
                self.rows.remove(self.sel);
                self.sel = self.sel.min(last.saturating_sub(1));
                self.changed = true;
            }
            _ => {}
        }
        Act::Stay
    }

    /// Saves, or asks first: about a secret unless `secret_ok`, and about a template of the same
    /// name unless `over` is that file.
    fn save(&mut self, templates: Option<&Path>, secret_ok: bool, over: Option<&str>) -> Act {
        let Some(dir) = templates else {
            return Act::Warn("not saved: HOME and XDG_CONFIG_HOME name no folder".into());
        };
        if self.name.is_empty() {
            self.type_in(Field::Template);
            let save = if self.tablet { "save" } else { "^S" };
            return Act::Warn(format!("name the template first, then {save}"));
        }
        let found = self.secrets();
        if !secret_ok && !found.is_empty() {
            self.ask(Ask::Secret);
            let how = if self.tablet {
                "tap save again, or ^S, to save it, anything else does not"
            } else {
                "^S again saves it, any other key does not"
            };
            return Act::Warn(format!("this would save {}. {how}", found.join(", ")));
        }
        let name = &self.name;
        match save(dir, name, &self.json(), over) {
            Ok(None) => Act::Leave(Some(format!("saved the template {name} in {}", shown(dir)))),
            Ok(Some(there)) => {
                let what = if over.is_some() {
                    "was changed meanwhile"
                } else {
                    "is there already"
                };
                let how = if self.tablet {
                    "tap save again, or ^S, to replace it, anything else keeps it"
                } else {
                    "^S again replaces it, any other key keeps it"
                };
                let said = format!("a template named {name} {what}. {how}");
                self.ask(Ask::Replace(there));
                Act::Warn(said)
            }
            Err(why) => Act::Warn(format!("not saved: {why}")),
        }
    }
}

/// Writes `t` as the template `name` in `dir`. A file of that name is replaced only while it still
/// holds `over`. Else it is left as it is, and what it holds now comes back.
fn save(dir: &Path, name: &str, t: &Value, over: Option<&str>) -> Result<Option<String>, String> {
    own_leaf(dir, euid())?;
    let path = dir.join(format!("{name}.json"));
    let tmp = dir.join(format!(".{name}.json.{}", std::process::id()));
    let bytes = format!("{t:#}\n");
    let cannot = |(p, e): (PathBuf, std::io::Error)| format!("cannot write {}: {e}", shown(&p));
    if let Some(seen) = over {
        let same = || read_small(&path, FILE_MAX).is_ok_and(|now| now == seen);
        if replace_if(dir, &tmp, &path, bytes.as_bytes(), same).map_err(cannot)? {
            return Ok(None);
        }
    }
    if create_file(dir, &tmp, &path, bytes.as_bytes()).map_err(cannot)? {
        return Ok(None);
    }
    let there = read_small(&path, FILE_MAX);
    there
        .map(Some)
        .map_err(|why| format!("{} is there and cannot be read: {why}", shown(&path)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    /// A value is cut only as a whole word, the longest one wins, and text that looks like a mark
    /// stays text (#2922).
    #[test]
    fn a_template_holds_the_text_with_its_values_cut_out() {
        let text = "in /w/app and /w/app-2, 3 of 13 at 3.5: {{x}} app main app.";
        let mut f = Form::new(text.into(), "/w/app".into());
        for v in ["3", "app", "app main"] {
            f.take(Field::Value, v).unwrap();
        }
        let body = json!([
            "in ", {"var": "folder"}, " and /w/app-2, ", {"var": "value_1"}, " of 13 at 3.5: {{x}} ",
            {"var": "value_3"}, " ", {"var": "value_2"}, "."
        ]);
        assert_eq!((f.json()["body"].clone(), f.places()), (body, vec![1, 1, 1, 1]));
        assert_eq!(f.filled(|r| r.value.clone()), text);
    }

    /// A template of the same name is replaced only on a second `^S` in a row, and only while it
    /// is the file that was asked about (#2922).
    #[test]
    fn a_template_is_replaced_only_on_a_second_key() {
        let d = std::env::temp_dir().join(format!("cockpit-template-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        own_leaf(&d, euid()).unwrap();
        let file = d.join("t.json");
        std::fs::write(&file, "old").unwrap();
        let mut f = Form::new("text".into(), "/w".into());
        f.name = "t".into();
        let kept = |f: &mut Form, k: KeyEvent| {
            f.key(k, k.modifiers.contains(KeyModifiers::CONTROL), Some(&d));
            std::fs::read_to_string(&file).unwrap()
        };
        let (s, no) = (
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
            KeyEvent::from(KeyCode::Down),
        );
        let mut seen: Vec<String> = [s, no, s].map(|k| kept(&mut f, k)).into();
        std::fs::write(&file, "newer").unwrap();
        seen.push(kept(&mut f, s));
        let last = kept(&mut f, s);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(seen, ["old", "old", "old", "newer"]);
        assert!(last.contains("schema_version"), "{last}");
    }

    /// A double tap on the last `[ next ]` never drops the row it made, and ^C asks before it loses
    /// a changed form (#2922).
    #[test]
    fn a_changed_form_is_lost_only_on_a_second_ctrl_c() {
        use crate::panel::app::{App, Tap, View};
        let mut a = App::new("%0", crate::panel::capture::Capture::default());
        (a.view, a.form) = (View::Form, Some(Form::new("v3 now".into(), "/w".into())));
        let rows = |a: &App| a.form.as_ref().map_or(0, |f| f.rows.len());
        for c in ['a', 'v', '3', '\n', '\n', '\n'] {
            a.key(KeyEvent::from(if c == '\n' { KeyCode::Enter } else { KeyCode::Char(c) }));
        }
        a.frame(0);
        for (k, now) in [(KeyCode::Enter, 5000), (KeyCode::Char('d'), 5100)] {
            a.tap(Tap::Key(KeyEvent::from(k)), now);
            a.frame(now);
        }
        assert_eq!(rows(&a), 1);
        let c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        let quit = [c, KeyEvent::from(KeyCode::Down), c, c].map(|k| {
            a.key(k);
            a.quit
        });
        assert_eq!(quit, [false, false, false, true]);
    }
}
