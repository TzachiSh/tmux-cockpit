//! #966: a read dir's name goes into the system prompt (`Profile::where_note`)
//! and to `--add-dir` whole, and a redacted name would name no folder. So a
//! folder that `redact::redact_clean` would hide part of is never read: `^R`
//! refuses it and the write runs on the screen alone, an Ask on a repo under
//! it is refused, and no claude starts on it. Each line names the folder as
//! redacted. Every key here is made up.
mod fake;

use cockpit_tui::data::workdir::WorkDir;
use cockpit_tui::panel::app::{App, Level, Tile, View};
use cockpit_tui::panel::ask;
use cockpit_tui::panel::capture::{Capture, window_kind};
use cockpit_tui::panel::envelope::{Flow, OutType};
use cockpit_tui::panel::prompts::{self, Ctx};
use cockpit_tui::panel::request::{Call, Effort, Fail, Profile, Request, read_dir_ok, secret_dir};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What the refusal says after the folder's redacted name.
const WHY: &str = concat!(
    "holds what looks like a secret, and the call would send its name; ",
    "rename the folder to read it"
);

/// A made-up key as a folder's whole name.
const PLAIN: &str = "/u/deploy-sk-ant-MADEUPFAKEFAKE00";
/// The key in a parent folder of the one read.
const PARENT: &str = "/u/deploy-sk-ant-MADEUPFAKEFAKE00/app";
/// The key behind U+2066, the only boundary before it.
const GLUED: &str = "/u/w\u{2066}sk-ant-MADEUPFAKEFAKE00";
/// The key cut in two by U+202E: too short to match on either side.
const SPLIT: &str = "/u/sk-ant-MADEUP\u{202E}FAKEFAKE00";

/// Each folder form, and the name the user is shown for it.
const FORMS: [(&str, &str, &str); 4] = [
    ("plain", PLAIN, "/u/deploy-[hidden]"),
    ("parent", PARENT, "/u/deploy-[hidden]/app"),
    ("glued", GLUED, "/u/w[hidden]"),
    ("split", SPLIT, "/u/[hidden]"),
];

/// The refusal for a folder shown as `shown`.
fn refusal(shown: &str) -> String {
    format!("{shown:?} {WHY}")
}

fn app(path: &str) -> App {
    fake::fixed_env();
    let cap = Capture {
        name: "work".into(),
        cmd: "bash".into(),
        path: path.into(),
        work: WorkDir {
            dir: path.into(),
            ..Default::default()
        },
        screen: "$ ".into(),
        ..Default::default()
    };
    App::new("%3", cap)
}

fn ctrl(a: &mut App, c: char) {
    a.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
}

fn compose(a: &mut App) {
    let i = a.tiles().iter().position(|t| t.0 == Tile::Compose).unwrap();
    a.key(KeyEvent::from(KeyCode::Char(char::from(b'1' + i as u8))));
    assert_eq!(a.view, View::Compose);
}

fn write_flow() -> Flow {
    Flow::Write {
        draft: "fix it".into(),
        out: OutType::Auto,
    }
}

// ------------------------------------------------------------- the check

// ------------------------------------------------------------- a write

/// ^R on the folder: whether explore came on, and the note it left.
fn toggled(dir: &str) -> (bool, Option<(Level, String)>) {
    let mut a = app(dir);
    compose(&mut a);
    ctrl(&mut a, 'r');
    (a.explore, a.note.as_ref().map(|n| (n.level, n.text.clone())))
}

/// A toggle left on (a hidden panel, a test) still runs the plain write.
/// A write sent from `dir` with the toggle forced on: its profile, and whether
/// its system prompt is the plain write's.
fn forced(dir: &str) -> (Profile, bool) {
    let mut a = app(dir);
    compose(&mut a);
    a.explore = true;
    a.draft = "fix it".into();
    ctrl(&mut a, 's');
    let ctx = Ctx {
        out: OutType::Auto,
        window: window_kind("bash", false),
        ..Ctx::default()
    };
    (a.profile_for(&write_flow()), a.request_parts().unwrap().0 == prompts::write(&ctx))
}

// ------------------------------------------------------------- the call

/// The check `start` runs: whatever profile names such a folder (a resumed
/// Ask's), no claude starts. The fake leaves a file when it runs.
#[test]
fn no_claude_starts_on_a_secret_read_dir() {
    let name = format!("cockpit-966-call-{}", std::process::id());
    let d = fake::Scratch::fresh(std::env::temp_dir().join(name));
    let claude = d.join("claude");
    fake::write_exec(&claude, &format!("#!/bin/sh\n: > '{}'\necho ok\n", d.join("ran").display()));
    let call = Call {
        claude: claude.display().to_string(),
        timeout: Duration::from_secs(30),
        dir: Some(d.join("cache")),
        effort: Effort::Medium,
    };
    let p = Profile::read_only(PathBuf::from(PLAIN), true, 0.25, Duration::from_secs(30));
    // a refusal is sent before spawn_with returns, so the first poll holds it
    let mut req = Request::spawn_with(&call, &p, "SYS", "p", "default");
    assert_eq!(req.poll(), Some(Err(Fail::Failed(refusal("/u/deploy-[hidden]")))));
    assert!(!d.join("ran").exists(), "a claude ran");
}

// ------------------------------------------------------------- an Ask

/// A repo whose folder's name is `name`, under the temp dir, holding `src/x.rs`.
fn repo(name: &str) -> (fake::Scratch, PathBuf) {
    fake::fixed_env();
    let top = std::env::temp_dir().canonicalize().unwrap();
    let d = fake::Scratch::fresh(top.join(format!("{name}{}", std::process::id())));
    std::fs::create_dir_all(d.join(".git")).unwrap();
    std::fs::create_dir_all(d.join("src")).unwrap();
    let f = d.join("src/x.rs");
    std::fs::write(&f, "a\nb\n").unwrap();
    (d, f)
}
