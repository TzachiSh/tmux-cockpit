//! `cockpit-tui layouts`, the saves picker (#1691 task 5): the view alone, with no tmux, tty,
//! clock or saves folder. The saves, the plans and the last report are handed to it, as
//! `layouts::main` does from `layout::listed`, `layout::plan_text` and `layout::last_report`.
use cockpit_tui::layout::{Listed, Report};
use cockpit_tui::layouts::{Args, Step, View, change, draw, parse_args};
use cockpit_tui::sessions::Act;
use cockpit_tui::theme::{Glyphs, Theme};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;

const NOW: u64 = 1_795_965_000_000;
const BIG: Rect = Rect::new(0, 0, 80, 24);
const NEWEST: &str = "1795964400000-manual.json";
const SECOND: &str = "1795960800000-manual.json";

fn save(name: &str, counts: Result<[usize; 5], &str>) -> Listed {
    Listed {
        name: name.into(),
        trigger: "manual".into(),
        ms: name[..13].parse().unwrap(),
        counts: counts.map_err(String::from),
    }
}

/// Four saves, newest first: 10 minutes, 70 minutes, 2 hours and 4 hours old. The third cannot
/// be read.
fn fixture() -> Vec<Listed> {
    vec![
        save(NEWEST, Ok([2, 5, 9, 3, 1])),
        save(SECOND, Ok([3, 6, 21, 4, 1])),
        save("1795957800000-manual.json", Err("not JSON: EOF while parsing")),
        save("1795950600000-manual.json", Ok([3, 6, 21, 4, 1])),
    ]
}

fn args(resurrect: Option<&str>) -> Args {
    Args {
        resurrect: resurrect.map(Into::into),
    }
}

fn view() -> View {
    View::new(fixture(), NOW, &args(None), Glyphs::unicode())
}

const PLAN: &str = "work:0.0  restore: shell in ~/src\nwork:0.1  restore: claude 3f2a in ~/src\nwork:1.0  already there\nops:0.0  fail: folder ~/gone is not there (shell)\nrestore 2 of 4 panes, 1 already there or running, 1 fail\n";

fn report_of(save: &str) -> Report {
    Report {
        save: save.into(),
        body: "work:0.0  restored: shell in ~/src\nrestored 8 of 9 panes, 0 already there or running, 1 failed\n".into(),
        ms: NOW - 40 * 60 * 1000,
    }
}

fn k(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn press(v: &mut View, e: KeyEvent) -> Step {
    v.key(e, BIG)
}

fn restore(name: &str) -> Step {
    Step::Act(Act {
        line: format!("restore {name}"),
        text: None,
        expect: None,
    })
}

fn draw_at(v: &mut View, w: u16, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    let th = Theme::fixed();
    t.draw(|f| draw(f, f.area(), v, &th)).unwrap();
    t.backend().to_string()
}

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

fn selected(v: &View) -> &str {
    &v.selected().unwrap().name
}

// --- the change from the save before ------------------------------------------

#[test]
fn the_change_names_the_panes_then_the_windows_then_the_sessions() {
    let n = |s, w, p| Ok([s, w, p, 0, 0]);
    assert_eq!(change(&n(2, 5, 9), Some(&n(3, 6, 21))), "12 panes fewer");
    assert_eq!(change(&n(2, 5, 10), Some(&n(2, 5, 9))), "1 pane more");
    assert_eq!(change(&n(2, 5, 9), Some(&n(2, 4, 9))), "1 window more");
    assert_eq!(change(&n(2, 3, 9), Some(&n(2, 5, 9))), "2 windows fewer");
    assert_eq!(change(&n(3, 5, 9), Some(&n(2, 5, 9))), "1 session more");
    assert_eq!(change(&n(2, 5, 9), Some(&n(2, 5, 9))), "same size");
    assert_eq!(change(&Err("x".into()), Some(&n(2, 5, 9))), "");
    assert_eq!(change(&n(2, 5, 9), Some(&Err("x".into()))), "");
    assert_eq!(change(&n(2, 5, 9), None), "");
}

// --- the keys ------------------------------------------------------------------

#[test]
fn enter_restores_the_selected_save() {
    let mut v = view();
    assert_eq!(press(&mut v, k(KeyCode::Enter)), restore(NEWEST));
    assert_eq!(press(&mut v, k(KeyCode::Down)), Step::Continue);
    assert_eq!(press(&mut v, k(KeyCode::Enter)), restore(SECOND));
}

#[test]
fn j_and_k_move_and_other_letters_type_nothing() {
    let mut v = view();
    assert_eq!(press(&mut v, k(KeyCode::Char('j'))), Step::Continue);
    assert_eq!(selected(&v), SECOND);
    assert_eq!(press(&mut v, k(KeyCode::Char('k'))), Step::Continue);
    assert_eq!(selected(&v), NEWEST);
    assert_eq!(press(&mut v, k(KeyCode::Char('x'))), Step::Continue);
    assert_eq!((v.pick.query.as_str(), v.pick.shown.len()), ("", 4));
    // ⌫ and ^U have no filter to edit: the selection stays where it is
    press(&mut v, k(KeyCode::Down));
    press(&mut v, k(KeyCode::Backspace));
    press(&mut v, ctrl('u'));
    assert_eq!(selected(&v), SECOND);
}

#[test]
fn s_saves_now_and_esc_q_and_ctrl_c_cancel() {
    let mut v = view();
    assert_eq!(press(&mut v, k(KeyCode::Char('s'))), Step::Save);
    assert_eq!(press(&mut v, k(KeyCode::Esc)), Step::Cancel);
    assert_eq!(press(&mut v, k(KeyCode::Char('q'))), Step::Cancel);
    assert_eq!(press(&mut v, ctrl('c')), Step::Cancel);
}

#[test]
fn with_no_save_enter_restores_nothing() {
    let mut v = View::new(Vec::new(), NOW, &args(None), Glyphs::unicode());
    assert_eq!(press(&mut v, k(KeyCode::Enter)), Step::Continue);
    assert_eq!(press(&mut v, k(KeyCode::Char('s'))), Step::Save);
}

#[test]
fn a_click_selects_and_a_second_click_on_it_restores() {
    let mut v = view();
    // draw once, so the list knows where it starts
    draw_at(&mut v, 80, 24);
    let click = |row| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 4,
        row,
        modifiers: KeyModifiers::NONE,
    };
    assert_eq!(v.mouse(click(3), BIG), Step::Continue);
    assert_eq!(selected(&v), SECOND);
    assert_eq!(v.mouse(click(3), BIG), restore(SECOND));
}

