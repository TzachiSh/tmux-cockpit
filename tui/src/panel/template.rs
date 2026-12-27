//! A template made from an entry of the panel's History (#2922, epic #2919): the entry's text with
//! named places, and a question and a default for each. The form picks the places, and [`save`]
//! writes one 0600 JSON file. docs/panel.md, "Templates", holds the format.
use super::action::{Obj, boxed, num, read_small, sanitize, text, tuple};
use super::again::About;
use super::app::{boundary, edit};
use super::{boundary_at, boundary_before, is_word, redact};
use crate::store::{create_file, euid, own_leaf, replace_if, shown, xdg_dir};
use crossterm::event::{KeyCode, KeyEvent};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The largest template file read back.
pub const FILE_MAX: u64 = 4 * 1024 * 1024;
/// The longest name of a template or of a place.
const NAME_MAX: usize = 64;
/// The most values of one text.
const ROWS_MAX: usize = 100;
/// In the text of a saved template each place is one character from here on, as its file does not
/// hold what the place stood for. The block is for private use, and a file with one is refused.
const SLOTS: std::ops::RangeInclusive<char> = '\u{100000}'..='\u{100063}';

fn slot(s: &str) -> bool {
    s.contains(|c| SLOTS.contains(&c))
}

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
    /// `value` is one of [`SLOTS`]: left off, the place is its default again.
    pub slot: bool,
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

const FIELDS: [(Field, &str); 6] = [
    (Field::Template, "template"),
    (Field::About, "about"),
    (Field::Value, "value"),
    (Field::Name, "name"),
    (Field::Question, "question"),
    (Field::Default, "default"),
];

fn template_name(s: &str) -> Result<(), String> {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    if s.is_empty() || s.len() > NAME_MAX || s.starts_with('-') || !s.bytes().all(ok) {
        return Err(format!(
            "a name is 1 to {NAME_MAX} letters, digits and dashes, and does not start with a dash"
        ));
    }
    Ok(())
}

fn place_name(s: &str) -> Result<(), String> {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    if s.len() > NAME_MAX || !s.starts_with(|c: char| c.is_ascii_alphabetic()) || !s.bytes().all(ok) {
        return Err(format!("a name is 1 to {NAME_MAX} letters, digits and _, and starts with a letter"));
    }
    Ok(())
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

/// What a key did, for the panel to show.
pub enum Act {
    Stay,
    Warn(String),
    Said(String),
    /// A question, in these words.
    Ask(About, String),
    /// Back to the list it came from, with what was saved.
    Leave(Option<String>),
}

/// What a tap on the form can meet, which each change of its buttons changes: the field being typed,
/// whether the whole text is shown, and how many rows there are.
pub type Shape = (Option<Field>, bool, usize);

#[derive(Clone)]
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
    /// The saved template it edits: its name, and its file as it was read.
    pub from: Option<(String, String)>,
    /// The words of a question name the button to tap.
    pub tablet: bool,
}

