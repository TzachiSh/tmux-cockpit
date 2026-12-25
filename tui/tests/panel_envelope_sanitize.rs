//! #936: every section of the panel's envelope that holds text from outside the
//! code goes through `action::sanitize`, as a ref already did. A direction
//! control (U+202E, U+2066, ...) or a line or paragraph separator is dropped;
//! newline, tab and right-to-left letters stay. Every value here is made up.

use cockpit_tui::data::AgentFacts;
use cockpit_tui::data::workdir::{Source, WorkDir};
use cockpit_tui::panel::ask::AskCode;
use cockpit_tui::panel::capture::Capture;
use cockpit_tui::panel::envelope::{Flow, OutType, Role, Turn, build};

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

// ------------------------- redact, clean, redact again (split and glued keys)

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

/// A window at `/p` whose work folder is `dir`, from the session.
fn work(dir: &str) -> Capture {
    Capture {
        work: WorkDir {
            dir: dir.into(),
            source: Source::Session,
            cwd: "/p".into(),
            recent: vec![],
        },
        ..cap("w", "b", "/p", "", "")
    }
}

/// An agent's window whose board facts are `facts`.
fn agent(facts: AgentFacts) -> Capture {
    Capture {
        agent: Some(facts),
        ..screen("")
    }
}

/// The board's facts of a running agent, every text empty.
fn facts() -> AgentFacts {
    AgentFacts {
        state: "running".into(),
        doing: String::new(),
        asked: String::new(),
        model: String::new(),
    }
}

/// The envelope of `value` in each redacted section, named: the screen, the repo block, a turn,
/// an ask's code, the window's name, its path, its work folder, the agent's model and its text.
fn redacted_sections(value: &str) -> [(&'static str, String); 9] {
    [
        ("screen", build(&write("x"), &screen(value), &[], 3)),
        ("repo", build(&write("x"), &cap("w", "b", "/p", "", value), &[], 3)),
        ("turn", build(&Flow::Explain, &screen(""), &turn(value), 3)),
        (
            "state-file ask code",
            build(&ask_with(&format!("1 {value}")), &Capture::default(), &[], 3),
        ),
        ("window name", build(&write("x"), &cap(value, "b", "/p", "", ""), &[], 3)),
        ("path", build(&write("x"), &cap("w", "b", value, "", ""), &[], 3)),
        ("work folder", build(&write("x"), &work(value), &[], 3)),
        (
            "model",
            build(
                &Flow::Explain,
                &agent(AgentFacts {
                    model: value.into(),
                    ..facts()
                }),
                &[],
                3,
            ),
        ),
        (
            "agent text",
            build(
                &Flow::Explain,
                &agent(AgentFacts {
                    asked: value.into(),
                    ..facts()
                }),
                &[],
                3,
            ),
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
