//! The board's TestBackend goldens and the contracts a golden cannot hold.
//! No tmux, no clock, no env: every fixture is a literal and every theme is
//! built by hand, so a failure means the layout moved and nothing else.
//!
//! COCKPIT_BLESS=1 cargo test  rewrites the goldens.
#[allow(dead_code)] // for its Scratch guard only, not write_exec
mod fake;

use cockpit_tui::board::{self, Act, EXTRAS, Focus, Grid, KEYS, Nav, Row, Sel, View};
use cockpit_tui::data::subagents::{Sub, SubState};
use cockpit_tui::data::{Draft, Pane, ReadFail, TmuxError};
use cockpit_tui::theme::{Glyphs, Theme};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use fake::Scratch;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use std::collections::{BTreeSet, HashSet};

fn golden(name: &str, got: &str) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");
    let path = format!("{dir}/{name}.txt");
    if std::env::var("COCKPIT_BLESS").as_deref() == Ok("1") {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(&path, got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing golden {path}; run COCKPIT_BLESS=1 cargo test"));
    assert_eq!(want, got, "\n{name} changed:\n--- want ---\n{want}\n--- got ---\n{got}");
}

fn draw(w: u16, h: u16, f: impl FnOnce(&mut ratatui::Frame)) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(f).unwrap();
    t.backend().to_string()
}

/// TestBackend's Display quotes every row, which is two columns a width check
/// must not count.
fn rows(screen: &str) -> Vec<&str> {
    screen
        .lines()
        .map(|l| l.strip_prefix('"').and_then(|l| l.strip_suffix('"')).unwrap_or(l))
        .collect()
}

/// The same render, kept as cells, so a test can assert a colour or a modifier.
fn render_to_buffer(w: u16, h: u16, f: impl FnOnce(&mut ratatui::Frame)) -> Buffer {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(f).unwrap();
    t.backend().buffer().clone()
}

fn pane(id: &str, wher: &str, title: &str, state: &str) -> Pane {
    Pane {
        id: id.into(),
        wher: wher.into(),
        title: title.into(),
        // #2116: the name the plugin's format gives an agent with a session name
        agent_name: title.into(),
        state: state.into(),
        cmd: "claude".into(),
        ..Default::default()
    }
}

/// ux.md §1.7-1.9's five agents, in tmux's own (unsorted) order.
fn fixture() -> Vec<Pane> {
    let mut a = pane("%9", "henosis:1", "Openvpn setup", "needs-input");
    a.msg = "permission: Bash(sudo openvpn --config /etc/openvpn/work.conf --daemon --log /var/log/ovpn.log)".into();
    a.since = Some(252);

    let mut b = pane("%14", "henosis:3", "Implement with test review and rig", "running");
    b.doing = "Bash: shellcheck on cockpit.tmux and tests/run.sh".into();
    b.said = "While the suite and rig run: shellcheck on the two scripts, and the independent review pass on the diff.".into();
    b.since = Some(32);
    b.review = "pending".into();

    let mut c = pane("%21", "work:2", "Fleet gate review", "running");
    c.doing = "Agent: whole-branch review of phase 1".into();
    c.said = "Dispatched the review agent; waiting on its report before the merge.".into();
    c.since = Some(252);

    let mut d = pane("%30", "work:4", "Left click issue", "done");
    d.doing = "idle · handover pending".into();
    d.said = "Pushed PR #28 and left the branch on master.".into();
    d.since = Some(720);
    d.review = "sent".into();

    let e = pane("%31", "work:5", "", "");

    vec![a, b, c, d, e]
}

fn previews() -> Vec<Option<String>> {
    [
        "Bash command\nsudo openvpn --config /etc/openvpn/work.conf --daemon\nDo you want to proceed?\n❯ 1. Yes   2. Yes, don't ask again   3. No",
        "$ make check\n1001 assertions, 0 failures\n$ shellcheck cockpit.tmux tests/run.sh",
        "⏺ Agent (fleet-gate-review)\n  Read tests/fleet.sh, 214 lines\n  Read scripts/agent-state, 412 lines",
        "  ✓ pushed to origin/fix/left-click\n  PR #28 opened\n❯",
        "❯",
    ]
    .iter()
    .map(|s| Some((*s).to_string()))
    .collect()
}

