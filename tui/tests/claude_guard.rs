//! The test run's guard against the developer's `claude` (#973): the rows of
//! `tests/claude-guard/runner`, the runner the repo's `.cargo/config.toml`
//! gives cargo, and of the `claude` it puts first on a test binary's PATH.
//!
//! A row starts the runner by its full path on a stand-in for a test binary, a
//! shell script. The stand-in's whole environment is made here: its PATH is
//! this rig's folder with a `claude` of its own that counts its starts, then
//! the default search. So a stand-in that starts `claude` by name finds the
//! guard's, and with the runner broken the rig's, never the developer's.
//! Nothing here sets a variable of this process.
//!
//! In a file of its own and not in tests/run.sh: the runner is what `cargo
//! test` goes through, so its rows run wherever it does, in the tui job too,
//! which never runs the shell suite.
mod fake;

use std::ffi::OsStr;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const RUNNER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/claude-guard/runner");

/// How long [`ended`] polls a child before it kills it.
const ENDED_FOR: Duration = Duration::from_secs(30);

/// How long [`appears`] polls for a file.
const APPEARS_FOR: Duration = Duration::from_secs(20);

/// How long [`release`] polls for a reader of a fifo.
const RELEASE_FOR: Duration = Duration::from_secs(20);

/// The signals [`a_signal_to_the_runner_waits_for_the_binary_and_its_log`] sends.
const TO_THE_RUNNER: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGHUP, libc::SIGINT];

// The row that starts this binary again waits for it through
// fake::rows_pass_handed, whose bound must outlast the row it runs: at or under
// it, it killed that binary before it could kill its runner, and left the runner
// and its folder (#1061). That row's longest run: for each signal a wait for the
// binary to start, one for its fifo, and one for the runner to end, the last
// also on the path where the release failed.
const _: () = {
    let one_signal = APPEARS_FOR.as_secs() + RELEASE_FOR.as_secs() + ENDED_FOR.as_secs();
    let signal_row = TO_THE_RUNNER.len() as u64 * one_signal;
    assert!(
        fake::HANDED_FOR.as_secs() > signal_row,
        "fake::HANDED_FOR must outlast the signal row's own waits"
    );
};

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
/// Then [`built_for`] asks rustc, and [`plain_target`] has none, so the rows
/// that need it print their SKIPPED line. It only chooses words and skips: no
/// row that fails without the guard reads it.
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

// --- gh, refused beside claude (#1346) ---
//
// The panel starts `gh` by PATH to read PRs, issues and CI (#1000). A test that
// reached the developer's gh would call GitHub with their login.

// --- the caller's tmux session, cleared for a test binary (#1066) ---
