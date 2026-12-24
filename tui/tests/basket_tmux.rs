//! The basket on a real tmux, a private `-L` server, never the user's. One
//! test in this binary: it points `COCKPIT_TMUX` at that server for the process.
mod fake;

use cockpit_tui::basket;
use cockpit_tui::refs::Ref;
use std::process::Command;

struct Server {
    sock: String,
    dir: std::path::PathBuf,
    /// killed with its socket before the folder goes
    _server: fake::Server,
}

impl Server {
    fn start() -> Option<Server> {
        let sock = format!("cockpit-basket-{}", std::process::id());
        let dir = std::env::temp_dir().join(&sock);
        std::fs::create_dir_all(&dir).ok()?;
        let dir = dir.canonicalize().ok()?;
        // built first, so a start that fails or panics still removes the folder
        let mut s = Server {
            _server: fake::Server::new(&sock),
            sock,
            dir,
        };
        let ok = s._server.start(|c| {
            c.args(["new-session", "-d", "-s", "b", "-c"]).arg(&s.dir).arg("sleep 300");
        });
        ok.then_some(s)
    }

    fn tmux(&self, args: &[&str]) -> String {
        let out = Command::new("tmux").args(["-L", &self.sock]).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self._server.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn the_basket_round_trips_through_a_pane_option() {
    let Some(s) = Server::start() else {
        eprintln!("SKIP: no tmux");
        return;
    };
    // SAFETY: the one test of this binary that writes the env; the others read it only
    // in their spawns, which std orders with this write (fake::rows_pass_handed).
    unsafe { fake::set_var(&fake::env_lock(), "COCKPIT_TMUX", format!("tmux -L {}", s.sock)) };
    let pane = s.tmux(&["display-message", "-p", "#{pane_id}"]);
    // tmux reads a new pane's folder empty until its process has taken the pane's terminal
    // (#2690), and the refs below are shown from that folder
    fake::folders(&s.sock, "=b");
    let f = s.dir.join("a.rs");
    std::fs::write(&f, "x\n").unwrap();
    let one = Ref::new(&f, Some((1, 1)), None).unwrap();

    assert_eq!(basket::add(&pane, one.clone()), Ok((1, true)));
    assert_eq!(basket::add(&pane, one.clone()), Ok((1, false)), "the same ref once");
    assert_eq!(basket::add(&pane, Ref::new(&f, None, None).unwrap()), Ok((2, true)));
    assert_eq!(basket::read(&pane).unwrap().len(), 2);
    assert_eq!(basket::shown(Some(&pane), &one), "a.rs:1", "from the pane's folder");

    // the readonly guard: nothing is written, and the add says so. The token is held from
    // the set to the remove, and a sibling's handed child waits for it to spawn (#1142)
    let held = fake::env_lock();
    unsafe { fake::set_var(&held, "COCKPIT_READONLY", "1") };
    let why = basket::write(&pane, &[]).unwrap_err();
    unsafe { fake::remove_var(&held, "COCKPIT_READONLY") };
    drop(held);
    assert!(why.contains("COCKPIT_READONLY"), "{why}");
    assert_eq!(basket::read(&pane).unwrap().len(), 2, "unchanged under readonly");

    // review-534: tmux strips a trailing `;` off the last argument; the value
    // carries a closing newline, so a file named `x;` is kept as itself
    let semi = s.dir.join("x;");
    std::fs::write(&semi, "x\n").unwrap();
    let semi = Ref::new(&semi, None, None).unwrap();
    assert_eq!(basket::add(&pane, semi.clone()), Ok((3, true)));
    assert!(basket::read(&pane).unwrap().contains(&semi), "x; read back as itself");

    // review-534: a gone pane is said, not read as an empty basket
    let why = basket::read("%999").unwrap_err();
    assert!(why.contains("gone"), "{why}");

    // the viewer's run loop: `a` reaches this pane's basket, `y` sends the ref
    {
        use cockpit_tui::mdview::{self, Out, Screen, render::Opts};
        let g = s.dir.join("g.rs");
        std::fs::write(&g, "one\ntwo\n").unwrap();
        let mut v = Screen::new("g.rs", Ok("one\ntwo\n".into()), Opts::default());
        v.can_add = true;
        // review-534: a copier that records, never OSC 52 on the test's own stdout,
        // which reaches the tmux the suite runs under
        let sent = std::cell::RefCell::new(vec![]);
        let copy = |t: &str| -> std::io::Result<()> {
            sent.borrow_mut().push(t.to_string());
            Ok(())
        };
        assert_eq!(
            mdview::act(&mut v, Out::Add(Some((2, 2))), &g, Some(&pane), &copy),
            None,
            "it stays"
        );
        let note = v.note.clone().unwrap_or_default();
        assert_eq!(note, "added g.rs:2 (4 in the basket)", "{note}");
        let two = Ref::new(&g, Some((2, 2)), None).unwrap();
        assert!(basket::read(&pane).unwrap().contains(&two));
        assert_eq!(mdview::act(&mut v, Out::Copy(None), &g, Some(&pane), &copy), None);
        assert_eq!(*sent.borrow(), ["g.rs"], "y hands the ref to the copier");
        let note = v.note.clone().unwrap_or_default();
        assert!(note.starts_with("sent g.rs") && note.contains("set-clipboard on"), "{note}");
        assert_eq!(mdview::act(&mut v, Out::Close, &g, Some(&pane), &copy), Some(Out::Close));
    }

    basket::write(&pane, &[]).unwrap();
    assert_eq!(
        s.tmux(&["show-options", "-pqv", "-t", &pane, basket::OPTION]),
        "",
        "unset when empty"
    );
}

/// #1407: a gone pane's basket error names no id: a gone pane has no label, and `%999` tells a
/// person nothing. The binary as the browser's alt-a runs it, on a stub tmux that finds no pane,
/// so no server and no write to this process's environment.
#[test]
fn a_gone_panes_basket_error_names_no_id() {
    let d = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-basket-gone-{}", std::process::id())));
    let stub = d.join("stub-tmux");
    fake::write_exec(&stub, "#!/bin/sh\nexit 1\n");
    let f = d.join("a.rs");
    std::fs::write(&f, "x\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["basket", "add", "%999"])
        .arg(&f)
        .env("COCKPIT_TMUX", &stub)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!((out.status.code(), said.trim_end()), (Some(1), "the pane is gone"), "{said}");
}

/// #1061, #1066: this binary's rig row, started again with TERM and HUP ignored and blocked, as a
/// suite under nohup or with them blocked hands them down: the rig's server, told to
/// go by a TERM it sends itself, is gone afterwards with its panes.
#[test]
fn the_rig_rows_leave_no_server_handed_a_blocked_term_and_hup() {
    let rows = ["the_basket_round_trips_through_a_pane_option"];
    let pid = fake::rows_pass_handed(&rows, &[libc::SIGTERM, libc::SIGHUP]);
    fake::assert_no_server_left(pid);
}

/// #1066: started by hand from a caller's session, `TMUX` kept, the rig's server start
/// refuses before tmux runs: status 101, the refusal, and nothing in the socket folder the
/// row hands it, where a server would have put its `tmux-<uid>` folder and socket.
#[test]
fn a_rig_started_by_hand_from_a_session_is_refused_before_its_server() {
    let folder = std::env::temp_dir().join(format!("cockpit-basket-kept-{}", std::process::id()));
    let folder = fake::Scratch::fresh(folder);
    let kept = [("TMUX", "/canary-1066/server,1,0"), ("TMUX_TMPDIR", folder.to_str().unwrap())];
    let (code, said) = fake::run_by_hand("the_basket_round_trips_through_a_pane_option", &kept);
    let left: Vec<_> = std::fs::read_dir(&folder.0).unwrap().map(|e| e.unwrap().file_name()).collect();
    let refused = said.contains("tmux refused (#1066): TMUX set. ");
    assert_eq!((code, refused, left.len()), (Some(101), true, 0), "{left:?} {said}");
}
