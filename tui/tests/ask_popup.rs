//! The ask popup (#1506): what `a` opens, the picks, the check step, NO_COLOR and the
//! goldens. No tmux, no clock: every ask is a literal. COCKPIT_BLESS=1 cargo test rewrites
//! the goldens.
use cockpit_tui::ask::model::{Ask, Choice, Question};
use cockpit_tui::ask::popup::{Popup, Step};
use cockpit_tui::backend::WideCellBackend;
use cockpit_tui::board::{self, AskGo};
use cockpit_tui::data::Pane;
use cockpit_tui::theme::{Glyphs, Theme};
use crossterm::event::KeyCode;
use ratatui::Terminal;
use ratatui::backend::{Backend, TestBackend};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

fn golden(name: &str, got: &str) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");
    let path = format!("{dir}/{name}.txt");
    if std::env::var("COCKPIT_BLESS").as_deref() == Ok("1") {
        std::fs::write(&path, got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing golden {path}; run COCKPIT_BLESS=1 cargo test"));
    assert_eq!(want, got, "\n{name} changed:\n--- want ---\n{want}\n--- got ---\n{got}");
}

fn buffer(w: u16, h: u16, th: &Theme, p: &Popup) -> Buffer {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| p.render(f, f.area(), th)).unwrap();
    t.backend().buffer().clone()
}

fn draw(w: u16, h: u16, th: &Theme, p: &Popup) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| p.render(f, f.area(), th)).unwrap();
    t.backend().to_string()
}

fn choice(label: &str, description: &str) -> Choice {
    Choice {
        label: label.into(),
        description: description.into(),
        preview: None,
    }
}

/// Three questions: a single-select, a multi-select, and a single-select of two options.
fn ask(use_id: &str) -> Ask {
    Ask {
        use_id: use_id.into(),
        questions: vec![
            Question {
                text: "Merge the lane's PR now?".into(),
                header: "Merge".into(),
                multi: false,
                options: vec![
                    choice("Merge", "squash-merge it at the head"),
                    choice("Wait", "hold until CI is green"),
                    choice("Close", "close the PR unmerged"),
                ],
            },
            Question {
                text: "Which checks run first?".into(),
                header: "Checks".into(),
                multi: true,
                options: vec![
                    choice("Lint", "clippy and rustfmt"),
                    choice("Unit", "the unit tests"),
                    choice("Suite", "the whole suite"),
                ],
            },
            Question {
                text: "Where does the note go?".into(),
                header: "Note".into(),
                multi: false,
                options: vec![choice("PR", "a comment on the PR"), choice("Issue", "a comment on the issue")],
            },
        ],
    }
}

fn agent(state: &str, ask: Option<Ask>) -> Pane {
    Pane {
        id: "%7".into(),
        wher: "work:2".into(),
        state: state.into(),
        cmd: "claude".into(),
        ask,
        ..Default::default()
    }
}

const AREA: Rect = Rect::new(0, 0, 80, 24);

fn keys(p: &mut Popup, ks: &[KeyCode]) {
    for &k in ks {
        assert_eq!(p.key(&Theme::fixed(), k, AREA), Step::Stay, "{k:?}");
    }
}

/// T1: `a` on a ▲ whose snapshot holds its open ask opens the popup on that ask.
#[test]
fn a_on_a_waiting_ask_opens_the_popup() {
    let p = agent("needs-input", Some(ask("toolu_01")));
    assert_eq!(board::ask_go(&p), AskGo::Popup(&ask("toolu_01")));
}

/// T2: `a` on a ▲ with no open ask (a tool's permission prompt) still jumps, and on an agent
/// not waiting, or an ended one, it gives the note.
#[test]
fn a_on_a_permission_prompt_still_jumps_and_elsewhere_notes() {
    assert_eq!(board::ask_go(&agent("needs-input", None)), AskGo::Jump);
    assert_eq!(board::ask_go(&agent("running", Some(ask("toolu_01")))), AskGo::NotWaiting);
    let ended = Pane {
        ended: true,
        ..agent("needs-input", Some(ask("toolu_01")))
    };
    assert_eq!(board::ask_go(&ended), AskGo::NotWaiting);
}

/// T3 (#1506's red row): no option starts selected, and no pick mark is drawn.
#[test]
fn no_option_starts_selected() {
    let mut p = Popup::open(ask("toolu_01"));
    assert!(p.picks.iter().all(Vec::is_empty), "{:?}", p.picks);
    for step in 0..3 {
        let s = draw(80, 24, &Theme::fixed(), &p);
        assert!(!s.contains("[x]") && !s.contains("(x)"), "question {step} shows a pick:\n{s}");
        keys(&mut p, &[KeyCode::Tab]);
    }
}

/// T4 (#1506's red row): the check step lists every question by its digit, each not answered
/// until it has a pick, which it then shows.
#[test]
fn the_check_step_lists_every_question() {
    let mut p = Popup::open(ask("toolu_01"));
    keys(&mut p, &[KeyCode::Char('c')]);
    assert_eq!(p.step, 3);
    let s = draw(80, 24, &Theme::fixed(), &p);
    for row in ["1 Merge: — not answered", "2 Checks: — not answered", "3 Note: — not answered"] {
        assert!(s.contains(row), "no {row:?}:\n{s}");
    }
    keys(&mut p, &[KeyCode::Char('2'), KeyCode::Down, KeyCode::Char(' '), KeyCode::Char('c')]);
    let s = draw(80, 24, &Theme::fixed(), &p);
    assert!(s.contains("2 Checks: Unit"), "the pick is on its row:\n{s}");
    assert_eq!(s.matches("not answered").count(), 2, "{s}");
}

