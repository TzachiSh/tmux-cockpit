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
use std::collections::HashSet;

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

/// One question of `options`, headed `header`.
fn one(header: &str, text: &str, options: Vec<Choice>) -> Question {
    Question {
        text: text.into(),
        header: header.into(),
        multi: false,
        options,
    }
}

/// `n` words, `word01` on, as one description.
fn words(n: usize) -> String {
    (1..=n).map(|i| format!("word{i:02}")).collect::<Vec<_>>().join(" ")
}

/// #2669 finding 1: a description longer than the room beside its label is drawn whole, wrapped
/// under the label, at 80 columns and at 45, where the old gloss was cut or not drawn at all.
#[test]
fn a_long_description_shows_whole_at_80_and_45_columns() {
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(
            "Merge",
            "Merge the lane's PR now?",
            vec![
                choice("Merge", &format!("squash-merge it at the head, then {}", words(12))),
                choice("Wait", "hold until CI is green"),
            ],
        )],
    };
    let p = Popup::open(a);
    for w in [80, 45] {
        let s = draw(w, 20, &Theme::fixed(), &p);
        for word in ["squash-merge", "word12", "hold until CI is green"] {
            assert!(s.contains(word), "{w} columns: no {word:?}:\n{s}");
        }
        golden(&format!("ask-popup-long-{w}"), &s);
    }
}

/// #2669 finding 1: an option taller than the popup scrolls a line per ↓ until its last line
/// shows, and only the next ↓ moves the cursor; ↑ from the first option scrolls back up to the
/// question's first line.
#[test]
fn an_option_taller_than_the_popup_scrolls_before_the_cursor_moves() {
    let th = Theme::fixed();
    let area = Rect::new(0, 0, 60, 12);
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(
            "Pick",
            "Pick one of the two?",
            vec![choice("First", &words(60)), choice("Second", "the other one")],
        )],
    };
    let mut p = Popup::open(a);
    assert!(!draw(60, 12, &th, &p).contains("word60"), "the option fits after all");
    for _ in 0..20 {
        if draw(60, 12, &th, &p).contains("word60") {
            break;
        }
        assert_eq!(p.key(&th, KeyCode::Down, area), Step::Stay);
        assert_eq!(p.cur[0], 0, "↓ left the option before its last line showed");
    }
    let s = draw(60, 12, &th, &p);
    assert!(s.contains("word60"), "↓ never reached the option's last line:\n{s}");
    p.key(&th, KeyCode::Down, area);
    assert_eq!(p.cur[0], 1, "the ↓ after the last line moves the cursor");
    let s = draw(60, 12, &th, &p);
    assert!(s.contains("Second") && !s.contains("Pick one of the two?"), "{s}");
    for _ in 0..20 {
        p.key(&th, KeyCode::Up, area);
    }
    assert_eq!((p.cur[0], p.top[0]), (0, 0));
    let s = draw(60, 12, &th, &p);
    assert!(s.contains("Pick one of the two?"), "↑ never reached the question:\n{s}");
}

/// The ask of the tall-option rows: a short first option and a second of 60 words.
fn tall_second() -> Ask {
    Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(
            "Pick",
            "Pick one of the two?",
            vec![choice("First", "the short one"), choice("Second", &words(60))],
        )],
    }
}

/// #2669 review 2 finding 1: ↑ inside a tall option that is not the first scrolls it a line
/// before the cursor moves to the option above.
#[test]
fn up_inside_a_tall_second_option_scrolls_before_the_cursor_moves() {
    let th = Theme::fixed();
    let area = Rect::new(0, 0, 60, 12);
    let mut p = Popup::open(tall_second());
    assert_eq!(p.key(&th, KeyCode::Down, area), Step::Stay);
    assert_eq!(p.cur[0], 1);
    let s = draw(60, 12, &th, &p);
    assert!(s.contains("Second"), "a tall option below comes in at its start:\n{s}");
    for _ in 0..20 {
        if draw(60, 12, &th, &p).contains("word60") {
            break;
        }
        p.key(&th, KeyCode::Down, area);
        assert_eq!(p.cur[0], 1, "↓ left the option before its last line showed");
    }
    let t = p.top[0];
    assert!(
        t > 0 && draw(60, 12, &th, &p).contains("word60"),
        "↓ never reached the option's end"
    );
    p.key(&th, KeyCode::Up, area);
    assert_eq!((p.cur[0], p.top[0]), (1, t - 1), "↑ inside the option scrolls a line");
}

/// #2669 review 2 finding 1: ↓ and ↑ on the check step scroll it a line. At 40x10 the step
/// line takes three rows, so five questions leave three rows for five; a taller area shows all.
#[test]
fn the_check_step_scrolls_a_line() {
    let th = Theme::fixed();
    let area = Rect::new(0, 0, 40, 10);
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: (1..=5)
            .map(|k| one(&format!("Header {k:05}"), "Which one?", vec![choice("Yes", ""), choice("No", "")]))
            .collect(),
    };
    let row = |k: usize| format!("{k} Header {k:05}:");
    let mut p = Popup::open(a);
    assert_eq!(p.key(&th, KeyCode::Char('c'), area), Step::Stay);
    let s = draw(40, 10, &th, &p);
    assert!(s.contains(&row(1)) && !s.contains(&row(5)), "the check fits after all:\n{s}");
    for _ in 0..5 {
        assert_eq!(p.key(&th, KeyCode::Down, area), Step::Stay);
    }
    let s = draw(40, 10, &th, &p);
    assert!(
        s.contains(&row(5)) && !s.contains(&row(1)),
        "↓ never showed the last question:\n{s}"
    );
    let s = draw(40, 24, &th, &p);
    assert!((1..=5).all(|k| s.contains(&row(k))), "a taller area shows every question:\n{s}");
    // the third ↑ is at the first line already
    for _ in 0..3 {
        p.key(&th, KeyCode::Up, area);
    }
    let s = draw(40, 10, &th, &p);
    assert!(s.contains(&row(1)), "↑ never brought the first question back:\n{s}");
}

/// #2669 review 2 finding 2: the draw keeps the cursor's option on screen after a resize, below
/// the view or above it, and ↑ goes on from what was drawn.
#[test]
fn the_cursors_option_stays_on_screen_after_a_resize() {
    let th = Theme::fixed();
    let names = ["Alpha", "Bravo", "Charlie", "Delta", "Echo"];
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(
            "Pick",
            "Pick one?",
            names.iter().map(|n| choice(n, &format!("the {} one", n.to_lowercase()))).collect(),
        )],
    };
    let mut p = Popup::open(a);
    keys(&mut p, &[KeyCode::Down; 4]);
    assert_eq!((p.cur[0], p.top[0]), (4, 0), "all five fit at 80x24");
    let s = draw(60, 12, &th, &p);
    assert!(s.contains("Echo"), "the cursor's option is off screen after the resize:\n{s}");
    let small = Rect::new(0, 0, 60, 12);
    p.key(&th, KeyCode::Down, small);
    assert_eq!((p.cur[0], p.top[0]), (4, 5), "↓ on the last option keeps the drawn top");
    p.key(&th, KeyCode::Up, small);
    assert_eq!((p.cur[0], p.top[0]), (3, 5), "↑ goes on from the drawn top");
    // a top kept from a layout where the option above it was in view
    p.cur[0] = 0;
    p.top[0] = usize::MAX;
    let s = draw(60, 12, &th, &p);
    assert!(s.contains("Alpha"), "the cursor's option above the view is not brought in:\n{s}");
}

/// #2669 review 2 finding 2: a tall option read mid-way keeps its line across a redraw, and the
/// next ↓ goes on from there.
#[test]
fn a_tall_option_read_mid_way_keeps_its_place() {
    let th = Theme::fixed();
    let area = Rect::new(0, 0, 60, 12);
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(
            "Pick",
            "Pick one of the two?",
            vec![choice("First", &words(60)), choice("Second", "the other one")],
        )],
    };
    let mut p = Popup::open(a);
    for _ in 0..3 {
        p.key(&th, KeyCode::Down, area);
    }
    assert_eq!((p.cur[0], p.top[0]), (0, 3));
    for _ in 0..2 {
        let s = draw(60, 12, &th, &p);
        assert!(!s.contains("First") && s.contains("word"), "the draw moved the option:\n{s}");
    }
    p.key(&th, KeyCode::Down, area);
    assert_eq!((p.cur[0], p.top[0]), (0, 4));
}

