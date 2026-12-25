//! The viewer's `?` in the panel (#365 child 4): the lines read for a question,
//! the envelope, the read-only call it makes, and the Q&A it opens. No tmux,
//! no claude: files are scratch files, the app is driven by keys.
mod fake;

use cockpit_tui::panel::ask::{self, AskCode};
use std::path::{Path, PathBuf};

/// A scratch dir under the temp dir, removed on drop.
struct Dir(PathBuf);

impl Dir {
    /// Every test here that reaches the product builds one first, so this is
    /// where the binary takes its one environment (#957): the developer's HOME,
    /// prompt overrides and COCKPIT_PANEL_MODEL answer no test.
    fn new(tag: &str) -> Dir {
        fake::fixed_env();
        let d = std::env::temp_dir().join(format!("cockpit-panel-ask-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d.canonicalize().unwrap())
    }

    fn file(&self, rel: &str, body: &str) -> PathBuf {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, body).unwrap();
        p
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn lines(n: usize) -> String {
    (1..=n).map(|i| format!("l{i}\n")).collect()
}

/// A repo: a `.git` beside `src/x.rs`.
fn repo(tag: &str, body: &str) -> (Dir, PathBuf) {
    let d = Dir::new(tag);
    std::fs::create_dir_all(d.0.join(".git")).unwrap();
    let f = d.file("src/x.rs", body);
    (d, f)
}

// ---------------------------------------------------------------- the lines

// ---------------------------------------------------------------- the envelope

use cockpit_tui::panel::app::{App, InputKind, View};
use cockpit_tui::panel::capture::Capture;
use cockpit_tui::panel::envelope::{Flow, Role, Turn, build_parts};
use cockpit_tui::panel::route::route;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn turn(t: &str) -> Vec<Turn> {
    vec![Turn {
        role: Role::User,
        text: t.into(),
    }]
}

// ---------------------------------------------------------------- the panel

fn key(a: &mut App, code: KeyCode) {
    a.key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn typ(a: &mut App, s: &str) {
    for c in s.chars() {
        key(a, KeyCode::Char(c));
    }
}

fn opened(tag: &str) -> (Dir, App) {
    let (d, f) = repo(tag, &lines(10));
    let mut a = App::new("%3", Capture::default());
    a.ask_open(ask::load(&f, 3, 5).unwrap());
    (d, a)
}

// ---------------------------------------------------------------- the arguments

use cockpit_tui::panel::{Start, start_args};

fn args(s: &[&str]) -> Vec<String> {
    s.iter().map(|x| x.to_string()).collect()
}

// ------------------------------------------------- review-464: floor, redaction, cut

/// A scratch home holding `rel`, and the file.
fn in_home(d: &Dir, rel: &str) -> (PathBuf, PathBuf) {
    let home = d.0.join("home");
    std::fs::create_dir_all(&home).unwrap();
    (home.clone(), d.file(&format!("home/{rel}"), &lines(3)))
}

/// Redaction runs on each line before any cut: a key straddling the cut never
/// goes out as a prefix too short to match.
#[test]
fn a_key_at_the_cut_is_hidden_whole() {
    let key = format!("sk-ant-{}", "A".repeat(60));
    let line = format!("{} {key}", "x".repeat(ask::MAX_BYTES - 12));
    let (_d, f) = repo("keycut", &format!("{line}\n"));
    let a = ask::load(&f, 1, 1).unwrap();
    assert!(!a.code.contains("sk-ant"), "a key prefix went out");
    assert!(a.hidden >= 1);
}
