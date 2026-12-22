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