/// #2669 review 2 finding 3: a description's line breaks stay, so its lines are not joined.
#[test]
fn a_description_keeps_its_line_breaks() {
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(
            "Pick",
            "Pick one?",
            vec![choice("One", "first line\nsecond line"), choice("Two", "")],
        )],
    };
    let s = draw(80, 24, &Theme::fixed(), &Popup::open(a));
    assert!(!s.contains("linesecond"), "the lines are joined:\n{s}");
    let at = |t: &str| s.lines().position(|l| l.contains(t));
    let (first, second) = (at("first line"), at("second line"));
    assert!(first.is_some() && second.is_some() && first != second, "{s}");
}

/// #2669 finding 2: `?` opens the help, ↓ scrolls it on an area too short for its rows, and
/// any other key closes it.
#[test]
fn the_help_opens_scrolls_and_closes() {
    let th = Theme::fixed();
    let mut p = Popup::open(ask("toolu_01"));
    assert_eq!(p.key(&th, KeyCode::Char('?'), AREA), Step::Stay);
    assert_eq!(p.help, Some(0));
    let s = draw(80, 24, &th, &p);
    // every row whole, its words starting in one column
    let rows = [
        "move, and scroll a long option",
        "pick: a multi-select toggles, others replace the pick",
        "change question",
        "check: every question and its picks",
        "on the check, back to that question",
        "jump to the pane",
        "close",
        "this help",
    ];
    let cols: Vec<Option<usize>> = rows
        .iter()
        .map(|v| s.lines().find_map(|l| l.find(&format!("  {v}")).map(|i| l[..i].chars().count())))
        .collect();
    assert!(cols.iter().all(|c| c.is_some() && *c == cols[0]), "{cols:?}:\n{s}");
    assert_eq!(p.key(&th, KeyCode::Down, Rect::new(0, 0, 80, 9)), Step::Stay);
    assert_eq!(p.help, Some(1), "↓ scrolls a help taller than the area");
    let s = draw(80, 24, &th, &p);
    assert!(
        s.contains("move, and scroll a long option"),
        "a help that fits shows its first row:\n{s}"
    );
    assert_eq!(p.key(&th, KeyCode::Char('x'), AREA), Step::Stay);
    assert_eq!(p.help, None, "another key closes the help");
}

/// #2669 finding 2: under 40 columns or 10 rows the popup draws the floor card, and any key
/// there closes it.
#[test]
fn under_the_floor_the_card_shows_and_any_key_closes() {
    let th = Theme::fixed();
    for (w, h) in [(39, 20), (40, 9)] {
        let p = Popup::open(ask("toolu_01"));
        let s = draw(w, h, &th, &p);
        assert!(s.contains("make the window larger or rotate"), "{w}x{h}: no floor card:\n{s}");
        for k in [KeyCode::Down, KeyCode::Char(' '), KeyCode::Enter] {
            let mut p = Popup::open(ask("toolu_01"));
            assert_eq!(p.key(&th, k, Rect::new(0, 0, w, h)), Step::Close, "{w}x{h}: {k:?}");
        }
    }
}

/// #2669 finding 4: four 12-column headers at 60 columns wrap the step line, and the check
/// step keeps its mark.
#[test]
fn the_step_line_wraps_and_keeps_the_mark() {
    let th = Theme::fixed();
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: (1..=4)
            .map(|k| one(&format!("Header {k:05}"), "Which one?", vec![choice("Yes", ""), choice("No", "")]))
            .collect(),
    };
    let mut p = Popup::open(a);
    keys(&mut p, &[KeyCode::Char('c')]);
    let s = draw(60, 20, &th, &p);
    assert!(s.contains(&format!("{}check", th.g.active)), "the check's mark is cut:\n{s}");
    golden("ask-popup-steps-60", &s);
}

/// #2669: an ask whose question has no options (`"options": []` reads as an empty list) still
/// draws its question, and ↑, ↓ and space change nothing and do not panic.
#[test]
fn a_question_with_no_options_draws_and_its_keys_change_nothing() {
    let th = Theme::fixed();
    let area = Rect::new(0, 0, 60, 12);
    let mut p = Popup::open(Ask {
        use_id: "toolu_01".into(),
        questions: vec![one("Empty", "Nothing to pick?", vec![])],
    });
    for k in [KeyCode::Down, KeyCode::Up, KeyCode::Char(' '), KeyCode::Down] {
        assert_eq!(p.key(&th, k, area), Step::Stay);
    }
    assert_eq!((p.cur[0], p.top[0], p.picks[0].len()), (0, 0, 0), "nothing moved or was picked");
    let s = draw(60, 12, &th, &p);
    assert!(s.contains("Nothing to pick?"), "the question is drawn:\n{s}");
}

/// #2669: moving onto an option that is only partly in view brings the whole of it up in one
/// key. At 60x12 the body has 7 rows; the head takes lines 0-1, First 2-5, Second 6-8 and
/// Third 9-12. From First, ↓ lands on Second, whose label alone showed at the bottom, and
/// shows all of it. From Second with First's last line alone at the top, ↑ lands on First and
/// shows all of it.
#[test]
fn moving_onto_an_option_partly_in_view_shows_it_whole() {
    let th = Theme::fixed();
    let area = Rect::new(0, 0, 60, 12);
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(
            "Pick",
            "Pick one?",
            vec![
                choice("First", "alpha1\nalpha2\nalpha3"),
                choice("Second", "beta1\nbeta2"),
                choice("Third", "gamma1\ngamma2\ngamma3"),
            ],
        )],
    };
    let mut p = Popup::open(a.clone());
    let s = draw(60, 12, &th, &p);
    assert!(
        s.contains("Second") && !s.contains("beta1"),
        "Second's label alone at the bottom:\n{s}"
    );
    assert_eq!(p.key(&th, KeyCode::Down, area), Step::Stay);
    assert_eq!(p.cur[0], 1);
    let s = draw(60, 12, &th, &p);
    assert!(s.contains("Second") && s.contains("beta2"), "↓ shows the whole of Second:\n{s}");
    let mut p = Popup::open(a);
    p.cur[0] = 1;
    p.top[0] = 5;
    let s = draw(60, 12, &th, &p);
    assert!(
        s.contains("alpha3") && !s.contains("alpha2"),
        "First's last line alone at the top:\n{s}"
    );
    assert_eq!(p.key(&th, KeyCode::Up, area), Step::Stay);
    assert_eq!(p.cur[0], 0);
    let s = draw(60, 12, &th, &p);
    assert!(
        s.contains("First") && s.contains("alpha1") && s.contains("alpha3"),
        "↑ shows the whole of First:\n{s}"
    );
}

/// #2669 review 3: a question whose head is taller than the view opens at its first line. At
/// 45x12 four 12-column headers take two step lines, leaving six rows, and the head (the
/// "question 1 of 4" line, five lines of text and a blank) takes seven. ↓ scrolls through the
/// head a line at a time to the first option, and ↑ comes back to the first line and stays.
#[test]
fn a_head_taller_than_the_view_opens_at_its_first_line() {
    let th = Theme::fixed();
    let area = Rect::new(0, 0, 45, 12);
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: (1..=4)
            .map(|k| one(&format!("Header {k:05}"), &words(30), vec![choice("Yes", ""), choice("No", "")]))
            .collect(),
    };
    let mut p = Popup::open(a);
    let s = draw(45, 12, &th, &p);
    assert!(
        s.contains("question 1 of 4") && s.contains("word01") && !s.contains("Yes"),
        "the popup does not open at the question's first line:\n{s}"
    );
    for k in 1..=2 {
        assert_eq!(p.key(&th, KeyCode::Down, area), Step::Stay);
        assert_eq!((p.cur[0], p.top[0]), (0, k), "↓ scrolls the head a line");
    }
    let s = draw(45, 12, &th, &p);
    assert!(s.contains("Yes"), "↓ never reached the first option:\n{s}");
    for _ in 0..4 {
        assert_eq!(p.key(&th, KeyCode::Up, area), Step::Stay);
    }
    assert_eq!((p.cur[0], p.top[0]), (0, 0), "↑ stops at the first line");
    let s = draw(45, 12, &th, &p);
    assert!(s.contains("question 1 of 4"), "↑ never brought the first line back:\n{s}");
}

