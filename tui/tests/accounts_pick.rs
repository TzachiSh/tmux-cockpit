//! `cockpit-tui accounts pick`, the accounts picker: the view alone, with no tmux, tty, clock or
//! state folder. The accounts and their readings are handed to it, as `fleet`'s `accounts pick` does
//! from the state folder, and the warning lines as `data::warn_lines` reads them. Every email,
//! name and figure here is made up.
//!
//! COCKPIT_BLESS=1 cargo test  rewrites the goldens.
use cockpit_tui::data::Lines;
use cockpit_tui::fleet::accounts_pick::{Account, Answers, Fit, Step, View, bar_cells, draw, fit, run};
use cockpit_tui::theme::{Glyphs, Theme};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;

const NOW: u64 = 1_795_965_000;
/// The popup scripts/tm opens on a client 100 columns wide, inside its border: 90 by 14.
const BIG: Rect = Rect::new(0, 0, 88, 12);
/// The lines `@cockpit_warn_5h` and `@cockpit_warn_7d` take when unset.
const LINES: Lines = Lines {
    five: Some(10),
    week: Some(3),
};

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

fn account(name: &str, reading: Option<String>) -> Account {
    Account {
        name: name.into(),
        email: Ok(None),
        reading: Ok(reading),
        login: Some(Ok(true)),
    }
}

fn with_email(a: Account, email: &str) -> Account {
    Account {
        email: Ok(Some(email.into())),
        ..a
    }
}

/// Four accounts. `main` has 9% of its 5-hour window left, under its line, and 47% of its week.
/// `2` has no 5-hour window and 88% of its week. `work`'s 5-hour window is full: it is closed
/// for 41 minutes, and 19% of its week is left; its email is the longest, 36 cells. `backup` has
/// no reading.
fn fixture() -> Vec<Account> {
    vec![
        with_email(
            account(
                "main",
                Some(format!("{}_91_{}_53_{}", NOW - 60, NOW + 4320, NOW + 3 * 86400 + 5000)),
            ),
            "alex@example.com",
        ),
        with_email(
            account("2", Some(format!("{}_-_-_12_{}", NOW - 60, NOW + 4 * 86400 + 100))),
            "alex.side@example.net",
        ),
        with_email(
            account(
                "work",
                Some(format!("{}_100_{}_81_{}", NOW - 60, NOW + 2400, NOW + 2 * 86400 + 600)),
            ),
            "alexander.longname.work@corp.example",
        ),
        with_email(account("backup", None), "alex+backup@example.org"),
    ]
}

fn view_of(accounts: Vec<Account>) -> View {
    View::new(accounts, NOW, LINES, Glyphs::unicode())
}

fn view() -> View {
    view_of(fixture())
}

fn one(reading: &str) -> View {
    view_of(vec![account("main", Some(reading.into()))])
}

fn draw_with(v: &mut View, w: u16, h: u16, th: &Theme) -> Terminal<TestBackend> {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| draw(f, f.area(), v, th)).unwrap();
    t
}

fn draw_at(v: &mut View, w: u16, h: u16) -> String {
    draw_with(v, w, h, &Theme::fixed()).backend().to_string()
}

fn text(l: &Line) -> String {
    l.spans.iter().map(|s| s.content.as_ref()).collect()
}

/// The style of the span that reads `s` in `l`.
fn style_of(l: &Line, s: &str) -> Style {
    l.spans
        .iter()
        .find(|x| x.content == s)
        .unwrap_or_else(|| panic!("no span {s:?} in {:?}", text(l)))
        .style
}

