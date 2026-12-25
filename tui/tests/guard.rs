//! The test run's two guards: this run is behind the claude guard where one was asked for
//! (#973), and under test the product's own tmux calls refuse a plain `tmux` bound for the
//! caller's server (#1089). The guards themselves are `tui/tests/claude-guard/runner`, the
//! runner the repo's `.cargo/config.toml` gives cargo, and the check in `data::tmux` that
//! `COCKPIT_TEST_TMUX_GUARD` lifts.
mod fake;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const RUNNER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/claude-guard/runner");

/// What the row below holds of a run: `switch` is COCKPIT_TEST_CLAUDE_GUARD,
/// `dir` the folder the runner says it made, `path` the PATH. Unset or 0, the
/// run is not one the guard was asked for: a binary started by hand, cargo
/// started outside the checkout, or the switch lifted. Else the first `claude`
/// on PATH is the one in that folder.
fn behind_the_guard(switch: Option<&str>, dir: Option<&Path>, path: &OsStr) -> Result<(), String> {
    if matches!(switch, None | Some("0")) {
        return Ok(());
    }
    let first = dir.filter(|d| d.is_absolute()).map(|d| fake::rigs_claude(path, d));
    if matches!(first, Some(Ok(_))) {
        return Ok(());
    }
    Err(format!("the guard's claude is not first on PATH ({first:?}, folder {dir:?})"))
}

/// The line that names the runner under each target's key in the repo's cargo config.
const RUNNER_LINE: &str = "runner = \"tui/tests/claude-guard/runner\"";

/// What the row below says once it has failed: `found` is what
/// [`behind_the_guard`] found. Choosing the words is a diagnosis and no rule.
/// Where `target`, the one these tests were built for, has no key of its own in
/// `config`, the repo's cargo config, no runner ran, and the words are the two
/// lines to add. Where it has one, or either of the two could not be read,
/// another runner took the repo's place.
fn why_no_guard(found: &str, target: Option<&str>, config: Option<&str>) -> String {
    let lift = "or set COCKPIT_TEST_CLAUDE_GUARD=0, which runs the tests with no guard, so that one of them may \
                start your own claude (docs/contributing/testing.md)";
    let keyed = |t: &str, c: &str| c.lines().any(|l| l.trim() == format!("[target.{t}]"));
    match target.zip(config).filter(|(t, c)| !keyed(t, c)) {
        Some((t, _)) => format!(
            "COCKPIT_TEST_CLAUDE_GUARD is set and {found}: the target these tests were built for, {t}, has no \
             runner in the repo's .cargo/config.toml, so no test binary is guarded here (#973). Add \
             there\n[target.{t}]\n{RUNNER_LINE}\n{lift}."
        ),
        None => format!(
            "COCKPIT_TEST_CLAUDE_GUARD is set and {found}: another cargo runner took the place of the repo's \
             (.cargo/config.toml, #973). End yours with `exec {RUNNER} \"$@\"`, {lift}."
        ),
    }
}

/// Where cargo built the binary at `exe`, `<above>/<profile>/deps/<binary>`:
/// the target folder, and the triple when cargo was given `--target`. Read by
/// `.rustc_info.json`, the file cargo keeps its rustc's details in. cargo 1.88
/// and 1.92 write it into the target folder in all four layouts measured (a
/// plain build and a `--target` one, each into a folder cargo made and into one
/// made before) and never into the triple's folder: in `<above>` it is a plain
/// build, in the folder above that a `--target` one (#997). `CACHEDIR.TAG` was
/// read before and cannot tell the four apart. The file is cargo's own and no
/// documented contract. None where neither folder holds it: a binary started
/// by hand, `CARGO_CACHE_RUSTC_INFO=0`, or a cargo that no longer writes it.
/// Then [`built_for`] asks rustc. It only chooses words: the row fails without
/// the guard whatever it reads.
fn built_into(exe: &Path) -> Option<(PathBuf, Option<String>)> {
    let above = exe.parent()?.parent()?.parent()?;
    let made = |d: &Path| d.join(".rustc_info.json").is_file();
    if made(above) {
        return Some((above.to_path_buf(), None));
    }
    let root = above.parent().filter(|r| made(r))?;
    Some((root.to_path_buf(), Some(above.file_name()?.to_string_lossy().into_owned())))
}

/// The target the binary at `exe` was built for: the triple of a `--target`
/// build, and else the one `host` names. None where neither can be read.
fn built_for(exe: &Path, host: impl FnOnce() -> Option<String>) -> Option<String> {
    match built_into(exe) {
        Some((_, Some(triple))) => Some(triple),
        _ => host(),
    }
}

/// The host `rustc -vV` names.
fn rustc_host() -> Option<String> {
    let out = Command::new("rustc").arg("-vV").stdin(Stdio::null()).output().ok()?;
    let said = String::from_utf8_lossy(&out.stdout);
    said.lines().find_map(|l| l.strip_prefix("host: ")).map(str::to_string)
}

/// This binary's own run. The repo's config sets the switch for every cargo
/// started inside the checkout, and `make tui-test` sets it too, so a run with
/// no guard fails here: under a runner of the developer's own that replaced
/// the repo's, and on a target the repo's config has no key for.
#[test]
fn this_run_is_behind_the_guard_where_one_was_asked_for() {
    let var = |k: &str| std::env::var_os(k);
    let (switch, dir) = (var("COCKPIT_TEST_CLAUDE_GUARD"), var("COCKPIT_TEST_CLAUDE_GUARD_DIR"));
    let switch = switch.as_deref().map(|s| s.to_string_lossy());
    let held = behind_the_guard(switch.as_deref(), dir.as_deref().map(Path::new), &var("PATH").unwrap_or_default());
    if let Err(found) = held {
        let config = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../.cargo/config.toml"));
        let target = std::env::current_exe().ok().and_then(|exe| built_for(&exe, rustc_host));
        panic!("{}", why_no_guard(&found, target.as_deref(), config.ok().as_deref()));
    }
}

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
