//! The board's contracts: who waits for you on top with no row that moves, and the strict read of
//! its state file. No tmux, no clock, no env: every fixture is
//! a literal.
#[allow(dead_code)] // for its Scratch guard only, not write_exec
mod fake;

use cockpit_tui::board::{self, Row};

use cockpit_tui::data::Pane;

use fake::Scratch;
use ratatui::layout::Rect;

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

/// The clock of a read, in epoch seconds.
const NOW: u64 = 1_800_000_000;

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
    // a file from before #3281, with a folded session, still loads
    std::fs::write(&p, "cockpit-board-state 1\nsel %1\nfold api\nfilter web\n").unwrap();
    let old = board::read_state(&p).unwrap().unwrap();
    assert_eq!((old.sel.as_deref(), old.filter.as_deref()), (Some("%1"), Some("web")));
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
            done: true,
            live: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(&real).unwrap(), "cockpit-board-state 1\nsel %1\n");
    assert!(!std::fs::symlink_metadata(&p).unwrap().file_type().is_symlink());
    let back = board::read_state(&p).unwrap().unwrap();
    assert!(back.done && back.live);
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
        a("%4", "api:1", "tests", "running", "Run  cargo test --workspace", Some(63)),
        a("%5", "api:3", "migrate", "running", "Edit  migrate.rs", Some(22)),
        a("%6", "api:4", "auth", "done", "Pushed PR #231, waiting on review", Some(720)),
        a("%7", "web:2", "docs", "needs-input", "plan ready: approve?", Some(38)),
        a("%8", "web:0", "ui", "running", "Run  pnpm test Board", Some(220)),
        a("%9", "web:1", "checkout", "done", "Opened PR #88: card form a11y", Some(1500)),
        a("%10", "web:5", "a11y", "", "", None),
        a("%11", "infra:0", "terraform", "error", "terraform plan: state lock held", Some(362)),
        a("%12", "infra:1", "dns", "running", "Run  dig +short api.internal", Some(9)),
        a("%13", "infra:2", "k8s", "", "", None),
        a("%14", "ml:0", "train", "running", "Run  python train.py --epochs 40", Some(2460)),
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

/// The list as text: each agent's pane id, and the names of the other rows.
fn shown(ps: &[Pane], done: bool) -> Vec<String> {
    let say = |r| match r {
        Row::Agent(i) => ps[i].id.clone(),
        r => format!("{r:?}"),
    };
    board::rows(ps, "", done).into_iter().map(say).collect()
}

/// A board 95 columns wide that is as low as it gets with `rows` rows for the list of `ps`.
fn window(nav: &board::Nav, ps: &[Pane], rows: usize) -> Rect {
    let mut areas = (8..200).map(|h| Rect::new(0, 0, 95, h));
    areas.find(|a| nav.list_room(ps, *a) == rows).unwrap()
}

fn set(ps: &mut [Pane], id: &str, state: &str) {
    let p = ps.iter_mut().find(|p| p.id == id).unwrap();
    p.state = state.into();
}

