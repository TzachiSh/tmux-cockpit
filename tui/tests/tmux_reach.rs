//! Which test binaries run a real tmux, and that each goes through the helpers'
//! check first (#1066). cargo's runner clears the caller's TMUX, TMUX_PANE and
//! TMUX_COCKPIT_DIR for a test binary and gives it a TMUX_TMPDIR of its own;
//! `fake::checked_tmux` refuses a binary started without them. A binary that
//! runs tmux and never reaches that check would run unrefused by hand from
//! inside a tmux session.
mod fake;

use std::path::Path;

// --- the code of a source file, comments and literals blanked, for the scans ---

/// Set in the child of [`the_product_refuses_a_plain_tmux_bound_for_the_callers_server`]:
/// that row then makes the product's read once and ends.
const PRODUCT_READ: &str = "COCKPIT_TEST_PRODUCT_READ";

/// How many calls the product's agent list read (`data::tmux`) made, in a child of row `me`
/// started by hand as a bare start is, no TMUX, TMUX_TMPDIR, COCKPIT_TMUX or
/// COCKPIT_TEST_TMUX_GUARD (so a debug build's own keying is on), then `set`, and
/// two stubs first on PATH that record each call and open no socket: `tmux`, and `stub`.
fn product_reads(s: &Path, me: &str, set: &[(&str, &str)]) -> usize {
    let path = format!("{}:{}", s.display(), std::env::var("PATH").unwrap_or_default());
    let mut c = std::process::Command::new(std::env::current_exe().unwrap());
    for v in ["TMUX", "TMUX_TMPDIR", "COCKPIT_TMUX", "COCKPIT_TEST_TMUX_GUARD"] {
        c.env_remove(v);
    }
    c.args(["--exact", me]).env("PATH", path.as_str());
    c.env(PRODUCT_READ, "1")
        .envs(set.iter().copied())
        .stdin(std::process::Stdio::null());
    let out = c.output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{out:?}");
    let mut calls = 0;
    for f in ["tmux.calls", "stub.calls"] {
        calls += std::fs::read_to_string(s.join(f)).unwrap_or_default().lines().count();
        let _ = std::fs::remove_file(s.join(f));
    }
    calls
}

/// A case of the row below: its name, what its child has set, and the calls it wants.
type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], usize);

/// #1089: under test the product's own tmux call refuses a plain `tmux` that would reach the
/// caller's server, by TMUX or as the default socket in /tmp, and reads it as no value. It
/// still runs the runner's case, a `-L` server, a stub, and any tmux with the guard lifted.
#[test]
fn the_product_refuses_a_plain_tmux_bound_for_the_callers_server() {
    if std::env::var_os(PRODUCT_READ).is_some() {
        let glob = cockpit_tui::data::tmux(&["show-option", "-gqv", "@cockpit_agents_glob"]);
        assert_eq!(glob, None);
        return;
    }
    let tag = format!("cockpit-product-read-{}", std::process::id());
    let s = fake::Scratch::fresh(std::env::temp_dir().join(tag));
    for name in ["tmux", "stub"] {
        fake::write_exec(&s.0.join(name), "#!/bin/sh\necho \"$*\" >> \"$0.calls\"\nexit 1\n");
    }
    let (dir, none) = (s.0.display().to_string(), s.0.join("none").display().to_string());
    let cases: [Case; 9] = [
        ("the runner's: TMUX unset, a TMUX_TMPDIR folder", &[("TMUX_TMPDIR", &dir)], 1),
        ("no TMUX_TMPDIR, a debug build with no variable", &[], 0),
        ("no TMUX_TMPDIR, COCKPIT_TEST_TMUX_GUARD=1", &[("COCKPIT_TEST_TMUX_GUARD", "1")], 0),
        ("a TMUX_TMPDIR that is no folder", &[("TMUX_TMPDIR", &none)], 0),
        ("TMUX set", &[("TMUX_TMPDIR", &dir), ("TMUX", "/elsewhere/default,1,0")], 0),
        ("a -L server, no TMUX_TMPDIR", &[("COCKPIT_TMUX", "tmux -L cockpit-read")], 1),
        ("a -S socket, no TMUX_TMPDIR", &[("COCKPIT_TMUX", "tmux -S /nowhere-1089/s")], 1),
        ("a stub by another name, no TMUX_TMPDIR", &[("COCKPIT_TMUX", "stub")], 1),
        ("the guard lifted, no TMUX_TMPDIR", &[("COCKPIT_TEST_TMUX_GUARD", "0")], 1),
    ];
    let me = "the_product_refuses_a_plain_tmux_bound_for_the_callers_server";
    let got: Vec<_> = cases.iter().map(|(n, set, _)| (*n, product_reads(&s.0, me, set))).collect();
    assert_eq!(got, cases.map(|(n, _, want)| (n, want)));
}

// --- #1132: the environment written only through the lock's token ---
