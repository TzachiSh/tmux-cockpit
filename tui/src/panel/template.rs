//! A template (#2922, epic #2919): a text with named places, and a question and a default for each.
//! reuse.rs makes and changes them, and [`save`] writes one 0600 JSON file. docs/panel.md, "Templates", holds the format.
use super::action::{Obj, sanitize, text, tuple};
use super::again::About;
use super::changes::repo_key;
use super::{boundary_at, boundary_before, is_word, project, redact};
use crate::board::read_small;
use crate::pick::clean;
use crate::store::{create_file, euid, own_leaf, present_dir, replace_if, shown, xdg_dir};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The largest template file read back.
pub const FILE_MAX: u64 = 4 * 1024 * 1024;
/// The longest name of a template or of a place.
const NAME_MAX: usize = 64;
/// The most values of one text.
const ROWS_MAX: usize = 100;
/// What a template with no places does (#3109).
pub const SAME_TEXT: &str = "no places, so it gives this same text every time";
/// In the text of a saved template each place is one character from here on, as its file does not
/// hold what the place stood for. The block is for private use, and a file with one is refused.
pub const SLOTS: std::ops::RangeInclusive<char> = '\u{100000}'..='\u{100063}';

/// Whether `s` holds one of them, so it is no text for a template.
pub fn slot(s: &str) -> bool {
    s.contains(|c| SLOTS.contains(&c))
}

/// `$XDG_CONFIG_HOME/tmux-cockpit/templates`. `None` with no absolute config or home folder.
pub fn dir() -> Option<PathBuf> {
    let var = |k| std::env::var(k).ok();
    dir_in(var("XDG_CONFIG_HOME").as_deref(), var("HOME").as_deref())
}

/// [`dir`] for these two variables.
pub(crate) fn dir_in(config_home: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    Some(xdg_dir(config_home, home, ".config")?.join("tmux-cockpit/templates"))
}

/// Whom a template is for (#3030), which is the folder its file is in.
#[derive(Clone, Debug, PartialEq)]
pub enum Owner {
    Every,
    /// One project, by its [`project::Project::path`].
    Only(String),
}

impl Owner {
    /// Its folder under `templates`, the one [`dir`] gave, with each folder on the way that must be
    /// private too. A project's is named by its path's hash, so no path leads out of `templates`,
    /// after the project's name, for a person who looks there.
    fn folders(&self, templates: &Path) -> (PathBuf, Vec<PathBuf>) {
        let Owner::Only(path) = self else {
            return (templates.into(), vec![]);
        };
        let all = templates.join("projects");
        let plain = |c: char| if c.is_ascii_alphanumeric() { c } else { '-' };
        let name: String = project::name(path).chars().take(NAME_MAX).map(plain).collect();
        (all.join(format!("{name}-{}", repo_key(path))), vec![templates.into(), all])
    }

    pub fn dir(&self, templates: &Path) -> PathBuf {
        self.folders(templates).0
    }

    /// Its folder, `None` when nothing was saved there yet.
    pub fn present(&self, templates: &Path) -> Result<Option<PathBuf>, String> {
        let (dir, mut all) = self.folders(templates);
        all.push(dir.clone());
        for d in &all {
            if !present_dir(d, euid())? {
                return Ok(None);
            }
        }
        Ok(Some(dir))
    }

    /// Its folder, made when it is not there.
    fn make(&self, templates: &Path) -> Result<PathBuf, String> {
        let (dir, all) = self.folders(templates);
        all.iter().chain([&dir]).try_for_each(|d| own_leaf(d, euid()))?;
        Ok(dir)
    }

    /// The word that marks its templates in the list.
    pub fn mark(&self) -> &'static str {
        match self {
            Owner::Every => "global",
            Owner::Only(_) => "project",
        }
    }

    /// Whom it is for, in words.
    pub fn whom(&self) -> String {
        match self {
            Owner::Every => "every project".into(),
            Owner::Only(path) => format!("only {}", project::name(path)),
        }
    }

    /// For a hidden panel's state, which [`Owner::restore`] reads.
    pub fn state(&self) -> Value {
        match self {
            Owner::Every => Value::Null,
            Owner::Only(path) => json!(path),
        }
    }

    pub fn restore(v: Value) -> Result<Self, String> {
        match v {
            Value::Null => Ok(Owner::Every),
            v => match text(v)? {
                path if path.starts_with('/') => Ok(Owner::Only(path)),
                _ => Err("a project that is no whole path".into()),
            },
        }
    }
}