/// Claim 7, #3281: who waits for you stands on top when the board opens. While it is open no row changes its
/// place, a digit stays with its agent, and one under the done line that starts to wait comes in above that line.
#[test]
fn who_waits_is_on_top_and_no_row_moves() {
    let mut last = None;
    let mut ps = board::arrange(&[], fleet(), &mut last, NOW);
    let opened = [
        "%3", "%7", "%11", "Gap", "%4", "%5", "%12", "%14", "%8", "Gap", "Rest", "%6", "%13", "%15", "%9", "%10",
    ];
    // the done ones are one line, until they show
    assert_eq!(shown(&ps, false), opened[..11]);
    // one that left something running and is quiet for 5 hours stands under who failed, until someone opens its pane
    let quiet = |id: &str, hours: u64, opened: Option<u64>| {
        let mut p = pane(id, "api:9", "night", "behind");
        p.turn = (None, Some(NOW - hours * 3600));
        p.opened = opened.map(|ago| NOW - ago);
        p
    };
    let mut left = fleet();
    left.extend([
        quiet("%21", 4, None),
        quiet("%22", 6, Some(60)),
        quiet("%23", 6, None),
        quiet("%24", 6, Some(7200)),
    ]);
    let left = board::arrange(&[], left, &mut None, NOW);
    assert_eq!(shown(&left, false)[..6], ["%3", "%7", "%11", "%23", "%24", "Gap"]);
    assert_eq!(shown(&left, false)[12..14], ["%21", "%22"]);
    // #3482: under those stands who finished 5 hours ago with an answer that nobody has looked at, also once its claude was
    // restarted. A later turn of another agent's counts the hours again
    let answer = |id: &str, state: &str, ended: u64, last: Option<u64>| {
        let mut p = pane(id, "api:9", "night", state);
        (p.unseen, p.turn) = (Some(NOW - ended * 3600), (None, last.map(|h| NOW - h * 3600)));
        p
    };
    let mut done = fleet();
    done.extend([
        answer("%31", "done", 4, Some(4)),
        answer("%32", "done", 6, Some(6)),
        answer("%33", "done", 9, Some(1)),
        answer("%34", "", 6, None),
        answer("%35", "running", 9, None),
        quiet("%36", 6, None),
    ]);
    let mut last_num = None;
    let up = board::arrange(&[], done.clone(), &mut last_num, NOW);
    assert_eq!(shown(&up, false)[..7], ["%3", "%7", "%11", "%36", "%32", "%34", "Gap"]);
    // while the board is open nobody comes up, and one that was looked at keeps its row
    let hour = NOW + 3600;
    done.iter_mut().filter(|p| p.id == "%32").for_each(|p| p.unseen = None);
    let still = board::arrange(&up, done.clone(), &mut last_num, hour);
    assert_eq!(shown(&still, true), shown(&up, true));
    let next = board::arrange(&[], done, &mut None, hour);
    assert_eq!(shown(&next, false)[..7], ["%3", "%7", "%11", "%36", "%31", "%34", "Gap"]);
    // coming back to a done one shows them on this board, and the choice for the next one stays
    let mut nav = board::Nav::new(String::new());
    nav.reveal(&ps, "%9".into());
    nav.settle(&ps, window(&nav, &ps, 30));
    assert_eq!((nav.pane(&ps).unwrap().id.as_str(), nav.open(), nav.done), ("%9", true, false));
    // the tiles draw the digits, and the done ones get theirs there, but not while a sort is due
    let tiles = |ps: &[Pane]| -> Vec<(u8, String)> { ps.iter().map(|p| (p.num, p.id.clone())).collect() };
    let nums = |ps: &[Pane]| ps.iter().map(|p| p.num).collect::<Vec<_>>();
    let before = tiles(&ps);
    board::number_done(&mut ps, &mut None);
    assert_eq!(tiles(&ps), before);
    board::number_done(&mut ps, &mut last);
    assert_eq!(nums(&ps), [1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 0, 0, 0]);
    let digits = tiles(&ps);
    // on the list a digit goes to the agent on that row
    let pick = |ps: &[Pane], n: u8| {
        let mut nav = board::Nav::new(String::new());
        nav.settle(ps, window(&nav, ps, 30));
        nav.act(board::Act::Tile(n), ps);
        nav.sel
    };
    let rows: Vec<String> = (1..=8).map(|n| pick(&ps, n)).collect();
    assert_eq!(rows, ["%3", "%7", "%11", "%4", "%5", "%12", "%14", "%8"]);
    // the next read: one that waited goes on, one that ran is done, a done one waits, and one is new
    let mut read = fleet();
    set(&mut read, "%3", "running");
    set(&mut read, "%4", "done");
    set(&mut read, "%6", "needs-input");
    read.push(pane("%20", "new:0", "fresh", "running"));
    let ps = board::arrange(&ps, read.clone(), &mut last, NOW);
    let later = [
        "%3", "%7", "%11", "Gap", "%4", "%5", "%12", "%14", "%8", "%6", "%20", "Gap", "Rest", "%13", "%15", "%9", "%10",
    ];
    assert_eq!(shown(&ps, true), later);
    assert_eq!(shown(&ps, false), later[..13]);
    // each agent has the digit it had, and the new one gets none, as nine are given
    assert!(digits.iter().all(|d| tiles(&ps).contains(d)), "{:?}", tiles(&ps));
    assert!(tiles(&ps).contains(&(0, "%20".into())));
    assert_eq!((1..=8).map(|n| pick(&ps, n)).collect::<Vec<_>>(), rows);
    // a wheel shows the last row and then the first one again, however little of the list fits
    for done in [true, false] {
        for rows in 2..=30 {
            let mut nav = board::Nav::new(ps[0].id.clone());
            nav.done = done;
            let room = window(&nav, &ps, rows);
            nav.settle(&ps, room);
            (0..60).for_each(|_| nav.wheel(true, &ps));
            let all = nav.rows(&ps);
            let r = nav.find(&all, &ps);
            // two rows are an agent and the line, which names the done ones
            let end = all.len() - usize::from(rows == 2 && !done);
            assert_eq!(nav.view(&all, r, rows).last, end, "{room:?}");
            (0..60).for_each(|_| nav.wheel(false, &ps));
            assert_eq!(nav.top, 0, "{room:?}");
            // the lines at its edges scroll there and back, past no agent, and the selection stays
            let mut nav = board::Nav::new(ps[0].id.clone());
            nav.done = done;
            nav.settle(&ps, room);
            for (edge, want) in [(board::BELOW, end), (board::ABOVE, 0)] {
                let mut was = nav.view(&all, Some(0), rows);
                for _ in 0..60 {
                    nav.tap(edge, &ps);
                    nav.settle(&ps, room);
                    let at = nav.view(&all, Some(0), rows);
                    let gap = if edge == board::BELOW { was.last..at.top } else { at.last..was.top };
                    assert!(!gap.into_iter().any(|k| matches!(all[k], Row::Agent(_))), "{room:?} {was:?} {at:?}");
                    was = at;
                }
                assert_eq!(if edge == board::BELOW { was.last } else { was.top }, want, "{room:?}");
                assert_eq!(nav.sel, ps[0].id);
            }
        }
    }
    // `d` in a low window shows the first of the done ones and leaves the selection, and a key goes back to it
    let mut nav = board::Nav::new(ps[0].id.clone());
    let room = window(&nav, &ps, 12);
    nav.settle(&ps, room);
    nav.toggle_done(&ps);
    nav.settle(&ps, room);
    let all = nav.rows(&ps);
    let first = all.iter().position(|r| matches!(r, Row::Rest)).unwrap() + 1;
    let at = nav.view(&all, Some(1), nav.list_room(&ps, room));
    assert!(at.top > 1 && (at.top..at.last).contains(&first), "{at:?}");
    assert_eq!(nav.sel, ps[0].id);
    // scrolled into the done ones, a new agent above moves no row in sight, and when the selected one goes, the first in
    // sight is selected
    let low = window(&nav, &ps, 5);
    let seen = |nav: &board::Nav, ps: &[Pane]| {
        let rows = nav.rows(ps);
        let at = nav.view(&rows, nav.find(&rows, ps), 5);
        let id = |k: usize| {
            if let Row::Agent(i) = rows[k] {
                Some(ps[i].id.clone())
            } else {
                None
            }
        };
        (at.top..at.last).map(id).collect::<Vec<_>>()
    };
    let mut held = nav.clone();
    held.settle(&ps, low);
    (0..60).for_each(|_| _ = held.tap(board::BELOW, &ps));
    let was = seen(&held, &ps);
    assert!(was.iter().all(Option::is_some), "{was:?}");
    let (mut next, mut num) = (read.clone(), last);
    next.push(pane("%21", "new:1", "later", "running"));
    let more = board::arrange(&ps, next.clone(), &mut num, NOW);
    held.settle(&more, low);
    assert_eq!(seen(&held, &more), was);
    assert_eq!(held.sel, ps[0].id);
    next.retain(|p| p.id != ps[0].id);
    let less = board::arrange(&more, next, &mut num, NOW);
    held.settle(&less, low);
    assert_eq!(seen(&held, &less), was);
    assert_eq!(Some(&held.sel), was[0].as_ref());
    nav.act(board::Act::Down, &ps);
    assert_eq!((nav.sel.as_str(), nav.top), (ps[1].id.as_str(), 0));
    // a digit picks the row that stands there, counted from the first one in sight
    let room = window(&nav, &ps, 30);
    nav.settle(&ps, room);
    nav.act(board::Act::Tile(4), &ps);
    assert_eq!(nav.sel, ps[3].id);
    // ^L sorts again, and only then a digit goes to another agent
    last = None;
    let ps = board::arrange(&ps, read, &mut last, NOW);
    assert_eq!(shown(&ps, true)[..3], ["%6", "%7", "%11"]);
    assert_eq!(tiles(&ps)[0], (1, "%6".into()));
    let one = board::arrange(
        &[],
        vec![pane("%1", "a:0", "one", "running"), pane("%2", "a:1", "two", "running")],
        &mut None,
        NOW,
    );
    let two = board::arrange(
        &one,
        vec![pane("%1", "a:0", "one", "running"), pane("%3", "a:2", "new", "running")],
        &mut Some(2),
        NOW,
    );
    assert_eq!(shown(&two, true), ["%1", "%3"]);
    // the digit of one that is gone goes to nobody
    assert_eq!(nums(&two), [1, 3]);
    // #3369: the last agents under the done line hide with the chosen one on a lower row, or a word finds none: no agent is
    // left for a key, until one is listed again
    let mut read = vec![
        pane("%1", "a:0", "one", "done"),
        pane("%2", "a:1", "two", "done"),
        pane("%3", "a:2", "last", "done"),
    ];
    let ps = board::arrange(&[], read.clone(), &mut None, NOW);
    let mut nav = board::Nav::new(String::new());
    nav.reveal(&ps, ps[2].id.clone());
    nav.settle(&ps, room);
    let on = |nav: &board::Nav, ps: &[Pane]| nav.pane(ps).map(|p| p.id.clone());
    nav.open_find(&ps);
    nav.find_act(board::FindKey::Type('~'), &ps);
    assert_eq!(on(&nav, &ps), None);
    nav.clear_find(&ps);
    assert_eq!(on(&nav, &ps), Some(ps[2].id.clone()));
    nav.toggle_done(&ps);
    nav.act(board::Act::Down, &ps);
    nav.wheel(true, &ps);
    assert_eq!((nav.rows(&ps).len(), on(&nav, &ps)), (1, None));
    // a tap on the line shows them, with one chosen
    nav.tap(0, &ps);
    assert_eq!(on(&nav, &ps), Some(ps[2].id.clone()));
    nav.tap(0, &ps);
    read[1].state = "running".into();
    let ps = board::arrange(&[], read, &mut None, NOW);
    nav.settle(&ps, room);
    assert_eq!(on(&nav, &ps), Some("%2".into()));
}