// --- the preview -----------------------------------------------------------------

/// A plan is asked for once while it is read, and once read it is kept. Only the newest asked
/// is pending, so an answer for another save leaves it pending.
#[test]
fn the_preview_asks_for_each_saves_plan_once() {
    let mut v = view();
    assert_eq!(v.plan_request().as_deref(), Some(NEWEST));
    assert_eq!(v.plan_request(), None);
    press(&mut v, k(KeyCode::Down));
    assert_eq!(v.plan_request().as_deref(), Some(SECOND));
    assert_eq!(v.plan_request(), None);
    // NEWEST's answer comes after SECOND was asked: SECOND stays pending
    v.set_plan(NEWEST, Ok(PLAN.into()));
    assert_eq!(v.plan_request(), None);
    press(&mut v, k(KeyCode::Up));
    assert_eq!(v.plan_request(), None);
    press(&mut v, k(KeyCode::Down));
    assert_eq!(v.plan_request(), None);
    v.set_plan(SECOND, Ok(PLAN.into()));
    assert_eq!(v.plan_request(), None);
    // an unreadable save has no plan to ask for
    press(&mut v, k(KeyCode::Down));
    assert_eq!(v.plan_request(), None);
}

#[test]
fn the_preview_is_the_plan_and_the_last_report_when_it_was_of_this_save() {
    let th = Theme::fixed();
    let mut v = view();
    v.set_report(Some(report_of(NEWEST)));
    let waiting = v.preview(&th, 60);
    assert!(waiting.contains("reading what a restore would do"), "{waiting}");
    v.set_plan(NEWEST, Ok(PLAN.into()));
    // wide enough that no line wraps
    let p = v.preview(&th, 80);
    let head = "2 sessions, 5 windows, 9 panes (3 claude, 1 ssh)\n12 panes fewer than the save before";
    assert!(p.starts_with(&format!("{NEWEST} · 10m ago\n{head}\n\n{PLAN}")), "{p}");
    assert!(p.contains("last restore, 40m ago"), "{p}");
    assert!(p.ends_with("restored 8 of 9 panes, 0 already there or running, 1 failed"), "{p}");
    v.set_report(Some(report_of(SECOND)));
    assert!(!v.preview(&th, 60).contains("last restore"));
}

/// No preview line is cut as drawn, whatever its length: each part of a wrapped line, its
/// indent included, fits the preview.
#[test]
fn no_preview_line_is_cut_as_drawn() {
    for n in 1..90 {
        let mut v = view();
        let reason = format!("ops:0.0  fail: folder gone: /home/someone/{} (shell)\n", "x".repeat(n));
        v.set_plan(NEWEST, Ok(format!("{reason}{reason}")));
        let screen = draw_at(&mut v, 80, 40);
        assert!(!screen.contains('…'), "a part of {n} was cut:\n{screen}");
    }
}

/// A failed pane's reason is wrapped, never cut, in a narrow preview.
#[test]
fn a_long_plan_line_is_wrapped_not_cut() {
    let th = Theme::fixed();
    let mut v = view();
    v.set_plan(
        NEWEST,
        Ok("ops:0.0  fail: the account dir /home/someone/.claude-work is not there (claude 3f2a)\n".into()),
    );
    let p = v.preview(&th, 40);
    assert!(p.lines().all(|l| l.chars().count() <= 37), "{p}");
    assert!(p.contains("ops:0.0  fail:") && p.contains("(claude 3f2a)"), "{p}");
}