/// Which saved template: a global one and a project's may have the same name.
#[derive(Clone, Debug, PartialEq)]
pub struct Id {
    pub owner: Owner,
    pub name: String,
}

impl Id {
    pub fn file(&self, templates: &Path) -> PathBuf {
        self.owner.dir(templates).join(format!("{}.json", self.name))
    }

    /// Its name with the first number after it that no template has: `weekly-note-2`.
    pub fn free(&self, templates: &Path) -> Self {
        let numbered = |n: usize| {
            let end = format!("-{n}");
            let name: String = self.name.chars().take(NAME_MAX - end.len()).collect();
            Self {
                owner: self.owner.clone(),
                name: name + &end,
            }
        };
        let mut n = 2;
        while std::fs::symlink_metadata(numbered(n).file(templates)).is_ok() {
            n += 1;
        }
        numbered(n)
    }

    /// Its name and whom it is for.
    pub fn title(&self) -> String {
        format!("{} for {}", clean(&self.name), self.owner.whom())
    }

    pub fn state(&self) -> Value {
        json!([self.name, self.owner.state()])
    }

    /// An [`Id::state`] read back. No name in it leads out of its folder.
    pub fn restore(v: Value) -> Result<Self, String> {
        let [name, owner] = tuple(v)?;
        let (name, owner) = (text(name)?, Owner::restore(owner)?);
        template_name(&name)?;
        Ok(Self { owner, name })
    }
}

/// A place of a template.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: String,
    pub question: String,
    /// Its mark in the text, one of [`SLOTS`].
    pub value: String,
    pub default: String,
}

impl Row {
    /// What it asks: its question, or its name when it has none.
    pub fn asks(&self) -> &str {
        if self.question.is_empty() { &self.name } else { &self.question }
    }
}