/// `w` moves no row where the screen stands beside the list or has the place of the details. A longer list gives rows to it,
/// keeps three and the agent you are on, and `w` again puts it back.
#[test]
fn the_live_screen_leaves_the_list_and_gives_its_rows_back() {
    let many = board::arrange(&[], fleet(), &mut None, NOW);
    for (n, area) in [
        (many.len(), Rect::new(0, 0, 199, 26)),
        (3, Rect::new(0, 0, 95, 19)),
        (many.len(), Rect::new(0, 0, 95, 44)),
        (many.len(), Rect::new(0, 0, 95, 24)),
        (many.len(), Rect::new(0, 0, 95, 12)),
    ] {
        let ps = &many[..n];
        let mut nav = board::Nav::new(ps[n - 1].id.clone());
        nav.done = n > 3;
        let room = nav.list_room(ps, area);
        nav.settle(ps, area);
        let was = nav.clone();
        nav.toggle_live(ps);
        let less = nav.list_room(ps, area);
        let rows = nav.rows(ps);
        let r = nav.find(&rows, ps);
        let at = nav.view(&rows, r, less);
        assert!((at.top..at.last).contains(&r.unwrap()), "{area}: {at:?}");
        if area.width > 150 || n == 3 {
            assert_eq!(less, room, "{area}");
        } else {
            assert!((3..room.max(4)).contains(&less), "{area}: {less:?} of {room:?}");
        }
        nav.toggle_live(ps);
        assert_eq!(nav, was, "{area}");
    }
}