fn k(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn the_picker_at_100_columns() {
    golden("accounts-100", &draw_at(&mut view(), 88, 12));
}

/// At 60 columns the popup is the client's width, and the bars take 5 cells.
#[test]
fn the_picker_at_60_columns_shrinks_the_bars() {
    golden("accounts-60", &draw_at(&mut view(), 58, 12));
}

#[test]
fn f1_shows_the_keys() {
    let mut v = view();
    assert_eq!(v.key(k(KeyCode::F(1)), Rect::new(0, 0, 88, 20)), Step::Continue);
    golden("accounts-help", &draw_at(&mut v, 88, 20));
}

#[test]
fn the_layout_steps_down_as_the_row_narrows() {
    let f = |email, bar, resets| Fit { email, bar, resets };
    // the email's column, 20 cells at least, cut in the middle: 36 is the longest email
    assert_eq!(fit(86, 6, 36), f(23, 10, true));
    assert_eq!(fit(81, 6, 36), f(28, 5, true));
    assert_eq!(fit(71, 6, 36), f(0, 10, true), "under 20 cells, the email goes to the header");
    assert_eq!(fit(86, 6, 16), f(16, 10, true), "an email under 20 cells takes its own width");
    assert_eq!(fit(86, 6, 0), f(0, 10, true), "no email, no column");
    assert_eq!(fit(61, 6, 36), f(0, 10, true));
    assert_eq!(fit(60, 6, 36), f(0, 5, true), "the header's last resets takes a cell more");
    assert_eq!(fit(56, 6, 36), f(0, 5, true));
    assert_eq!(fit(40, 6, 36), f(0, 0, true));
    assert_eq!(fit(30, 6, 36), f(0, 0, false));
    assert_eq!(fit(0, 6, 36), f(0, 0, false), "the floor");
}

/// pick.rs cuts a header wider than a row with an ellipsis, and the last `resets` runs a cell past
/// its window.
#[test]
fn the_header_fits_every_width_a_row_has() {
    let v = view();
    for w in 26..=200 {
        let h = v.header(w);
        assert!(h.chars().count() <= w, "at {w}: {h:?}");
    }
}

/// pick.rs draws no list narrower than its floor, 28 columns, where a row has 26 cells.
#[test]
fn every_row_fits_its_width() {
    let (v, th) = (view(), Theme::fixed());
    for w in 26..=200 {
        for i in 0..4 {
            for sel in [false, true] {
                let l = v.line(i, sel, w, &th);
                assert!(l.width() <= w, "row {i} at {w}: {} cells: {:?}", l.width(), text(&l));
            }
        }
    }
}

#[test]
fn a_bar_is_the_share_left_in_whole_and_half_cells() {
    assert_eq!(bar_cells(62, 10), (6, false));
    assert_eq!(bar_cells(65, 10), (6, true));
    assert_eq!(bar_cells(9, 10), (0, true));
    assert_eq!(bar_cells(0, 10), (0, false));
    assert_eq!(bar_cells(100, 10), (10, false));
    assert_eq!(bar_cells(47, 5), (2, false));
}

/// The figure and the bar are what is left, as on the board's tile, where `5h 9%` is 9% left.
#[test]
fn a_row_shows_what_is_left_of_each_window_and_when_it_resets() {
    let row = text(&view().line(0, false, 86, &Theme::fixed()));
    assert_eq!(
        row,
        "  main    alex@example.com         5h ╸─────────   9% 1h12m  7d ━━━━╸─────  47% 3d   "
    );
}

/// On a client that takes no UTF-8 the bar is ASCII: `=` a whole cell, `-` a half and `.` the track.
#[test]
fn an_ascii_bar_is_whole_half_and_track_cells() {
    let v = View::new(fixture(), NOW, LINES, Glyphs::ascii());
    let row = text(&v.line(0, false, 86, &Theme::fixed()));
    assert_eq!(
        row,
        "  main    alex@example.com         5h -.........   9% 1h12m  7d ====-.....  47% 3d   "
    );
}

#[test]
fn a_window_takes_done_above_its_line_and_error_at_or_under_it() {
    let th = Theme::fixed();
    let r = |u5: u8, u7: u8| format!("{}_{u5}_{}_{u7}_{}", NOW - 60, NOW + 3600, NOW + 86400);
    let at = one(&r(90, 97));
    let l = at.line(0, false, 86, &th);
    assert_eq!(style_of(&l, " 10%").fg, Some(th.error), "10% left at the 5h line of 10");
    assert_eq!(style_of(&l, "  3%").fg, Some(th.error), "3% left at the 7d line of 3");
    let over = one(&r(89, 96));
    let l = over.line(0, false, 86, &th);
    assert_eq!(style_of(&l, " 11%").fg, Some(th.done));
    assert_eq!(style_of(&l, "  4%").fg, Some(th.done));
}

#[test]
fn the_full_window_of_a_closed_account_takes_needs_and_its_other_window_its_own() {
    let (v, th) = (view(), Theme::fixed());
    let l = v.line(2, false, 86, &th);
    assert_eq!(style_of(&l, "  0%").fg, Some(th.needs));
    assert_eq!(style_of(&l, " 19%").fg, Some(th.done));
    let l = v.line(0, false, 86, &th);
    assert_eq!(style_of(&l, "  9%").fg, Some(th.error), "under its line, but not closed");
}

/// In the minute past its reset a closed account has no window open: it says how long it stays
/// closed, in the needs colour.
#[test]
fn an_account_in_its_grace_says_closed() {
    let th = Theme::fixed();
    let v = one(&format!("{}_100_{}_-_-", NOW - 600, NOW - 30));
    let l = v.line(0, false, 86, &th);
    assert_eq!(style_of(&l, "closed 30s").fg, Some(th.needs));
}

/// #1846: a row's name is faint until its folder's claude says whether it is logged in, then drawn
/// as any. A folder that is not logged in says so in place of its windows, in the needs colour,
/// and one whose claude gave no answer says its login is unknown. Its digit still starts it.
#[test]
fn a_row_shows_its_folders_login_as_its_claude_answers() {
    let th = Theme::fixed();
    let due = |name: &str| Account {
        login: None,
        ..account(name, None)
    };
    let mut v = view_of(vec![due("main"), due("2"), due("3")]);
    assert!(v.checking());
    assert_eq!(style_of(&v.line(0, false, 86, &th), "main").fg, Some(th.faint));
    assert_eq!(text(&v.line(0, false, 86, &th)), "  main  no reading");
    v.logged(0, Ok(true));
    v.logged(1, Ok(false));
    assert!(v.checking(), "3 has not answered");
    v.logged(2, Err("zz-claude auth status exited 3".into()));
    assert!(!v.checking());
    v.logged(3, Ok(false)); // no fourth account: nothing changes
    let (main, two, three) = (v.line(0, false, 86, &th), v.line(1, false, 86, &th), v.line(2, false, 86, &th));
    assert_eq!(style_of(&main, "main").fg, Some(th.value));
    assert_eq!(text(&main), "  main  no reading");
    assert_eq!(text(&two), "  2     not logged in");
    assert_eq!(style_of(&two, "not logged in").fg, Some(th.needs));
    assert_eq!(text(&three), "  3     login unknown");
    assert_eq!(style_of(&three, "login unknown").fg, Some(th.meta));
    assert_eq!(v.key(k(KeyCode::Char('2')), BIG), Step::Start("2".into()));
}

/// #2018: a check that ends with no answer leaves no row waiting. Once every check has ended, the
/// answers' channel is closed and no answer can still come: each row still due says its login is
/// unknown, and the picker waits for none. An answer sent before the close is read as it came.
/// As for any login with no answer (#2017), the picker logs each such row by the account's name,
/// with the reason the check ended with no answer. Only the lines that name this test's accounts
/// are read, as another test here can log a line of its own meanwhile.
#[test]
fn a_check_that_ends_with_no_answer_leaves_no_row_waiting() {
    let th = Theme::fixed();
    let due = |name: &str| Account {
        login: None,
        ..account(name, None)
    };
    let dir = std::env::temp_dir().join(format!("cockpit-accounts-pick-2018-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("tui.log");
    let mut v = view_of(vec![due("zz2018-a"), due("zz2018-b"), due("zz2018-c"), due("zz2018-d")]);
    let (tx, answers) = std::sync::mpsc::channel();
    tx.send((0, Ok(true))).unwrap();
    v.take_answers(&answers);
    assert!(v.checking(), "b, c and d are due while a check can still answer");
    tx.send((1, Ok(false))).unwrap();
    drop(tx);
    let held = test_env::env_lock();
    // SAFETY: under the binary's lock, which every test here that writes the environment takes.
    // The tests that can read COCKPIT_LOG meanwhile read it through std, whose own lock orders
    // any number of readers against this write.
    unsafe { test_env::set_var(&held, "COCKPIT_LOG", &log) };
    v.take_answers(&answers);
    // SAFETY: as for the set_var above.
    unsafe { test_env::remove_var(&held, "COCKPIT_LOG") };
    drop(held);
    let said = std::fs::read_to_string(&log).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!v.checking(), "no check is left to answer");
    let rows: Vec<String> = (0..4).map(|i| text(&v.line(i, false, 86, &th))).collect();
    assert_eq!(
        rows,
        [
            "  zz2018-a  no reading",
            "  zz2018-b  not logged in",
            "  zz2018-c  login unknown",
            "  zz2018-d  login unknown"
        ]
    );
    let ours: Vec<&str> = said
        .lines()
        .filter_map(|l| l.split_once(' ').map(|(_, s)| s))
        .filter(|s| s.contains("zz2018"))
        .collect();
    let want = [
        "accounts pick: zz2018-c: login unknown: the check ended with no answer",
        "accounts pick: zz2018-d: login unknown: the check ended with no answer",
    ];
    assert_eq!(ours, want, "the log:\n{said}");
}

/// #1846: the picker opens its screen before it asks any claude, so one that cannot draw asks
/// none: it exits as the screen's failure says, 2 for no terminal, and no login check starts.
#[test]
fn a_picker_that_cannot_draw_asks_no_claude() {
    let ask = || -> Answers { panic!("a login check started before the screen opened") };
    assert_eq!(run(fixture(), || Err(2), ask), 2);
}

/// #2017: a row has no room for why its login is unknown, so the picker logs it, one line in the
/// file COCKPIT_LOG names: the account's name and the reason its claude's check gave. An answer,
/// logged in or not, logs nothing. Another test here can log a line of its own meanwhile, so only
/// the lines that name this test's accounts are read.
#[test]
fn a_login_with_no_answer_logs_its_accounts_name_and_why_and_an_answer_logs_nothing() {
    let dir = std::env::temp_dir().join(format!("cockpit-accounts-pick-log-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("tui.log");
    let mut v = view_of(vec![
        account("zz2017-in", None),
        account("zz2017-out", None),
        account("zz2017-lost", None),
    ]);
    let held = test_env::env_lock();
    // SAFETY: under the binary's lock, which every test here that writes the environment takes.
    // The tests that can read COCKPIT_LOG meanwhile read it through std, whose own lock orders
    // any number of readers against this write.
    unsafe { test_env::set_var(&held, "COCKPIT_LOG", &log) };
    v.logged(0, Ok(true));
    v.logged(1, Ok(false));
    v.logged(2, Err("/zz/claude auth status gave no answer in 10s".into()));
    // SAFETY: as for the set_var above.
    unsafe { test_env::remove_var(&held, "COCKPIT_LOG") };
    drop(held);
    let said = std::fs::read_to_string(&log).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
    let ours: Vec<&str> = said
        .lines()
        .filter_map(|l| l.split_once(' ').map(|(_, s)| s))
        .filter(|s| s.contains("zz2017"))
        .collect();
    let want = "accounts pick: zz2017-lost: login unknown: /zz/claude auth status gave no answer in 10s";
    assert_eq!(ours, [want], "the log:\n{said}");
}

#[test]
fn an_account_with_no_reading_says_so() {
    let (v, th) = (view(), Theme::fixed());
    let l = v.line(3, false, 86, &th);
    assert_eq!(text(&l), "  backup  alex+backup@example.org  no reading");
    assert_eq!(style_of(&l, "no reading").fg, Some(th.meta));
}

#[test]
fn a_reading_five_minutes_old_draws_dim() {
    let th = Theme::fixed();
    for (age, dim) in [(300, true), (299, false)] {
        let v = one(&format!("{}_40_{}_12_{}", NOW - age, NOW + 3600, NOW + 86400));
        let l = v.line(0, false, 86, &th);
        for s in [" 60%", "━━━━━━", " 1h00m"] {
            assert_eq!(style_of(&l, s).add_modifier.contains(Modifier::DIM), dim, "{s:?} at {age} s");
        }
    }
}

#[test]
fn no_color_draws_no_colour() {
    let mut v = view();
    let t = draw_with(&mut v, 88, 12, &Theme::fixed());
    assert!(
        t.backend().buffer().content.iter().any(|c| c.fg == Theme::fixed().done),
        "the fixed theme colours a bar"
    );
    let t = draw_with(&mut v, 88, 12, &Theme::no_color());
    assert!(
        t.backend()
            .buffer()
            .content
            .iter()
            .all(|c| c.fg == Color::Reset && c.bg == Color::Reset)
    );
}

/// A long name is cut with an ellipsis, so the rest of the row keeps its place.
#[test]
fn a_long_name_is_cut() {
    let v = view_of(vec![account("a-very-long-account", None), account("2", None)]);
    let th = Theme::fixed();
    assert_eq!(text(&v.line(0, false, 86, &th)), "  a-very-long…  no reading");
    assert_eq!(text(&v.line(1, false, 86, &th)), "  2             no reading");
}

/// The weekly window says it runs ahead of its pace when the row has room.
#[test]
fn a_week_ahead_of_its_pace_says_so() {
    let th = Theme::fixed();
    // half the week gone and 80% used: 30 points ahead
    let v = one(&format!("{}_-_-_80_{}", NOW - 60, NOW + 302_400));
    assert!(
        text(&v.line(0, false, 86, &th)).ends_with(" ahead"),
        "{:?}",
        text(&v.line(0, false, 86, &th))
    );
    assert!(!text(&v.line(0, false, 50, &th)).contains("ahead"), "no room at 50");
}

#[test]
fn the_header_names_each_column_over_it() {
    let v = view();
    assert_eq!(
        v.header(86),
        "         email                    5h left            resets  7d left            resets"
    );
    let v = view_of(fixture().into_iter().map(|a| Account { email: Ok(None), ..a }).collect());
    assert_eq!(
        v.header(56),
        "         5h left       resets  7d left       resets",
        "no email at all"
    );
}

/// A long email is cut in the middle, so its row keeps the name and the rest in place.
#[test]
fn a_long_email_is_cut_in_the_middle() {
    let row = text(&view().line(2, false, 86, &Theme::fixed()));
    assert!(row.starts_with("  work    alexander.l…orp.example  5h "), "{row:?}");
}

/// With no room for the email's column, the line under the prompt names the selected account and
/// its email, and follows the selection.
#[test]
fn a_narrow_header_has_the_selected_rows_email() {
    let mut v = view();
    assert_eq!(v.header(56), "main · alex@example.com");
    v.key(k(KeyCode::Down), BIG);
    assert_eq!(v.header(56), "2 · alex.side@example.net");
    v.key(k(KeyCode::End), BIG);
    assert_eq!(v.header(56), "backup · alex+backup@example.org");
    assert_eq!(v.header(30), "backup · alex+backu…xample.org", "cut in the middle to the row");
    let mut v = view_of(vec![with_email(account("main", None), "alex@example.com"), account("2", None)]);
    v.key(k(KeyCode::Down), BIG);
    assert_eq!(v.header(56), "2 · no email");
}

/// An account whose global config names no email has a dash in the column, and an email's
/// control characters are dropped, as pick.rs drops them from any row.
#[test]
fn no_email_is_a_dash_and_an_email_draws_no_control_character() {
    let v = view_of(vec![
        with_email(account("main", None), "alex\u{1b}[31m@example.com"),
        account("2", None),
        with_email(account("3", None), "\u{1b}"),
    ]);
    let th = Theme::fixed();
    assert_eq!(text(&v.line(0, false, 86, &th)), "  main  alex[31m@example.com  no reading");
    assert_eq!(text(&v.line(1, false, 86, &th)), "  2     —                     no reading");
    assert_eq!(
        text(&v.line(2, false, 86, &th)),
        "  3     —                     no reading",
        "nothing left"
    );
    assert_eq!(style_of(&v.line(1, false, 86, &th), &format!("{:<20}", "—")).fg, Some(th.meta));
}

/// #1817: an account whose global config cannot be read says `email unknown` in the email's
/// column, in meta, and in the header when the column has no room, never the dash of no email.
#[test]
fn an_unreadable_config_is_email_unknown_and_not_no_email() {
    let v = view_of(vec![
        Account {
            email: Err("/h/.claude.json cannot be read, zz".into()),
            ..account("main", None)
        },
        account("2", None),
    ]);
    let th = Theme::fixed();
    let row = v.line(0, false, 86, &th);
    assert_eq!(text(&row), "  main  email unknown  no reading");
    assert_eq!(style_of(&row, "email unknown").fg, Some(th.meta));
    assert_eq!(v.header(20), "main · email unknown");
}

#[test]
fn a_digit_starts_that_rows_account_and_a_adds_one() {
    let mut v = view();
    assert_eq!(v.key(k(KeyCode::Char('1')), BIG), Step::Start("main".into()));
    assert_eq!(v.key(k(KeyCode::Char('3')), BIG), Step::Start("work".into()));
    assert_eq!(v.key(k(KeyCode::Char('5')), BIG), Step::Continue, "no fifth account");
    assert_eq!(v.key(k(KeyCode::Char('a')), BIG), Step::Add);
}

#[test]
fn enter_starts_the_selected_and_j_k_and_the_arrows_move() {
    let mut v = view();
    assert_eq!(v.key(k(KeyCode::Enter), BIG), Step::Start("main".into()));
    v.key(k(KeyCode::Down), BIG);
    v.key(k(KeyCode::Char('j')), BIG);
    assert_eq!(v.key(k(KeyCode::Enter), BIG), Step::Start("work".into()));
    v.key(k(KeyCode::Char('k')), BIG);
    assert_eq!(v.key(k(KeyCode::Enter), BIG), Step::Start("2".into()));
    v.key(k(KeyCode::Up), BIG);
    assert_eq!(v.key(k(KeyCode::Enter), BIG), Step::Start("main".into()));
}

#[test]
fn q_esc_and_ctrl_c_cancel_and_other_letters_do_nothing() {
    let mut v = view();
    v.key(k(KeyCode::Down), BIG);
    assert_eq!(v.key(k(KeyCode::Char('x')), BIG), Step::Continue);
    assert_eq!(v.pick.sel, 1, "a letter moves nothing");
    assert_eq!(v.key(k(KeyCode::Char('q')), BIG), Step::Cancel);
    assert_eq!(v.key(k(KeyCode::Esc), BIG), Step::Cancel);
    assert_eq!(v.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL), BIG), Step::Cancel);
}

#[test]
fn a_click_selects_and_a_second_click_on_it_starts_it() {
    let mut v = view();
    // the prompt, then the header: the list starts on the third row
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 4,
        row: 3,
        modifiers: KeyModifiers::NONE,
    };
    assert_eq!(v.mouse(click, BIG), Step::Continue);
    assert_eq!(v.pick.sel, 1);
    assert_eq!(v.mouse(click, BIG), Step::Start("2".into()));
}