/// #2669 review 3: a question with no options and a text taller than the view scrolls a line
/// per ↓ to the text's last line, and ↑ back to its first.
#[test]
fn a_question_with_no_options_scrolls_its_long_text() {
    let th = Theme::fixed();
    let area = Rect::new(0, 0, 60, 12);
    let text = (1..=20).map(|i| format!("line{i:02}")).collect::<Vec<_>>().join("\n");
    let mut p = Popup::open(Ask {
        use_id: "toolu_01".into(),
        questions: vec![one("Empty", &text, vec![])],
    });
    assert!(!draw(60, 12, &th, &p).contains("line20"), "the text fits after all");
    for _ in 0..30 {
        assert_eq!(p.key(&th, KeyCode::Down, area), Step::Stay);
    }
    let s = draw(60, 12, &th, &p);
    assert!(s.contains("line20"), "↓ never reached the text's last line:\n{s}");
    for _ in 0..30 {
        assert_eq!(p.key(&th, KeyCode::Up, area), Step::Stay);
    }
    assert_eq!(p.top[0], 0);
    let s = draw(60, 12, &th, &p);
    assert!(s.contains("line01"), "↑ never reached the text's first line:\n{s}");
}

/// #2669 review 3: at 40 columns a header wider than the step line is cut with the ellipsis,
/// its mark kept, and the check goes to the next line.
#[test]
fn a_header_wider_than_the_step_line_is_cut() {
    let th = Theme::fixed();
    let header = "a header far wider than the step line can hold";
    let p = Popup::open(Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(header, "Which one?", vec![choice("Yes", "")])],
    });
    let s = draw(40, 12, &th, &p);
    // the step line is the popup's inner width: 40 less two borders and a blank each side
    let cut = th.g.trunc(&format!("{}{header}", th.g.active), 36);
    assert!(cut.ends_with(th.g.ellipsis), "{cut:?}");
    assert!(s.contains(&cut) && s.contains(" check"), "the header is not cut:\n{s}");
}

/// #2669 review 3: in the ascii tier the footer is wider than 40 columns, and is cut to the
/// width with the ellipsis.
#[test]
fn the_footer_is_cut_to_the_width() {
    let th = Theme {
        g: Glyphs::ascii(),
        ..Theme::fixed()
    };
    let g = &th.g;
    let say = format!("read-only {} answer in the pane {} {} jump", g.dot, g.dot, g.key_enter);
    assert!(say.len() > 39, "the footer fits after all");
    let s = draw(40, 12, &th, &Popup::open(ask("toolu_01")));
    let cut = format!(" {}", g.trunc(&say, 39));
    assert!(s.contains(&cut), "the footer is not cut to {cut:?}:\n{s}");
}

/// #2669 review 3: j and k move as ↓ and ↑ do, and F1 opens the help as ? does.
#[test]
fn j_k_and_f1_do_what_their_twins_do() {
    for (key, twin) in [
        (KeyCode::Char('j'), KeyCode::Down),
        (KeyCode::Char('k'), KeyCode::Up),
        (KeyCode::F(1), KeyCode::Char('?')),
    ] {
        let (mut a, mut b) = (Popup::open(ask("toolu_01")), Popup::open(ask("toolu_01")));
        keys(&mut a, &[KeyCode::Down, key]);
        keys(&mut b, &[KeyCode::Down, twin]);
        assert_eq!((&a.cur, &a.top, a.help), (&b.cur, &b.top, b.help), "{key:?} is not {twin:?}");
    }
}

/// One question of one option, `label`, described by `description`.
fn single(label: &str, description: &str) -> Popup {
    Popup::open(Ask {
        use_id: "toolu_01".into(),
        questions: vec![one("Pick", "Pick one?", vec![choice(label, description)])],
    })
}

/// The screen's line that holds `s`.
fn line_of<'a>(screen: &'a str, s: &str) -> &'a str {
    screen
        .lines()
        .find(|l| l.contains(s))
        .unwrap_or_else(|| panic!("no line holds {s:?}:\n{screen}"))
}

/// The column, in characters, where `s` starts on its line.
fn column(screen: &str, s: &str) -> usize {
    let l = line_of(screen, s);
    l[..l.find(s).unwrap()].chars().count()
}

/// A question of three options: the first with every tag, the second with a risk and an undo,
/// the third with none.
fn tagged() -> Ask {
    Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(
            "Merge",
            "Merge the lane's PR now?",
            vec![
                choice(
                    "Merge",
                    "squash-merge it at the head [rec: CI green at the head] [risk: high] [undo: no] [qty: files 3]",
                ),
                choice("Wait", "hold until CI is green [risk: low] [undo: yes]"),
                choice("Close", "close the PR unmerged"),
            ],
        )],
    }
}

/// #1505: a tagged option shows its text without the tags but its `qty`, then under the text, at its column,
/// the risk and the undo on one line and the agent's reason on the next. The option tagged
/// `risk: high` and `undo: no` takes no star, though the agent recommends it. One line under the
/// question says the tags are the agent's own. An untagged option shows none of it.
#[test]
fn a_tagged_option_shows_its_lines_under_it() {
    let s = draw(80, 24, &Theme::fixed(), &Popup::open(tagged()));
    for tag in ["[rec", "[risk", "[undo"] {
        assert!(!s.contains(tag), "{tag:?} is drawn:\n{s}");
    }
    assert!(s.contains("squash-merge it at the head [qty: files 3]"), "{s}");
    assert!(line_of(&s, "( ) Merge").trim_end_matches(['"', ' ', '│']).ends_with("Merge"), "{s}");
    assert!(!s.contains("recommended"), "{s}");
    let (risk, why) = ("risk: high · can't be undone", "agent suggests: CI green at the head");
    for part in [risk, why] {
        assert_eq!(column(&s, part), column(&s, "squash-merge it at the head"), "{part}:\n{s}");
    }
    assert!(s.find(risk) < s.find(why), "the risk before the reason:\n{s}");
    assert!(line_of(&s, "( ) Wait").trim_end_matches(['"', ' ', '│']).ends_with("Wait"), "{s}");
    assert_eq!(column(&s, "risk: low · can be undone"), column(&s, "hold until CI is green"), "{s}");
    assert_eq!(s.matches("agent suggests:").count(), 1, "{s}");
    assert_eq!(s.matches("tags are the agent's own, not checked").count(), 1, "{s}");
    assert!(
        s.find("tags are the agent's own") < s.find("( ) Merge"),
        "the note above the options:\n{s}"
    );
}

/// #1505: each tag alone shows only its own lines. A recommendation alone takes the star, says no
/// risk was given and gives the agent's reason.
#[test]
fn each_tag_alone_shows_only_its_part() {
    let th = Theme::fixed();
    let plain = draw(80, 24, &th, &single("Go", "go on"));
    let rows: [(&str, Option<&str>, &[&str]); 7] = [
        (
            "[rec: the safe one]",
            Some("★ recommended"),
            &["risk not given", "agent suggests: the safe one"],
        ),
        ("[risk: low]", None, &["risk: low"]),
        ("[risk: medium]", None, &["risk: medium"]),
        ("[risk: high]", None, &["risk: high"]),
        ("[undo: yes]", None, &["can be undone"]),
        ("[undo: no]", None, &["can't be undone"]),
        ("", None, &[]),
    ];
    for (tag, badge, meta) in rows {
        let s = draw(80, 24, &th, &single("Go", &format!("go on {tag}")));
        let label = line_of(&s, "( ) Go").trim_end_matches(['"', ' ', '│']);
        match badge {
            Some(b) => assert!(label.ends_with(&format!("Go  {b}")), "{tag}:\n{s}"),
            None => assert!(label.ends_with("Go"), "{tag}:\n{s}"),
        }
        for m in meta {
            let l = line_of(&s, m).trim_end_matches(['"', ' ', '│']);
            assert!(l.ends_with(&format!("       {m}")) && !l.contains('·'), "{tag}:\n{s}");
            assert_eq!(column(&s, m), column(&s, "go on"), "{tag}:\n{s}");
        }
        if meta.is_empty() {
            assert_eq!(s, plain, "{tag} changed the option");
        }
    }
}

/// #1505: no star on an option the agent tagged `risk: high` or `undo: no`, and no "risk not
/// given" on it, though it keeps the agent's reason.
#[test]
fn a_risky_or_final_option_takes_no_star() {
    for tags in ["[rec: x] [risk: high]", "[rec: x] [undo: no]"] {
        let s = draw(80, 24, &Theme::fixed(), &single("Go", &format!("go on {tags}")));
        assert!(
            line_of(&s, "( ) Go").trim_end_matches(['"', ' ', '│']).ends_with("Go"),
            "{tags}:\n{s}"
        );
        assert!(!s.contains("recommended") && !s.contains("risk not given"), "{tags}:\n{s}");
        assert!(s.contains("agent suggests: x"), "{tags}:\n{s}");
    }
}

