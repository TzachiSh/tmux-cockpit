//! "Press it again to go on" (#2962): the one question the panel has open, what it asks about and
//! which key is its yes. `App::handle` gives it to the next key before anything else, so any key
//! but the yes, a paste, or a tap on a row ends it.
use super::app::View;
use super::template::Id;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::mem::Discriminant;

/// What a yes does, with what it does it to as it was when asked.
#[derive(Clone, Debug, PartialEq)]
pub enum About {
    /// This key replaces or leaves a draft typed into Compose and never sent (#2921).
    Draft(KeyCode),
    /// Esc drops Explain's conversation, whose answers were paid calls.
    Discard,
    /// `y` sends a refused text to a pane with a shell in front (#2875).
    SendToShell,
    /// `^X` deletes the history's entry whose file has this name (#2921).
    Delete(String),
    /// `^X` deletes this template, whose file held this (#2922).
    DeleteTemplate(Id, String),
    /// Esc leaves what was typed or changed for a template (#2922).
    Leave,
    /// The button takes back a change with something typed in it (#3164).
    TakeBack,
    /// Save, on a template with no places (#3109).
    Static,
    /// Save, on a template with a secret in it.
    Secret,
    /// "Replace the old one", on a template whose file held this. The screen it is on is the question.
    Replace(String),
}

