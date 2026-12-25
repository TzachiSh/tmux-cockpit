//! #936: every section of the panel's envelope that holds text from outside the
//! code goes through `action::sanitize`, as a ref already did. A direction
//! control (U+202E, U+2066, ...) or a line or paragraph separator is dropped;
//! newline, tab and right-to-left letters stay. Every value here is made up.
mod fake;

use cockpit_tui::panel::action;
use cockpit_tui::panel::app::App;
use cockpit_tui::panel::ask::{self, AskCode};
use cockpit_tui::panel::capture::Capture;
use cockpit_tui::panel::envelope::{Flow, OutType, Role, Turn, build, build_parts};
use std::path::PathBuf;

/// A capture with `screen` and `repo`, and the window's name, command and path.
fn cap(name: &str, cmd: &str, path: &str, screen: &str, repo: &str) -> Capture {
    Capture {
        name: name.into(),
        cmd: cmd.into(),
        path: path.into(),
        screen: screen.into(),
        repo: repo.into(),
        ..Default::default()
    }
}

fn screen(s: &str) -> Capture {
    cap("w", "bash", "/home/u", s, "")
}

fn write(draft: &str) -> Flow {
    Flow::Write {
        draft: draft.into(),
        out: OutType::Auto,
    }
}

fn fix(draft: &str) -> Flow {
    Flow::Fix { draft: draft.into() }
}

fn turn(text: &str) -> [Turn; 1] {
    [Turn {
        role: Role::User,
        text: text.into(),
    }]
}

/// An Ask whose code is `code`, as a state file or `ask::load` hands it over.
fn ask_with(code: &str) -> Flow {
    Flow::Ask(AskCode {
        at: "src/x.rs:1-1".into(),
        path: "src/x.rs".into(),
        repo: "/r".into(),
        code: code.into(),
        hidden: 0,
        asked: (1, 1),
        shown: (1, 1),
        cut: false,
    })
}

/// The text from the end of the first tag opening with `open` to `close`, one
/// newline trimmed at each end, as the block forms write it.
fn body(env: &str, open: &str, close: &str) -> String {
    let at = env.find(open).unwrap_or_else(|| panic!("no {open} in {env}"));
    let from = at + env[at..].find('>').unwrap() + 1;
    let to = from + env[from..].find(close).unwrap_or_else(|| panic!("no {close} in {env}"));
    let b = &env[from..to];
    let b = b.strip_prefix('\n').unwrap_or(b);
    b.strip_suffix('\n').unwrap_or(b).to_string()
}

/// The text after the first `start` up to the next `end`.
fn between(env: &str, start: &str, end: &str) -> String {
    let from = env.find(start).unwrap_or_else(|| panic!("no {start} in {env}")) + start.len();
    env[from..from + env[from..].find(end).unwrap()].to_string()
}

// ------------------------------------------------------- one test per section

/// A scratch repo under the temp dir holding `src/x.rs`, removed on drop.
struct Repo(PathBuf);

impl Repo {
    fn new(tag: &str, body: &str) -> (Repo, PathBuf) {
        let name = format!("cockpit-panel-envelope-sanitize-{tag}-{}", std::process::id());
        let d = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::create_dir_all(d.join("src")).unwrap();
        let f = d.join("src/x.rs");
        std::fs::write(&f, body).unwrap();
        (Repo(d), f)
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ------------------------- redact, clean, redact again (split and glued keys)

/// A made-up key with a direction control inside: redact alone stops at it and
/// sees a run too short to be a key, so the halves would go out joined.
const SPLIT: &str = "sk-ant-MADEUP\u{202E}FAKEFAKE00";

/// Made-up keys behind a word and a direction control: the control is the word
/// boundary each matcher needs, so cleaning alone would glue the key to the word.
const GLUED: [(&str, &str); 3] = [
    ("x\u{202E}sk-ant-MADEUPFAKEFAKE00", "MADEUPFAKEFAKE00"),
    ("a\u{2066}password=MADEUPVALUE", "MADEUPVALUE"),
    (
        "x\u{200F}ghp_MADEUPFAKEFAKEFAKEFAKEFAKEFAKE0000",
        "MADEUPFAKEFAKEFAKEFAKEFAKEFAKE0000",
    ),
];

/// The envelope of `value` in each redacted section, named.
fn redacted_sections(value: &str) -> [(&'static str, String); 4] {
    [
        ("screen", build(&write("x"), &screen(value), &[], 3)),
        ("repo", build(&write("x"), &cap("w", "b", "/p", "", value), &[], 3)),
        ("turn", build(&Flow::Explain, &screen(""), &turn(value), 3)),
        (
            "state-file ask code",
            build(&ask_with(&format!("1 {value}")), &Capture::default(), &[], 3),
        ),
    ]
}

#[test]
fn a_key_glued_to_a_word_by_a_direction_control_is_hidden_in_every_redacted_section() {
    for (value, tail) in GLUED {
        for (section, env) in redacted_sections(value) {
            assert!(env.contains("[hidden]"), "{section}: {env}");
            assert!(!env.contains(tail), "{section}: {env}");
        }
    }
}

/// Made-up keys split after the matcher's minimum run: the raw pass hides the
/// head, the cleaning glues `[hidden]` to the tail, and the tail has no prefix.
const LATE: [(&str, &str); 3] = [
    ("sk-ant-MADEUPMADEUP\u{202E}FAKEFAKE00", "sk-ant-"),
    ("ghp_MADEUPMADEUPMADEUPMADE\u{2066}FAKEFAKE00", "ghp_"),
    ("sk-ant-MADEUPMADEUP\u{202E}FAKE\u{2066}FAKE00", "two controls"),
];

// ------------------------------------------------------------ what stays

/// Each section's text as the envelope carries it, for the input `s`.
fn every_section(s: &str) -> Vec<(&'static str, String)> {
    let w = |c: Capture| build(&write("x"), &c, &[], 3);
    let turns = turn(s);
    vec![
        ("screen", body(&w(screen(s)), "<screen", "</screen>")),
        ("name", between(&w(cap(s, "b", "/p", "", "")), "<window>", " · b · /p")),
        ("command", between(&w(cap("n", s, "/p", "", "")), "<window>n · ", " · /p")),
        ("path", between(&w(cap("n", "b", s, "", "")), "<window>n · b · ", "</window>")),
        ("repo", body(&w(cap("n", "b", "/p", "", s)), "<repo>", "</repo>")),
        ("request", body(&build(&write(s), &screen(""), &[], 3), "<request>", "</request>")),
        ("text", body(&build(&fix(s), &screen(""), &[], 3), "<text>", "</text>")),
        (
            "turn",
            body(&build(&Flow::Explain, &screen(""), &turns, 3), "<turn role=\"user\"", "</turn>"),
        ),
        ("code", body(&build(&ask_with(s), &Capture::default(), &[], 3), "<code", "</code>")),
    ]
}

// ------------------------------------------- a restored Ask's path (review of #954)

/// A hidden panel's state file, written then read back for `%3`: why it was
/// refused, or `None` when it was not.
fn refused(dir: &std::path::Path, body: &str) -> Option<String> {
    let p = dir.join("state");
    let _ = std::fs::remove_file(&p);
    std::fs::write(&p, body).unwrap();
    action::read_hidden(&p, "%3", 0).err()
}

/// What a restored Ask with such a path or repo is refused with.
const ASK_REFUSED: &str = "the ask's path or repo has a control, bidi or separator character";