/// #1505 review: a `qty` is shown in the text as the agent wrote it until the bars read it,
/// before, between or after the other tags, which are still read.
#[test]
fn a_qty_stays_in_the_text_and_the_other_tags_are_read() {
    for d in [
        "go on [qty: files 3] [risk: high]",
        "go on [risk: high] [qty: files 3]",
        "go on [undo: no] [qty: files 3] [risk: high]",
    ] {
        let s = draw(80, 24, &Theme::fixed(), &single("Go", d));
        assert!(s.contains("go on [qty: files 3]") && s.contains("risk: high"), "{d}:\n{s}");
        assert!(!s.contains("[risk") && !s.contains("[undo"), "{d}:\n{s}");
    }
}

/// #1505 review: tags on the line under the text are read: the risky option takes no star,
/// shows its risk and its reason, and keeps no tag in its text.
#[test]
fn tags_after_a_line_break_are_read() {
    let d = "squash-merge it at the head\n[risk: high] [rec: CI green]";
    let s = draw(80, 24, &Theme::fixed(), &single("Go", d));
    assert!(!s.contains("[risk") && !s.contains("[rec"), "{s}");
    assert!(!s.contains("recommended") && !s.contains("risk not given"), "{s}");
    assert!(s.contains("risk: high") && s.contains("agent suggests: CI green"), "{s}");
}

/// #1505 review: a `[risk:` or `[undo:` the parse left in the text, in any case, takes the star
/// away, and the popup does not say no risk was given.
#[test]
fn an_unread_risk_or_undo_takes_the_star_away() {
    for d in [
        "go on [risk: hgh] [rec: fast]",
        "go on [undo: nah] [rec: fast]",
        "go on [Risk: high] [rec: fast]",
    ] {
        let s = draw(80, 24, &Theme::fixed(), &single("Go", d));
        assert!(!s.contains("recommended") && !s.contains("risk not given"), "{d}:\n{s}");
        assert!(s.contains("agent suggests: fast"), "{d}:\n{s}");
    }
}

/// #1505 review: a line break in the agent's reason is a space between its words.
#[test]
fn a_line_break_in_a_reason_is_a_space() {
    let s = draw(80, 24, &Theme::fixed(), &single("Go", "go on [rec: CI\ngreen]"));
    assert!(s.contains("agent suggests: CI green"), "{s}");
}

/// #1505 review: at 40 columns, the phone layout, a badge that does not fit after its label goes
/// under it, at the label's column.
#[test]
fn a_badge_that_does_not_fit_goes_under_the_label() {
    let label = "rebase onto master";
    let s = draw(40, 24, &Theme::fixed(), &single(label, "go on [rec: fast]"));
    assert!(!line_of(&s, label).contains("recommended"), "{s}");
    assert_eq!(column(&s, "★ recommended"), column(&s, label), "{s}");
}

/// #1505 review: at 40 columns a set's parts that do not fit on one line split, the second part
/// starting its own line at the text's column.
#[test]
fn the_parts_of_a_set_split_at_40_columns() {
    let s = draw(40, 24, &Theme::fixed(), &single("Go", "go on [rec: fast] [undo: yes]"));
    assert!(!line_of(&s, "risk not given").contains("can be undone"), "{s}");
    assert_eq!(column(&s, "can be undone"), column(&s, "go on"), "{s}");
}

/// One question asking `text`, with two untagged options.
fn asked(text: &str) -> Popup {
    Popup::open(Ask {
        use_id: "toolu_01".into(),
        questions: vec![one("Act", text, vec![choice("Yes", "do it"), choice("No", "leave it")])],
    })
}

/// The screen's lines without the quotes `draw` puts round them, the borders or the padding,
/// joined, so a word wrapped across lines reads whole.
fn flat(s: &str) -> String {
    s.lines().map(|l| l.trim_matches(['"', '│', ' '])).collect()
}

/// #1506: each action's tag leaves the question's text and gives one line, at the text's column,
/// in the agreed words, under the note about tags, as the owner approved.
#[test]
fn each_action_tag_shows_its_line() {
    for (tag, line) in [
        ("[cockpit: merge pr=1234]", "agent says this is: merge PR 1234"),
        ("[cockpit: cleanup-lane branch=fix/x]", "agent says this is: clean up lane fix/x"),
        ("[cockpit: continue-queue]", "agent says this is: continue the queue"),
    ] {
        let s = draw(80, 24, &Theme::fixed(), &asked(&format!("Go on? {tag}")));
        assert!(!s.contains("[cockpit"), "{tag}:\n{s}");
        assert_eq!(column(&s, line), column(&s, "Go on?"), "{tag}:\n{s}");
        assert!(s.find("Go on?") < s.find("tags are the agent's own"), "{tag}:\n{s}");
        assert!(s.find("tags are the agent's own") < s.find(line), "{tag}:\n{s}");
        assert_eq!(s.matches("tags are the agent's own, not checked").count(), 1, "{tag}:\n{s}");
    }
}

/// #1506: the line says what the agent says and nothing more: no word that the cockpit
/// checked, verified or agreed.
#[test]
fn the_action_line_claims_nothing_checked() {
    let s = draw(80, 24, &Theme::fixed(), &asked("Merge it? [cockpit: merge pr=1234]"));
    assert_eq!(
        line_of(&s, "agent says").trim_matches(['"', '│', ' ']),
        "agent says this is: merge PR 1234",
        "{s}"
    );
}

/// #1506: a tag that names one PR while the text names another shows both as they are.
#[test]
fn a_tag_naming_another_pr_shows_both() {
    let s = draw(80, 24, &Theme::fixed(), &asked("Merge PR 99? [cockpit: merge pr=1234]"));
    assert!(s.contains("Merge PR 99?") && s.contains("agent says this is: merge PR 1234"), "{s}");
}

/// #1506: a malformed action tag stays in the question's text as written, with no line and no
/// note.
#[test]
fn a_malformed_action_tag_stays_in_the_text() {
    let s = draw(80, 24, &Theme::fixed(), &asked("Go on? [cockpit: merge pr=x1]"));
    assert!(s.contains("Go on? [cockpit: merge pr=x1]"), "{s}");
    assert!(!s.contains("agent says") && !s.contains("tags are the agent's own"), "{s}");
}

/// #1506: a branch longer than the line wraps, its end on screen, never cut.
#[test]
fn a_long_branch_wraps_whole_at_40_columns() {
    let branch = "feat/a-branch-name-much-longer-than-forty-columns-1234";
    let s = draw(
        40,
        24,
        &Theme::fixed(),
        &asked(&format!("Clean up? [cockpit: cleanup-lane branch={branch}]")),
    );
    assert!(flat(&s).contains(branch), "{s}");
    assert!(s.contains("agent says this is:"), "{s}");
}

/// #1506: the action line is dim, and under NO_COLOR no colour escape is written.
#[test]
fn the_action_line_is_dim_and_no_color_none() {
    let p = asked("Go on? [cockpit: continue-queue]");
    let th = Theme::fixed();
    let buf = buffer(80, 24, &th, &p);
    let w = usize::from(buf.area.width);
    let syms: Vec<&str> = buf.content.iter().map(|c| c.symbol()).collect();
    let row = syms.chunks(w).position(|r| r.concat().contains("agent says")).unwrap();
    let at = syms[row * w..(row + 1) * w].iter().position(|s| *s == "a").unwrap();
    assert_eq!(buf.content[row * w + at].fg, th.meta);
    let buf = buffer(80, 24, &Theme::no_color(), &p);
    let mut bytes: Vec<u8> = Vec::new();
    let cells = buf.content.iter().enumerate().map(|(i, c)| ((i % w) as u16, (i / w) as u16, c));
    WideCellBackend::new(&mut bytes).draw(cells).unwrap();
    assert_eq!(colour_sets(&bytes), Vec::<String>::new());
}

/// #1506: a question with an action tag at 80 and 40 columns and in the ascii tier.
#[test]
fn action_goldens() {
    let p = asked("Merge the lane's PR now? [cockpit: merge pr=1234]");
    for w in [80, 40] {
        golden(&format!("ask-popup-action-{w}"), &draw(w, 20, &Theme::fixed(), &p));
    }
    let ascii = Theme {
        g: Glyphs::ascii(),
        ..Theme::fixed()
    };
    golden("ask-popup-action-ascii", &draw(80, 20, &ascii, &p));
}

/// #1505: a question with no tag the popup shows has no line about tags.
#[test]
fn an_untagged_question_has_no_tags_note() {
    for d in ["go on", "go on [qty: files 3]", "go on [Risk: low]"] {
        let s = draw(80, 24, &Theme::fixed(), &single("Go", d));
        assert!(!s.contains("tags are the agent's own"), "{d}:\n{s}");
    }
}