impl About {
    /// `enter`: the question came from a button, which Enter presses again.
    fn yes(&self, k: KeyEvent, enter: bool) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let is = |c| k.code == KeyCode::Char(c);
        match self {
            About::Draft(c) => k.code == *c && !ctrl,
            About::Discard => k.code == KeyCode::Esc || is('q') && !ctrl,
            About::SendToShell => is('y') && !ctrl,
            About::DeleteTemplate(..) if enter => k.code == KeyCode::Enter,
            About::Delete(_) | About::DeleteTemplate(..) => is('x') && ctrl,
            About::Leave => k.code == KeyCode::Esc,
            About::TakeBack | About::Static | About::Secret | About::Replace(_) => k.code == KeyCode::Enter,
        }
    }

    /// Whether a no is all that the key does. Else it also does what it does with no question.
    pub fn spends(&self) -> bool {
        !matches!(self, About::Draft(_) | About::Discard | About::SendToShell)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Again {
    pub about: About,
    pub words: String,
    /// It is a question of this view: in another one it is neither drawn nor answered.
    view: Discriminant<View>,
    enter: bool,
}

/// What a key was to the question that was open.
pub enum Press {
    Yes(About),
    /// A no that spent the key.
    Spent,
    /// A no, or there was no question: the key goes on.
    Free,
}

impl Again {
    pub fn new(about: About, words: String, view: &View) -> Self {
        let enter = matches!(view, View::Result { .. });
        let view = std::mem::discriminant(view);
        Self { about, words, view, enter }
    }

    pub fn here(&self, view: &View) -> bool {
        self.view == std::mem::discriminant(view)
    }

    /// What `k` is to it.
    pub fn answer(self, k: KeyEvent) -> Press {
        if self.about.yes(k, self.enter) {
            Press::Yes(self.about)
        } else if self.about.spends() {
            Press::Spent
        } else {
            Press::Free
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::panel::app::{App, Tap, Tile, View};
    use crate::panel::capture::Capture;
    use crate::panel::fill::Here;
    use crate::panel::reuse::Reuse;
    use crate::panel::template::{Id, Owner};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::Path;

    const NAMES: [&str; 7] = ["draft", "discard", "shell", "delete", "leave", "static", "secret"];

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    /// The panel where `name` is asked by the key that comes back, with its files in `d`.
    fn before(name: &str, d: &Path) -> (App, KeyEvent) {
        let _ = std::fs::remove_dir_all(d);
        crate::store::own_leaf(d, crate::store::euid()).unwrap();
        let mut a = App::new("%0", Capture::default());
        (a.size, a.templates, a.history) = (Some((80, 24)), Some(d.into()), Some(Ok(d.into())));
        let result = View::Result {
            label: "Prompt".into(),
            text: "theirs".into(),
            scroll: 0,
        };
        // the saved template `t`, with `about` typed for it, on its changes
        let edit = |a: &mut App, about: &str, vars: &str| {
            let body = if vars.is_empty() {
                r#""the same""#
            } else {
                r#""now ",{"var":"v"}"#
            };
            let file = format!(r#"{{"schema_version":1,"name":"t","description":"","body":[{body}],"vars":[{vars}]}}"#);
            let id = Id {
                owner: Owner::Every,
                name: "t".into(),
            };
            std::fs::write(d.join("t.json"), &file).unwrap();
            let mut r = Reuse::edit_saved(&id, file, Here::default()).unwrap();
            r.name.all[1].text = about.into();
            (a.view, a.reuse) = (View::Reuse { sel: 0, scroll: None }, Some(r));
        };
        let place = r#"{"name":"v","question":"Which?","default":"v3","folder":false}"#;
        let k = match name {
            "draft" => {
                (a.draft, a.view) = ("my words".into(), result);
                KeyEvent::from(KeyCode::Enter)
            }
            "discard" => {
                a.view = View::Answer { scroll: 0 };
                KeyEvent::from(KeyCode::Esc)
            }
            "shell" => {
                a.view = View::Refused {
                    lines: vec![],
                    verb: "send",
                    shell: true,
                    back: Box::new(result),
                };
                KeyEvent::from(KeyCode::Char('y'))
            }
            "delete" => {
                std::fs::write(d.join("1000000000001-7.json"), "").unwrap();
                let tile = a.tiles().iter().position(|t| t.0 == Tile::History).unwrap();
                a.key(KeyEvent::from(KeyCode::Char((b'1' + tile as u8) as char)));
                ctrl('x')
            }
            "leave" => {
                edit(&mut a, "", place);
                a.key(KeyEvent::from(KeyCode::Char(' ')));
                KeyEvent::from(KeyCode::Esc)
            }
            "static" => {
                edit(&mut a, "new", "");
                a.view = View::Name;
                KeyEvent::from(KeyCode::Enter)
            }
            _ => {
                edit(&mut a, "AKIAABCDEFGHIJKLMNOP", place);
                a.view = View::Name;
                KeyEvent::from(KeyCode::Enter)
            }
        };
        (a, k)
    }

    fn went_on(name: &str, a: &App, d: &Path) -> bool {
        match name {
            "draft" => a.action.is_some(),
            "discard" => a.view == View::Home { sel: 0 },
            "shell" => a.action.is_some(),
            "delete" => !d.join("1000000000001-7.json").exists(),
            // a paste goes into the name, so the file saved may have another one
            _ => a.reuse.is_none(),
        }
    }

    /// Each question of the panel goes on only when its own key comes right after it. The help, a
    /// paste, another key, the "too small" card or another view in between, and it asks anew
    /// (#2962).
    #[test]
    fn a_question_is_answered_only_by_the_next_key() {
        let d = std::env::temp_dir().join(format!("cockpit-again-{}", std::process::id()));
        type Event = fn(&mut App, KeyEvent);
        let events: [(&str, Event); 5] = [
            ("help", |a, _| {
                a.key(KeyEvent::from(KeyCode::F(1)));
                a.key(KeyEvent::from(KeyCode::Null));
            }),
            ("paste", |a, _| a.paste("hi")),
            ("another key", |a, _| a.key(KeyEvent::from(KeyCode::Down))),
            ("too small", |a, _| {
                a.shrunk(true);
                a.shrunk(false);
            }),
            ("another view", |a, _| {
                let v = std::mem::replace(&mut a.view, View::Home { sel: 0 });
                a.key(KeyEvent::from(KeyCode::Null));
                a.view = v;
            }),
        ];
        let mut bad = vec![];
        for name in NAMES {
            for (what, event) in events {
                let (mut a, k) = before(name, &d);
                a.key(k);
                event(&mut a, k);
                a.key(k);
                if went_on(name, &a, &d) || a.again().is_none() {
                    bad.push(format!("{name}: {what} is no no"));
                }
                a.key(k);
                if !went_on(name, &a, &d) {
                    bad.push(format!("{name}: after {what} the yes does nothing"));
                }
            }
            let (mut a, k) = before(name, &d);
            a.frame(0);
            a.key(k);
            a.frame(5000);
            a.tap(Tap::Key(k), 5100);
            if went_on(name, &a, &d) {
                bad.push(format!("{name}: a double tap is a yes"));
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
        assert!(bad.is_empty(), "{bad:#?}");
    }
}