/// A piece of the text: as it is, or the place of a row.
pub enum Part<'a> {
    Text(&'a str),
    Place(&'a Row),
}

/// Whether `v` is at `i` as a whole word: `3` is not in `13`, `3.5` or `v-3`, nor `/a/b` in
/// `/x/a/b` or `/a/b-2`.
pub fn at(text: &str, i: usize, v: &str) -> bool {
    if !text[i..].starts_with(v) {
        return false;
    }
    let joins = |c: Option<char>, next: Option<char>| matches!(c, Some('-' | '.')) && next.is_some_and(is_word);
    let (end, mut before) = (i + v.len(), text[..i].chars().rev());
    let mut after = text.get(end..).unwrap_or_default().chars();
    (!v.starts_with(|c| is_word(c) || c == '/') || boundary_before(text, i) && !joins(before.next(), before.next()))
        && (!v.ends_with(is_word) || boundary_at(text, end) && !joins(after.next(), after.next()))
}

pub fn template_name(s: &str) -> Result<(), String> {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b"-_".contains(&b);
    if s.is_empty() || s.len() > NAME_MAX || s.starts_with('-') || !s.bytes().all(ok) {
        return Err(format!(
            "a name is 1 to {NAME_MAX} letters, digits, - and _, and does not start with a dash"
        ));
    }
    Ok(())
}

pub fn place_name(s: &str) -> Result<(), String> {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    if s.len() > NAME_MAX || !s.starts_with(|c: char| c.is_ascii_alphabetic()) || !s.bytes().all(ok) {
        return Err(format!("a name is 1 to {NAME_MAX} letters, digits and _, and starts with a letter"));
    }
    Ok(())
}

/// What a save did.
pub enum Act {
    Warn(String),
    /// A question, in these words.
    Ask(About, String),
    /// There is another file of that name, and this is what it holds.
    There(String),
    /// It is saved, in these words.
    Saved(String),
}

/// A template: its text, with a character of [`SLOTS`] for each place, and its places.
#[derive(Clone)]
pub struct Form {
    text: String,
    rows: Vec<Row>,
    /// The mark of the place that stands for the project's folder.
    folder: Option<String>,
    pub name: String,
    pub about: String,
    pub owner: Owner,
    /// The saved template it edits, and its file as it was read.
    pub from: Option<(Id, String)>,
}

impl Form {
    /// `folder` is the row that stands for the project's folder.
    pub fn new(text: String, rows: Vec<Row>, folder: Option<usize>) -> Self {
        Self {
            folder: folder.and_then(|i| rows.get(i)).map(|r| r.value.clone()),
            text,
            rows,
            name: String::new(),
            about: String::new(),
            owner: Owner::Every,
            from: None,
        }
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The saved template `id`, whose file holds `file`. It is read whole or not at all, under the
    /// rules of what is typed, so no name in it leads out of the templates' folder. What opens and what
    /// a closed panel brings back both go through here, so nothing opens that could not come back.
    pub fn read(id: &Id, file: &str) -> Result<Self, String> {
        template_name(&id.name)?;
        let mut o = Obj::of(serde_json::from_str(file).map_err(|_| "not a whole JSON file")?)?;
        if o.num("schema_version")? != 1 {
            return Err("not a version 1 template".into());
        }
        if o.text("name")? != id.name {
            return Err("the name in it is not its file's".into());
        }
        let (about, body, vars) = (o.text("description")?, o.list("body")?, o.list("vars")?);
        o.done()?;
        if vars.len() > ROWS_MAX {
            return Err(format!("it has {} places, and a template has at most {ROWS_MAX}", vars.len()));
        }
        let (mut rows, mut folder) = (Vec::<Row>::new(), None);
        for (v, c) in vars.into_iter().zip(SLOTS) {
            let mut v = Obj::of(v)?;
            let r = Row {
                name: v.text("name")?,
                question: sanitize(&v.text("question")?),
                value: c.into(),
                default: sanitize(&v.text("default")?),
            };
            if v.flag("folder")? {
                folder = Some(rows.len());
            }
            v.done()?;
            place_name(&r.name)?;
            if r.question.is_empty() || slot(&r.question) || slot(&r.default) || rows.iter().any(|q| q.name == r.name) {
                return Err(format!("its place {} has no question of its own, or is there twice", r.name));
            }
            rows.push(r);
        }
        let mut whole = String::new();
        for part in body {
            if let Value::String(s) = part {
                if slot(&s) {
                    return Err("its text has a character that marks a place".into());
                }
                whole.push_str(&sanitize(&s));
                continue;
            }
            let mut o = Obj::of(part)?;
            let var = o.text("var")?;
            o.done()?;
            let r = rows.iter().find(|r| r.name == var).ok_or(format!("{var} is no place of it"))?;
            whole.push_str(&r.value);
        }
        if let Some(r) = rows.iter().find(|r| !whole.contains(&r.value)) {
            return Err(format!("its place {} is not in its text", r.name));
        }
        Ok(Self {
            name: id.name.clone(),
            about: sanitize(&about),
            owner: id.owner.clone(),
            from: Some((id.clone(), file.into())),
            ..Self::new(whole, rows, folder)
        })
    }

    /// The place that stands for the project's folder.
    pub fn is_folder(&self, r: &Row) -> bool {
        self.folder.as_ref() == Some(&r.value)
    }

    /// What of the window fills the place `r` at first: `folder`, `project` or `branch`, by its name.
    pub fn own<'a>(&self, r: &'a Row) -> Option<&'a str> {
        let name = if self.is_folder(r) { "folder" } else { r.name.as_str() };
        ["folder", "project", "branch"].contains(&name).then_some(name)
    }

    /// Whom it is for, and its name.
    pub fn id(&self) -> Id {
        Id {
            owner: self.owner.clone(),
            name: self.name.clone(),
        }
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

    /// It to read, for a tmux buffer when no panel can bring it back (#2970).
    pub fn plain(&self) -> String {
        let mut out = "A template that was not saved\n".to_string();
        let mut say = |k: &str, v: &str| {
            if !v.is_empty() {
                out.push_str(&format!("{k}: {v}\n"));
            }
        };
        say("name", &self.name);
        say("what it is for", &self.about);
        say("for", &self.owner.whom());
        for r in &self.rows {
            say("\nplace", &r.name);
            say("  question", &r.question);
            say("  default", &r.default);
        }
        out.push_str(&format!("\nThe text:\n{}", self.marked()));
        out
    }

    pub fn parts(&self) -> Vec<Part<'_>> {
        let (mut out, mut from) = (vec![], 0);
        for (i, c) in self.text.char_indices().filter(|(_, c)| SLOTS.contains(c)) {
            let Some(r) = self.rows.iter().find(|r| r.value.starts_with(c)) else {
                continue;
            };
            if from < i {
                out.push(Part::Text(&self.text[from..i]));
            }
            out.push(Part::Place(r));
            from = i + c.len_utf8();
        }
        if from < self.text.len() {
            out.push(Part::Text(&self.text[from..]));
        }
        out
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

    pub fn json(&self) -> Value {
        let part = |p: &Part| match p {
            Part::Text(t) => json!(t),
            Part::Place(r) => json!({"var": r.name}),
        };
        let var = |r: &Row| json!({"name": r.name, "question": r.question, "default": r.default, "folder": self.is_folder(r)});
        json!({
            "schema_version": 1,
            "name": self.name,
            "description": self.about,
            "body": self.parts().iter().map(part).collect::<Vec<_>>(),
            "vars": self.rows.iter().map(var).collect::<Vec<_>>(),
        })
    }

    /// Each secret in what would be saved, by its kind and where it is, never the secret.
    pub fn secrets(&self) -> Vec<String> {
        let mut said = vec![
            // x for an empty default, or the word after the place would read as a password's value
            (
                "the prompt".to_string(),
                self.filled(|r| if r.default.is_empty() { "x".into() } else { r.default.clone() }),
            ),
            ("the template's name".into(), self.name.clone()),
            ("the description".into(), self.about.clone()),
        ];
        for r in &self.rows {
            said.push((format!("the question of {}", r.name), r.question.clone()));
            said.push((format!("the default of {}", r.name), r.default.clone()));
        }
        let one = |(at, text): &(String, String)| redact::kinds(text).iter().map(|k| format!("{k} in {at}")).collect::<Vec<_>>();
        said.iter().flat_map(one).collect()
    }

    /// Saves, or asks first: with no places, then about a secret, then about a template of the same
    /// name. `yes` is the question that was just answered, so none before it is asked again.
    pub fn save(&self, templates: Option<&Path>, yes: Option<&About>, tablet: bool) -> Act {
        let Some(templates) = templates else {
            return Act::Warn("not saved: HOME and XDG_CONFIG_HOME name no folder".into());
        };
        let how = |what: &str| match tablet {
            true => format!("tap save again to {what}, anything else does not"),
            false => format!("Enter again {}, any other key does not", what.replacen("save", "saves", 1)),
        };
        if yes.is_none() && self.rows.is_empty() {
            return Act::Ask(About::Static, format!("{SAME_TEXT}. {}", how("save it as it is")));
        }
        let found = self.secrets();
        if matches!(yes, None | Some(About::Static)) && !found.is_empty() {
            return Act::Ask(About::Secret, format!("this would save {}. {}", found.join(", "), how("save it")));
        }
        let id = self.id();
        // an edit replaces its own file unasked, while it is as it was when it was opened
        let own = self.from.as_ref().filter(|(old, _)| *old == id).map(|(_, file)| file.as_str());
        let over = match yes {
            Some(About::Replace(seen)) => Some(seen.as_str()),
            _ => own,
        };
        let gone = own.is_some() && std::fs::symlink_metadata(id.file(templates)).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        match save(templates, &id, &self.json(), over) {
            Ok(None) => {
                let other = self.from.as_ref().filter(|(old, _)| *old != id);
                let still = match other {
                    Some((old, _)) => format!("; {} is still there", old.title()),
                    None if gone => "; it was deleted meanwhile, so this is a new file".into(),
                    None => String::new(),
                };
                let dir = id.owner.dir(templates);
                Act::Saved(format!("saved the template {} in {}{still}", id.title(), shown(&dir)))
            }
            Ok(Some(there)) => Act::There(there),
            Err(why) => Act::Warn(format!("not saved: {why}")),
        }
    }
}

/// Writes `t` as the template `id` under `templates`. A file of that name is replaced only while it
/// still holds `over`. Else it is left as it is, and what it holds now comes back.
fn save(templates: &Path, id: &Id, t: &Value, over: Option<&str>) -> Result<Option<String>, String> {
    let dir = &id.owner.make(templates)?;
    let path = id.file(templates);
    let tmp = dir.join(format!(".{}.json.{}", id.name, std::process::id()));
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
    use crate::panel::app::{App, Do, Tap, View};
    use crate::panel::capture::Capture;
    use crate::panel::saved::Item;
    use crossterm::event::{KeyCode, KeyEvent};

    /// A folder with the template `t`: "Deploy v3 to the folder now", both of them places.
    fn saved(name: &str) -> (PathBuf, String) {
        let d = std::env::temp_dir().join(format!("cockpit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        own_leaf(&d, euid()).unwrap();
        let place = |name: &str, default: &str| json!({"name": name, "question": "Which?", "default": default, "folder": name == "dir"});
        let t = json!({
            "schema_version": 1, "name": "t", "description": "",
            "body": ["Deploy ", {"var": "rel"}, " to ", {"var": "dir"}, " now"], "vars": [place("dir", ""), place("rel", "v3")],
        });
        let file = format!("{t:#}\n");
        std::fs::write(d.join("t.json"), &file).unwrap();
        (d, file)
    }

    fn press(a: &mut App, act: Do) {
        a.lit = a.buttons(&a.view).iter().position(|b| b.act == act).unwrap();
        a.key(KeyEvent::from(KeyCode::Enter));
    }

    fn open(a: &mut App) {
        a.view = View::Compose;
        press(a, Do::Saved);
        assert_eq!(a.view, View::Saved);
    }

    fn picked(a: &App) -> &crate::panel::shelf::Saved {
        match a.saved.as_ref().unwrap().selected() {
            Some(Item::Template(s)) => s,
            _ => panic!("no template is picked"),
        }
    }

    fn delete(a: &mut App) {
        press(a, Do::Delete);
        press(a, Do::Gone);
        assert_eq!(a.view, View::Saved);
    }

    /// A double tap on "Keep" keeps the place, and does nothing on the screen it leads to (#2922).
    #[test]
    fn a_double_tap_drops_no_place_of_a_template() {
        let (d, _) = saved("tap");
        let mut a = App::new("%0", Capture::default());
        a.templates = Some(d.clone());
        open(&mut a);
        press(&mut a, Do::Rework);
        [KeyCode::Tab, KeyCode::Enter]
            .map(KeyEvent::from)
            .iter()
            .for_each(|k| a.key(*k));
        assert_eq!(a.view, View::Change);
        a.frame(0);
        for (k, now) in [(KeyCode::Enter, 5000), (KeyCode::Char(' '), 5100)] {
            // the loop looked at 4999, and not again before the second tap
            a.wait.no_input(4999, false);
            a.tap(Tap::Key(KeyEvent::from(k)), now);
            a.frame(now);
        }
        std::fs::remove_dir_all(&d).unwrap();
        assert!(matches!(a.view, View::Reuse { .. }), "{:?}", a.view);
        assert!(a.reuse.unwrap().plan().unwrap().edits.iter().all(|e| e.on));
    }

    /// A saved template opens with its places, an edit saves over its own file unasked only while
    /// nobody else changed it, a place that is taken back becomes its default, and Delete leaves a file
    /// that changed after it was listed (#2922). A project's template of the same name is another one:
    /// each key takes the one that was chosen (#3030). One with a secret is not opened (#3164).
    #[test]
    fn a_saved_template_is_edited_and_deleted_only_as_it_was_read() {
        let (d, first) = saved("shelf");
        let file = d.join("t.json");
        let read = || std::fs::read_to_string(&file).unwrap();
        let mut a = App::new("%0", Capture::default());
        a.templates = Some(d.clone());
        let keys = |a: &mut App, ks: &[KeyEvent]| ks.iter().for_each(|k| a.key(*k));
        let [enter, tab, down, esc, space] =
            [KeyCode::Enter, KeyCode::Tab, KeyCode::Down, KeyCode::Esc, KeyCode::Char(' ')].map(KeyEvent::from);
        // nothing changed: the same file comes out, the folder's mark too
        open(&mut a);
        press(&mut a, Do::Rework);
        keys(&mut a, &[enter, enter]);
        assert_eq!((read(), &a.view), (first.clone(), &View::Saved));
        // rel is v3 in the text again, the folder stays a place, as nothing would stand there
        press(&mut a, Do::Rework);
        keys(&mut a, &[space, down, space]);
        let now = |a: &App| a.reuse.as_ref().unwrap().form().unwrap().marked();
        assert_eq!(now(&a), "Deploy v3 to <<dir>> now");
        std::fs::write(&file, first.replace("Deploy", "Theirs")).unwrap();
        keys(&mut a, &[KeyEvent::from(KeyCode::BackTab), enter, enter]);
        assert!(read().contains("Theirs") && matches!(a.view, View::Taken { .. }), "{:?}", a.view);
        keys(&mut a, &[tab, enter]);
        assert!(
            read().contains("Deploy v3 to ") && read().contains("\"folder\": true"),
            "{}",
            read()
        );
        // a secret in the file: it stays as it is
        let secret = first.replace("Deploy", "token=ghp_abcdefghijklmnopqrstuvwxyz0123456789");
        std::fs::write(&file, &secret).unwrap();
        open(&mut a);
        press(&mut a, Do::Rework);
        let said = a.note.as_ref().unwrap().text.clone();
        assert!(
            a.reuse.is_none() && said.contains("GitHub token") && !said.contains("ghp_"),
            "{said}"
        );
        // changed after it was listed: it is kept
        std::fs::write(&file, &first).unwrap();
        delete(&mut a);
        assert_eq!(read(), first);
        delete(&mut a);
        assert!(!file.exists());
        // the same name for this project only: both list, its own first
        let here = d.to_str().unwrap().to_string();
        let owner = Owner::Only(here.clone());
        let own = owner.dir(&d).join("t.json");
        let both = || [&own, &file].map(|p| std::fs::read_to_string(p).unwrap_or_default());
        std::fs::write(&file, &first).unwrap();
        let ours = first.replace("\"description\": \"\"", "\"description\": \"ours\"");
        owner.make(&d).unwrap();
        std::fs::write(&own, &ours).unwrap();
        (a.cap.cmd, a.cap.work.dir) = ("bash".into(), here);
        a = App::new("%0", a.cap);
        a.templates = Some(d.clone());
        // an edit of the global one leaves the project's, and the list comes back on it
        open(&mut a);
        keys(&mut a, &[down]);
        press(&mut a, Do::Rework);
        keys(&mut a, &[space, enter, enter]);
        let edited = both();
        assert!(
            edited[0] == ours && edited[1] != first && edited[1].contains("Deploy v3 to "),
            "{edited:?}"
        );
        assert_eq!(picked(&a).id.owner, Owner::Every);
        // the project's one made global asks about the one there, and esc keeps both
        open(&mut a);
        press(&mut a, Do::Rework);
        keys(&mut a, &[enter, tab, tab, space, enter]);
        assert!(matches!(a.view, View::Taken { .. }), "{:?}", a.view);
        keys(&mut a, &[esc]);
        assert_eq!(both(), edited);
        keys(&mut a, &[enter, tab, enter]);
        assert_eq!(both(), [ours.clone(), ours.clone()]);
        assert!(a.note.as_ref().unwrap().text.ends_with("is still there"));
        // each delete takes its own row's
        open(&mut a);
        delete(&mut a);
        assert_eq!(both(), [String::new(), ours]);
        delete(&mut a);
        assert_eq!(both(), [String::new(), String::new()]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