/// #1505: `risk: high` is drawn in the warning colour and `risk: low` dim; under NO_COLOR no
/// colour escape is written for either.
#[test]
fn risk_high_takes_the_warning_colour_and_no_color_none() {
    let th = Theme::fixed();
    let p = Popup::open(tagged());
    let buf = buffer(80, 24, &th, &p);
    let w = usize::from(buf.area.width);
    let colour = |word: &str| {
        let syms: Vec<&str> = buf.content.iter().map(|c| c.symbol()).collect();
        let n = word.chars().count();
        let at = (0..syms.len() - n)
            .find(|&i| i % w + n <= w && syms[i..i + n].concat() == word)
            .unwrap_or_else(|| panic!("no {word:?} on screen"));
        buf.content[at..at + n].iter().map(|c| c.fg).collect::<HashSet<_>>()
    };
    assert_eq!(colour("risk: high"), HashSet::from([th.needs]));
    assert_eq!(colour("risk: low"), HashSet::from([th.meta]));
    let buf = buffer(80, 24, &Theme::no_color(), &p);
    let mut bytes: Vec<u8> = Vec::new();
    let cells = buf.content.iter().enumerate().map(|(i, c)| ((i % w) as u16, (i / w) as u16, c));
    WideCellBackend::new(&mut bytes).draw(cells).unwrap();
    assert_eq!(colour_sets(&bytes), Vec::<String>::new());
}

/// #1505: a malformed tag stays in the text as written, and the well-formed one after it is
/// still shown as a tag.
#[test]
fn a_malformed_tag_is_shown_as_written() {
    let s = draw(80, 24, &Theme::fixed(), &single("Go", "go on [Risk: low] [undo: yes]"));
    assert!(s.contains("go on [Risk: low]"), "{s}");
    assert!(!s.contains("[undo") && s.contains("can be undone"), "{s}");
    assert!(!s.contains("risk: low"), "{s}");
}

/// #1505: in the ascii tier the badge's star is the ascii one, and the dot between parts too.
#[test]
fn the_ascii_tier_shows_the_ascii_star() {
    let th = Theme {
        g: Glyphs::ascii(),
        ..Theme::fixed()
    };
    let s = draw(80, 24, &th, &single("Go", "go on [rec: the safe one] [risk: low] [undo: yes]"));
    assert!(line_of(&s, "( ) Go").contains("Go  * recommended"), "{s}");
    assert!(s.contains("risk: low . can be undone"), "{s}");
    assert!(!s.contains('★') && !s.contains('·'), "{s}");
}

/// #1505: at 45 columns a badge that does not fit after a long label goes under it, at the
/// text's column; the reason starts its own line under the risk and the undo, and a reason wider
/// than the line wraps whole.
#[test]
fn a_badge_and_parts_wrap_at_45_columns() {
    let th = Theme::fixed();
    let label = "a label long enough to fill most";
    let s = draw(45, 24, &th, &single(label, "go on [rec: CI green] [risk: low] [undo: yes]"));
    assert!(!line_of(&s, label).contains("recommended"), "{s}");
    assert_eq!(column(&s, "★ recommended"), column(&s, "go on"), "{s}");
    assert!(line_of(&s, "risk: low").contains("risk: low · can be undone"), "{s}");
    assert!(!line_of(&s, "agent suggests: CI green").contains("risk"), "{s}");
    let s = draw(45, 24, &th, &single("Go", &format!("go on [rec: {}] [undo: yes]", words(12))));
    for word in ["agent suggests: word01", "word12", "risk not given · can be undone"] {
        assert!(s.contains(word), "no {word:?}:\n{s}");
    }
    assert!(!line_of(&s, "word12").contains("can be undone"), "{s}");
}

/// #1505: the tagged question at 80, 45 and 40 columns and in the ascii tier, the cursor on the
/// option with every tag.
#[test]
fn tag_goldens() {
    let p = Popup::open(tagged());
    for w in [80, 45, 40] {
        golden(&format!("ask-popup-tags-{w}"), &draw(w, 20, &Theme::fixed(), &p));
    }
    let ascii = Theme {
        g: Glyphs::ascii(),
        ..Theme::fixed()
    };
    golden("ask-popup-tags-ascii", &draw(80, 20, &ascii, &p));
}

/// One question with an option per tag group in `tags`, labelled o1, o2 and on, each described
/// as `go` and its tags.
fn sized(tags: &[&str]) -> Popup {
    let options = tags
        .iter()
        .enumerate()
        .map(|(i, t)| choice(&format!("o{}", i + 1), &format!("go {t}")))
        .collect();
    Popup::open(Ask {
        use_id: "toolu_01".into(),
        questions: vec![one("Pick", "Pick one?", options)],
    })
}

/// #1505: when every option has a qty of one name and one unit, each gets a line under its text
/// at the text's column: the name, a bar whose largest is 10 cells and the others in proportion
/// to an eighth of a cell, and the number and unit as the tag wrote them. A 0 draws no bar.
#[test]
fn matching_qtys_draw_bars_in_proportion() {
    let p = sized(&["[qty: size 8.00s]", "[qty: size 3s]", "[qty: size 0s]"]);
    let s = draw(80, 24, &Theme::fixed(), &p);
    let full = format!("size {} 8.00s", "█".repeat(10));
    assert!(line_of(&s, "8.00s").contains(&full), "{s}");
    assert!(line_of(&s, " 3s").contains("size ███▊ 3s"), "{s}");
    assert!(line_of(&s, " 0s").contains("size 0s"), "{s}");
    assert_eq!(column(&s, &full), column(&s, "go"), "{s}");
    assert_eq!(s.matches("size").count(), 3, "{s}");
}

/// #1505: no bar line is drawn, and each qty stays in its option's text as written, when the
/// names differ, the units differ, the unit is empty, an option has no qty, there is one option,
/// or all are 0.
#[test]
fn qtys_that_do_not_compare_draw_no_bars() {
    let th = Theme::fixed();
    let rows: [&[&str]; 6] = [
        &["[qty: size 3mb]", "[qty: cost 4mb]"],
        &["[qty: size 3mb]", "[qty: size 4kb]"],
        &["[qty: files 3]", "[qty: files 4]"],
        &["[qty: size 3mb]", ""],
        &["[qty: size 3mb]"],
        &["[qty: size 0mb]", "[qty: size 0mb]"],
    ];
    for tags in rows {
        let s = draw(80, 24, &th, &sized(tags));
        assert!(!s.contains(['█', '▊']), "{tags:?} drew a bar:\n{s}");
        for t in tags.iter().filter(|t| !t.is_empty()) {
            assert!(s.contains(&format!("go {t}")), "{t} left the text:\n{s}");
        }
    }
}

/// #1505: in the ascii tier a bar is a `#` per whole cell, and an eighth glyph is never drawn.
#[test]
fn the_ascii_tier_draws_whole_cells_of_hashes() {
    let th = Theme {
        g: Glyphs::ascii(),
        ..Theme::fixed()
    };
    let s = draw(80, 24, &th, &sized(&["[qty: size 8s]", "[qty: size 3s]"]));
    assert!(s.contains(&format!("size {} 8s", "#".repeat(10))), "{s}");
    assert!(s.contains("size ### 3s"), "{s}");
    assert!(!s.contains(['█', '▊']), "{s}");
}

/// #1505 review: every bar takes the text's own colour, one for all, the high-risk option's
/// longest bar too, never the accent that marks advice; under NO_COLOR no colour escape is
/// written.
#[test]
fn the_bar_takes_the_text_colour_and_no_color_none() {
    let th = Theme::fixed();
    let p = sized(&["[qty: size 8s] [risk: high]", "[qty: size 3s]"]);
    let buf = buffer(80, 24, &th, &p);
    let fg: HashSet<Color> = buf.content.iter().filter(|c| c.symbol() == "█").map(|c| c.fg).collect();
    assert_eq!(fg, HashSet::from([th.value]));
    assert_ne!(th.value, th.accent);
    let buf = buffer(80, 24, &Theme::no_color(), &p);
    for c in &buf.content {
        assert_eq!((c.fg, c.bg), (Color::Reset, Color::Reset), "{:?} is coloured", c.symbol());
    }
    let mut bytes: Vec<u8> = Vec::new();
    let w = usize::from(buf.area.width);
    let cells = buf.content.iter().enumerate().map(|(i, c)| ((i % w) as u16, (i / w) as u16, c));
    WideCellBackend::new(&mut bytes).draw(cells).unwrap();
    assert_eq!(colour_sets(&bytes), Vec::<String>::new());
}