fn view<'a>(ps: &'a [Pane], pvs: &'a [Option<String>], th: &'a Theme, sel: usize, top: usize) -> View<'a> {
    View {
        panes: ps,
        pvs,
        th,
        sel,
        top,
        active: "%14",
        note: None,
        help: None,
        stale: None,
        lost: false,
        never: false,
        cause: None,
        list: None,
        confirm: None,
        poll_err: "",
    }
}

/// The widths step 1's goldens pin: a phone in landscape, the common popup,
/// a wide monitor.
const SIZES: [(u16, u16); 3] = [(60, 24), (100, 30), (180, 40)];

fn board_at(w: u16, h: u16, top: usize, th: &Theme) -> String {
    let (ps, pvs) = (fixture(), previews());
    let v = view(&ps, &pvs, th, 1, top);
    draw(w, h, |f| board::render(f, f.area(), &v))
}

// ---------------------------------------------------------------- the grid

// ------------------------------------------------- the tile's screen (#354)

/// One running tile, 72x10, its preview `pv`, in glyph tier `g`: the rows drawn.
fn one_tile(pv: &str, g: Glyphs) -> Vec<String> {
    let mut th = Theme::fixed();
    th.g = g;
    let one = [fixture()[2].clone()];
    let pvs = [Some(pv.to_string())];
    let v = view(&one, &pvs, &th, 0, 0);
    rows(&draw(72, 10, |f| board::render(f, f.area(), &v)))
        .iter()
        .map(|r| r.to_string())
        .collect()
}

// ------------------------------------------------------------- needs-input

// ------------------------------------------------------------ colour tiers

// --------------------------------------------------------------- the keymap