/// While the board is open, an agent that comes or goes moves neither the line over the list nor a row above it, with `w` on
/// and off. A list that gets too long scrolls. After agents came, `w` twice, a window that is low for a while and a filter
/// that finds nothing leave the list as it was, and at the right of a wide board `w` moves nothing at the left.
#[test]
fn the_list_never_moves_by_itself() {
    let agent = |n: usize| {
        pane(
            &format!("%{n}"),
            &format!("s:{n}"),
            "",
            if n < 3 { "needs-input" } else { "running" },
        )
    };
    for (n, live, w) in (3..=12).flat_map(|n| [(n, true, 95), (n, false, 95), (n, true, 199), (n, false, 199)]) {
        // as high as the popup is that opens for these, and as a window that is too low for it
        for h in [12 + n as u16 + 4, 22] {
            let area = Rect::new(0, 0, w, h);
            let mut num = None;
            let ps = board::arrange(&[], (1..=n).map(agent).collect(), &mut num, NOW);
            let mut nav = board::Nav::new("%1".into());
            nav.popup = Some((h + 2, 47));
            nav.settle(&ps, area);
            if live {
                nav.toggle_live(&ps);
            }
            let (room, rows) = (nav.list_room(&ps, area), nav.rows(&ps));
            for more in [n + 1, n + 6, n] {
                let now = board::arrange(&ps, (1..=more).map(agent).collect(), &mut num, NOW);
                nav.settle(&now, area);
                let at = format!("{n} agents, then {more}, w {live}, {w}x{h}");
                assert_eq!((nav.list_room(&now, area), nav.top), (room, 0), "{at}");
                assert_eq!(nav.rows(&now)[..rows.len()], rows, "{at}");
                let was = (nav.list_room(&now, area), nav.top, nav.rows(&now));
                let stands = |nav: &board::Nav| (nav.list_room(&now, area), nav.top, nav.rows(&now));
                nav.toggle_live(&now);
                if w == 199 {
                    assert_eq!(stands(&nav), was, "{at}, w");
                } else if !live {
                    assert!(nav.list_room(&now, area) >= 5.min(room), "{at}: {nav:?}");
                }
                nav.toggle_live(&now);
                assert_eq!(stands(&nav), was, "{at}, w twice");
                let low = Rect { height: 15, ..area };
                nav.settle(&now, low);
                nav.settle(&now, area);
                assert_eq!(stands(&nav), was, "{at}, low for a while");
                nav.open_find(&now);
                nav.find_act(board::FindKey::Type('~'), &now);
                assert_eq!(nav.pane(&now).map(|p| &p.id), None, "{at}");
                nav.settle(&now, area);
                nav.find_act(board::FindKey::Cancel, &now);
                assert_eq!(stands(&nav), was, "{at}, no hit");
                // `d`, and a tap on each row that shows: the agent under the finger is chosen, and tapped again it opens
                let mut some = now.clone();
                some.iter_mut().rev().take(3).for_each(|p| p.state = "done".into());
                let some = board::arrange(&[], some, &mut None, NOW);
                let mut nav = nav.clone();
                nav.settle(&some, area);
                nav.toggle_done(&some);
                let drawn = nav.rows(&some);
                nav.settle(&some, area);
                assert_eq!(nav.rows(&some), drawn, "{at}, d");
                let seen = nav.view(&drawn, nav.find(&drawn, &some), nav.list_room(&some, area));
                for (k, row) in drawn.iter().enumerate().take(seen.last).skip(seen.top) {
                    if let Row::Agent(i) = *row {
                        let mut nav = nav.clone();
                        nav.tap(k, &some);
                        assert_eq!(nav.sel, some[i].id, "{at}, d and row {k}");
                        assert!(nav.tap(k, &some), "{at}, d and row {k} again");
                    }
                }
            }
        }
    }
    // in a low window the list keeps three rows, those of the find field not counted
    let ps: Vec<Pane> = (1..=12).map(agent).collect();
    let mut nav = board::Nav::new("%1".into());
    let area = Rect::new(0, 0, 95, 23);
    nav.popup = Some((25, 25));
    nav.live = true;
    nav.settle(&ps, area);
    assert_eq!(nav.list_room(&ps, area), 3);
    nav.open_find(&ps);
    assert_eq!(nav.list_room(&ps, area), 3);
    // nor the row that the line over the list takes there
    nav.field = false;
    let under = Rect { y: 1, height: 22, ..area };
    assert_eq!(nav.list_room(&ps, under), 3);
}