/// #1505 review: at 40 columns the name, the bar and the number fit on one line, and every
/// option's bar starts at one column.
#[test]
fn bars_line_up_at_40_columns() {
    let s = draw(40, 24, &Theme::fixed(), &sized(&["[qty: size 12.5mb]", "[qty: size 3.25mb]"]));
    let full = format!("size {} 12.5mb", "█".repeat(10));
    assert!(s.contains(&full), "{s}");
    assert_eq!(column(&s, &full), column(&s, "size ██"), "{s}");
    let bar_col = |n: &str| {
        let l = line_of(&s, n);
        l[..l.find('█').unwrap()].chars().count()
    };
    assert_eq!(bar_col("12.5mb"), bar_col("3.25mb"), "{s}");
}

/// #1505 review: a name too long for the name and the largest bar on one line puts every
/// option's bar on the next line, at the text's column, so the bars still start at one column.
#[test]
fn a_long_name_puts_every_bar_on_its_own_line() {
    let name = "a_quantity_name_this_long";
    let (big, small) = (format!("[qty: {name} 8s]"), format!("[qty: {name} 1s]"));
    let p = sized(&[big.as_str(), small.as_str()]);
    let s = draw(40, 24, &Theme::fixed(), &p);
    for l in s.lines().filter(|l| l.contains(name)) {
        assert!(!l.contains('█'), "{s}");
    }
    let starts: Vec<usize> = s.lines().filter_map(|l| l.find('█').map(|at| l[..at].chars().count())).collect();
    assert_eq!(starts.len(), 2, "{s}");
    assert_eq!(starts[0], starts[1], "{s}");
    assert_eq!(starts[0], column(&s, "go"), "{s}");
}

/// #1505 review: a name wider than the line wraps whole, its end on screen, since its group has
/// left the text; the bars still start at the text's column.
#[test]
fn a_name_wider_than_the_line_wraps_whole() {
    let name = "estimated_monthly_storage_cost";
    let (big, small) = (format!("[qty: {name} 8s]"), format!("[qty: {name} 1s]"));
    let p = sized(&[big.as_str(), small.as_str()]);
    let s = draw(40, 24, &Theme::fixed(), &p);
    let flat: String = s.lines().map(|l| l.trim_matches(['"', '│', ' '])).collect();
    assert_eq!(flat.matches(name).count(), 2, "{s}");
    let starts: Vec<usize> = s.lines().filter_map(|l| l.find('█').map(|at| l[..at].chars().count())).collect();
    assert_eq!(starts, vec![column(&s, "go"); 2], "{s}");
}

/// #1505 review: where the text holds the qty's group twice, the bar takes the place of the copy
/// the parse read, the last, and the earlier copy stays.
#[test]
fn a_bar_takes_the_place_of_the_last_copy_of_its_group() {
    let s = draw(
        80,
        24,
        &Theme::fixed(),
        &sized(&["[qty: size 3s] then [qty: size 3s]", "[qty: size 6s]"]),
    );
    assert!(s.contains("go [qty: size 3s] then"), "{s}");
    assert!(!s.contains("then [qty"), "{s}");
}

/// #1505: a question whose only tags are qtys drawn as bars has the line about tags too.
#[test]
fn a_bar_alone_brings_the_tags_note() {
    let s = draw(80, 24, &Theme::fixed(), &sized(&["[qty: size 8s]", "[qty: size 3s]"]));
    assert_eq!(s.matches("tags are the agent's own, not checked").count(), 1, "{s}");
}

/// #1505: a question of three sizes at 80 columns.
#[test]
fn bar_golden() {
    let p = sized(&["[qty: size 12.5mb]", "[qty: size 3.25mb]", "[qty: size 0.1mb]"]);
    golden("ask-popup-bars-80", &draw(80, 20, &Theme::fixed(), &p));
}

/// The walk's last screen, with the cursor, the top and the area it was drawn at.
struct Drawn {
    at: (Option<usize>, usize, Rect),
    screen: String,
}

/// A fixed-seed xorshift: the walk's shapes are the same on every run.
struct Rng(u64);

impl Rng {
    fn bits(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number in `lo..=hi`.
    fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + (self.bits() % (hi - lo + 1) as u64) as usize
    }
}

/// `lines` lines of words made of the letter `l` alone: most short, one in ten long
/// enough to be cut across lines, one in ten the letter and wide characters. Every drawn line
/// of such a text holds the letter.
fn letter_text(r: &mut Rng, l: char, lines: usize) -> Vec<String> {
    const WIDE: [&str; 5] = ["中", "文", "字", "😀", "🎉"];
    let mut out = vec![];
    for _ in 0..lines {
        let mut words = vec![];
        for _ in 0..r.range(1, 8) {
            let word = match r.range(0, 9) {
                0 => l.to_string().repeat(r.range(30, 150)),
                1 => {
                    let mut w = l.to_string();
                    for _ in 0..r.range(1, 4) {
                        w.push_str(WIDE[r.range(0, 4)]);
                    }
                    w
                }
                _ => l.to_string().repeat(r.range(1, 8)),
            };
            words.push(word);
        }
        out.push(words.join(" "));
    }
    out
}

/// Whether the screen shows a line of the cursor's option in step `s` or, for the first option, a
/// line of the head. Option k's lines hold the letter A + k, the text's lines Z, and its bar line
/// its number, `k + 1` tens, with `%`.
fn shows_cursor(p: &Popup, s: usize, scr: &str) -> bool {
    let Some(q) = p.ask.questions.get(s) else {
        return true;
    };
    if q.options.is_empty() {
        return true;
    }
    let c = p.cur[s];
    let head = scr.contains('Z') || scr.contains(&format!("question {} of {}", s + 1, p.ask.questions.len()));
    scr.contains((b'A' + c as u8) as char) || scr.contains(&format!(" {}0%", c + 1)) || (c == 0 && head)
}

