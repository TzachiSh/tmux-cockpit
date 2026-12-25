//! The pure halves of the panel: redaction, the envelope, routing, examples and
//! the session sniff. No test here sets a variable of its own; panel_env.rs
//! does. The binary takes one fixed environment instead (#957).
#[allow(dead_code)] // for its fixed environment only, not write_exec
mod fake;

use cockpit_tui::data::AgentFacts;
use cockpit_tui::panel::ask::AskCode;
use cockpit_tui::panel::capture::{Capture, Session, session_state, window_kind};
use cockpit_tui::panel::envelope::{Flow, OutType, Role, Turn, build, build_counted, build_parts, esc, unesc};
use cockpit_tui::panel::prompts::{Ctx, WRITE_EXAMPLES, examples, render};
use cockpit_tui::panel::redact::redact;
use cockpit_tui::panel::route::{Route, model_argv};

fn hid(s: &str) -> String {
    redact(s).0
}

#[test]
fn a_private_key_block_goes_whole_even_when_cut_off() {
    let pem = "a\n-----BEGIN RSA PRIVATE KEY-----\nMIIx\nabc\n-----END RSA PRIVATE KEY-----\nb";
    assert_eq!(redact(pem), ("a\n[hidden]\nb".into(), 1));
    assert_eq!(hid("x -----BEGIN PRIVATE KEY-----\nMIIx"), "x [hidden]");
    assert_eq!(hid("-----BEGIN PUBLIC KEY-----\nMIIx"), "-----BEGIN PUBLIC KEY-----\nMIIx");
}

#[test]
fn each_token_shape_is_hidden() {
    let cases = [
        ("k sk-ant-api03-abcdefghij end", "k [hidden] end"),
        ("sk-abcdefghijklmnopqrst1", "[hidden]"),
        ("ghp_abcdefghijABCDEFGHIJ12", "[hidden]"),
        ("github_pat_11AAAAAAA_bbbbbbbbbbbbbbbb", "[hidden]"),
        ("id AKIAABCDEFGHIJKLMNOP.", "id [hidden]."),
        ("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.abcd", "[hidden]"),
        ("xoxb-1234567890-abc", "[hidden]"),
        ("abcdefghij-abcdefghijklmnopqrstuv", "[hidden]"),
    ];
    for (input, want) in cases {
        assert_eq!(redact(input), (want.to_string(), 1), "{input}");
    }
}

fn cap(name: &str, cmd: &str, screen: &str) -> Capture {
    Capture {
        name: name.into(),
        cmd: cmd.into(),
        path: "/home/u".into(),
        screen: screen.into(),
        ..Default::default()
    }
}

fn with_repo(repo: &str) -> Capture {
    Capture {
        repo: repo.into(),
        ..cap("w", "bash", "$ git log")
    }
}

const WRITE: Flow = Flow::Write {
    draft: String::new(),
    out: OutType::Auto,
};

/// An Ask about line 1 of `path`.
fn ask_about(path: &str) -> Flow {
    Flow::Ask(AskCode {
        at: format!("{path}:1-1"),
        path: path.into(),
        repo: "/r".into(),
        code: "1 fn x() {}".into(),
        hidden: 0,
        asked: (1, 1),
        shown: (1, 1),
        cut: false,
    })
}

const FIX: Flow = Flow::Fix { draft: String::new() };

/// #932: the first line starting with `start` in the envelope `flow` builds on `c`.
fn line_of(flow: &Flow, c: &Capture, start: &str) -> Option<String> {
    let got = build(flow, c, &[], 3);
    got.lines().find(|l| l.starts_with(start)).map(str::to_string)
}

/// The product's `route`, under the binary's one environment (#957): an
/// exported COCKPIT_PANEL_MODEL beats every choice a test here compares.
fn route(flow: &Flow, choice: &str) -> Route {
    fake::fixed_env();
    cockpit_tui::panel::route::route(flow, choice)
}

fn r(model: &str, why: &str, suggest: Option<(&str, &str)>) -> Route {
    Route {
        model: model.into(),
        why: why.into(),
        suggest: suggest.map(|(a, b)| (a.into(), b.into())),
    }
}

fn picked(ctx: Ctx) -> Vec<&'static str> {
    let block = examples(WRITE_EXAMPLES, &ctx);
    assert!(
        block.starts_with("<examples>\n<example>") && block.ends_with("</example>\n</examples>"),
        "{block}"
    );
    assert!(
        !block.contains(" core=") && !block.contains("<!--"),
        "attributes and the comment are never sent"
    );
    let ids = [
        ("crash", "fix this crash"),
        ("investigate", "check why tmux"),
        ("plan", "help me plan"),
        ("math", "solve 3x+5"),
        ("message", "tell the team"),
        ("json", "json for user"),
        ("which-file", "change the timeout there"),
        ("unclear", "make claude faster"),
        ("no-expected", "the export is broken"),
        ("command", "the 10 biggest files"),
        ("steps", "set up an ssh key"),
        ("bare-ref", "rename the --dry flag"),
    ];
    assert_eq!(block.matches("<example>").count(), 9);
    ids.iter().filter(|(_, needle)| block.contains(needle)).map(|(id, _)| *id).collect()
}

/// Each example's reply, parsed the way the panel parses a write (#503).
fn example_replies() -> Vec<cockpit_tui::panel::parse::Reply> {
    use cockpit_tui::panel::parse;
    let replies: Vec<&str> = WRITE_EXAMPLES.split("<reply>").skip(1).collect();
    assert!(replies.len() >= 10, "the pool has its examples: {}", replies.len());
    let body = |r: &str| r.split("</reply>").next().unwrap_or("").to_string();
    replies.iter().map(|r| parse::write(&body(r), OutType::Auto).reply).collect()
}
