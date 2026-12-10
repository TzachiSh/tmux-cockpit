//! `cockpit-tui trace` (#2119): a session's hook trace read back, by session, by pane through its
//! `@cockpit_session`, or for the caller's own pane, as text, with `--json` as the file holds
//! it, or with `--otlp` as OTLP JSON. Each row writes only under a fixture dir of its own, and the
//! pane rows run a stub tmux.
mod fake;

use serde_json::Value;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The session every row reads, as the hooks save it.
const SID: &str = "aaaaaaaa-1111-4222-8333-444444444444";
/// [`SID`] as a line writes it.
const HEX: &str = "aaaaaaaa111142228333444444444444";
/// A prompt id as a line writes it.
const PROMPT: &str = "550e8400e29b41d4a716446655440000";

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

/// `cockpit-tui trace <args>` with the fixture's state folder, out of any tmux pane.
fn command(f: &Fix, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
    c.arg("trace")
        .args(args)
        .env("XDG_STATE_HOME", state(f))
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("COCKPIT_TMUX")
        .stdin(Stdio::null());
    c
}

/// A run's exit status, stdout and stderr.
fn said(o: std::process::Output) -> (Option<i32>, String, String) {
    (
        o.status.code(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// [`command`] run to its end: its exit status, stdout and stderr.
fn trace(f: &Fix, args: &[&str]) -> (Option<i32>, String, String) {
    said(command(f, args).output().unwrap())
}

/// [`trace`] with `env` set.
fn trace_env(f: &Fix, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String, String) {
    said(command(f, args).envs(env.iter().copied()).output().unwrap())
}

/// A stub tmux whose pane %5 holds `sid` in `@cockpit_session`, as the reader's
/// `display-message` asks: its path, for COCKPIT_TMUX.
fn pane_rig(f: &Fix, sid: &str) -> String {
    let stub = f.0.join("stub-tmux");
    fake::stub_tmux(
        &stub,
        &format!("[ \"$1\" = display-message ] || exit 1\nprintf '%%5\\037{sid}\\n'\n"),
    );
    stub.display().to_string()
}

/// [`trace`] killed when it has not exited within 10 seconds, so a read that waits on a FIFO for
/// a writer is a red row, with no status, and not a hung run. Its output must fit a pipe.
fn bounded(f: &Fix, args: &[&str]) -> (Option<i32>, String, String) {
    let mut c = command(f, args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let start = Instant::now();
    while c.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = c.kill();
    said(c.wait_with_output().unwrap())
}

/// `--otlp`'s run on `args`: its exit status, its stdout as JSON (null when empty) and its stderr.
/// The stdout is one line.
fn otlp(f: &Fix, args: &[&str]) -> (Option<i32>, Value, String) {
    let (code, out, err) = trace(f, args);
    assert!(out.is_empty() || out.ends_with('\n') && out.lines().count() == 1, "{out}");
    let v = if out.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&out).unwrap()
    };
    (code, v, err)
}

/// The spans of a TracesData.
fn spans(v: &Value) -> &Vec<Value> {
    v["resourceSpans"][0]["scopeSpans"][0]["spans"].as_array().unwrap()
}

/// The value of attribute `key` in the list `attrs`, null when it is not there.
fn attr(attrs: &Value, key: &str) -> Value {
    let found = attrs.as_array().unwrap().iter().find(|a| a["key"] == key);
    found.map_or(Value::Null, |a| a["value"].clone())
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

/// #2119: a pane id reads the session the pane holds in `@cockpit_session`.
#[test]
fn by_pane_it_reads_the_session_the_pane_publishes() {
    let f = fixture("pane");
    put(&trace_dir(&f), &format!("{SID}.jsonl"), &[line(1)]);
    let stub = pane_rig(&f, SID);
    let got = trace_env(&f, &["%5"], &[("COCKPIT_TMUX", &stub)]);
    assert_eq!(got, (Some(0), text(1), String::new()));
    let (code, out, err) = trace_env(&f, &["%5", "--otlp"], &[("COCKPIT_TMUX", &stub)]);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        (code, spans(&v).len(), spans(&v)[0]["traceId"].as_str(), err),
        (Some(0), 1, Some(HEX), String::new())
    );
}

/// #2119: with no argument it reads the session of the pane it runs in.
#[test]
fn with_no_argument_it_reads_the_callers_pane() {
    let f = fixture("caller");
    put(&trace_dir(&f), &format!("{SID}.jsonl"), &[line(1)]);
    let stub = pane_rig(&f, SID);
    let env = [("COCKPIT_TMUX", stub.as_str()), ("TMUX", "/zz/default,1,0"), ("TMUX_PANE", "%5")];
    assert_eq!(trace_env(&f, &[], &env), (Some(0), text(1), String::new()));
}

/// #2119: a pane that holds no session id is a refusal in msg's words, exit 1. A file named as an
/// empty session would be is there, and it is not read.
#[test]
fn a_pane_that_publishes_no_session_exits_1_and_says_so() {
    let f = fixture("no-session");
    put(&trace_dir(&f), ".jsonl", &[line(1)]);
    let stub = pane_rig(&f, "");
    let why = "cockpit-tui: trace: pane %5 publishes no session in @cockpit_session\n";
    let got = trace_env(&f, &["%5"], &[("COCKPIT_TMUX", &stub)]);
    assert_eq!(got, (Some(1), String::new(), why.to_string()));
}

/// #2119: with no argument out of a tmux pane it is a refusal, exit 1, and no tmux is asked: the
/// stub would answer for %5.
#[test]
fn outside_a_pane_with_no_argument_it_exits_1() {
    let f = fixture("outside");
    put(&trace_dir(&f), &format!("{SID}.jsonl"), &[line(1)]);
    let stub = pane_rig(&f, SID);
    let why = "cockpit-tui: trace: not in a tmux pane: TMUX must be set and TMUX_PANE must be %N\n";
    let got = trace_env(&f, &[], &[("COCKPIT_TMUX", &stub)]);
    assert_eq!(got, (Some(1), String::new(), why.to_string()));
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
    for args in [&[SID][..], &[SID, "--json"][..], &[SID, "--otlp"][..]] {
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

/// #2119: any other call is usage, exit 2, with nothing on stdout: the 32 hex a line holds, any
/// other word, a second argument that is not `--json` or `--otlp`, and both of those.
#[test]
fn another_argument_is_usage_2() {
    let f = fixture("usage");
    let usage = "usage: cockpit-tui trace [%N|<session-id>] [--json|--otlp]\n";
    for args in [
        &[HEX][..],
        &["x"][..],
        &[SID, "extra"][..],
        &["%5", "extra"][..],
        &["--json", SID][..],
        &["--json", "--otlp"][..],
        &["--otlp", "--json"][..],
        &[SID, "--otlp", "--json"][..],
        &[SID, "--json", "--otlp"][..],
    ] {
        assert_eq!(trace(&f, args), (Some(2), String::new(), usage.to_string()), "{args:?}");
    }
}

/// #2119: the text printer cleans each field as `pick::clean` does: an escape sequence loses its
/// ESC and a BEL goes, a tab is a space and a bidi mark goes. Here in the pane, the tool, a
/// plugin's name and its fault's place.
#[test]
fn text_cleans_an_escape_a_tab_and_a_bidi_mark_in_each_field() {
    let f = fixture("clean");
    let raw = r#"{"schema_version":2,"at":"2026-12-06T05:05:07Z","session":"aaaaaaaa111142228333444444444444","pane":"%5\u001b[2J\t\u202ex","event":"PostToolUse","tool":"Task\u001b]0;t\u0007\t\u202eStop","cut":false,"us":7,"tmux_calls":0,"plugins":[{"name":"can\u001b[31m\t\u202eary","us":3,"effects":[],"dropped":[],"fault":{"kind":"panic","at":"src/x.rs\u001b[0m\t\u202e:1:2"}}]}"#;
    put(&trace_dir(&f), &format!("{SID}.jsonl"), &[raw.to_string()]);
    let want =
        "2026-12-06T05:05:07Z\t%5[2J x\tPostToolUse\tTask]0;t Stop\t-\t7us\ttmux 0\tcan[31m ary 3us fault panic at src/x.rs[0m :1:2\n";
    assert_eq!(trace(&f, &[SID]), (Some(0), want.to_string(), String::new()));
}

/// #2119: a trace path that is there and is no regular file is refused without opening it, exit 1
/// in the reader's words, with nothing printed: a FIFO at the live file, which a read would wait
/// on for a writer ([`bounded`] ends such a run), and a folder at the `.1` file.
#[test]
fn a_fifo_or_a_folder_at_a_trace_path_exits_1_unread() {
    let f = fixture("special");
    let d = trace_dir(&f);
    let why = |p: &Path| format!("cockpit-tui: trace: cannot read {}: not a regular file\n", p.display());
    let live = d.join(format!("{SID}.jsonl"));
    let fifo = std::ffi::CString::new(live.as_os_str().as_bytes()).unwrap();
    // SAFETY: a NUL-terminated path and a mode; mkfifo reads nothing else.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    assert_eq!(bounded(&f, &[SID]), (Some(1), String::new(), why(&live)));
    std::fs::remove_file(&live).unwrap();
    put(&d, &format!("{SID}.jsonl"), &[line(1)]);
    let capped = d.join(format!("{SID}.jsonl.1"));
    std::fs::create_dir(&capped).unwrap();
    assert_eq!(bounded(&f, &[SID]), (Some(1), String::new(), why(&capped)));
}

/// #2119: `--otlp` prints one OTLP JSON TracesData line for the read, the `.1` file first: one
/// span per call, each a root of kind INTERNAL named by its event, in the session's trace with a
/// span id of 16 lowercase hex of its own. The resource is cockpit-tui and the scope cockpit.hook.
/// A line's prompt is the cockpit.prompt_id attribute. No span sets the W3C Random trace flag
/// (0x02), as the ids are derived from the line.
#[test]
fn otlp_prints_one_traces_data_with_one_span_per_call() {
    let f = fixture("otlp");
    let d = trace_dir(&f);
    let prompted = line(2).replace(r#""pane""#, &format!(r#""prompt_id":"{PROMPT}","pane""#));
    put(&d, &format!("{SID}.jsonl.1"), &[line(1)]);
    put(&d, &format!("{SID}.jsonl"), &[prompted, FULL.to_string()]);
    let (code, v, err) = otlp(&f, &[SID, "--otlp"]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert_eq!(
        attr(&v["resourceSpans"][0]["resource"]["attributes"], "service.name"),
        serde_json::json!({"stringValue": "cockpit-tui"})
    );
    assert_eq!(v["resourceSpans"][0]["scopeSpans"][0]["scope"]["name"], "cockpit.hook");
    let s = spans(&v);
    let names: Vec<&str> = s.iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["SubagentStart", "SubagentStart", "PostToolUse"]);
    let prompt = serde_json::json!({"stringValue": PROMPT});
    assert_eq!(
        (
            attr(&s[0]["attributes"], "cockpit.prompt_id"),
            attr(&s[1]["attributes"], "cockpit.prompt_id")
        ),
        (Value::Null, prompt)
    );
    let mut ids: Vec<&str> = s.iter().map(|s| s["spanId"].as_str().unwrap()).collect();
    for (s, id) in s.iter().zip(&ids) {
        assert_eq!((s["traceId"].as_str(), s["kind"].as_u64()), (Some(HEX), Some(1)), "{s}");
        assert!(
            id.len() == 16 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "{id}"
        );
        assert!(
            s.get("parentSpanId").is_none() && s.get("flags").is_none_or(|f| f.as_u64().unwrap() & 0x02 == 0),
            "{s}"
        );
    }
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 3);
    let full = &s[2]["attributes"];
    assert_eq!(attr(full, "cockpit.tool"), serde_json::json!({"stringValue": "TaskStop"}));
    assert_eq!(attr(full, "cockpit.cut"), serde_json::json!({"boolValue": true}));
    assert_eq!(attr(full, "cockpit.tmux_calls"), serde_json::json!({"intValue": "0"}));
    assert_eq!(attr(&s[0]["attributes"], "cockpit.pane"), serde_json::json!({"stringValue": "%5"}));
}

/// #2119: a span starts at its line's second and ends its microseconds later, in UNIX nanoseconds
/// written as decimal strings, as OTLP JSON writes a fixed64. 05:05:03 is 54 seconds before the
/// unit tests' 2026-12-06T05:05:57Z, 1_796_533_557.
#[test]
fn otlp_times_are_nanoseconds_as_decimal_strings() {
    let f = fixture("otlp-times");
    put(&trace_dir(&f), &format!("{SID}.jsonl"), &[line(3)]);
    let (_, v, _) = otlp(&f, &[SID, "--otlp"]);
    let s = &spans(&v)[0];
    assert_eq!(s["startTimeUnixNano"], "1796533503000000000");
    assert_eq!(s["endTimeUnixNano"], "1796533503000003000");
}

/// #2119: a span's id is the same in two reads, and after the cap moves its line to `.1` over
/// the older `.1`, which shifts every line's place in the read.
#[test]
fn otlp_span_ids_hold_across_two_reads_and_the_cap() {
    let f = fixture("otlp-stable");
    let d = trace_dir(&f);
    put(&d, &format!("{SID}.jsonl.1"), &[line(1)]);
    put(&d, &format!("{SID}.jsonl"), &[line(2), line(3)]);
    let first = trace(&f, &[SID, "--otlp"]);
    assert_eq!(trace(&f, &[SID, "--otlp"]), first);
    let (_, before, _) = otlp(&f, &[SID, "--otlp"]);
    std::fs::rename(d.join(format!("{SID}.jsonl")), d.join(format!("{SID}.jsonl.1"))).unwrap();
    put(&d, &format!("{SID}.jsonl"), &[line(4)]);
    let (_, after, _) = otlp(&f, &[SID, "--otlp"]);
    let id = |v: &Value, i: usize| spans(v)[i]["spanId"].clone();
    assert_eq!((id(&after, 0), id(&after, 1)), (id(&before, 1), id(&before, 2)));
}

/// #2119: two lines of the same text are two calls with two span ids.
#[test]
fn otlp_identical_lines_get_distinct_span_ids() {
    let f = fixture("otlp-twins");
    put(&trace_dir(&f), &format!("{SID}.jsonl"), &[line(1), line(1)]);
    let (_, v, _) = otlp(&f, &[SID, "--otlp"]);
    let s = spans(&v);
    assert_eq!(s.len(), 2);
    assert_ne!(s[0]["spanId"], s[1]["spanId"]);
}

/// #2119: a fault makes the span's status an error that names the plugin and the kind, and so does
/// a drop by a plugin that is not observed. An observed plugin's drop and a clean call leave the
/// status unset.
#[test]
fn otlp_a_fault_or_a_drop_is_an_error_status() {
    let f = fixture("otlp-status");
    let dropped = FULL.replace(r#","switch":"observe""#, "");
    let canary = r#"{"name":"canary","us":38,"effects":[],"dropped":[],"fault":{"kind":"panic","at":"src/hook/plugins/canary.rs:29:9"}},"#;
    assert!(FULL.contains(canary));
    let observed = FULL.replace(canary, "");
    put(
        &trace_dir(&f),
        &format!("{SID}.jsonl"),
        &[FULL.to_string(), dropped, observed, line(1)],
    );
    let (_, v, _) = otlp(&f, &[SID, "--otlp"]);
    let s = spans(&v);
    let status: Vec<&Value> = s.iter().map(|s| &s["status"]).collect();
    assert_eq!(*status[0], serde_json::json!({"code": 2, "message": "canary panic"}));
    assert_eq!(
        *status[1],
        serde_json::json!({"code": 2, "message": "canary panic, subagent-log dropped subs"})
    );
    assert_eq!((status[2], status[3]), (&Value::Null, &Value::Null));
}

/// #2119: each plugin is a span event at the span's start, in the line's order, with its name,
/// time, folders, switch and fault, a panic's place in the `code.*` keys. A plugin with no switch
/// or no fault writes no such key.
#[test]
fn otlp_each_plugin_is_an_event() {
    let f = fixture("otlp-events");
    put(&trace_dir(&f), &format!("{SID}.jsonl"), &[FULL.to_string()]);
    let (_, v, _) = otlp(&f, &[SID, "--otlp"]);
    let s = &spans(&v)[0];
    let ev = s["events"].as_array().unwrap();
    assert_eq!(ev.len(), 2);
    for e in ev {
        assert_eq!(
            (&e["name"], &e["timeUnixNano"]),
            (&serde_json::json!("cockpit.plugin"), &s["startTimeUnixNano"])
        );
    }
    let (canary, log) = (&ev[0]["attributes"], &ev[1]["attributes"]);
    let st = |v: &str| serde_json::json!({"stringValue": v});
    let int = |v: &str| serde_json::json!({"intValue": v});
    assert_eq!(attr(canary, "cockpit.plugin.name"), st("canary"));
    assert_eq!(attr(canary, "cockpit.plugin.us"), int("38"));
    assert_eq!(attr(canary, "cockpit.fault.kind"), st("panic"));
    assert_eq!(attr(canary, "code.file.path"), st("src/hook/plugins/canary.rs"));
    assert_eq!(
        (attr(canary, "code.line.number"), attr(canary, "code.column.number")),
        (int("29"), int("9"))
    );
    assert_eq!(
        (attr(canary, "cockpit.plugin.switch"), attr(log, "cockpit.fault.kind")),
        (Value::Null, Value::Null)
    );
    assert_eq!(attr(log, "cockpit.plugin.switch"), st("observe"));
    assert_eq!(
        attr(log, "cockpit.plugin.dropped"),
        serde_json::json!({"arrayValue": {"values": [st("subs")]}})
    );
    assert_eq!(
        attr(log, "cockpit.plugin.effects"),
        serde_json::json!({"arrayValue": {"values": []}})
    );
}

/// #2119: a line whose time OTLP cannot hold, here before 1970, makes no span and is counted on a
/// stderr line of its own, after the count of lines that are no trace line. A read with no span
/// prints nothing on stdout.
#[test]
fn otlp_an_unconvertible_time_is_skipped_and_counted() {
    let f = fixture("otlp-time");
    let old = line(1).replace("2026-12-06T05:05:01Z", "1969-12-31T23:59:58Z");
    let d = trace_dir(&f);
    put(&d, &format!("{SID}.jsonl"), &[old.clone(), "not json".into(), line(2)]);
    let skipped = "cockpit-tui: trace: skipped 1 line(s) that are no trace line of schema_version 2\n";
    let unheld = "cockpit-tui: trace: skipped 1 line(s) whose time or id OTLP cannot hold\n";
    let (code, v, err) = otlp(&f, &[SID, "--otlp"]);
    assert_eq!((code, spans(&v).len(), err), (Some(0), 1, format!("{skipped}{unheld}")));
    put(&d, &format!("{SID}.jsonl"), &[old]);
    assert_eq!(trace(&f, &[SID, "--otlp"]), (Some(0), String::new(), unheld.to_string()));
}

/// #2119: a line with a plugin time past i64::MAX, which OTLP JSON's int64 cannot hold, makes no
/// span and is counted on the stderr line of times OTLP cannot hold. The other lines' spans print.
#[test]
fn otlp_a_plugin_time_past_i64_is_skipped_and_counted() {
    let f = fixture("otlp-big");
    let big = line(1).replace(r#""us":4,"effects""#, r#""us":9223372036854775808,"effects""#);
    assert_ne!(big, line(1));
    put(&trace_dir(&f), &format!("{SID}.jsonl"), &[big, line(2)]);
    let unheld = "cockpit-tui: trace: skipped 1 line(s) whose time or id OTLP cannot hold\n";
    let (code, v, err) = otlp(&f, &[SID, "--otlp"]);
    let s = spans(&v);
    assert_eq!((code, s.len(), err.as_str()), (Some(0), 1, unheld));
    assert_eq!(s[0]["startTimeUnixNano"], "1796533502000000000");
}

/// #2119: a kept place whose line and column have leading zeros writes them as numbers, 7 and 9,
/// in the code.* keys, and counts nothing on stderr.
#[test]
fn otlp_a_place_with_leading_zeros_writes_numbers() {
    let f = fixture("otlp-zeros");
    let zeros = FULL.replace("src/hook/plugins/canary.rs:29:9", "src/hook/plugins/canary.rs:007:09");
    assert_ne!(zeros, FULL);
    put(&trace_dir(&f), &format!("{SID}.jsonl"), &[zeros]);
    let (code, v, err) = otlp(&f, &[SID, "--otlp"]);
    let canary = &spans(&v)[0]["events"][0]["attributes"];
    let int = |v: &str| serde_json::json!({"intValue": v});
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert_eq!(
        attr(canary, "code.file.path"),
        serde_json::json!({"stringValue": "src/hook/plugins/canary.rs"})
    );
    assert_eq!(
        (attr(canary, "code.line.number"), attr(canary, "code.column.number")),
        (int("7"), int("9"))
    );
}

/// #2119: a fault whose place is outside the schema's form keeps its span and its kind, writes no
/// `code.*` key, and one stderr line counts the place. A fault with no place is not counted. A
/// line that makes no span, here for a plugin time past i64::MAX, adds its refused place to no
/// count: it is in the count of lines OTLP cannot hold alone.
#[test]
fn otlp_a_place_outside_the_schema_is_counted() {
    let f = fixture("otlp-place");
    let odd = FULL.replace("src/hook/plugins/canary.rs:29:9", "/zz/x.rs:1:1");
    let error = FULL.replace(r#"{"kind":"panic","at":"src/hook/plugins/canary.rs:29:9"}"#, r#"{"kind":"error"}"#);
    let big = odd.replace(r#""us":38,"#, r#""us":9223372036854775808,"#);
    assert!(odd != FULL && error != FULL && big != odd);
    put(&trace_dir(&f), &format!("{SID}.jsonl"), &[odd, line(1), error, big]);
    let unheld = "cockpit-tui: trace: skipped 1 line(s) whose time or id OTLP cannot hold\n";
    let why = "cockpit-tui: trace: wrote 1 fault place(s) without code keys, as they are outside the schema's form\n";
    let (code, v, err) = otlp(&f, &[SID, "--otlp"]);
    let s = spans(&v);
    assert_eq!((code, s.len(), err), (Some(0), 3, format!("{unheld}{why}")));
    let canary = &s[0]["events"][0]["attributes"];
    assert_eq!(attr(canary, "cockpit.fault.kind"), serde_json::json!({"stringValue": "panic"}));
    for k in ["code.file.path", "code.line.number", "code.column.number"] {
        assert_eq!(attr(canary, k), Value::Null, "{k}");
    }
}

/// #2119: a session of all zeros is refused with `--otlp`, exit 1, as OTLP holds an all-zero
/// trace id as none. Text still prints it.
#[test]
fn otlp_an_all_zero_session_exits_1() {
    let f = fixture("otlp-zero");
    let zero = "00000000-0000-0000-0000-000000000000";
    put(&trace_dir(&f), &format!("{zero}.jsonl"), &[line(1)]);
    let why = format!("cockpit-tui: trace: session {zero} is all zero, which OTLP holds as no trace id\n");
    assert_eq!(trace(&f, &[zero, "--otlp"]), (Some(1), String::new(), why));
    assert_eq!(trace(&f, &[zero]), (Some(0), text(1), String::new()));
}