/// #2669 review 3: a walk over shapes of a fixed seed, 40x10 to 90x20 and one at 120x40, one to
/// five questions of none to six options, texts and descriptions from none to three rows past the
/// view with long words and wide characters, one option in three tagged (#1505), the second
/// question's options with qtys that compare, so it draws bars, and one option in three with a
/// preview (#2665). On each step ↓ runs to the end and ↑ back to the first line, drawn after every
/// key, and once on each step the area changes size. R1: every option's label and last word, the
/// head's first and last line, and on the check every row, are on screen at some point. R2: moving
/// one way the top never goes back, and a move onto or off an option with a preview moves the
/// cursor the key's way. R3: after every key, and R4 after the resize, the cursor's option, or for
/// the first option the head, has a line on screen.
#[test]
fn walking_every_shape_keeps_the_scroll_rules() {
    const SHAPES: usize = 18;
    const HEADS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let th = Theme::fixed();
    let mut r = Rng(0x2669_1506_5eed_0003);
    for i in 0..SHAPES {
        // shape 0 is the one large shape, and keeps its size through its resizes
        let size = |r: &mut Rng| {
            if i == 0 {
                (120, 40)
            } else {
                (r.range(40, 90) as u16, r.range(10, 20) as u16)
            }
        };
        let (w, h) = size(&mut r);
        // a view: the rows a step gets under a three-line step line, its blank, the border and the footer
        let v = h as usize - 7;
        let n = r.range(1, 5);
        let mut questions = vec![];
        for _ in 0..n {
            let header: String = (0..r.range(1, 14)).map(|_| HEADS[r.range(0, 35)] as char).collect();
            let lines = match r.range(0, 9) {
                0..=3 => r.range(0, 2),
                4..=7 => r.range(1, v),
                _ => r.range(v, v + 3),
            };
            let mut text = letter_text(&mut r, 'Z', lines);
            if let Some(last) = text.last_mut() {
                last.push_str(" ZeZ");
                text[0].insert_str(0, "ZbZ ");
            }
            let multi = r.range(0, 1) == 1;
            let mut options = vec![];
            for k in 0..r.range(0, 6) {
                let l = (b'A' + k as u8) as char;
                let lines = match r.range(0, 19) {
                    0..=9 => 0,
                    10..=16 => r.range(1, 3),
                    17 | 18 => r.range(1, v),
                    _ => r.range(v, v + 3),
                };
                let mut note = letter_text(&mut r, l, lines);
                if let Some(last) = note.last_mut() {
                    last.push_str(&format!(" {l}e{l}"));
                }
                let mut d = note.join("\n");
                // one option in three carries tags: the reason holds the letter, and with at most
                // one of risk and undo the lines under the description fit every width
                if r.range(0, 2) == 0 {
                    let mut tags = vec![format!("[rec: {l}r{l}]")];
                    match r.range(0, 2) {
                        0 => tags.push("[risk: medium]".to_string()),
                        1 => tags.push("[undo: no]".to_string()),
                        _ => {}
                    }
                    for t in tags {
                        if !d.is_empty() {
                            d.push(' ');
                        }
                        d.push_str(&t);
                    }
                }
                // the second question's qtys share a name and a unit, so two options or more draw bars
                if questions.len() == 1 {
                    if !d.is_empty() {
                        d.push(' ');
                    }
                    d.push_str(&format!("[qty: size {}0%]", k + 1));
                }
                // #2665: one option in three has a preview, from one line to three past the view
                let preview = (r.range(0, 2) == 0).then(|| {
                    let n = r.range(1, v + 3);
                    letter_text(&mut r, l, n).join("\n")
                });
                options.push(Choice {
                    label: format!("{l}x{l}"),
                    description: d,
                    preview,
                });
            }
            questions.push(Question {
                text: text.join("\n"),
                header,
                multi,
                options,
            });
        }
        let mut p = Popup::open(Ask {
            use_id: "toolu_01".into(),
            questions,
        });
        let mut area = Rect::new(0, 0, w, h);
        // one terminal per area; a screen is drawn again only when the cursor, the top or the area moved
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        for s in 0..=n {
            // the key after which this step's walk changes size, and the size
            let at = r.range(1, 24);
            let (rw, rh) = size(&mut r);
            if s > 0 {
                assert_eq!(p.key(&th, KeyCode::Tab, area), Step::Stay);
            }
            assert_eq!(p.step, s);
            let shape = format!("shape {i} ({w}x{h}, {n} questions), step {s}");
            let want: Vec<String> = match p.ask.questions.get(s) {
                None => p
                    .ask
                    .questions
                    .iter()
                    .enumerate()
                    .map(|(k, q)| format!("{} {}:", k + 1, q.header))
                    .collect(),
                Some(q) => {
                    let mut want = vec![];
                    if n > 1 {
                        want.push(format!("question {} of {n}", s + 1));
                    }
                    if !q.text.is_empty() {
                        want.extend(["ZbZ".to_string(), "ZeZ".to_string()]);
                    }
                    for (c, o) in q.options.iter().enumerate() {
                        let l = (b'A' + c as u8) as char;
                        want.push(format!("{l}x{l}"));
                        // the description's last word, and a tagged option's reason
                        for m in [format!("{l}e{l}"), format!("{l}r{l}")] {
                            if o.description.contains(&m) {
                                want.push(m);
                            }
                        }
                        // and its bar line's number when the question draws bars
                        if s == 1 && q.options.len() > 1 {
                            want.push(format!(" {}0%", c + 1));
                        }
                    }
                    want
                }
            };
            // R1 needs only whether each wanted mark was ever drawn
            let mut seen: HashSet<&str> = HashSet::new();
            let mut drawn: Option<Drawn> = None;
            let mut screen = |term: &mut Terminal<TestBackend>, p: &Popup, area: Rect| -> String {
                let now = (p.cur.get(s).copied(), p.top[s], area);
                if let Some(d) = &drawn
                    && d.at == now
                {
                    return d.screen.clone();
                }
                term.draw(|f| p.render(f, f.area(), &th)).unwrap();
                let scr = term.backend().to_string();
                seen.extend(want.iter().map(String::as_str).filter(|m| scr.contains(*m)));
                drawn = Some(Drawn {
                    at: now,
                    screen: scr.clone(),
                });
                scr
            };
            let mut scr = screen(&mut term, &p, area);
            assert!(shows_cursor(&p, s, &scr), "{shape}: R3 at the start:\n{scr}");
            let mut k = 0;
            // the stored top is the view's only from the first key after a resize: the draw
            // moves the view without storing it, so R2 counts from that key
            let mut resized = false;
            for up in [false, true] {
                let key = if up { KeyCode::Up } else { KeyCode::Down };
                let mut last = if resized { None } else { Some(p.top[s]) };
                resized = false;
                for tries in 0.. {
                    let what = format!("{shape}, {key:?} {tries} at {}x{}", area.width, area.height);
                    assert!(tries < 2000, "{what}: the walk never stops");
                    let before = (p.cur.get(s).copied(), p.top[s]);
                    assert_eq!(p.key(&th, key, area), Step::Stay);
                    let after = (p.cur.get(s).copied(), p.top[s]);
                    scr = screen(&mut term, &p, area);
                    // #2665: a move onto or off an option with a preview folds one preview and
                    // unfolds another, so the lines above the view change and the top's index
                    // may go either way: R2 then asks that the cursor moved the key's way
                    let has_preview = |c: Option<usize>| {
                        let q = p.ask.questions.get(s);
                        c.and_then(|c| q?.options.get(c)).is_some_and(|o| o.preview.is_some())
                    };
                    let folds = after.0 != before.0 && (has_preview(before.0) || has_preview(after.0));
                    if folds {
                        let on = if up { after.0 < before.0 } else { after.0 > before.0 };
                        assert!(on, "{what}: R2 the cursor went from {before:?} to {after:?}:\n{scr}");
                    } else if let Some(t) = last {
                        let kept = if up { after.1 <= t } else { after.1 >= t };
                        assert!(kept, "{what}: R2 the top went back from {t} to {}:\n{scr}", after.1);
                    }
                    last = Some(after.1);
                    resized = false;
                    assert!(shows_cursor(&p, s, &scr), "{what}: R3 the cursor {after:?} is off screen:\n{scr}");
                    k += 1;
                    if k == at {
                        area = Rect::new(0, 0, rw, rh);
                        term = Terminal::new(TestBackend::new(rw, rh)).unwrap();
                        last = None;
                        resized = true;
                        scr = screen(&mut term, &p, area);
                        assert!(
                            shows_cursor(&p, s, &scr),
                            "{what}: R4 off screen after a resize to {rw}x{rh}:\n{scr}"
                        );
                    }
                    if after == before {
                        break;
                    }
                }
            }
            assert_eq!(
                (p.cur.get(s).copied().unwrap_or(0), p.top[s]),
                (0, 0),
                "{shape}: ↑ did not end at the first line:\n{scr}"
            );
            for m in &want {
                assert!(
                    seen.contains(m.as_str()),
                    "{shape}: R1 {m:?} was never on screen; the last screen:\n{scr}"
                );
            }
        }
    }
}

/// #2665: an option with the preview Claude Code shows while it has focus.
fn previewed(label: &str, description: &str, preview: &str) -> Choice {
    Choice {
        label: label.into(),
        description: description.into(),
        preview: Some(preview.into()),
    }
}

/// #2665: one question of three layouts, Compact with a preview of 6 lines, Grouped with one of
/// 10, Cards with none.
fn layouts() -> Ask {
    Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(
            "Layout",
            "Which layout for the list?",
            vec![
                previewed(
                    "Compact",
                    "one line per row",
                    "id  name   state\n1   build  done\n2   lint   running\n3   test   waiting\n4   docs   idle\n5   ship   idle",
                ),
                previewed(
                    "Grouped",
                    "rows under their state",
                    "running\n  2  lint\nwaiting\n  3  test\nidle\n  4  docs\n  5  ship\ndone\n  1  build\n  6  bench",
                ),
                choice("Cards", "a box per row, no preview"),
            ],
        )],
    }
}

/// #2665 rows 1-3: the focused option's preview under its description, after a gutter, at most
/// half the rows (2 to 12), then "… N more lines". At 80x20 (15 rows, 7 lines) on Grouped, in
/// both tiers, and at the 40x10 floor (5 rows, 2 lines) after two ↓ inside Compact.
#[test]
fn the_focused_options_preview_shows_capped_with_its_cut_line() {
    let mut p = Popup::open(layouts());
    keys(&mut p, &[KeyCode::Down]);
    assert_eq!(p.cur[0], 1);
    golden("ask-popup-preview-80", &draw(80, 20, &Theme::fixed(), &p));
    let ascii = Theme {
        g: Glyphs::ascii(),
        ..Theme::fixed()
    };
    golden("ask-popup-preview-ascii", &draw(80, 20, &ascii, &p));
    let mut p = Popup::open(layouts());
    let floor = Rect::new(0, 0, 40, 10);
    for _ in 0..2 {
        assert_eq!(p.key(&Theme::fixed(), KeyCode::Down, floor), Step::Stay);
    }
    assert_eq!(p.cur[0], 0, "two ↓ scroll inside Compact");
    golden("ask-popup-preview-min", &draw(40, 10, &Theme::fixed(), &p));
}

