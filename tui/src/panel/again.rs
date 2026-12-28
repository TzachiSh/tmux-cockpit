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
    /// Esc leaves a changed template form (#2922).
    FormLeave,
    /// The button takes back a change with something typed in it (#3164).
    TakeBack,
    /// `^S` saves a template with no places, and `a` adds one (#3109).
    FormStatic,
    /// `^S` saves a template with a secret in it.
    FormSecret,
    /// `^S` replaces the template of the same name, whose file held this.
    FormReplace(String),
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
            About::FormLeave => k.code == KeyCode::Esc,
            About::TakeBack => k.code == KeyCode::Enter,
            About::FormStatic | About::FormSecret if enter => k.code == KeyCode::Enter,
            About::FormStatic | About::FormSecret | About::FormReplace(_) => is('s') && ctrl,
        }
    }

    /// Whether a no is all that `k` does. Else it also does what it does with no question.
    pub fn spends(&self, k: KeyEvent) -> bool {
        match self {
            About::Draft(_) | About::Discard | About::SendToShell => false,
            About::FormStatic => k.code != KeyCode::Char('a') || k.modifiers.contains(KeyModifiers::CONTROL),
            _ => true,
        }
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
        let enter = matches!(view, View::Name | View::Result { .. });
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
        } else if self.about.spends(k) {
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
    use crate::panel::template::Form;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::Path;

    const NAMES: [&str; 8] = ["draft", "discard", "shell", "delete", "leave", "static", "secret", "replace"];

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
        let mut form = |about: &str, file: &str| {
            let mut f = Form::new("v3 now".into(), "/w".into());
            (f.name, f.about) = ("t".into(), about.into());
            f.key(KeyEvent::from(KeyCode::Char('a')), false, None);
            for k in [KeyCode::Char('v'), KeyCode::Char('3'), KeyCode::Enter, KeyCode::Esc] {
                f.key(KeyEvent::from(k), false, None);
            }
            std::fs::write(d.join(file), "old").unwrap();
            (a.view, a.form) = (View::Form, Some(f));
        };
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
                form("", "t.json");
                KeyEvent::from(KeyCode::Esc)
            }
            "static" => {
                let mut f = Form::new("the same".into(), "/w".into());
                f.name = "t".into();
                (a.view, a.form) = (View::Form, Some(f));
                ctrl('s')
            }
            "secret" => {
                form("AKIAABCDEFGHIJKLMNOP", "other.json");
                ctrl('s')
            }
            _ => {
                form("", "t.json");
                ctrl('s')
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
            "leave" => a.form.is_none(),
            "static" | "secret" => d.join("t.json").exists(),
            _ => std::fs::read_to_string(d.join("t.json")).unwrap() != "old",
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