/// Two agents of one name in one session have their project on the row, and it is never dropped: the name is cut for it, and
/// then the project so that the rows differ. With one session alone, and with a column for the sessions.
#[test]
fn two_agents_of_one_name_never_look_the_same() {
    let th = cockpit_tui::theme::Theme::fixed();
    let pairs = [
        ("Builder", ["infra", "store"]),
        ("Orchestrator", ["blueprint", "webshop"]),
        (
            "Orchestrator-of-the-north",
            ["customer-portal-backend-api", "customer-portal-backend-web"],
        ),
        (
            "Orchestrator-of-the-south",
            ["customer-portal-backend-api", "customer-portal-frontend-api"],
        ),
    ];
    for (w, other) in [(44, None), (44, Some("notes:0")), (97, None), (97, Some("notes:0"))] {
        let mut ps = vec![];
        for (k, (name, project)) in pairs.iter().flat_map(|(n, ps)| ps.iter().map(move |p| (n, p))).enumerate() {
            let mut p = pane(&format!("%{k}"), &format!("main:{k}"), name, "running");
            p.dir = format!("/src/{project}");
            ps.push(p);
        }
        ps.extend(other.map(|at| pane("%20", at, "release", "running")));
        let ps = board::arrange(&[], ps, &mut None, NOW);
        let mut nav = board::Nav::new("%0".into());
        nav.meet(&ps, true);
        nav.settle(&ps, Rect::new(0, 0, w, 40));
        let v = board::View {
            panes: &ps,
            pvs: &[],
            th: &th,
            sel: 0,
            top: 0,
            clock: NOW,
            note: None,
            help: None,
            go: None,
            stale: None,
            lost: false,
            never: false,
            cause: None,
            list: Some(&nav),
            confirm: None,
            poll_err: "",
        };
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 40)).unwrap();
        t.draw(|f| {
            board::render(f, f.area(), &v);
        })
        .unwrap();
        let cells: Vec<&str> = t.backend().buffer().content().iter().map(ratatui::buffer::Cell::symbol).collect();
        // with no mark, as the first row is lit
        let lines = cells.chunks(w.into()).map(|l| l[3..].concat());
        let named = |l: &String| ["· inf", "· sto", "· blu", "· web", "· cu"].iter().any(|p| l.contains(p));
        let rows: Vec<String> = lines.filter(named).collect();
        let apart: std::collections::HashSet<&String> = rows.iter().collect();
        assert_eq!((rows.len(), apart.len()), (8, 8), "{w}: {rows:#?}");
    }
}