#[test]
fn a_plan_that_was_refused_says_why_and_an_unreadable_save_says_so() {
    let th = Theme::fixed();
    let mut v = view();
    v.set_plan(NEWEST, Err("the live read left out 1 pane whose row did not parse".into()));
    assert!(
        v.preview(&th, 80)
            .contains("✕ the live read left out 1 pane whose row did not parse")
    );
    press(&mut v, k(KeyCode::Down));
    press(&mut v, k(KeyCode::Down));
    let p = v.preview(&th, 60);
    assert!(p.contains("cannot be read: not JSON: EOF while parsing"), "{p}");
}

// --- the header --------------------------------------------------------------

/// The two warnings, with the short form of scripts/lib/resurrect.sh's advice: drop both
/// plugins from tmux.conf (#1691).
const WARN_CONTINUUM: &str = "⚠ continuum restores first · drop it and tmux-resurrect from tmux.conf";
const WARN_RESURRECT: &str = "⚠ tmux-resurrect is loaded · drop it and tmux-continuum from tmux.conf";

#[test]
fn the_header_warns_while_continuum_restores_or_tmux_resurrect_is_loaded() {
    let v = View::new(fixture(), NOW, &args(Some("continuum")), Glyphs::unicode());
    assert_eq!(v.header(), WARN_CONTINUUM);
    let mut v = View::new(fixture(), NOW, &args(Some("resurrect")), Glyphs::unicode());
    assert_eq!(v.header(), WARN_RESURRECT);
    assert_eq!(view().header(), "4 saves");
    // a note, such as what `s` saved, comes first until the next key
    v.note = Some("saved 1795964990000-manual.json".into());
    assert_eq!(v.header(), "saved 1795964990000-manual.json");
    press(&mut v, k(KeyCode::Down));
    assert_eq!(v.header(), WARN_RESURRECT);
}

/// The header is one row, cut to fit: each warning fits it whole at 80 columns.
#[test]
fn each_warning_is_shown_uncut_at_80_columns() {
    for (r, want) in [("continuum", WARN_CONTINUUM), ("resurrect", WARN_RESURRECT)] {
        let mut v = View::new(fixture(), NOW, &args(Some(r)), Glyphs::unicode());
        let screen = draw_at(&mut v, 80, 12);
        assert!(screen.lines().nth(1).is_some_and(|l| l.contains(want)), "{r}:\n{screen}");
    }
}

#[test]
fn the_arguments_are_resurrect_and_its_two_answers() {
    let a = |v: &[&str]| parse_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(a(&[]).unwrap().resurrect, None);
    assert_eq!(a(&["--resurrect", "continuum"]).unwrap().resurrect.as_deref(), Some("continuum"));
    assert_eq!(a(&["--resurrect", "resurrect"]).unwrap().resurrect.as_deref(), Some("resurrect"));
    assert!(a(&["--resurrect", "other"]).is_err());
    assert!(a(&["--resurrect"]).is_err());
    assert!(a(&["--x"]).is_err());
}

#[test]
fn a_reload_after_a_save_selects_the_save_it_names() {
    let mut v = view();
    press(&mut v, k(KeyCode::Down));
    let mut fresh = fixture();
    fresh.insert(0, save("1795964990000-manual.json", Ok([2, 5, 9, 3, 1])));
    v.reload(fresh, NOW, BIG, Some("1795964990000-manual.json"));
    assert_eq!(selected(&v), "1795964990000-manual.json");
    assert_eq!(v.header(), "5 saves");
}

// --- the screen --------------------------------------------------------------------

#[test]
fn the_screen_at_80_columns() {
    let mut v = view();
    v.set_plan(NEWEST, Ok(PLAN.into()));
    v.set_report(Some(report_of(NEWEST)));
    golden("layouts-80", &draw_at(&mut v, 80, 24));
}

#[test]
fn the_screen_at_40_columns_has_no_preview() {
    let mut v = view();
    golden("layouts-40", &draw_at(&mut v, 40, 14));
}

#[test]
fn the_screen_with_no_save() {
    let mut v = View::new(Vec::new(), NOW, &args(None), Glyphs::unicode());
    golden("layouts-empty", &draw_at(&mut v, 80, 14));
}

#[test]
fn the_screen_warns_of_continuum() {
    let mut v = View::new(fixture(), NOW, &args(Some("continuum")), Glyphs::unicode());
    v.set_plan(NEWEST, Ok(PLAN.into()));
    golden("layouts-continuum", &draw_at(&mut v, 80, 12));
}

#[test]
fn f1_shows_the_keys() {
    let mut v = view();
    press(&mut v, k(KeyCode::F(1)));
    golden("layouts-help", &draw_at(&mut v, 80, 20));
}