fn dispatch_matches_help(list: bool) {
    let norm = |a: Act| if matches!(a, Act::Tile(_)) { Act::Tile(0) } else { a };
    let documented: HashSet<Act> = KEYS
        .iter()
        .filter(|k| k.on.shown(list))
        .flat_map(|k| k.acts.iter().copied())
        .chain(EXTRAS.iter().map(|e| Act::Extra(e.key)))
        .map(norm)
        .collect();

    let mut codes: Vec<KeyEvent> = ('a'..='z')
        .chain('A'..='Z')
        .chain('0'..='9')
        .chain("[]? -=/".chars())
        .map(|c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
        .collect();
    codes.extend(
        [
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Tab,
            KeyCode::BackTab,
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::PageUp,
            KeyCode::PageDown,
        ]
        .map(|c| KeyEvent::new(c, KeyModifiers::NONE)),
    );
    codes.push(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
    codes.push(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    let bound: HashSet<Act> = codes.iter().filter_map(|k| board::action(*k, list)).map(norm).collect();

    assert_eq!(bound, documented, "the dispatch table and the help overlay disagree (list: {list})");
}

// -------------------------------------------------------------- truncation

// ------------------------------------------------------------- the bans

/// The card's text with its border and padding off each row, the rows joined by a space: a
/// line the card wrapped reads whole again.
fn card_text(screen: &str) -> String {
    rows(screen)
        .iter()
        .filter_map(|l| {
            let (_, rest) = l.split_once('│')?;
            Some(rest.rsplit_once('│').map_or(rest, |(t, _)| t).trim().to_string())
        })
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// #1855: the fixture with an allowance on each pane that `on` gives a window: whether it has
/// the 5-hour window, `5h 58% 2h10m`, and whether it has the weekly one, `7d 82% 3d`.
fn with_allowances(on: [(bool, bool); 5]) -> Vec<Pane> {
    use cockpit_tui::data::{Allowance, Window};
    let five = Window {
        used: 42,
        left: 7830,
        warn: false,
    };
    let week = Window {
        used: 18,
        left: 259_200,
        warn: false,
    };
    let mut ps = fixture();
    for (p, (f, w)) in ps.iter_mut().zip(on) {
        p.allow = (f || w).then_some(Allowance {
            age: 30,
            five: f.then_some(five),
            week: w.then_some(week),
            ahead: false,
        });
    }
    ps
}

/// Every SGR parameter crossterm emitted, in order.
fn sgr_params(bytes: &[u8]) -> Vec<u16> {
    let s = String::from_utf8_lossy(bytes).into_owned();
    let mut out = Vec::new();
    let mut rest = s.as_str();
    while let Some(i) = rest.find("\u{1b}[") {
        rest = &rest[i + 2..];
        let Some(end) = rest.find(|c: char| c.is_ascii_alphabetic()) else {
            break;
        };
        let (params, tail) = rest.split_at(end);
        if tail.starts_with('m') {
            out.extend(params.split(';').filter_map(|p| p.parse::<u16>().ok()));
        }
        rest = &tail[1..];
    }
    out
}

// ---------------------------------------------------------------- the return trip

/// A private scratch dir per test (cargo runs tests on threads), the shared
/// guard: removed on a pass and on a failing assert's unwind (#543).
fn scratch(tag: &str) -> Scratch {
    let name = format!("cockpit-board-{tag}-{}", std::process::id());
    Scratch::fresh(std::env::temp_dir().join(name))
}

#[test]
fn board_state_is_read_strictly() {
    let d = scratch("state-strict");
    let p = d.join("board.state");
    for (body, why) in [
        ("cockpit-board-state 2\nsel %1\n", "a newer head"),
        ("cockpit-panel-state 1\nsel %1\n", "another file's head"),
        ("cockpit-board-state 1\nsel %1", "cut short"),
        ("cockpit-board-state 1\nsel 1\n", "not a pane id"),
        ("cockpit-board-state 1\nsel %1\nsel %2\n", "two selections"),
        ("cockpit-board-state 1\nwho knows\n", "an unknown line"),
        ("", "empty"),
    ] {
        std::fs::write(&p, body).unwrap();
        assert!(board::read_state(&p).is_err(), "{why}");
    }
    // oversize, even with a good head
    let mut big = String::from("cockpit-board-state 1\n");
    big.push_str(&"x".repeat(board::STATE_MAX as usize));
    std::fs::write(&p, big).unwrap();
    assert!(board::read_state(&p).is_err(), "over 64 KiB");
    // a symlink to a good file is still refused
    let real = d.join("real");
    std::fs::write(&real, "cockpit-board-state 1\nsel %1\n").unwrap();
    std::fs::remove_file(&p).unwrap();
    std::os::unix::fs::symlink(&real, &p).unwrap();
    assert!(board::read_state(&p).is_err(), "a symlink");
    // and a write replaces the link, never the file it points at
    board::write_state(
        &p,
        &board::Saved {
            sel: Some("%2".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(&real).unwrap(), "cockpit-board-state 1\nsel %1\n");
    assert!(!std::fs::symlink_metadata(&p).unwrap().file_type().is_symlink());
}

// ------------------------------------------------------- the list (step 3)

/// 6.1's fleet: four sessions, thirteen agents, in tmux's own order.
fn fleet() -> Vec<Pane> {
    let a = |id: &str, wher: &str, title: &str, state: &str, line: &str, since: Option<u64>| {
        let mut p = pane(id, wher, title, state);
        if matches!(state, "needs-input" | "error") {
            p.msg = line.into();
        } else {
            p.doing = line.into();
        }
        p.since = since;
        p
    };
    let mut ps = vec![
        a("%3", "api:0", "server", "needs-input", "Do you want to run npm test?", Some(252)),
        a("%4", "api:1", "tests", "running", "Bash: cargo test --workspace", Some(63)),
        a("%5", "api:3", "migrate", "running", "Edit src/db/migrate.rs", Some(22)),
        a("%6", "api:4", "auth", "done", "Pushed PR #231, waiting on review", Some(720)),
        a("%7", "web:2", "docs", "needs-input", "plan ready: approve?", Some(38)),
        a("%8", "web:0", "ui", "running", "Bash: pnpm test Board", Some(220)),
        a("%9", "web:1", "checkout", "done", "Opened PR #88: card form a11y", Some(1500)),
        a("%10", "web:5", "a11y", "", "", None),
        a("%11", "infra:0", "terraform", "error", "terraform plan: state lock held", Some(362)),
        a("%12", "infra:1", "dns", "running", "Bash: dig +short api.internal", Some(9)),
        a("%13", "infra:2", "k8s", "", "", None),
        a("%14", "ml:0", "train", "running", "Bash: python train.py --epochs 40", Some(2460)),
        a("%15", "ml:1", "eval", "done", "Wrote eval/test_report.md", Some(7500)),
    ];
    ps[0].review = "pending".into();
    ps[3].review = "pending".into();
    ps[6].review = "pending".into();
    // what data::fleet fills in on the fetch thread: repo⑂branch and the stat
    for (id, loc, pm) in [
        ("%3", "api⑂feat/rate-limit", "+42 -7"),
        ("%4", "api⑂feat/rate-limit", "+42 -7"),
        ("%5", "api⑂feat/rate-limit", "+42 -7"),
        ("%6", "api⑂main", "clean"),
        ("%7", "web⑂docs-plan", "+3 -1"),
        ("%8", "web⑂main", "+120 -33  ?2 new"),
        ("%9", "web⑂checkout-a11y", "+0 -0  ?1 new"),
        ("%10", "web⑂main", "clean"),
        ("%11", "infra⑂main", "+9 -2"),
        ("%12", "infra⑂main", "clean"),
        ("%14", "ml⑂exp-40", "+15 -4"),
        ("%15", "ml⑂exp-40", "+15 -4"),
    ] {
        let p = ps.iter_mut().find(|p| p.id == id).unwrap();
        (p.loc, p.pm) = (loc.into(), pm.into());
    }
    ps.reverse();
    ps
}

fn folds(ss: &[&str]) -> BTreeSet<String> {
    ss.iter().map(|s| s.to_string()).collect()
}

/// The list as text: `[api]` for a header, the pane id for an agent.
fn shown(ps: &[Pane], f: &BTreeSet<String>) -> Vec<String> {
    board::rows(ps, f)
        .into_iter()
        .map(|r| match r {
            Row::Head(s) => format!("[{s}]"),
            Row::Agent(i) => ps[i].id.clone(),
            r => format!("{r:?}"),
        })
        .collect()
}

fn names(ps: &[Pane]) -> Vec<&str> {
    board::groups(ps).into_iter().map(|(n, _)| n).collect()
}

fn set(ps: &mut [Pane], id: &str, state: &str) {
    let p = ps.iter_mut().find(|p| p.id == id).unwrap();
    p.state = state.into();
}

fn list_view<'a>(ps: &'a [Pane], th: &'a Theme, nav: &'a Nav) -> View<'a> {
    View {
        active: "%8",
        list: Some(nav),
        ..view(ps, &[], th, 0, 0)
    }
}

fn nav_on(ps: &[Pane], sel: Sel, f: &[&str], room: usize) -> Nav {
    let mut n = Nav::new(sel, folds(f));
    n.settle(ps, room);
    n
}

/// D4: a folded group shows its header and every ▲ and ✕ row, and nothing
/// unfolds by itself.
#[test]
fn a_fold_never_hides_an_urgent_row_and_never_opens_by_itself() {
    let mut ps = fleet();
    let f = folds(&["api", "infra", "web", "ml"]);
    assert_eq!(shown(&ps, &f), ["[api]", "%3", "[infra]", "%11", "[web]", "%7", "[ml]"]);
    // a folded session that gains a ▲ stays folded and shows the row
    let mut nav = nav_on(&ps, Sel::Head("ml".into()), &["api", "infra", "web", "ml"], 20);
    set(&mut ps, "%15", "needs-input");
    nav.settle(&ps, 20);
    assert!(nav.folds.contains("ml"), "nothing unfolds by itself");
    assert_eq!(
        shown(&ps, &nav.folds),
        ["[api]", "%3", "[infra]", "%11", "[ml]", "%15", "[web]", "%7"]
    );
    assert_eq!(nav.sel, Sel::Head("ml".into()), "the selection stays on its header");
    // a new session appears unfolded
    ps.push(pane("%20", "new:0", "fresh", "running"));
    nav.settle(&ps, 20);
    assert!(shown(&ps, &nav.folds).ends_with(&["[new]".to_string(), "%20".to_string()]));
}

// ------------------------------------------- extra actions and the confirm (#228)

/// The fleet with each window named as its title, which a kill names.
fn named() -> Vec<Pane> {
    let mut ps = fleet();
    for p in &mut ps {
        p.name = p.title.clone();
        p.win = format!("@{}", p.id.trim_start_matches('%'));
    }
    ps
}

fn id(ps: &[Pane], id: &str) -> Pane {
    ps.iter().find(|p| p.id == id).unwrap().clone()
}

fn key(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn kill() -> &'static board::Extra {
    board::extra('x').unwrap()
}

/// #2671: `m`'s question, the owner's words.
const SWITCH_ASK: &str = "A background command may still be running. Claude would lose track of it. Restart anyway?";

/// #2673: `m`'s question for a claude that holds unsent or queued text, one that may, and that
/// with a background command that may still run.
const UNSENT_ASK: &str = "Unsent or queued text would be lost. Restart anyway?";
const MAYBE_ASK: &str = "It may have unsent or queued text. Restart anyway?";
/// #2673: the question `text` and what a yes to it covers, `words`, as `$COCKPIT_ACTION.yes` holds it.
fn asked(text: &str, words: &'static str) -> Option<board::ConfirmAsk> {
    Some(board::ConfirmAsk {
        text: text.into(),
        yes: Some(words),
    })
}

const BOTH_ASK: &str =
    "Unsent or queued text may be lost, and Claude would lose track of a background command that may still be running. Restart anyway?";

fn confirm_view<'a>(ps: &'a [Pane], th: &'a Theme, nav: &'a Nav, c: &'a board::Confirm) -> View<'a> {
    View {
        confirm: Some(c),
        ..list_view(ps, th, nav)
    }
}

// ------------------------------------------------------------- find (D7, D21)

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

/// The list as text under a filter, the field open or not.
fn found(nav: &Nav, ps: &[Pane]) -> Vec<String> {
    nav.rows(ps)
        .into_iter()
        .map(|r| match r {
            Row::Head(s) => format!("[{s}]"),
            Row::Agent(i) => ps[i].id.clone(),
            r => format!("{r:?}"),
        })
        .collect()
}

/// Type `s` into an open field, one key at a time, as the board does.
fn typed(nav: &mut Nav, ps: &[Pane], s: &str) {
    for c in s.chars() {
        let k = board::find_key(key(KeyCode::Char(c))).unwrap();
        assert_eq!(k, board::FindKey::Type(c));
        nav.find_act(k, ps, 26);
    }
}

fn th_fixed() -> Theme {
    Theme::fixed()
}

fn find_view<'a>(ps: &'a [Pane], th: &'a Theme, nav: &'a Nav) -> View<'a> {
    list_view(ps, th, nav)
}

/// The extra cells as text, of a row with that loc and `±` string (#312).
fn extra_pm(th: &Theme, loc: &str, pm: &str, room: u16) -> String {
    let p = Pane {
        loc: loc.into(),
        pm: pm.into(),
        ..Pane::default()
    };
    board::row_extra(&p, th, room, &Default::default())
        .iter()
        .map(|s| s.content.to_string())
        .collect()
}

/// The extra cells as text, of a clean row with that loc.
fn extra_in(th: &Theme, loc: &str, room: u16) -> String {
    extra_pm(th, loc, "clean", room)
}

fn extra(loc: &str, room: u16) -> String {
    extra_in(&Theme::fixed(), loc, room)
}

// ------------------------------------------- ended agents, kill a pane, resume (#301)

const SID: &str = "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";

/// An agent whose process is gone, left on `needs-input`: the worst state it
/// could have died on, so every ▲ rule has something to get wrong.
fn ended(id: &str, sess: &str) -> Pane {
    let mut p = pane(id, "api:0", "server", "needs-input");
    (p.msg, p.sess, p.win, p.ended) = ("Do you want to run npm test?".into(), sess.into(), "@3".into(), true);
    p
}

/// The fleet with `%3` (api's ▲) ended.
fn fleet_ended() -> Vec<Pane> {
    let mut ps = fleet();
    ps.iter_mut().find(|p| p.id == "%3").unwrap().ended = true;
    ps
}

/// At 95 columns, the widest list with no right pane (#284) to name the title too.
fn list_line(ps: &[Pane], sel: &str, id: &str) -> (Buffer, u16) {
    let (th, nav) = (Theme::fixed(), nav_on(ps, Sel::Pane(sel.into()), &[], 26));
    let b = render_to_buffer(95, 30, |f| board::render(f, f.area(), &list_view(ps, &th, &nav)));
    let p = ps.iter().find(|p| p.id == id).unwrap();
    let y = (0..30).find(|&y| (0..95).map(|x| b[(x, y)].symbol()).collect::<String>().contains(p.title.as_str()));
    (b.clone(), y.unwrap())
}