/// #2665 row 4: only the focused option's preview shows. At open Compact's first line shows and
/// none of Grouped's; after ↓ the other way round.
#[test]
fn only_the_focused_options_preview_shows() {
    let th = Theme::fixed();
    let mut p = Popup::open(layouts());
    let s = draw(80, 20, &th, &p);
    assert!(s.contains("id  name   state") && !s.contains("  5  ship"), "at open:\n{s}");
    keys(&mut p, &[KeyCode::Down]);
    let s = draw(80, 20, &th, &p);
    assert!(s.contains("  5  ship") && !s.contains("id  name   state"), "after ↓:\n{s}");
}

/// #2665 row 5: a preview line wider than the room is cut by the ellipsis, not wrapped, so the
/// preview takes as many rows as it has lines.
#[test]
fn a_wide_preview_line_is_cut_not_wrapped() {
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(
            "Wide",
            "Wide?",
            vec![previewed("Long", "a wide line", &format!("{}\nend", "x".repeat(100)))],
        )],
    };
    let s = draw(60, 20, &Theme::fixed(), &Popup::open(a));
    let xs: Vec<&str> = s.lines().filter(|l| l.contains("│ xxx")).collect();
    assert_eq!(xs.len(), 1, "one row of x:\n{s}");
    assert!(xs[0].contains("x…"), "cut by the ellipsis:\n{s}");
    assert!(s.contains("│ end"), "the next line follows:\n{s}");
}

/// #2665 row 6: a preview's ESC, bidi control and line separator are not drawn: the popup cleans
/// it with pick::clean_lines, as it cleans every other field.
#[test]
fn a_previews_control_characters_are_dropped() {
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(
            "Raw",
            "Raw?",
            vec![previewed("One", "raw text", "a\u{1b}[31mb\u{202e}c\u{2028}d")],
        )],
    };
    let s = draw(60, 20, &Theme::fixed(), &Popup::open(a));
    assert!(s.contains("│ a[31mbcd"), "the cleaned line:\n{s}");
}

/// #2665 row 7: ↓ onto an option whose preview takes it past the bottom brings in all of it, label
/// to last line, as the move lays out the option with its preview. At 60x12 (7 rows, 3 preview
/// lines) Second's label and description show at open, and its preview only once it has focus.
#[test]
fn moving_onto_an_option_with_a_preview_shows_it_whole() {
    let th = Theme::fixed();
    let area = Rect::new(0, 0, 60, 12);
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(
            "Pick",
            "Pick one?",
            vec![
                choice("First", "alpha"),
                previewed("Second", "beta", "zeta1\nzeta2\nzeta3"),
                choice("Third", "gamma"),
            ],
        )],
    };
    let mut p = Popup::open(a);
    let s = draw(60, 12, &th, &p);
    assert!(s.contains("beta") && !s.contains("zeta1"), "Second without its preview:\n{s}");
    assert_eq!(p.key(&th, KeyCode::Down, area), Step::Stay);
    assert_eq!(p.cur[0], 1);
    let s = draw(60, 12, &th, &p);
    assert!(s.contains("Second") && s.contains("zeta3"), "↓ shows the whole of Second:\n{s}");
}

/// #2665 row 8: under NO_COLOR a preview and its cut line keep the default colours, write no
/// colour escape, and still show by their glyphs and words.
#[test]
fn under_no_color_a_preview_shows_by_its_glyphs() {
    let th = Theme::no_color();
    let mut p = Popup::open(layouts());
    keys(&mut p, &[KeyCode::Down]);
    let buf = buffer(80, 20, &th, &p);
    for c in &buf.content {
        assert_eq!((c.fg, c.bg), (Color::Reset, Color::Reset), "{:?} is coloured", c.symbol());
    }
    let mut bytes: Vec<u8> = Vec::new();
    let w = usize::from(buf.area.width);
    let cells = buf.content.iter().enumerate().map(|(i, c)| ((i % w) as u16, (i / w) as u16, c));
    WideCellBackend::new(&mut bytes).draw(cells).unwrap();
    assert_eq!(colour_sets(&bytes), Vec::<String>::new());
    let s = draw(80, 20, &th, &p);
    assert!(
        s.contains("│ running") && s.contains("… 3 more lines"),
        "the gutter and the cut line:\n{s}"
    );
}

/// #2665: clean turns a tab into one space, so a preview indented by tabs shows each tab as one
/// column.
#[test]
fn a_tab_in_a_preview_shows_as_one_space() {
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(
            "Code",
            "Code?",
            vec![previewed("Main", "the entry point", "fn main() {\n\tlet x = 1;\n}")],
        )],
    };
    let s = draw(60, 20, &Theme::fixed(), &Popup::open(a));
    assert!(
        s.contains("│ fn main() {") && s.contains("│  let x = 1;") && s.contains("│ }"),
        "{s}"
    );
}

/// #2665 row 9: ↓ off an option whose preview folds keeps the top the draw shows. At 60x12 the
/// view has 7 rows. First, with its 4-line description and its preview of 3 lines and a cut
/// line, takes 9, so five ↓ scroll the view to line 4 and move the cursor to Second. First then
/// folds to 5 lines, the question to 8, and the last top that shows Second is 1. Without the fix
/// the popup kept 4, and the next ↓ moved the view up from 4 to 1.
#[test]
fn moving_off_a_folding_preview_keeps_the_top_on_screen() {
    let th = Theme::fixed();
    let area = Rect::new(0, 0, 60, 12);
    let rows: Vec<String> = (1..=10).map(|k| format!("row{k}")).collect();
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: vec![one(
            "Pick",
            "Pick one?",
            vec![previewed("First", "d1\nd2\nd3\nd4", &rows.join("\n")), choice("Second", "")],
        )],
    };
    let mut p = Popup::open(a);
    for k in 0..5 {
        assert_eq!(p.key(&th, KeyCode::Down, area), Step::Stay, "↓ {k}");
    }
    assert_eq!((p.cur[0], p.top[0]), (1, 1), "\n{}", draw(60, 12, &th, &p));
    assert_eq!(p.key(&th, KeyCode::Down, area), Step::Stay);
    assert_eq!((p.cur[0], p.top[0]), (1, 1), "↓ on the last option moved the view");
}

/// #2665 row 10: at 80x40 the view has 35 rows, half of it 17, so the cap's ceiling of 12 holds:
/// a preview of 13 lines shows 12 and `… 1 more line`, its word singular, and one of 12 lines
/// shows whole with no cut line.
#[test]
fn a_preview_shows_at_most_12_lines() {
    let th = Theme::fixed();
    let shown = |n: usize| {
        let rows: Vec<String> = (1..=n).map(|k| format!("row{k}")).collect();
        let a = Ask {
            use_id: "toolu_01".into(),
            questions: vec![one("Pick", "Pick one?", vec![previewed("First", "", &rows.join("\n"))])],
        };
        draw(80, 40, &th, &Popup::open(a))
    };
    let s = shown(13);
    assert!(s.contains("│ row12") && !s.contains("row13"), "12 of 13 lines:\n{s}");
    assert!(s.contains("… 1 more line ") && !s.contains("more lines"), "one line left:\n{s}");
    let s = shown(12);
    assert!(s.contains("│ row12") && !s.contains("more line"), "12 lines whole:\n{s}");
}

/// #2665 row 11: at 40x10 three long headers wrap the step line to 3 lines, which leaves a view
/// of 3 rows, half of it 1, so the cap's floor of 2 holds: a preview of 5 lines shows 2 and
/// `… 3 more lines`.
#[test]
fn a_preview_shows_at_least_2_lines() {
    let th = Theme::fixed();
    let area = Rect::new(0, 0, 40, 10);
    let rows: Vec<String> = (1..=5).map(|k| format!("row{k}")).collect();
    let long = |c: &str| c.repeat(20);
    let a = Ask {
        use_id: "toolu_01".into(),
        questions: vec![
            one(&long("a"), "Pick one?", vec![previewed("First", "", &rows.join("\n"))]),
            one(&long("b"), "Next?", vec![choice("Yes", "")]),
            one(&long("c"), "Last?", vec![choice("No", "")]),
        ],
    };
    let mut p = Popup::open(a);
    let mut seen = draw(40, 10, &th, &p);
    for k in 0..6 {
        assert_eq!(p.key(&th, KeyCode::Down, area), Step::Stay, "↓ {k}");
        seen.push_str(&draw(40, 10, &th, &p));
    }
    assert!(seen.contains("│ row2") && !seen.contains("row3"), "2 of 5 lines:\n{seen}");
    assert!(seen.contains("… 3 more lines"), "the cut line:\n{seen}");
}