/// T5: on the check step a digit goes back to its question; elsewhere, or past the last
/// question, it does nothing.
#[test]
fn a_change_key_returns_to_its_question() {
    let mut p = Popup::open(ask("toolu_01"));
    keys(&mut p, &[KeyCode::Char('c'), KeyCode::Char('2')]);
    assert_eq!(p.step, 1);
    keys(&mut p, &[KeyCode::Char('3')]);
    assert_eq!(p.step, 1, "a digit on a question changes nothing");
    keys(&mut p, &[KeyCode::Char('c'), KeyCode::Char('9')]);
    assert_eq!(p.step, 3, "no ninth question");
    keys(&mut p, &[KeyCode::Char('3')]);
    assert_eq!(p.step, 2);
    keys(&mut p, &[KeyCode::Right, KeyCode::Right]);
    assert_eq!(p.step, 3, "→ past the last question is the check, and stops there");
    keys(&mut p, &[KeyCode::BackTab, KeyCode::Left, KeyCode::Left, KeyCode::Left]);
    assert_eq!(p.step, 0, "← stops at the first question");
}

/// ↵ jumps to the pane; esc and q close the popup.
#[test]
fn enter_jumps_and_esc_or_q_closes() {
    let th = Theme::fixed();
    let mut p = Popup::open(ask("toolu_01"));
    assert_eq!(p.key(&th, KeyCode::Enter, AREA), Step::Jump);
    assert_eq!(p.key(&th, KeyCode::Esc, AREA), Step::Close);
    assert_eq!(p.key(&th, KeyCode::Char('q'), AREA), Step::Close);
}

/// Every SGR parameter that sets a colour: 30-38 and 40-48, and the bright 90-97 and 100-107.
/// 39 and 49, the default colours, are no colour: ratatui's draw ends with them.
fn colour_sets(bytes: &[u8]) -> Vec<String> {
    let s = String::from_utf8_lossy(bytes);
    let mut out = vec![];
    for seq in s.split("\x1b[").skip(1) {
        let Some(end) = seq.find(|c: char| ('\x40'..='\x7e').contains(&c)) else {
            continue;
        };
        if !seq[end..].starts_with('m') {
            continue;
        }
        for n in seq[..end].split(';').filter_map(|n| n.parse::<u16>().ok()) {
            if matches!(n, 30..=38 | 40..=48 | 90..=97 | 100..=107) {
                out.push(format!("\\x1b[{}m", &seq[..end]));
            }
        }
    }
    out
}

/// T7 (#1506's red row): under NO_COLOR every cell keeps the default colours, and the bytes
/// the board's backend writes set no colour, on a question with a pick and on the check step.
#[test]
fn under_no_color_no_colour_escape_is_written() {
    let th = Theme::no_color();
    let mut p = Popup::open(ask("toolu_01"));
    keys(&mut p, &[KeyCode::Down, KeyCode::Char(' ')]);
    let picked = buffer(80, 24, &th, &p);
    keys(&mut p, &[KeyCode::Char('c')]);
    for (what, buf) in [("a question", picked), ("the check", buffer(80, 24, &th, &p))] {
        for c in &buf.content {
            assert_eq!((c.fg, c.bg), (Color::Reset, Color::Reset), "{what}: {:?} is coloured", c.symbol());
        }
        let mut bytes: Vec<u8> = Vec::new();
        let w = usize::from(buf.area.width);
        let cells = buf.content.iter().enumerate().map(|(i, c)| ((i % w) as u16, (i / w) as u16, c));
        WideCellBackend::new(&mut bytes).draw(cells).unwrap();
        assert_eq!(colour_sets(&bytes), Vec::<String>::new(), "{what}");
    }
    // the check itself: a theme with colour writes them
    let mut bytes: Vec<u8> = Vec::new();
    let buf = buffer(80, 24, &Theme::fixed(), &p);
    let w = usize::from(buf.area.width);
    let cells = buf.content.iter().enumerate().map(|(i, c)| ((i % w) as u16, (i / w) as u16, c));
    WideCellBackend::new(&mut bytes).draw(cells).unwrap();
    assert!(!colour_sets(&bytes).is_empty(), "the scan finds no colour in a coloured theme");
}

/// T9: the popup at 60, 80 and 120 columns, in the ascii tier, and the check step. The cursor is
/// on the second option of the multi-select question, with the first picked.
#[test]
fn goldens() {
    let mut p = Popup::open(ask("toolu_01"));
    keys(&mut p, &[KeyCode::Tab, KeyCode::Char(' '), KeyCode::Down]);
    for w in [60, 80, 120] {
        golden(&format!("ask-popup-{w}"), &draw(w, 20, &Theme::fixed(), &p));
    }
    let ascii = Theme {
        g: Glyphs::ascii(),
        ..Theme::fixed()
    };
    golden("ask-popup-ascii", &draw(80, 20, &ascii, &p));
    keys(&mut p, &[KeyCode::Char('c')]);
    golden("ask-popup-check", &draw(80, 20, &Theme::fixed(), &p));
}