impl Form {
    /// The form on an entry's `text`. The folder it was written in is proposed when the text has it.
    pub fn new(text: String, folder: String) -> Self {
        // clean as an insert would send it, and as `restore` reads it back
        let mut f = Self {
            text: sanitize(&text),
            folder: sanitize(&folder),
            name: String::new(),
            about: String::new(),
            rows: vec![],
            sel: 0,
            typing: None,
            whole: None,
            changed: false,
            from: None,
            tablet: false,
        };
        let row = Row {
            on: true,
            name: "folder".into(),
            question: "Which folder?".into(),
            value: f.folder.clone(),
            default: f.folder.clone(),
            slot: false,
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

    pub fn shape(&self) -> Shape {
        (self.typing.as_ref().map(|t| t.0), self.whole.is_some(), self.rows.len())
    }

    /// Whether leaving it would lose something, a line that is being typed too.
    pub fn unsaved(&self) -> bool {
        self.changed || self.typing.as_ref().is_some_and(|(f, line, _)| *line != self.held(*f))
    }

    pub fn esc_asks(&self) -> bool {
        self.changed && self.typing.is_none() && self.whole.is_none()
    }

    /// The form for a hidden panel's state (#2970), which [`Form::restore`] reads.
    pub fn state(&self) -> Value {
        let row = |r: &Row| json!([r.on, r.name, r.question, r.value, r.default, r.slot]);
        let typing = self.typing.as_ref().map(|(f, line, cur)| {
            let name = FIELDS.iter().find(|(g, _)| g == f).map(|(_, n)| n);
            json!([name, line, cur])
        });
        json!({
            "text": self.text,
            "folder": self.folder,
            "name": self.name,
            "about": self.about,
            "rows": self.rows.iter().map(row).collect::<Vec<_>>(),
            "sel": self.sel,
            "typing": typing,
            "changed": self.changed,
            "from": self.from.as_ref().map(|(name, file)| json!([name, file])),
        })
    }

    /// A [`Form::state`] read back under the rules a typed field has, so no name in it leads out of
    /// the templates' folder. It saves nothing, and [`Form::save`] still asks before it replaces.
    pub fn restore(v: Value) -> Result<Self, String> {
        let mut o = Obj::of(v)?;
        let said = |v: Value| text(v).map(|s| sanitize(&s));
        let mut f = Self {
            text: said(o.take("text")?)?,
            folder: said(o.take("folder")?)?,
            name: o.text("name")?,
            about: said(o.take("about")?)?,
            rows: vec![],
            sel: o.num("sel")?,
            typing: None,
            whole: None,
            changed: o.flag("changed")?,
            from: match o.take("from")? {
                Value::Null => None,
                v => {
                    let [name, file] = tuple(v)?;
                    Some((text(name)?, text(file)?))
                }
            },
            tablet: false,
        };
        if let Some((name, _)) = &f.from {
            template_name(name)?;
        }
        if !f.name.is_empty() {
            template_name(&f.name)?;
        }
        let rows = o.list("rows")?;
        if rows.len() > ROWS_MAX || f.sel >= rows.len().max(1) {
            return Err("a template with too many values, or none selected".into());
        }
        for r in rows {
            let [on, name, question, value, default, slot] = tuple(r)?;
            let r = Row {
                on: on.as_bool().ok_or("a bad mark on a value")?,
                name: text(name)?,
                question: said(question)?,
                value: said(value)?,
                default: said(default)?,
                slot: slot.as_bool().ok_or("a bad mark on a value")?,
            };
            place_name(&r.name)?;
            if r.slot != self::slot(&r.value) || r.slot && r.value.chars().count() != 1 {
                return Err("a place that is not one of its template".into());
            }
            if r.question.is_empty() || !f.has(&r.value) || f.rows.iter().any(|q| q.name == r.name || q.value == r.value) {
                return Err("a value that does not fit its template".into());
            }
            f.rows.push(r);
        }
        f.typing = match o.take("typing")? {
            Value::Null => None,
            v => {
                let [name, line, cur] = tuple(v)?;
                let field = FIELDS.iter().find(|(_, n)| name == *n).ok_or("an unknown field")?.0;
                let line = said(line)?;
                let cur = boxed(&line, num(cur)?)?;
                Some((field, line, cur))
            }
        };
        o.done()?;
        let known = |c: char| !SLOTS.contains(&c) || f.rows.iter().any(|r| r.value.starts_with(c));
        if !f.text.chars().all(known) {
            return Err("a text with a place that is not listed".into());
        }
        Ok(f)
    }

    /// The form on the saved template `name`, whose file holds `file`. It is read whole or not at
    /// all: through [`Form::restore`], so under the rules a typed field has.
    pub fn edit(name: &str, file: String) -> Result<Self, String> {
        let mut o = Obj::of(serde_json::from_str(&file).map_err(|_| "not a whole JSON file")?)?;
        if o.num("schema_version")? != 1 {
            return Err("not a version 1 template".into());
        }
        if o.text("name")? != name {
            return Err("the name in it is not its file's".into());
        }
        let (about, body, vars) = (o.text("description")?, o.list("body")?, o.list("vars")?);
        o.done()?;
        if vars.len() > ROWS_MAX {
            return Err(format!("it has {} places, and a form takes at most {ROWS_MAX}", vars.len()));
        }
        let (mut rows, mut names, mut folder) = (vec![], vec![], String::new());
        for (v, c) in vars.into_iter().zip(SLOTS) {
            let mut v = Obj::of(v)?;
            let (name, question, default) = (v.text("name")?, v.text("question")?, v.text("default")?);
            if v.flag("folder")? {
                folder = c.into();
            }
            v.done()?;
            rows.push(json!([true, name, question, c, default, true]));
            names.push((name, c));
        }
        let mut whole = String::new();
        for part in body {
            if let Value::String(s) = part {
                if slot(&s) {
                    return Err("its text has a character that marks a place".into());
                }
                whole.push_str(&s);
                continue;
            }
            let mut o = Obj::of(part)?;
            let var = o.text("var")?;
            o.done()?;
            let c = names.iter().find(|(n, _)| *n == var).ok_or(format!("{var} is no place of it"))?.1;
            whole.push(c);
        }
        Self::restore(json!({
            "text": whole, "folder": folder, "name": name, "about": about, "rows": rows,
            "sel": 0, "typing": null, "changed": false, "from": [name, file],
        }))
    }

    /// Whether the text around the places holds `s`.
    pub fn says(&self, s: &str) -> bool {
        self.parts().iter().any(|p| matches!(p, Part::Text(t) if t.contains(s)))
    }

    /// The place that stands for the project's folder.
    pub fn is_folder(&self, r: &Row) -> bool {
        r.value == self.folder
    }

    /// `^S` saves over this file, the one it was opened on.
    pub fn saves_over(&self) -> Option<&str> {
        self.from.as_ref().map(|(n, _)| n.as_str()).filter(|n| *n == self.name)
    }

    /// Why the place `r` cannot be left off or dropped: with no default nothing would be there.
    fn no_default(r: &Row) -> Option<String> {
        let gap = r.slot && r.default.is_empty();
        gap.then(|| format!("give {} a default first: it is the text that goes back in its place", r.name))
    }

    /// The text with its places, then each place's question and default.
    pub fn whole_text(&self) -> String {
        let about = if self.about.is_empty() {
            String::new()
        } else {
            format!("{}\n\n", self.about)
        };
        let one = |r: &Row| format!("\n<<{}>>\n  {}\n  default: {}", r.name, r.question, r.default);
        let places: Vec<String> = self.rows.iter().map(one).collect();
        format!("{about}{}\n{}", self.marked(), places.join("\n"))
    }

    /// The form to read, for a tmux buffer when no panel can bring it back (#2970).
    pub fn plain(&self) -> String {
        let mut out = "A template that was not saved\n".to_string();
        let mut say = |k: &str, v: &str| {
            if !v.is_empty() {
                out.push_str(&format!("{k}: {v}\n"));
            }
        };
        say("name", &self.name);
        say("what it is for", &self.about);
        if let Some((f, line, _)) = &self.typing {
            say(&format!("not entered yet, {}", f.label()), line);
        }
        for r in &self.rows {
            say(if r.on { "\nplace" } else { "\nplace, left off" }, &r.name);
            say("  value", if r.slot { "" } else { &r.value });
            say("  question", &r.question);
            say("  default", &r.default);
        }
        // a saved template's own text has no value to read where a place is
        let text = if self.from.is_some() { &self.marked() } else { &self.text };
        out.push_str(&format!("\nThe text:\n{text}"));
        out
    }

    fn parts(&self) -> Vec<Part<'_>> {
        let mut parts = cut(&self.text, &self.rows.iter().filter(|r| r.on || r.slot).collect::<Vec<_>>());
        for p in &mut parts {
            if let Part::Place(r) = *p
                && !r.on
            {
                *p = Part::Text(&r.default);
            }
        }
        parts
    }

    /// How many places each row has: none for one that is off, or whose places longer values took.
    pub fn places(&self) -> Vec<usize> {
        let parts = self.parts();
        let is = |p: &Part, r: &Row| matches!(p, Part::Place(q) if q.name == r.name);
        self.rows.iter().map(|r| parts.iter().filter(|p| is(p, r)).count()).collect()
    }

    /// The text with each place filled by `f`.
    pub fn filled(&self, f: impl Fn(&Row) -> String) -> String {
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
    pub fn used(&self) -> Vec<&Row> {
        let n = self.places();
        self.rows.iter().zip(n).filter(|(_, n)| *n > 0).map(|(r, _)| r).collect()
    }

    fn json(&self) -> Value {
        let part = |p: &Part| match p {
            Part::Text(t) => json!(t),
            Part::Place(r) => json!({"var": r.name}),
        };
        let var = |r: &&Row| json!({"name": r.name, "question": r.question, "default": r.default, "folder": self.is_folder(r)});
        json!({
            "schema_version": 1,
            "name": self.name,
            "description": self.about,
            "body": self.parts().iter().map(part).collect::<Vec<_>>(),
            "vars": self.used().iter().map(var).collect::<Vec<_>>(),
        })
    }

    /// Each secret in what would be saved, by its kind and where it is, never the secret.
    pub fn secrets(&self) -> Vec<String> {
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
        if slot(&line) {
            return Err("that has a character that marks a place".into());
        }
        if matches!(f, Field::Name | Field::Question | Field::Default) && self.rows.get(sel).is_none() {
            return Ok(None);
        }
        let next = match f {
            Field::Template => {
                template_name(&line)?;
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
                if self.rows.len() >= ROWS_MAX {
                    return Err(format!("a template has at most {ROWS_MAX} values"));
                }
                let free = |n: &usize| self.rows.iter().all(|r| r.name != format!("value_{n}"));
                let n = (1..).find(free).unwrap_or_default();
                self.rows.push(Row {
                    on: true,
                    name: format!("value_{n}"),
                    question: format!("What is value_{n}?"),
                    default: line.clone(),
                    value: line,
                    slot: false,
                });
                self.sel = self.rows.len() - 1;
                Some(Field::Name)
            }
            Field::Name => {
                place_name(&line)?;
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
                let off = Row {
                    default: line,
                    ..self.rows[sel].clone()
                };
                if let Some(why) = Self::no_default(&off).filter(|_| !off.on) {
                    return Err(why);
                }
                self.rows[sel] = off;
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
        if let Some((f, line, cur)) = self.typing.take() {
            return self.typed(k, ctrl, f, line, cur);
        }
        let last = self.rows.len().saturating_sub(1);
        match k.code {
            KeyCode::Char('s') if ctrl => return self.save(templates, false, None),
            KeyCode::Esc if self.esc_asks() => {
                let how = if self.tablet {
                    "tap that button again, or esc, to leave it, anything else stays"
                } else {
                    "esc again leaves it, any other key stays"
                };
                return Act::Ask(About::FormLeave, format!("not saved: {how}"));
            }
            KeyCode::Esc => return Act::Leave(None),
            _ if ctrl => {}
            KeyCode::Up => self.sel = self.sel.saturating_sub(1),
            KeyCode::Down => self.sel = (self.sel + 1).min(last),
            KeyCode::Tab => self.whole = Some(0),
            KeyCode::Char('n') => self.type_in(Field::Template),
            KeyCode::Char('a') => self.type_in(Field::Value),
            KeyCode::Enter if !self.rows.is_empty() => self.type_in(Field::Name),
            KeyCode::Char(' ' | 'd') | KeyCode::Delete if !self.rows.is_empty() => {
                let (r, flip) = (&mut self.rows[self.sel], k.code == KeyCode::Char(' '));
                if let Some(why) = Self::no_default(r).filter(|_| r.on) {
                    return Act::Warn(why);
                }
                let back = (r.slot && r.on).then(|| format!("{} is \"{}\" in the text again", r.name, r.default));
                if flip {
                    r.on ^= true;
                } else {
                    let r = self.rows.remove(self.sel);
                    if r.slot {
                        self.text = self.text.replace(&r.value, &r.default);
                    }
                    self.sel = self.sel.min(last.saturating_sub(1));
                }
                self.changed = true;
                return back.map_or(Act::Stay, Act::Said);
            }
            _ => {}
        }
        Act::Stay
    }

    /// Saves, or asks first: about a secret unless `secret_ok`, and about a template of the same
    /// name unless `over` is that file.
    pub fn save(&mut self, templates: Option<&Path>, secret_ok: bool, over: Option<&str>) -> Act {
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
            let how = if self.tablet {
                "tap save again, or ^S, to save it, anything else does not"
            } else {
                "^S again saves it, any other key does not"
            };
            return Act::Ask(About::FormSecret, format!("this would save {}. {how}", found.join(", ")));
        }
        let name = &self.name;
        // an edit replaces its own file unasked, while it is as it was when the form opened on it
        let own = self.from.as_ref().filter(|(n, _)| n == name).map(|(_, file)| file.as_str());
        let gone = || std::fs::symlink_metadata(dir.join(format!("{name}.json"))).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if over.is_none() && own.is_some() && gone() {
            let how = if self.tablet {
                "tap save again, or ^S, to save it anew, anything else does not"
            } else {
                "^S again saves it anew, any other key does not"
            };
            let said = format!("the template {name} was deleted meanwhile. {how}");
            return Act::Ask(About::FormReplace(String::new()), said);
        }
        let over = over.or(own);
        match save(dir, name, &self.json(), over) {
            Ok(None) => {
                let other = self.from.as_ref().filter(|(n, _)| n != name);
                let still = other.map_or(String::new(), |(old, _)| format!("; {old} is still there"));
                Act::Leave(Some(format!("saved the template {name} in {}{still}", shown(dir))))
            }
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
                Act::Ask(About::FormReplace(there), said)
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
    use crate::panel::app::{App, Tap, Tile, View};
    use crate::panel::capture::Capture;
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
        let mut a = App::new("%0", Capture::default());
        (a.view, a.form, a.templates) = (View::Form, Some(f), Some(d.clone()));
        let kept = |a: &mut App, k: KeyEvent| {
            a.key(k);
            std::fs::read_to_string(&file).unwrap()
        };
        let (s, no) = (
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
            KeyEvent::from(KeyCode::Down),
        );
        let mut seen: Vec<String> = [s, no, s].map(|k| kept(&mut a, k)).into();
        std::fs::write(&file, "newer").unwrap();
        seen.push(kept(&mut a, s));
        let last = kept(&mut a, s);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(seen, ["old", "old", "old", "newer"]);
        assert!(last.contains("schema_version"), "{last}");
    }

    /// A double tap on the last `[ next ]` never drops the row it made (#2922).
    #[test]
    fn a_double_tap_drops_no_row_of_a_form() {
        let mut a = App::new("%0", Capture::default());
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
    }

    /// A saved template opens with its places, an edit saves over its own file unasked only while
    /// nobody else changed it, a place that is dropped becomes its default, and `^X` leaves a file
    /// that changed after it was listed (#2922).
    #[test]
    fn a_saved_template_is_edited_and_deleted_only_as_it_was_read() {
        let d = std::env::temp_dir().join(format!("cockpit-shelf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        own_leaf(&d, euid()).unwrap();
        let file = d.join("t.json");
        let read = || std::fs::read_to_string(&file).unwrap();
        let mut f = Form::new("Deploy v3 to /w now".into(), "/w".into());
        f.name = "t".into();
        f.key(KeyEvent::from(KeyCode::Char('a')), false, None);
        for c in ['v', '3', '\n', '\n', '\n', '\n'] {
            f.key(
                KeyEvent::from(if c == '\n' { KeyCode::Enter } else { KeyCode::Char(c) }),
                false,
                None,
            );
        }
        assert!(matches!(f.save(Some(&d), false, None), Act::Leave(_)));
        let first = read();
        let mut a = App::new("%0", Capture::default());
        a.templates = Some(d.clone());
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        let open = |a: &mut App| {
            a.view = View::Home { sel: 0 };
            let i = a.tiles().iter().position(|t| t.0 == Tile::Templates).unwrap();
            a.key(KeyEvent::from(KeyCode::Char((b'1' + i as u8) as char)));
            assert_eq!(a.view, View::Templates);
        };
        // nothing changed: the same file comes out
        open(&mut a);
        [ctrl('e'), ctrl('s')].iter().for_each(|k| a.key(*k));
        assert_eq!((read(), &a.view), (first.clone(), &View::Templates));
        // value_1 is v3 in the text again, the folder stays a place
        [ctrl('e'), KeyEvent::from(KeyCode::Down), KeyEvent::from(KeyCode::Char('d'))]
            .iter()
            .for_each(|k| a.key(*k));
        assert_eq!(a.form.as_ref().unwrap().marked(), "Deploy v3 to <<folder>> now");
        std::fs::write(&file, first.replace("Deploy", "Theirs")).unwrap();
        a.key(ctrl('s'));
        assert!(read().contains("Theirs") && a.again().is_some());
        a.key(ctrl('s'));
        assert!(
            read().contains("Deploy v3 to ") && read().contains("\"folder\": true"),
            "{}",
            read()
        );
        // changed after it was listed: it is kept
        open(&mut a);
        std::fs::write(&file, &first).unwrap();
        [ctrl('x'), ctrl('x')].iter().for_each(|k| a.key(*k));
        assert_eq!(read(), first);
        [ctrl('x'), ctrl('x')].iter().for_each(|k| a.key(*k));
        assert!(!file.exists());
        std::fs::remove_dir_all(&d).unwrap();
        // direction marks in Hebrew text are dropped, and it opens
        let marked = first
            .replace("Deploy ", "פרוס\u{200f} את ")
            .replace("Which folder?", "איזו תיקייה?\u{200f}");
        let f = Form::edit("t", marked).unwrap();
        assert_eq!(
            (f.marked().as_str(), f.rows[0].question.as_str()),
            ("פרוס את <<value_1>> to <<folder>> now", "איזו תיקייה?")
        );
        // one that is odd is refused whole
        for (what, odd) in [("name", "../t"), ("name", "value_1"), ("schema_version", "2"), ("var", "nobody")] {
            let mut v: Value = serde_json::from_str(&first).unwrap();
            match what {
                "var" => v["body"][1]["var"] = json!(odd),
                _ => v[what] = json!(odd),
            }
            assert!(Form::edit("t", v.to_string()).is_err(), "{what} {odd}");
        }
    }
}
