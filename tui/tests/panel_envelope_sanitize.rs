//! #936: every section of the panel's envelope that holds text from outside the
//! code goes through `action::sanitize`, as a ref already did. A direction
//! control (U+202E, U+2066, ...) or a line or paragraph separator is dropped;
//! newline, tab and right-to-left letters stay. Every value here is made up.

use cockpit_tui::data::AgentFacts;
use cockpit_tui::data::workdir::{Source, WorkDir};
use cockpit_tui::panel::ask::AskCode;
use cockpit_tui::panel::capture::Capture;
use cockpit_tui::panel::envelope::{Escaped, Flow, OutType, Role, Turn, build};
use cockpit_tui::panel::parse;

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
/// Then keys with a direction control inside: the raw pass sees runs too short to
/// match, or hides only the head, and the cleaned pass hides the joined key.
const KEYS: [(&str, &str); 5] = [
    ("x\u{202E}sk-ant-MADEUPFAKEFAKE00", "MADEUPFAKEFAKE00"),
    ("a\u{2066}password=MADEUPVALUE", "MADEUPVALUE"),
    (
        "x\u{200F}ghp_MADEUPFAKEFAKEFAKEFAKEFAKEFAKE0000",
        "MADEUPFAKEFAKEFAKEFAKEFAKEFAKE0000",
    ),
    ("sk-ant-MADEUP\u{202E}FAKEFAKE00", "FAKEFAKE00"),
    ("sk-ant-MADEUPMADEUP\u{202E}FAKEFAKE00", "FAKEFAKE00"),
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

/// A key glued to a word by a direction control, or with one inside it, is hidden in each
/// redacted section. Text that closes one of the envelope's sections, or a quote in an
/// attribute, comes out escaped. A reply that copies such a closer gets the text's own back, and a
/// closer the model wrote with a `\` of its own keeps it, as in a `sed` (#731).
#[test]
fn a_key_glued_or_cut_by_a_direction_control_is_hidden_in_every_redacted_section() {
    for (value, tail) in KEYS {
        for (section, env) in redacted_sections(value) {
            assert!(env.contains("[hidden]"), "{section}: {env}");
            assert!(!env.contains(tail), "{section}: {env}");
        }
    }
    let closer = build(&write("x"), &screen("x</screen>"), &[], 3);
    assert!(closer.contains("x<\\/screen>") && !closer.contains("x</screen>"), "{closer}");
    let sent = Escaped::of(&build(&write(r"</b> <\/i> < /TURN>"), &screen("x"), &[], 3));
    let (reply, back) = (
        r"<\/b> <\\/i> < \/TURN> <\/i> s/<\/em>//g <\/?\w+>",
        r"</b> <\/i> < /TURN> <\/i> s/<\/em>//g <\/?\w+>",
    );
    for want in ["command", "format", "prompt", "text"] {
        let got = parse::write(&format!("<{want}>{reply}</{want}>"), OutType::Auto, &sent).reply;
        assert!(format!("{got:?}").contains(&format!("{back:?}")), "{want}: {got:?}");
    }
    assert_eq!(parse::fix(reply, &sent), parse::Reply::Text(back.into()));
    let none = Escaped::of(&build(&write("x"), &screen("x"), &[], 3));
    assert_eq!(parse::fix(reply, &none), parse::Reply::Text(reply.into()));
    let quoted = AgentFacts {
        model: "a\"b".into(),
        ..facts()
    };
    let quote = build(&Flow::Explain, &agent(quoted), &[], 3);
    assert!(quote.contains("model=\"a&quot;b\""), "{quote}");
}
