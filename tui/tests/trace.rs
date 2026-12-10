//! `cockpit-tui trace` (#2119): a session's hook trace read back by its id, as text or, with
//! `--json`, as the file holds it. Each row writes only under a fixture dir of its own.
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The session every row reads, as the hooks save it.
const SID: &str = "aaaaaaaa-1111-4222-8333-444444444444";
/// [`SID`] as a line writes it.
const HEX: &str = "aaaaaaaa111142228333444444444444";

/// A fixture dir, removed when the test ends, pass or fail.
struct Fix(PathBuf);

impl Drop for Fix {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(name: &str) -> Fix {
    let d = std::env::temp_dir().join(format!("cockpit-trace-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Fix(d)
}

/// The fixture's state folder.
fn state(f: &Fix) -> PathBuf {
    f.0.join("state")
}

/// The hook's `trace/` in the fixture's state folder, made private as the hook makes it.
fn trace_dir(f: &Fix) -> PathBuf {
    let d = state(f).join("tmux-cockpit/trace");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
    d
}

/// A clean SubagentStart line of [`SID`] at second `n`, which also takes `n` microseconds.
fn line(n: u32) -> String {
    format!(
        r#"{{"schema_version":2,"at":"2026-12-06T05:05:0{n}Z","session":"{HEX}","pane":"%5","event":"SubagentStart","cut":false,"us":{n},"tmux_calls":1,"plugins":[{{"name":"subagent-log","us":4,"effects":["subs"],"dropped":[]}}]}}"#
    )
}

/// [`line`] as the reader prints it.
fn text(n: u32) -> String {
    format!("2026-12-06T05:05:0{n}Z\t%5\tSubagentStart\t-\t-\t{n}us\ttmux 1\tsubagent-log 4us kept subs\n")
}

/// A line with every optional column: a tool, a cut payload, a panic with its place and an observed
/// plugin's drop.
const FULL: &str = r#"{"schema_version":2,"at":"2026-12-06T05:05:09Z","session":"aaaaaaaa111142228333444444444444","event":"PostToolUse","tool":"TaskStop","cut":true,"us":9,"tmux_calls":0,"plugins":[{"name":"canary","us":38,"effects":[],"dropped":[],"fault":{"kind":"panic","at":"src/hook/plugins/canary.rs:29:9"}},{"name":"subagent-log","us":5,"effects":[],"dropped":["subs"],"switch":"observe"}]}"#;

/// [`FULL`] as the reader prints it.
const FULL_TEXT: &str = "2026-12-06T05:05:09Z\t-\tPostToolUse\tTaskStop\tcut\t9us\ttmux 0\tcanary 38us fault panic at src/hook/plugins/canary.rs:29:9; subagent-log 5us [observe] dropped subs\n";

/// `lines`, one a line, as the file `name` in `dir`.
fn put(dir: &Path, name: &str, lines: &[String]) {
    std::fs::write(dir.join(name), lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
}

/// `cockpit-tui trace <args>` with the fixture's state folder, out of any tmux pane: its exit
/// status, stdout and stderr.
fn trace(f: &Fix, args: &[&str]) -> (Option<i32>, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .arg("trace")
        .args(args)
        .env("XDG_STATE_HOME", state(f))
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("COCKPIT_TMUX")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// The names, sizes and modification times in `dir`, sorted.
fn listing(dir: &Path) -> Vec<(String, u64, std::time::SystemTime)> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            let m = e.metadata().unwrap();
            (e.file_name().to_string_lossy().into_owned(), m.len(), m.modified().unwrap())
        })
        .collect();
    v.sort();
    v
}

/// #2119: by session, the capped `.1` first and then the live file, oldest first, one text line
/// per call with every column.
#[test]
fn by_session_it_prints_the_capped_file_then_the_live_one() {
    let f = fixture("session");
    let d = trace_dir(&f);
    put(&d, &format!("{SID}.jsonl.1"), &[line(1), line(2)]);
    put(&d, &format!("{SID}.jsonl"), &[line(3), FULL.to_string()]);
    let want = format!("{}{}{}{FULL_TEXT}", text(1), text(2), text(3));
    assert_eq!(trace(&f, &[SID]), (Some(0), want, String::new()));
}

/// #2119: `--json` prints each kept line as the file holds it, its spaces too, and no skipped one.
#[test]
fn json_prints_the_kept_lines_as_the_file_holds_them() {
    let f = fixture("json");
    let spaced = line(1).replace("\":", "\": ").replace(",\"", ", \"");
    put(
        &trace_dir(&f),
        &format!("{SID}.jsonl"),
        &[spaced.clone(), "{".into(), FULL.to_string()],
    );
    let (code, out, _) = trace(&f, &[SID, "--json"]);
    assert_eq!((code, out), (Some(0), format!("{spaced}\n{FULL}\n")));
}

/// #2119, ruling O6: a session with no trace file, or no trace folder, prints nothing and exits 0,
/// and one stderr line names the session and the file, so a wrong id is not taken for a clean
/// trace. The reader makes no folder.
#[test]
fn a_missing_file_prints_nothing_says_so_and_exits_0() {
    let f = fixture("missing");
    let live = state(&f).join(format!("tmux-cockpit/trace/{SID}.jsonl"));
    let why = format!("cockpit-tui: trace: no trace for session {SID}: {} is not there\n", live.display());
    for args in [&[SID][..], &[SID, "--json"][..]] {
        assert_eq!(trace(&f, args), (Some(0), String::new(), why.clone()), "{args:?}");
    }
    assert!(!state(&f).join("tmux-cockpit").exists(), "the reader made a folder");
    trace_dir(&f);
    assert_eq!(trace(&f, &[SID]), (Some(0), String::new(), why));
}

/// #2119: a line of another schema_version and one that is no JSON are skipped, never a failure,
/// and one stderr line counts them.
#[test]
fn a_line_of_another_version_or_not_json_is_skipped() {
    let f = fixture("skip");
    let old = line(2).replace("\"schema_version\":2", "\"schema_version\":1");
    put(&trace_dir(&f), &format!("{SID}.jsonl"), &[line(1), old, "not json".into(), line(3)]);
    let why = "cockpit-tui: trace: skipped 2 line(s) that are no trace line of schema_version 2\n";
    assert_eq!(trace(&f, &[SID]), (Some(0), format!("{}{}", text(1), text(3)), why.to_string()));
}

/// #2119: a `trace/` the store refuses is read not at all: exit 1 with the store's words.
#[test]
fn a_refused_trace_folder_exits_1_with_the_stores_words() {
    let f = fixture("refused");
    let d = trace_dir(&f);
    put(&d, &format!("{SID}.jsonl"), &[line(1)]);
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
    let why = format!(
        "cockpit-tui: trace: {} is not a private folder: it has mode 755: chmod 700 it\n",
        d.display()
    );
    assert_eq!(trace(&f, &[SID]), (Some(1), String::new(), why));
}

/// #2119: the reader writes nothing, a file past the 1 MiB cap included: no move to `.1`, no
/// sweep, the folder's names, sizes and times as they were.
#[test]
fn the_reader_writes_nothing() {
    let f = fixture("still");
    let d = trace_dir(&f);
    let lines: Vec<String> = (0..6000).map(|_| line(1)).collect();
    put(&d, &format!("{SID}.jsonl"), &lines);
    put(&d, "bbbbbbbb-1111-4222-8333-444444444444.jsonl", &[line(2)]);
    assert!(std::fs::metadata(d.join(format!("{SID}.jsonl"))).unwrap().len() > 1 << 20);
    let before = listing(&d);
    let (code, out, err) = trace(&f, &[SID]);
    assert_eq!((code, out.lines().count(), err), (Some(0), 6000, String::new()));
    assert_eq!(listing(&d), before);
}

/// #2119: any other call is usage, exit 2, with nothing on stdout: a pane id, no argument, the
/// 32 hex a line holds, and any other word.
#[test]
fn another_argument_is_usage_2() {
    let f = fixture("usage");
    let usage = "usage: cockpit-tui trace <session-id> [--json]\n";
    for args in [
        &[][..],
        &["%5"][..],
        &[HEX][..],
        &["x"][..],
        &[SID, "extra"][..],
        &["--json", SID][..],
    ] {
        assert_eq!(trace(&f, args), (Some(2), String::new(), usage.to_string()), "{args:?}");
    }
}