/// An agent whose turn ended with an old watcher left has a full circle, from 3 hours after that on a half one and from 5 an
/// empty one. The frame names the newest task with its own time, and the age of an old one beside it. The half circle dims for
/// one second of six and the empty one for every other, until someone opens the pane. One opened at 4 hours calls again at 5.
#[test]
fn a_circle_is_half_from_3_hours_and_empty_from_5() {
    const END: u64 = 1_800_000_000;
    let (h, th) = (3600, cockpit_tui::theme::Theme::fixed());
    // the sign of the agent's row, and in how many of the six seconds from that age on it is dim
    let drawn = |age: u64, opened: Option<u64>| {
        let mut p = pane("%1", "w:0", "server", "behind");
        let (old, new) = (END - 20 * h, END - 60);
        p.behind = cockpit_tui::behind::newest(&format!("monitor {old} b1 The mail|shell {new} b2 The dev server"));
        p.turn = (None, Some(END));
        p.opened = opened.map(|o| END + o);
        let ps = [p];
        let signs: Vec<_> = (0..6)
            .map(|s| {
                let mut nav = board::Nav::new("%1".into());
                nav.settle(&ps, Rect::new(0, 0, 97, 30));
                nav.clock = END + age + s;
                let v = board::View {
                    panes: &ps,
                    pvs: &[],
                    th: &th,
                    sel: 0,
                    top: 0,
                    clock: nav.clock,
                    note: None,
                    help: None,
                    go: None,
                    stale: None,
                    lost: false,
                    never: false,
                    cause: None,
                    list: Some(&nav),
                    confirm: None,
                    poll_err: "",
                };
                let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(97, 30)).unwrap();
                t.draw(|f| {
                    board::render(f, f.area(), &v);
                })
                .unwrap();
                let text: String = t.backend().buffer().content().iter().map(ratatui::buffer::Cell::symbol).collect();
                let shown = ["Runs in the background", "The dev server", "1 more, oldest ", "1 in background"];
                assert!(shown.iter().all(|w| text.contains(w)), "{text}");
                let circle = |c: &&ratatui::buffer::Cell| ["●", "◑", "○"].contains(&c.symbol());
                let c = t.backend().buffer().content().iter().rfind(circle).expect("a circle").clone();
                (c.symbol().to_string(), c.fg)
            })
            .collect();
        let dim = signs.iter().filter(|(_, c)| *c != th.behind).count();
        (signs[0].0.clone(), dim)
    };
    let all = [
        (0, None, "●", 0),
        (3 * h - 6, None, "●", 0),
        (3 * h, None, "◑", 1),
        (4 * h, Some(4 * h), "◑", 0),
        (5 * h - 6, None, "◑", 1),
        (5 * h, None, "○", 3),
        (5 * h, Some(4 * h), "○", 3),
        (6 * h, Some(5 * h), "○", 0),
    ];
    for (age, opened, sign, dim) in all {
        assert_eq!(drawn(age, opened), (sign.to_string(), dim), "{age} s, opened at {opened:?}");
    }
}
