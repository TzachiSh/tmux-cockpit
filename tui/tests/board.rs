//! The board's TestBackend goldens and the contracts a golden cannot hold.
//! No tmux, no clock, no env: every fixture is a literal and every theme is
//! built by hand, so a failure means the layout moved and nothing else.
//!
//! COCKPIT_BLESS=1 cargo test  rewrites the goldens.
#[allow(dead_code)] // for its Scratch guard only, not write_exec
mod fake;

use cockpit_tui::board::{self, Nav, Row, Sel};

use cockpit_tui::data::Pane;

use fake::Scratch;

use std::collections::BTreeSet;

/// TestBackend's Display quotes every row, which is two columns a width check
/// must not count.
fn rows(screen: &str) -> Vec<&str> {
    screen
        .lines()
        .map(|l| l.strip_prefix('"').and_then(|l| l.strip_suffix('"')).unwrap_or(l))
        .collect()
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

// ---------------------------------------------------------------- the grid

// ------------------------------------------------- the tile's screen (#354)

// ------------------------------------------------------------- needs-input

// ------------------------------------------------------------ colour tiers

// --------------------------------------------------------------- the keymap

// -------------------------------------------------------------- truncation

// ------------------------------------------------------------- the bans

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

fn set(ps: &mut [Pane], id: &str, state: &str) {
    let p = ps.iter_mut().find(|p| p.id == id).unwrap();
    p.state = state.into();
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

fn id(ps: &[Pane], id: &str) -> Pane {
    ps.iter().find(|p| p.id == id).unwrap().clone()
}

// ------------------------------------------------------------- find (D7, D21)

// ------------------------------------------- ended agents, kill a pane, resume (#301)
