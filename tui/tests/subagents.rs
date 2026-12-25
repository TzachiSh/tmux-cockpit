//! The subagents reader (#313): `<session>/subagents/agent-<id>.meta.json` and the token
//! figure off `agent-<id>.jsonl`. Its own test binary: the reader keeps a thread-local
//! cache and a read counter, and each test runs on a thread of its own.
use cockpit_tui::data::subagents::{
    END_UNKNOWN_AFTER, Reconcile, Sub, SubKind, SubState, read_bytes, read_in, reads, reconcile, reconcile_line, state_dir, take_unread,
};
use std::fs::{FileTimes, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// A fixture dir, removed when the test ends, pass or fail.
struct Fix(PathBuf);

impl std::ops::Deref for Fix {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Fix {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(name: &str) -> Fix {
    let d = std::env::temp_dir().join(format!("cockpit-subs-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Fix(d)
}

fn meta(dir: &Path, id: &str, json: &str) {
    std::fs::write(dir.join(format!("agent-{id}.meta.json")), json).unwrap();
}

fn rows(dir: &Path, id: &str, lines: &[&str]) {
    std::fs::write(dir.join(format!("agent-{id}.jsonl")), lines.join("\n") + "\n").unwrap();
}

fn usage(i: u64, o: u64, cc: u64, cr: u64) -> String {
    let u = format!(
        concat!(
            r#"{{"input_tokens":{},"output_tokens":{},"#,
            r#""cache_creation_input_tokens":{},"cache_read_input_tokens":{}}}"#
        ),
        i, o, cc, cr
    );
    let at = r#""timestamp":"2026-11-03T10:00:09Z""#;
    format!(r#"{{"type":"assistant",{at},"message":{{"usage":{u}}}}}"#)
}

const FIRST: &str = concat!(
    r#"{"type":"user","timestamp":"2026-11-03T10:00:00Z","#,
    r#""message":{"role":"user","content":"go"}}"#
);
const T0: u64 = 1_793_700_000; // 2026-11-03T10:00:00Z

fn h(s: &Sub) -> u64 {
    let mut x = DefaultHasher::new();
    s.hash(&mut x);
    x.finish()
}

/// Reads with no hook log: the state root names nothing, so a test never meets the owner's.
fn read(dir: &Path) -> Vec<Sub> {
    read_in(dir, T0 + 60, Path::new("/nonexistent-cockpit-state"))
}

fn one(dir: &Path) -> Sub {
    let v = read(dir);
    assert_eq!(v.len(), 1, "{v:?}");
    v.into_iter().next().unwrap()
}

#[test]
fn no_subagents_dir_reads_nothing() {
    let d = fixture("none");
    let before = reads();
    assert!(read(&d.join("subagents")).is_empty());
    assert_eq!(reads(), before, "no file is opened for a pane without the dir");
}

#[test]
fn a_running_subagent_has_its_type_description_start_and_tokens() {
    let d = fixture("running");
    meta(
        &d,
        "a1",
        r#"{"agentType":"Explore","description":"map the hooks","toolUseId":"toolu_1"}"#,
    );
    rows(&d, "a1", &[FIRST, &usage(10, 20, 30, 40)]);
    let s = one(&d);
    let want = Sub {
        id: "a1".into(),
        kind: SubKind::Subagent,
        ty: "Explore".into(),
        desc: "map the hooks".into(),
        state: SubState::Running,
        started: Some(T0),
        finished_at: None,
        active_at: Some(T0 + 9),
        resumed_at: None,
        tokens: 100,
    };
    assert_eq!(s, want);
}

#[test]
fn finished_is_done_an_api_error_row_is_failed_and_a_user_stop_is_stopped() {
    let d = fixture("states");
    meta(&d, "d", r#"{"agentType":"x","finished":true}"#);
    meta(&d, "e", r#"{"agentType":"x","finished":true}"#);
    rows(
        &d,
        "e",
        &[
            FIRST,
            r#"{"type":"assistant","isApiErrorMessage":true,"message":{"role":"assistant"}}"#,
        ],
    );
    meta(&d, "u", r#"{"agentType":"x","stoppedByUser":true}"#);
    meta(&d, "y", r#"{"agentType":"x","finished":"yes"}"#);
    meta(&d, "v", r#"{"agentType":"x","stoppedByUser":"true"}"#);
    let mut got: Vec<(String, SubState)> = read(&d).into_iter().map(|s| (s.id, s.state)).collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    let want = [
        ("d", SubState::Done),
        ("e", SubState::Failed),
        ("u", SubState::Stopped),
        ("v", SubState::Running),
        ("y", SubState::Running),
    ];
    let want: Vec<(String, SubState)> = want.iter().map(|(i, s)| (i.to_string(), *s)).collect();
    assert_eq!(got, want, "finished and stoppedByUser must be the boolean true");
}

#[test]
fn a_user_stop_wins_over_an_api_error_row() {
    let d = fixture("stop-wins");
    meta(&d, "s", r#"{"agentType":"x","stoppedByUser":true,"finished":true}"#);
    rows(
        &d,
        "s",
        &[
            FIRST,
            r#"{"type":"assistant","isApiErrorMessage":true,"message":{"role":"assistant"}}"#,
        ],
    );
    assert_eq!(one(&d).state, SubState::Stopped);
}

#[test]
fn stopped_hashes_apart_from_failed_and_done() {
    let s = Sub {
        state: SubState::Stopped,
        ..Default::default()
    };
    for other in [SubState::Failed, SubState::Done, SubState::Running] {
        assert_ne!(h(&s), h(&Sub { state: other, ..s.clone() }), "{other:?}");
    }
}

/// A row of a type that carries no usage, `secs` after `T0` (10:00:00Z).
fn tick(secs: u64) -> String {
    let at = format!("2026-11-03T10:{:02}:{:02}Z", secs / 60, secs % 60);
    format!(r#"{{"type":"attachment","timestamp":"{at}"}}"#)
}

/// Set the meta file's mtime to `T0 + secs`: the write that set its flags.
fn touch_meta(dir: &Path, id: &str, secs: u64) {
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(T0 + secs);
    let f = OpenOptions::new()
        .write(true)
        .open(dir.join(format!("agent-{id}.meta.json")))
        .unwrap();
    f.set_times(FileTimes::new().set_modified(t)).unwrap();
}

/// Set the transcript's mtime to `T0 + secs`.
fn touch(dir: &Path, id: &str, secs: u64) {
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(T0 + secs);
    let f = OpenOptions::new().write(true).open(dir.join(format!("agent-{id}.jsonl"))).unwrap();
    f.set_times(FileTimes::new().set_modified(t)).unwrap();
}

#[test]
fn finished_at_is_the_newest_rows_timestamp_not_the_files_mtime() {
    let d = fixture("fin-row");
    meta(&d, "a", r#"{"agentType":"x","finished":true}"#);
    rows(&d, "a", &[FIRST, &usage(1, 1, 0, 0), &tick(30)]);
    touch(&d, "a", 5000);
    assert_eq!(one(&d).finished_at, Some(T0 + 30), "a copy or touch moves mtime, not rows");
}

#[test]
fn finished_at_is_the_same_on_a_warm_cache_and_a_fresh_read() {
    let d = fixture("fin-warm");
    meta(&d, "a", r#"{"agentType":"x"}"#);
    rows(&d, "a", &[FIRST, &tick(10)]);
    assert_eq!(one(&d).finished_at, None);
    // a row past the tail window with no timestamp: the tail holds no row with a time
    let big = format!(r#"{{"type":"assistant","message":{{"content":"{}"}}}}"#, "x".repeat(300_000));
    rows(&d, "a", &[FIRST, &tick(10), &big]);
    touch(&d, "a", 900);
    meta(&d, "a", r#"{"agentType":"x","finished":true,"pad":"changes the length"}"#);
    let warm = one(&d).finished_at;
    let path = d.to_path_buf();
    let fresh = std::thread::spawn(move || one(&path).finished_at).join().unwrap();
    assert_eq!((warm, fresh), (Some(T0 + 900), Some(T0 + 900)));
}

#[test]
fn a_stopped_subagent_finishes_at_the_later_of_its_stop_and_its_newest_row() {
    for (name, row, stop, want) in [
        ("stop during a long call: the stop is later", 20, 300, 300),
        ("a closing row after the stop: the row is later", 500, 300, 500),
    ] {
        let d = fixture("fin-stop");
        meta(&d, "s", r#"{"agentType":"x","stoppedByUser":true}"#);
        rows(&d, "s", &[FIRST, &tick(row)]);
        touch_meta(&d, "s", stop);
        let s = one(&d);
        assert_eq!((s.state, s.finished_at), (SubState::Stopped, Some(T0 + want)), "{name}");
    }
}

#[test]
fn a_stopped_subagent_with_no_transcript_finishes_at_its_meta_files_mtime() {
    let d = fixture("fin-stop-bare");
    meta(&d, "s", r#"{"agentType":"x","stoppedByUser":true}"#);
    touch_meta(&d, "s", 300);
    let s = one(&d);
    assert_eq!((s.state, s.finished_at), (SubState::Stopped, Some(T0 + 300)));
}

#[test]
fn the_stopped_path_opens_no_file_beyond_the_meta_and_the_transcript() {
    let d = fixture("fin-stop-reads");
    meta(&d, "s", r#"{"agentType":"x","stoppedByUser":true}"#);
    rows(&d, "s", &[FIRST, &tick(20)]);
    let cold = reads();
    one(&d);
    assert_eq!(reads() - cold, 2, "the meta file and the transcript");
    let warm = reads();
    one(&d);
    assert_eq!(reads(), warm, "a warm read opens nothing");
}

#[test]
fn finished_at_is_none_while_running_and_set_for_every_other_state() {
    let d = fixture("fin-states");
    meta(&d, "r", r#"{"agentType":"x"}"#);
    meta(&d, "d", r#"{"agentType":"x","finished":true}"#);
    meta(&d, "s", r#"{"agentType":"x","stoppedByUser":true}"#);
    meta(&d, "f", r#"{"agentType":"x","finished":true}"#);
    let err = r#"{"type":"assistant","isApiErrorMessage":true,"timestamp":"2026-11-03T10:00:20Z"}"#;
    for id in ["r", "d", "s"] {
        rows(&d, id, &[FIRST, &tick(20)]);
    }
    touch_meta(&d, "s", 5);
    rows(&d, "f", &[FIRST, err]);
    let mut got: Vec<_> = read(&d).into_iter().map(|s| (s.id, s.state, s.finished_at)).collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    let at = Some(T0 + 20);
    let want = [
        ("d", SubState::Done, at),
        ("f", SubState::Failed, at),
        ("r", SubState::Running, None),
        ("s", SubState::Stopped, at),
    ];
    let want: Vec<_> = want.iter().map(|(i, st, f)| (i.to_string(), *st, *f)).collect();
    assert_eq!(got, want);
}

#[test]
fn finished_at_falls_back_to_the_mtime_when_no_row_has_a_timestamp() {
    let d = fixture("fin-mtime");
    meta(&d, "a", r#"{"agentType":"x","finished":true}"#);
    rows(&d, "a", &[r#"{"type":"assistant","message":{"role":"assistant"}}"#]);
    touch(&d, "a", 77);
    assert_eq!(one(&d).finished_at, Some(T0 + 77));
}

#[test]
fn finished_at_is_none_for_a_finished_subagent_with_no_transcript() {
    let d = fixture("fin-nofile");
    meta(&d, "a", r#"{"agentType":"x","finished":true}"#);
    let s = one(&d);
    assert_eq!((s.state, s.finished_at), (SubState::Done, None));
}

#[test]
fn finished_at_follows_the_meta_flipping_without_the_transcript_changing() {
    let d = fixture("fin-flip");
    meta(&d, "a", r#"{"agentType":"x"}"#);
    rows(&d, "a", &[FIRST, &tick(40)]);
    assert_eq!(one(&d).finished_at, None);
    meta(&d, "a", r#"{"agentType":"x","finished":true,"pad":"changes the length"}"#);
    assert_eq!(one(&d).finished_at, Some(T0 + 40));
}

#[test]
fn the_hash_ignores_finished_at() {
    let s = Sub {
        ty: "x".into(),
        state: SubState::Done,
        ..Default::default()
    };
    assert_eq!(
        h(&s),
        h(&Sub {
            finished_at: Some(9),
            ..s.clone()
        })
    );
}

// ---------------------------------------------------------------- the hook log (#361)

/// A session on disk: `<root>/<sid>/subagents` for the agents and `<root>/state` for the log
/// dir the hooks write (`tmux-cockpit/subs/<sid>.log`).
struct Sess {
    _root: Fix,
    dir: PathBuf,
    subs: PathBuf,
    log: PathBuf,
}

const SID: &str = "sess1";

fn session(name: &str) -> Sess {
    let root = fixture(name);
    let dir = root.join(SID).join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    let subs = root.join("state").join("tmux-cockpit").join("subs");
    std::fs::create_dir_all(&subs).unwrap();
    // 0700, as the hook makes it, so the folder rule takes it (#1921)
    std::fs::set_permissions(&subs, std::fs::Permissions::from_mode(0o700)).unwrap();
    let log = subs.join(format!("{SID}.log"));
    Sess {
        _root: root,
        dir,
        subs,
        log,
    }
}

impl Sess {
    fn log(&self, lines: &[String]) {
        std::fs::write(&self.log, lines.join("\n") + "\n").unwrap();
    }
    /// The `.live` file, as the Stop hook writes it: one line.
    fn live(&self, line: &str) {
        std::fs::write(self.subs.join(format!("{SID}.live")), format!("{line}\n")).unwrap();
    }
    fn read(&self, now: u64) -> Vec<Sub> {
        read_in(&self.dir, now, &self.subs)
    }
    fn one(&self, now: u64) -> Sub {
        let v = self.read(now);
        assert_eq!(v.len(), 1, "{v:?}");
        v.into_iter().next().unwrap()
    }
}

/// One hook line: the epoch is `T0 + secs`.
fn ev(secs: u64, event: &str, id: &str) -> String {
    format!("{}\t{event}\t{id}", T0 + secs)
}

const PLAIN: &str = r#"{"agentType":"x"}"#;
const TEAMMATE: &str = r#"{"agentType":"x","taskKind":"in_process_teammate","teamName":"crew"}"#;

#[test]
fn the_last_hook_event_decides_the_state_by_kind() {
    let table: [(&str, &str, &[&str], SubState); 6] = [
        ("start", PLAIN, &["start"], SubState::Running),
        ("start then stop, a subagent", PLAIN, &["start", "stop"], SubState::Done),
        ("start then stop, a teammate", TEAMMATE, &["start", "stop"], SubState::Idle),
        ("a teammate idles", TEAMMATE, &["start", "stop", "idle"], SubState::Idle),
        (
            "a teammate's next message",
            TEAMMATE,
            &["start", "stop", "idle", "start"],
            SubState::Running,
        ),
        ("a resumed subagent", PLAIN, &["start", "stop", "start"], SubState::Running),
    ];
    for (name, m, events, want) in table {
        let s = session("log-last");
        meta(&s.dir, "a", m);
        rows(&s.dir, "a", &[FIRST, &tick(5)]);
        let lines: Vec<String> = events.iter().enumerate().map(|(i, e)| ev(i as u64, e, "a")).collect();
        s.log(&lines);
        assert_eq!(s.one(T0 + 60).state, want, "{name}");
    }
}

#[test]
fn a_user_stop_in_the_meta_wins_over_the_log() {
    let s = session("log-stopped");
    meta(&s.dir, "a", r#"{"agentType":"x","stoppedByUser":true}"#);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "a"), ev(5, "stop", "a")]);
    assert_eq!(s.one(T0 + 60).state, SubState::Stopped);
}

#[test]
fn a_stop_after_an_api_error_row_is_failed_for_a_subagent_and_idle_for_a_teammate() {
    let err = r#"{"type":"assistant","isApiErrorMessage":true,"timestamp":"2026-11-03T10:00:20Z"}"#;
    for (m, want) in [(PLAIN, SubState::Failed), (TEAMMATE, SubState::Idle)] {
        let s = session("log-err");
        meta(&s.dir, "a", m);
        rows(&s.dir, "a", &[FIRST, err]);
        s.log(&[ev(0, "start", "a"), ev(20, "stop", "a")]);
        assert_eq!(s.one(T0 + 60).state, want);
    }
}

#[test]
fn a_start_with_no_transcript_write_for_15_minutes_is_end_unknown_never_running() {
    let gap = END_UNKNOWN_AFTER;
    for (now, want) in [
        (T0 + 10 + gap - 1, SubState::Running),
        (T0 + 10 + gap, SubState::EndUnknown),
        (T0 + 10 + 50 * gap, SubState::EndUnknown),
    ] {
        let s = session("log-unknown");
        meta(&s.dir, "a", TEAMMATE);
        rows(&s.dir, "a", &[FIRST, &tick(10)]);
        s.log(&[ev(0, "start", "a")]);
        let sub = s.one(now);
        assert_eq!((sub.state, sub.active_at), (want, Some(T0 + 10)), "now {}", now - T0);
        assert_eq!(sub.finished_at, None, "neither is finished");
    }
}

#[test]
fn active_at_is_the_newest_of_the_newest_row_and_the_last_event() {
    let s = session("log-active");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(10)]);
    s.log(&[ev(0, "start", "a"), ev(40, "idle", "a")]);
    assert_eq!(s.one(T0 + 60).active_at, Some(T0 + 40));
    s.log(&[ev(0, "start", "a")]);
    assert_eq!(s.one(T0 + 60).active_at, Some(T0 + 10));
}

#[test]
fn a_stop_with_no_start_is_ignored_and_the_meta_decides() {
    // Claude Code's internal agents send a stop with no start; a log cut by the tail can too.
    let s = session("log-orphan");
    meta(&s.dir, "a", TEAMMATE);
    meta(&s.dir, "b", r#"{"agentType":"x","finished":true}"#);
    s.log(&[ev(0, "stop", "a"), ev(1, "idle", "a"), ev(2, "stop", "b")]);
    let mut got: Vec<_> = s.read(T0 + 60).into_iter().map(|x| (x.id, x.state)).collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(got, [("a".to_string(), SubState::Running), ("b".to_string(), SubState::Done)]);
}

/// The fallback is the original #361 bug: a teammate ended by TaskStop or a shutdown never gets
/// `finished`, and with no record in the log (hooks not installed, a session from before them, a
/// start past the tail) it read Running for good.
#[test]
fn an_agent_with_no_record_and_no_write_for_15_minutes_is_end_unknown_not_running() {
    let gap = END_UNKNOWN_AFTER;
    let table: [(&str, &str, bool, u64, SubState); 7] = [
        ("a teammate, quiet for 15 min", TEAMMATE, true, 10 + gap, SubState::EndUnknown),
        ("a subagent, quiet for 15 min", PLAIN, true, 10 + gap, SubState::EndUnknown),
        ("a teammate, one second short", TEAMMATE, true, 10 + gap - 1, SubState::Running),
        (
            "a finished subagent stays done",
            r#"{"agentType":"x","finished":true}"#,
            true,
            10 + 50 * gap,
            SubState::Done,
        ),
        (
            "a stopped one stays stopped",
            r#"{"agentType":"x","stoppedByUser":true}"#,
            true,
            10 + 50 * gap,
            SubState::Stopped,
        ),
        ("no transcript, a meta quiet for 15 min", TEAMMATE, false, gap, SubState::EndUnknown),
        ("no transcript, a fresh meta", TEAMMATE, false, gap - 1, SubState::Running),
    ];
    for (name, m, with_rows, at, want) in table {
        let s = session("log-fallback-aged");
        std::fs::remove_file(&s.log).ok();
        meta(&s.dir, "a", m);
        touch_meta(&s.dir, "a", 0);
        if with_rows {
            rows(&s.dir, "a", &[FIRST, &tick(10)]);
        }
        assert_eq!(s.one(T0 + at).state, want, "{name}");
    }
}

/// `finished` is written when the agent finishes; a log `start` after it is a resume, one before
/// it is an agent whose SubagentStop never came (an API error fires StopFailure, TaskStop fires
/// nothing): the meta file is the newer word.
#[test]
fn a_meta_written_at_or_after_the_last_start_beats_it_and_an_earlier_one_does_not() {
    let err = r#"{"type":"assistant","isApiErrorMessage":true,"timestamp":"2026-11-03T10:01:00Z"}"#;
    let table: [(&str, u64, &str, SubState); 5] = [
        ("meta after the start", 150, "ok", SubState::Done),
        ("meta at the start", 100, "ok", SubState::Done),
        ("meta after the start, an API error row", 150, "err", SubState::Failed),
        ("meta before the start: a resume", 50, "ok", SubState::Running),
        ("meta before the start: a resume, an API error row", 50, "err", SubState::Running),
    ];
    for (name, meta_at, last, want) in table {
        let s = session("log-resume");
        meta(&s.dir, "a", r#"{"agentType":"x","finished":true}"#);
        touch_meta(&s.dir, "a", meta_at);
        let quiet = tick(5);
        rows(&s.dir, "a", &[FIRST, if last == "err" { err } else { &quiet }]);
        s.log(&[ev(100, "start", "a")]);
        assert_eq!(s.one(T0 + 130).state, want, "{name}");
    }
}

#[test]
fn no_log_leaves_the_meta_to_decide() {
    let s = session("log-none");
    std::fs::remove_file(&s.log).ok();
    meta(&s.dir, "a", r#"{"agentType":"x","finished":true}"#);
    meta(&s.dir, "b", PLAIN);
    let mut got: Vec<_> = s.read(T0 + 60).into_iter().map(|x| (x.id, x.state)).collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(got, [("a".to_string(), SubState::Done), ("b".to_string(), SubState::Running)]);
}

#[test]
fn malformed_log_lines_are_skipped() {
    let s = session("log-junk");
    meta(&s.dir, "a", PLAIN);
    let junk = [
        "garbage".to_string(),
        format!("x{T0}\tstop\ta"),
        format!("{T0}\tfoo\ta"),
        format!("{T0}\tstop\ta b"),
        format!("{T0}\tstop"),
        String::new(),
    ];
    let mut lines = vec![ev(0, "start", "a")];
    lines.extend(junk);
    s.log(&lines);
    assert_eq!(s.one(T0 + 60).state, SubState::Running, "none of them is a stop");
}

#[test]
fn the_log_is_read_from_its_last_64_kb_and_a_start_before_it_is_not_seen() {
    let s = session("log-tail");
    meta(&s.dir, "old", PLAIN);
    rows(&s.dir, "old", &[FIRST, &tick(1)]);
    meta(&s.dir, "new", PLAIN);
    let mut lines = vec![ev(0, "start", "old"), ev(1, "stop", "old")];
    // more than 64 KB of another agent's events, then a start and a stop for "new"
    lines.extend((0..4000).map(|i| ev(2 + i % 50, if i % 2 == 0 { "start" } else { "stop" }, "zzzz")));
    lines.extend([ev(100, "start", "new"), ev(101, "stop", "new")]);
    s.log(&lines);
    let mut got: Vec<_> = s.read(T0 + 2000).into_iter().map(|x| (x.id, x.state)).collect();
    got.sort_by(|a, b| a.0.cmp(&b.0));
    // "old" has no record in the window, so its meta decides: no flags and quiet for 33 minutes
    assert_eq!(
        got,
        [("new".to_string(), SubState::Done), ("old".to_string(), SubState::EndUnknown)]
    );
}

#[test]
fn the_log_is_cached_on_its_stamp_and_read_again_only_when_it_changes() {
    let s = session("log-cache");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "a")]);
    let cold = reads();
    assert_eq!(s.one(T0 + 60).state, SubState::Running);
    assert_eq!(reads() - cold, 3, "the meta file, the transcript and the log");
    let warm = reads();
    s.one(T0 + 61);
    assert_eq!(reads(), warm, "nothing changed: no file is opened");
    s.log(&[ev(0, "start", "a"), ev(9, "stop", "a")]);
    assert_eq!(s.one(T0 + 62).state, SubState::Done);
    assert_eq!(reads() - warm, 1, "only the log grew");
}

#[test]
fn a_session_id_that_is_not_plain_names_no_log() {
    let root = fixture("log-badsid");
    let dir = root.join("bad id").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    let subs = root.join("state").join("tmux-cockpit").join("subs");
    std::fs::create_dir_all(&subs).unwrap();
    // 0700, as the hook makes it, so the session id is what names no log (#1921)
    std::fs::set_permissions(&subs, std::fs::Permissions::from_mode(0o700)).unwrap();
    // a kill the reader would act on, and a meta that leaves the state to it (#387)
    let rows = [ev(0, "start", "a"), ev(9, "kill", "a")].join("\n") + "\n";
    std::fs::write(subs.join("bad id.log"), &rows).unwrap();
    std::fs::write(subs.join("bad id.live"), live(30, &[], &[]) + "\n").unwrap();
    meta(&dir, "a", r#"{"agentType":"x"}"#);
    let before = reads();
    let got = read_in(&dir, T0 + 60, &subs);
    assert_eq!((got[0].state, reads() - before), (SubState::Running, 1), "the meta only");
}

/// #1921: a hook log in a folder the store refuses, one open to others here, is no hook data, as a
/// missing log is: the meta and the transcript alone decide. Made 0700, the same log is read.
#[test]
fn a_hook_log_in_a_folder_open_to_others_is_no_hook_data() {
    let s = session("log-wide");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "a"), ev(5, "stop", "a")]);
    std::fs::set_permissions(&s.subs, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(s.one(T0 + 60).state, SubState::Running, "open to others: no hook data");
    std::fs::set_permissions(&s.subs, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(s.one(T0 + 60).state, SubState::Done, "the same log, private");
}

/// #1921: a hook log reached through a linked folder is no hook data. Read in the folder the link
/// names, the same log is read.
#[test]
fn a_hook_log_through_a_linked_folder_is_no_hook_data() {
    let s = session("log-linked");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "a"), ev(5, "stop", "a")]);
    let real = s.subs.with_file_name("real");
    std::fs::rename(&s.subs, &real).unwrap();
    std::os::unix::fs::symlink(&real, &s.subs).unwrap();
    assert_eq!(s.one(T0 + 60).state, SubState::Running, "through a link: no hook data");
    let got = read_in(&s.dir, T0 + 60, &real);
    assert_eq!(got[0].state, SubState::Done, "the same log, in the real folder");
}

#[test]
fn the_state_root_is_xdg_state_home_else_home_local_state() {
    let sub = |r: &str| Some(PathBuf::from(r).join("tmux-cockpit").join("subs"));
    assert_eq!(state_dir(Some("/x"), Some("/h")), sub("/x"));
    assert_eq!(state_dir(Some(""), Some("/h")), sub("/h/.local/state"));
    assert_eq!(state_dir(None, Some("/h")), sub("/h/.local/state"));
    assert_eq!(state_dir(None, None), None);
    assert_eq!(state_dir(Some(""), Some("")), None);
}

/// #1588: store::xdg_dir's rule, as scripts/lib/xdg.sh has it: a relative XDG_STATE_HOME is
/// ignored, and a relative HOME gives no folder.
#[test]
fn a_relative_xdg_state_home_or_home_is_ignored_as_xdg_dir_ignores_it() {
    let sub = |r: &str| Some(PathBuf::from(r).join("tmux-cockpit").join("subs"));
    assert_eq!(state_dir(Some("rel"), Some("/h")), sub("/h/.local/state"));
    assert_eq!(state_dir(Some("rel"), Some("h")), None);
    assert_eq!(state_dir(None, Some("h")), None);
}

#[test]
fn the_hash_ignores_active_at_and_counts_the_new_states() {
    let s = Sub {
        ty: "x".into(),
        state: SubState::Idle,
        ..Default::default()
    };
    assert_eq!(
        h(&s),
        h(&Sub {
            active_at: Some(9),
            ..s.clone()
        })
    );
    for other in [SubState::EndUnknown, SubState::Done, SubState::Running, SubState::Stopped] {
        assert_ne!(h(&s), h(&Sub { state: other, ..s.clone() }), "{other:?}");
    }
}

#[test]
fn a_fork_and_a_teammate_say_so() {
    let d = fixture("kinds");
    meta(&d, "f", r#"{"agentType":"x","isFork":true}"#);
    meta(&d, "t", r#"{"agentType":"x","teamName":"crew"}"#);
    let got: Vec<SubKind> = read(&d).into_iter().map(|s| s.kind).collect();
    assert_eq!(got, [SubKind::Fork, SubKind::Teammate]);
}

#[test]
fn tokens_are_the_newest_usage_row_not_a_sum_over_turns() {
    let d = fixture("tokens");
    meta(&d, "a", r#"{"agentType":"x"}"#);
    rows(&d, "a", &[FIRST, &usage(1, 1, 1, 1), &usage(1000, 200, 30, 4)]);
    assert_eq!(one(&d).tokens, 1234);
}

#[test]
fn usage_fields_that_are_not_numbers_count_zero() {
    let d = fixture("badusage");
    meta(&d, "a", r#"{"agentType":"x"}"#);
    let bad = r#"{"type":"assistant","message":{"usage":{"input_tokens":"9","output_tokens":5}}}"#;
    rows(&d, "a", &[FIRST, bad]);
    assert_eq!(one(&d).tokens, 5);
}

#[test]
fn no_transcript_yet_reads_as_unstarted_with_no_tokens() {
    let d = fixture("nojsonl");
    meta(&d, "a", r#"{"agentType":"x","description":"d"}"#);
    let s = one(&d);
    assert_eq!((s.started, s.tokens, s.state), (None, 0, SubState::Running));
}

#[test]
fn a_meta_that_is_not_a_json_object_or_too_big_is_skipped() {
    let d = fixture("badmeta");
    meta(&d, "n", "not json");
    meta(&d, "a", "[1,2]");
    meta(
        &d,
        "b",
        &format!(r#"{{"agentType":"x","description":"{}"}}"#, "y".repeat(70 * 1024)),
    );
    meta(&d, "ok", r#"{"agentType":"x"}"#);
    let ids: Vec<String> = read(&d).into_iter().map(|s| s.id).collect();
    assert_eq!(ids, ["ok"]);
}

#[test]
fn only_agent_meta_files_with_a_plain_id_are_read() {
    let d = fixture("names");
    meta(&d, "ok", r#"{"agentType":"x"}"#);
    std::fs::write(d.join("foo.meta.json"), r#"{"agentType":"x"}"#).unwrap();
    std::fs::write(d.join("agent-a b.meta.json"), r#"{"agentType":"x"}"#).unwrap();
    std::fs::write(d.join("agent-.meta.json"), r#"{"agentType":"x"}"#).unwrap();
    rows(&d, "lone", &[FIRST]);
    let ids: Vec<String> = read(&d).into_iter().map(|s| s.id).collect();
    assert_eq!(ids, ["ok"]);
}

#[test]
fn strings_lose_control_characters_and_a_wrong_type_reads_empty() {
    let d = fixture("strings");
    meta(&d, "a", r#"{"agentType":"Ex\u001b[31mplore","description":7}"#);
    let s = one(&d);
    assert_eq!((s.ty.as_str(), s.desc.as_str()), ("Ex[31mplore", ""));
}

/// #1887: a model writes a subagent's type and description, so both lose a bidi character,
/// U+2028 and U+2029 as they lose a control character (`pick::clean`).
#[test]
fn type_and_description_lose_bidi_and_line_separators() {
    let d = fixture("bidi");
    meta(
        &d,
        "a",
        "{\"agentType\":\"Ex\u{202e}plore\",\"description\":\"fix\u{2028} the\u{2029} build\"}",
    );
    let s = one(&d);
    assert_eq!((s.ty.as_str(), s.desc.as_str()), ("Explore", "fix the build"));
}

#[test]
fn an_unchanged_dir_is_served_from_the_cache() {
    let d = fixture("cache");
    meta(&d, "a", r#"{"agentType":"x"}"#);
    rows(&d, "a", &[FIRST, &usage(1, 1, 0, 0)]);
    let first = read(&d);
    let n = reads();
    assert_eq!(read(&d), first);
    assert_eq!(reads(), n, "nothing changed, nothing read");
}

#[test]
fn a_grown_transcript_is_read_again_and_its_meta_is_not() {
    let d = fixture("grow");
    meta(&d, "a", r#"{"agentType":"x"}"#);
    rows(&d, "a", &[FIRST, &usage(1, 1, 0, 0)]);
    read(&d);
    let n = reads();
    rows(&d, "a", &[FIRST, &usage(1, 1, 0, 0), &usage(500, 500, 0, 0)]);
    assert_eq!(one(&d).tokens, 1000);
    assert_eq!(reads() - n, 1, "the transcript once, the meta not at all");
}

/// A row of type `ty` at `T0 + secs` (no timestamp for None), with `body`'s members and `pad`
/// bytes of content.
fn row(ty: &str, secs: Option<u64>, body: &str, pad: usize) -> String {
    let at = secs.map_or(String::new(), |s| {
        format!(r#""timestamp":"2026-11-03T10:{:02}:{:02}Z","#, s / 60, s % 60)
    });
    format!(r#"{{"type":"{ty}",{at}{body}"pad":"{}"}}"#, "x".repeat(pad))
}

/// What an end reads as: tokens, state and end time.
type Want = (u64, SubState, Option<u64>);
/// An end's id, whole rows, half-written last row and want.
type End = (&'static str, Vec<String>, String, Want);

/// #2876: the tail grows from 8 KB until it holds the newest usage row, assistant row and
/// timestamp, so each end reads as the whole 256 KB window reads it: every file here is under
/// 256 KB, and the wants are what a read of the whole file gives.
#[test]
fn the_growing_tail_says_what_a_256_kb_read_says_for_every_end() {
    let d = fixture("tail-grow");
    let u = |t: u64| format!(r#""message":{{"usage":{{"input_tokens":{t}}}}},"#);
    let err = r#""isApiErrorMessage":true,"#;
    let start = || vec![FIRST.to_string(), row("assistant", Some(9), &u(100), 0)];
    let ends: [End; 8] = [
        (
            "api-error",
            [
                start(),
                vec![
                    row("user", None, "", 20_000),
                    row("assistant", Some(20), err, 0),
                    row("user", Some(30), "", 20_000),
                ],
            ]
            .concat(),
            String::new(),
            (100, SubState::Failed, Some(T0 + 30)),
        ),
        (
            "long-answer",
            [start(), vec![row("assistant", Some(40), &u(15), 40_000)]].concat(),
            String::new(),
            (15, SubState::Done, Some(T0 + 40)),
        ),
        (
            "no-assistant",
            vec![
                FIRST.to_string(),
                row("user", Some(12), "", 10_000),
                row("attachment", Some(14), "", 0),
            ],
            String::new(),
            (0, SubState::Done, Some(T0 + 14)),
        ),
        (
            "cut-front",
            [
                start(),
                vec![
                    row("user", None, "", 100_000),
                    row("assistant", Some(60), &u(3), 12_000),
                    row("attachment", Some(70), "", 0),
                ],
            ]
            .concat(),
            String::new(),
            (3, SubState::Done, Some(T0 + 70)),
        ),
        (
            "half-written",
            [start(), vec![row("attachment", Some(80), "", 0)]].concat(),
            row("assistant", Some(85), &u(7), 20_000)[..15_000].to_string(),
            (100, SubState::Done, Some(T0 + 80)),
        ),
        (
            "small-end",
            [start(), vec![row("attachment", Some(90), "", 0)]].concat(),
            String::new(),
            (100, SubState::Done, Some(T0 + 90)),
        ),
        (
            "usage-not-assistant",
            vec![
                FIRST.to_string(),
                row("assistant", Some(5), err, 0),
                row("user", None, "", 20_000),
                row("system", Some(95), &u(3), 0),
            ],
            String::new(),
            (3, SubState::Failed, Some(T0 + 95)),
        ),
        (
            "no-time-assistant",
            vec![
                FIRST.to_string(),
                row("attachment", Some(15), "", 0),
                row("user", None, "", 20_000),
                row("assistant", None, &u(4), 0),
            ],
            String::new(),
            (4, SubState::Done, Some(T0 + 15)),
        ),
    ];
    for (id, lines, cut, _) in &ends {
        meta(&d, id, r#"{"agentType":"x","finished":true}"#);
        std::fs::write(d.join(format!("agent-{id}.jsonl")), lines.join("\n") + "\n" + cut).unwrap();
        touch(&d, id, 5000);
    }
    let got = read(&d);
    let bad: Vec<String> = ends
        .iter()
        .filter_map(|(id, _, _, want)| {
            let s = got.iter().find(|s| s.id == *id)?;
            let have = (s.tokens, s.state, s.finished_at, s.started);
            (have != (want.0, want.1, want.2, Some(T0))).then(|| format!("{id}: {have:?}, want {want:?}"))
        })
        .collect();
    assert_eq!((got.len(), bad), (ends.len(), Vec::<String>::new()));
    // The 8 KB window cuts the usage row's front and the 32 KB one holds it whole, so the read
    // stops there: the first row's buffer and two windows, not the whole 112 KB file.
    let d = fixture("tail-grow-cut");
    let (id, lines, _, _) = ends.iter().find(|e| e.0 == "cut-front").unwrap();
    meta(&d, id, r#"{"agentType":"x","finished":true}"#);
    std::fs::write(d.join(format!("agent-{id}.jsonl")), lines.join("\n") + "\n").unwrap();
    let before = read_bytes();
    assert_eq!(one(&d).tokens, 3);
    let read = read_bytes() - before;
    assert!(read < 64 * 1024, "{read} bytes, not the 8 KB window then the whole file");
}

/// #2876: a file smaller than the first window with no usage row is read whole once: the first
/// row's buffer and the 8 KB window, each the whole file, and no larger window of it after.
#[test]
fn a_small_file_with_no_usage_row_is_read_whole_once() {
    let d = fixture("tail-whole");
    meta(&d, "a", r#"{"agentType":"x","finished":true}"#);
    let body = [FIRST.to_string(), row("user", Some(12), "", 2_000)].join("\n") + "\n";
    std::fs::write(d.join("agent-a.jsonl"), &body).unwrap();
    let len = body.len() as u64;
    let before = read_bytes();
    assert_eq!(one(&d).finished_at, Some(T0 + 12));
    let read = read_bytes() - before;
    assert!(read < 3 * len, "{read} bytes of a {len} byte file, read whole more than twice");
}

/// #2876: a small end is found in the first 8 KB window, so a thousand transcripts of 32 KB read
/// the first row's 8 KB buffer and the 8 KB tail each, not the 256 KB window. The files are
/// links to one, so the disk holds it once.
#[test]
fn a_thousand_subagents_with_small_ends_read_about_16_kb_each() {
    let d = fixture("tail-small");
    let mut lines = vec![FIRST.to_string()];
    lines.extend((0..8).map(|_| row("user", None, "", 4_000)));
    lines.push(usage(1, 1, 0, 0));
    let src = d.join("src.jsonl");
    std::fs::write(&src, lines.join("\n") + "\n").unwrap();
    for i in 0..1000 {
        meta(&d, &format!("a{i}"), r#"{"agentType":"x"}"#);
        std::fs::hard_link(&src, d.join(format!("agent-a{i}.jsonl"))).unwrap();
    }
    let before = read_bytes();
    let got = read(&d);
    let per = (read_bytes() - before) / 1000;
    assert_eq!((got.len(), got.iter().filter(|s| s.tokens == 2).count()), (1000, 1000));
    assert!(per < 24 * 1024, "{per} bytes a file, not the 256 KB window");
}

#[test]
fn a_removed_subagent_drops_out() {
    let d = fixture("gone");
    meta(&d, "a", r#"{"agentType":"x"}"#);
    meta(&d, "b", r#"{"agentType":"x"}"#);
    assert_eq!(read(&d).len(), 2);
    std::fs::remove_file(d.join("agent-a.meta.json")).unwrap();
    let ids: Vec<String> = read(&d).into_iter().map(|s| s.id).collect();
    assert_eq!(ids, ["b"]);
}

#[test]
fn oldest_first_then_by_id_with_unstarted_last() {
    let d = fixture("order");
    meta(&d, "z", r#"{"agentType":"x"}"#);
    meta(&d, "b", r#"{"agentType":"x"}"#);
    meta(&d, "a", r#"{"agentType":"x"}"#);
    rows(&d, "z", &[FIRST]);
    rows(&d, "b", &[r#"{"timestamp":"2026-11-03T10:00:05Z"}"#]);
    let ids: Vec<String> = read(&d).into_iter().map(|s| s.id).collect();
    assert_eq!(ids, ["z", "b", "a"]);
}

#[test]
fn the_hash_skips_started_and_counts_tokens_by_the_thousand() {
    let s = Sub {
        ty: "x".into(),
        tokens: 1500,
        started: Some(1),
        ..Default::default()
    };
    let rows: [(&str, Sub, bool); 6] = [
        (
            "started moves",
            Sub {
                started: Some(99),
                ..s.clone()
            },
            true,
        ),
        ("1500 to 1999 tokens", Sub { tokens: 1999, ..s.clone() }, true),
        ("2000 tokens", Sub { tokens: 2000, ..s.clone() }, false),
        (
            "done",
            Sub {
                state: SubState::Done,
                ..s.clone()
            },
            false,
        ),
        (
            "a new description",
            Sub {
                desc: "d".into(),
                ..s.clone()
            },
            false,
        ),
        (
            "a new type",
            Sub {
                ty: "y".into(),
                ..s.clone()
            },
            false,
        ),
    ];
    for (name, other, same) in rows {
        assert_eq!(h(&s) == h(&other), same, "{name}");
    }
}

#[test]
fn a_first_row_still_being_written_is_read_again() {
    let d = fixture("partial");
    meta(&d, "a", r#"{"agentType":"x"}"#);
    std::fs::write(d.join("agent-a.jsonl"), &FIRST[..20]).unwrap();
    assert_eq!(one(&d).started, None);
    rows(&d, "a", &[FIRST]);
    assert_eq!(one(&d).started, Some(T0));
}

#[test]
fn a_meta_file_over_64_kb_is_not_even_opened() {
    let d = fixture("huge");
    meta(
        &d,
        "a",
        &format!(r#"{{"agentType":"x","description":"{}"}}"#, "y".repeat(70 * 1024)),
    );
    let n = reads();
    assert!(read(&d).is_empty());
    assert_eq!(reads(), n);
}

#[test]
fn a_panes_hash_follows_its_count_and_its_subs_drawing() {
    use cockpit_tui::data::Pane;
    let hp = |p: &Pane| {
        let mut x = DefaultHasher::new();
        p.hash(&mut x);
        x.finish()
    };
    let s = Sub {
        ty: "x".into(),
        ..Default::default()
    };
    let p = Pane {
        subs: vec![s.clone()],
        ..Default::default()
    };
    let done = Sub {
        state: SubState::Done,
        ..s.clone()
    };
    let later = Sub {
        started: Some(5),
        ..s.clone()
    };
    assert_ne!(hp(&p), hp(&Pane { subs_n: 2, ..p.clone() }), "the hook's count");
    // #301: an ended row draws dimmed, so the redraw gate must see it turn
    assert_ne!(hp(&p), hp(&Pane { ended: true, ..p.clone() }), "ended");
    assert_ne!(
        hp(&p),
        hp(&Pane {
            subs: vec![done],
            ..p.clone()
        }),
        "a sub's state"
    );
    assert_eq!(
        hp(&p),
        hp(&Pane {
            subs: vec![later],
            ..p.clone()
        }),
        "a sub's start"
    );
}

#[test]
fn a_shorter_transcript_was_replaced_and_its_start_is_read_again() {
    let d = fixture("replaced");
    meta(&d, "a", r#"{"agentType":"x"}"#);
    rows(&d, "a", &[FIRST, &usage(1, 1, 0, 0), &usage(2, 2, 0, 0)]);
    assert_eq!(one(&d).started, Some(T0));
    rows(&d, "a", &[r#"{"timestamp":"2026-11-03T10:00:05Z"}"#]);
    assert_eq!(one(&d).started, Some(T0 + 5));
}

#[test]
fn an_empty_team_name_is_no_teammate() {
    let d = fixture("noteam");
    meta(&d, "a", r#"{"agentType":"x","teamName":""}"#);
    assert_eq!(one(&d).kind, SubKind::Subagent);
}

// #403: the TaskStop rows and the Stop reconcile.

const NAMED: &str = r#"{"agentType":"tm1","description":"i1 named","name":"tm1","teamName":"crew"}"#;

/// A `kill-tm` row: the name the model gave TaskStop, and the description as the hook writes
/// it (the JSON string's body).
fn kill_tm(secs: u64, name: &str, desc: &str) -> String {
    format!("{}\tkill-tm\t{name}\t{desc}", T0 + secs)
}

/// A `.live` line: the epoch, the subagents' ids, then one field per teammate description.
fn live(secs: u64, ids: &[&str], descs: &[&str]) -> String {
    let mut l = format!("{}\t{}", T0 + secs, ids.join(","));
    for d in descs {
        l = format!("{l}\t{d}");
    }
    l
}

#[test]
fn a_plain_agent_stopped_mid_turn_is_stopped_with_no_subagent_stop() {
    let s = session("kill-plain");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "a"), ev(9, "kill", "a")]);
    assert_eq!(s.one(T0 + 60).state, SubState::Stopped);
    // and never ages into end-unknown
    assert_eq!(s.one(T0 + END_UNKNOWN_AFTER + 60).state, SubState::Stopped);
}

#[test]
fn a_kill_of_another_agent_leaves_this_one_running() {
    let s = session("kill-other");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "a"), ev(9, "kill", "b")]);
    assert_eq!(s.one(T0 + 60).state, SubState::Running);
}

#[test]
fn a_teammate_stopped_by_name_or_by_description_is_stopped() {
    for (name, row) in [
        ("by name", kill_tm(9, "tm1", "something else")),
        ("by description, the task id given", kill_tm(9, "t0sm6hcnt", "i1 named")),
        ("by description, no name", kill_tm(9, "", "i1 named")),
    ] {
        let s = session("kill-tm");
        meta(&s.dir, "a", NAMED);
        rows(&s.dir, "a", &[FIRST, &tick(5)]);
        // the SubagentStop a teammate's TaskStop also fires does not undo it
        s.log(&[ev(0, "start", "a"), row, ev(10, "stop", "a")]);
        assert_eq!(s.one(T0 + 60).state, SubState::Stopped, "{name}");
    }
}

/// #1887: the log's description and the meta's are cleaned by one rule, so a teammate stopped
/// by a description holding a bidi character, U+2028 and U+2029 still reads stopped.
#[test]
fn a_teammate_stopped_by_a_description_with_bidi_and_line_separators_is_stopped() {
    let desc = "i1\u{202e} na\u{2028}med\u{2029}";
    let s = session("kill-tm-bidi");
    meta(
        &s.dir,
        "a",
        &format!("{{\"agentType\":\"tm1\",\"description\":\"{desc}\",\"name\":\"tm1\",\"teamName\":\"crew\"}}"),
    );
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "a"), kill_tm(9, "", desc), ev(10, "stop", "a")]);
    assert_eq!(s.one(T0 + 60).state, SubState::Stopped);
}

#[test]
fn a_teammate_stop_by_name_does_not_reach_another_teammate_with_its_description() {
    let s = session("kill-tm-name-wins");
    meta(&s.dir, "a", NAMED);
    meta(
        &s.dir,
        "b",
        r#"{"agentType":"x","description":"i1 named","name":"tm2","teamName":"crew"}"#,
    );
    for id in ["a", "b"] {
        rows(&s.dir, id, &[FIRST, &tick(5)]);
    }
    s.log(&[ev(0, "start", "a"), ev(0, "start", "b"), kill_tm(9, "tm2", "i1 named")]);
    let v = s.read(T0 + 60);
    let st: Vec<(&str, SubState)> = v.iter().map(|x| (x.id.as_str(), x.state)).collect();
    assert_eq!(st, [("a", SubState::Running), ("b", SubState::Stopped)]);
}

#[test]
fn a_teammate_stop_matches_no_plain_agent_and_decodes_its_escapes() {
    let s = session("kill-tm-escapes");
    meta(&s.dir, "a", r#"{"agentType":"x","description":"say \"hi\" é"}"#);
    meta(&s.dir, "b", r#"{"agentType":"x","description":"say \"hi\" é","teamName":"crew"}"#);
    for id in ["a", "b"] {
        rows(&s.dir, id, &[FIRST, &tick(5)]);
    }
    s.log(&[ev(0, "start", "a"), ev(0, "start", "b"), kill_tm(9, "", r#"say \"hi\" é"#)]);
    let v = s.read(T0 + 60);
    let st: Vec<(&str, SubState)> = v.iter().map(|x| (x.id.as_str(), x.state)).collect();
    assert_eq!(st, [("a", SubState::Running), ("b", SubState::Stopped)]);
}

#[test]
fn a_stop_then_a_resume_runs_again() {
    let s = session("kill-resume");
    meta(&s.dir, "a", PLAIN);
    meta(&s.dir, "b", NAMED);
    for id in ["a", "b"] {
        rows(&s.dir, id, &[FIRST, &tick(5)]);
    }
    s.log(&[
        ev(0, "start", "a"),
        ev(0, "start", "b"),
        ev(9, "kill", "a"),
        kill_tm(9, "tm1", "i1 named"),
        ev(20, "start", "a"),
        ev(20, "start", "b"),
    ]);
    let v = s.read(T0 + 60);
    assert!(v.iter().all(|x| x.state == SubState::Running), "{v:?}");
}

#[test]
fn a_reconcile_ends_a_running_agent_it_does_not_list() {
    let s = session("live-drop");
    meta(&s.dir, "a", PLAIN);
    meta(&s.dir, "b", PLAIN);
    meta(&s.dir, "c", NAMED);
    meta(
        &s.dir,
        "d",
        r#"{"agentType":"x","description":"gone mate","name":"tm9","teamName":"crew"}"#,
    );
    for id in ["a", "b", "c", "d"] {
        rows(&s.dir, id, &[FIRST, &tick(5)]);
    }
    s.log(&[
        ev(0, "start", "a"),
        ev(0, "start", "b"),
        ev(0, "start", "c"),
        ev(0, "start", "d"),
        ev(8, "stop", "d"),
    ]);
    s.live(&live(30, &["a"], &["i1 named"]));
    let v = s.read(T0 + 60);
    let st: Vec<(&str, SubState)> = v.iter().map(|x| (x.id.as_str(), x.state)).collect();
    assert_eq!(
        st,
        [
            ("a", SubState::Running),
            ("b", SubState::Stopped),
            ("c", SubState::Running),
            ("d", SubState::Idle),
        ],
        "a listed by id, c by description; b is not listed; the idle teammate d is left alone"
    );
}

/// #1474: an Agent call whose description is empty or only whitespace gives a teammate whose
/// meta file holds no description, while the Stop's set lists a text Claude Code cut from the
/// prompt (measured on 2.1.332). The set cannot name that teammate, so it does not end it.
#[test]
fn a_reconcile_leaves_a_teammate_with_no_description_running() {
    let s = session("live-nodesc");
    meta(&s.dir, "t", r#"{"agentType":"x","name":"mate","teamName":"crew"}"#);
    rows(&s.dir, "t", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "t")]);
    s.live(&live(30, &[], &["Reply with the single word DONE. Do nothing else."]));
    assert_eq!(s.one(T0 + 60).state, SubState::Running);
}

#[test]
fn a_reconcile_leaves_an_agent_started_or_heard_from_after_it() {
    let s = session("live-later");
    meta(&s.dir, "a", PLAIN);
    meta(&s.dir, "b", NAMED);
    for id in ["a", "b"] {
        rows(&s.dir, id, &[FIRST, &tick(5)]);
    }
    // a started in the Stop's own second; b, a teammate, idled after it
    s.log(&[ev(0, "start", "b"), ev(30, "start", "a"), ev(31, "idle", "b")]);
    s.live(&live(30, &[], &[]));
    let v = s.read(T0 + 60);
    let st: Vec<(&str, SubState)> = v.iter().map(|x| (x.id.as_str(), x.state)).collect();
    assert_eq!(st, [("a", SubState::Running), ("b", SubState::Idle)]);
}

#[test]
fn a_reconcile_with_no_running_agents_ends_them_all_and_leaves_the_finished_alone() {
    let s = session("live-empty");
    meta(&s.dir, "a", PLAIN);
    meta(&s.dir, "b", PLAIN);
    meta(&s.dir, "c", r#"{"agentType":"x","finished":true}"#);
    for id in ["a", "b", "c"] {
        rows(&s.dir, id, &[FIRST, &tick(5)]);
    }
    touch_meta(&s.dir, "c", 20);
    s.log(&[ev(0, "start", "a"), ev(0, "start", "b"), ev(9, "stop", "b"), ev(0, "start", "c")]);
    s.live(&live(30, &[], &[]));
    let v = s.read(T0 + 60);
    let st: Vec<(&str, SubState)> = v.iter().map(|x| (x.id.as_str(), x.state)).collect();
    assert_eq!(
        st,
        [("a", SubState::Stopped), ("b", SubState::Done), ("c", SubState::Done)],
        "a running agent ends; a done one stays done; a finished meta still decides"
    );
}

#[test]
fn only_the_newest_reconcile_counts() {
    let s = session("live-newest");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "a")]);
    s.live(&live(20, &[], &[]));
    assert_eq!(s.one(T0 + 60).state, SubState::Stopped);
    s.live(&live(30, &["a"], &[]));
    assert_eq!(s.one(T0 + 60).state, SubState::Running, "the file replaced, read again");
}

#[test]
fn end_unknown_stays_only_when_no_stop_or_reconcile_applies() {
    let s = session("live-unknown");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "a")]);
    s.live(&live(30, &["a"], &[]));
    assert_eq!(s.one(T0 + END_UNKNOWN_AFTER + 60).state, SubState::EndUnknown);
}

#[test]
fn malformed_stop_and_reconcile_rows_are_skipped() {
    let s = session("kill-junk");
    meta(&s.dir, "a", NAMED);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    let junk = [
        format!("{T0}\tkill"),
        format!("{T0}\tkill\ta\textra"),
        format!("{T0}\tkill-tm\ttm1"),
        format!("{T0}\tkill-tm\t\t"),
        format!("{T0}\tkill-tm\ttm9\tbad \\x escape"),
        format!("x{T0}\tkill-tm\ttm1\ti1 named"),
    ];
    let mut lines = vec![ev(0, "start", "a")];
    lines.extend(junk);
    s.log(&lines);
    assert_eq!(s.one(T0 + 60).state, SubState::Running, "none of them ends it");
}

#[test]
fn a_set_renamed_in_with_the_same_length_and_mtime_is_read_again() {
    let s = session("live-inode");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "a")]);
    s.live(&live(30, &["b"], &[]));
    let p = s.subs.join(format!("{SID}.live"));
    let at = std::fs::metadata(&p).unwrap().modified().unwrap();
    assert_eq!(s.one(T0 + 60).state, SubState::Stopped);
    // as the hook writes it: a temp beside it, renamed over it, in the same mtime tick
    let tmp = s.subs.join(".live.tmp");
    std::fs::write(&tmp, live(30, &["a"], &[]) + "\n").unwrap();
    let f = OpenOptions::new().write(true).open(&tmp).unwrap();
    f.set_times(FileTimes::new().set_modified(at)).unwrap();
    std::fs::rename(&tmp, &p).unwrap();
    assert_eq!(s.one(T0 + 60).state, SubState::Running);
}

#[test]
fn a_malformed_live_file_ends_nothing() {
    let s = session("live-junk");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "a")]);
    for junk in [
        format!("{}\tb,../x", T0 + 30),
        format!("{}\tb\tbad \"quote", T0 + 30),
        format!("{}", T0 + 30),
        format!("x{}\t", T0 + 30),
        format!("{}\t\n{}\t", T0 + 30, T0 + 31),
        String::new(),
    ] {
        s.live(&junk);
        assert_eq!(s.one(T0 + 60).state, SubState::Running, "{junk:?}");
    }
}

#[test]
fn a_set_only_the_log_holds_ends_nothing() {
    // #405's hook appended the set to the log; the reader takes it only from `.live` (#423)
    let s = session("live-in-log");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "a"), format!("{}\tlive\t", T0 + 30)]);
    assert_eq!(s.one(T0 + 60).state, SubState::Running);
    s.live(&live(30, &[], &[]));
    assert_eq!(s.one(T0 + 60).state, SubState::Stopped);
}

#[test]
fn a_set_as_large_as_the_hook_writes_is_read() {
    // #1472: the hook's 64 KiB array bound bounds the set, a part of the array. 21 teammates
    // of 1000 CJK characters each make a set of 63 KB, which the hook writes whole.
    let s = session("live-large");
    let cjk = "中".repeat(1000);
    meta(&s.dir, "a", PLAIN);
    meta(
        &s.dir,
        "b",
        &format!(r#"{{"agentType":"x","description":"{cjk}","name":"b","teamName":"crew"}}"#),
    );
    for id in ["a", "b"] {
        rows(&s.dir, id, &[FIRST, &tick(5)]);
    }
    s.log(&[ev(0, "start", "a"), ev(0, "start", "b")]);
    s.live(&live(30, &[], &vec![cjk.as_str(); 21]));
    let v = s.read(T0 + 60);
    let st: Vec<(&str, SubState)> = v.iter().map(|x| (x.id.as_str(), x.state)).collect();
    assert_eq!(
        st,
        [("a", SubState::Stopped), ("b", SubState::Running)],
        "the 63 KB set is read: a, not in it, ended; b, listed by its description, runs"
    );
}

#[test]
fn a_live_file_past_the_hooks_bound_is_no_set() {
    // the hook writes no `.live` past 64 KiB, so one is no set and ends nothing (#1472)
    let s = session("live-past");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "a")]);
    let pad = "x".repeat(70 * 1024);
    s.live(&live(30, &[], &[pad.as_str()]));
    assert_eq!(s.one(T0 + 60).state, SubState::Running);
}

#[test]
fn two_teammates_with_one_description_are_not_mapped_by_it() {
    let s = session("kill-tm-twins");
    meta(&s.dir, "a", NAMED);
    meta(
        &s.dir,
        "b",
        r#"{"agentType":"x","description":"i1 named","name":"tm2","teamName":"crew"}"#,
    );
    for id in ["a", "b"] {
        rows(&s.dir, id, &[FIRST, &tick(5)]);
    }
    // the model gave the task id, which is no teammate's name
    s.log(&[ev(0, "start", "a"), ev(0, "start", "b"), kill_tm(9, "t0sm6hcnt", "i1 named")]);
    let v = s.read(T0 + END_UNKNOWN_AFTER + 60);
    assert!(v.iter().all(|x| x.state == SubState::EndUnknown), "{v:?}");
}

#[test]
fn a_teammate_stop_with_no_start_in_the_tail_matches_nothing() {
    let s = session("kill-tm-nostart");
    meta(&s.dir, "a", NAMED);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[kill_tm(9, "tm1", "i1 named")]);
    assert_eq!(s.one(T0 + 60).state, SubState::Running, "the meta decides");
}

#[test]
fn a_kill_then_a_stop_stays_stopped() {
    let s = session("kill-sticky");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(0, "start", "a"), ev(9, "kill", "a"), ev(10, "stop", "a"), ev(11, "idle", "a")]);
    assert_eq!(s.one(T0 + 60).state, SubState::Stopped);
}

#[test]
fn a_start_in_the_reconciles_own_second_is_not_ended_by_it() {
    let s = session("live-same-second");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(5)]);
    s.log(&[ev(30, "start", "a")]);
    s.live(&live(30, &[], &[]));
    assert_eq!(s.one(T0 + 60).state, SubState::Running);
}

#[test]
fn an_agent_that_wrote_after_the_reconcile_is_not_ended_by_it() {
    let s = session("live-wrote-after");
    meta(&s.dir, "a", PLAIN);
    rows(&s.dir, "a", &[FIRST, &tick(40)]);
    s.log(&[ev(0, "start", "a")]);
    s.live(&live(30, &[], &[]));
    assert_eq!(s.one(T0 + 60).state, SubState::Running);
}

/// #454 item 7: a teammate's `resumed_at` is its newest logged start; a plain
/// subagent has none, however many starts it logged.
#[test]
fn a_teammates_resumed_at_is_its_newest_logged_start() {
    for (m, want) in [(TEAMMATE, Some(T0 + 30)), (PLAIN, None)] {
        let s = session("resumed");
        meta(&s.dir, "a", m);
        rows(&s.dir, "a", &[FIRST, &tick(5)]);
        s.log(&[ev(0, "start", "a"), ev(10, "stop", "a"), ev(30, "start", "a")]);
        assert_eq!(s.one(T0 + 60).resumed_at, want, "{m}");
    }
}

/// #1946: a private `subs/` for the doctor's reconcile rows, in `name`'s fixture.
fn private_subs(name: &str) -> (Fix, PathBuf) {
    let f = fixture(name);
    let subs = f.join("subs");
    std::fs::create_dir(&subs).unwrap();
    std::fs::set_permissions(&subs, std::fs::Permissions::from_mode(0o700)).unwrap();
    (f, subs)
}

/// #407, #1946: a session is a log, or a `.live` with no log, by a plain id. It bailed when its
/// newest bail is newer than its set, or it has no set; a tie is no bail. The word is the newest
/// bail's.
#[test]
fn reconcile_counts_the_sessions_whose_newest_bail_is_newer_than_their_set() {
    let (_f, subs) = private_subs("rec-count");
    let w = |n: &str, s: &str| std::fs::write(subs.join(n), s).unwrap();
    w("s1.log", "5\tbail\tnested\n");
    w("s1.live", "4\ta1\n");
    w("s2.log", "5\tbail\tbound\n");
    w("s2.live", "6\ta1\n");
    w("s3.log", "5\tbail\tarray\n");
    w("s3.live", "5\ta1\n");
    w("s4.live", "3\ta1\n");
    w("s5.log", "2\tstart\ta1\n7\tbail\tbound\n3\tstop\ta1\n");
    w("x.y.log", "9\tbail\tjunk\n");
    let want = Reconcile {
        sessions: 5,
        bailed: 2,
        why: "bound".into(),
    };
    assert_eq!(reconcile(&subs), Ok(want));
}

/// #1946: a `subs/` the store refuses, open to others or a link, is the store's own line, and
/// no log in it is read. The control: the same folder, private, is read.
#[test]
fn reconcile_gives_the_stores_refusal_for_a_subs_folder_it_refuses() {
    let (f, subs) = private_subs("rec-refused");
    std::fs::write(subs.join("s1.log"), "5\tbail\tnested\n").unwrap();
    let mode = |m: u32| std::fs::set_permissions(&subs, std::fs::Permissions::from_mode(m)).unwrap();
    let line = |d: &Path| cockpit_tui::store::present_dir(d, cockpit_tui::store::euid()).err();
    mode(0o755);
    let want = line(&subs);
    assert!(want.is_some(), "0755 is refused");
    assert_eq!(reconcile(&subs).err(), want, "open to others");
    mode(0o700);
    let link = f.join("linked");
    std::os::unix::fs::symlink(&subs, &link).unwrap();
    let want = line(&link);
    assert!(want.is_some(), "a link is refused");
    assert_eq!(reconcile(&link).err(), want, "a link");
    assert_eq!(reconcile(&subs).map(|r| r.bailed), Ok(1), "the private folder is read");
}

/// #1946: the row's line, `<level>\t<found>\t<folder read>`, with the folder last and kept
/// whole, a tab in it too. No state folder, a missing folder and an empty one are no session
/// logs.
#[test]
fn reconcile_line_gives_the_level_the_text_and_the_folder_read() {
    let (f, subs) = private_subs("rec-line");
    let dir = subs.display().to_string();
    let gone = f.join("gone");
    assert_eq!(reconcile_line(None), Ok("skip\tno session logs\t".into()));
    assert_eq!(
        reconcile_line(Some(&gone)),
        Ok(format!("skip\tno session logs\t{}", gone.display()))
    );
    assert_eq!(reconcile_line(Some(&subs)), Ok(format!("skip\tno session logs\t{dir}")));
    std::fs::write(subs.join("s1.log"), "5\tbail\tnested\n").unwrap();
    std::fs::write(subs.join("s1.live"), "6\ta1\n").unwrap();
    assert_eq!(reconcile_line(Some(&subs)), Ok(format!("ok\t1 session read\t{dir}")));
    std::fs::write(subs.join("s2.log"), "7\tbail\tnested\n").unwrap();
    assert_eq!(reconcile_line(Some(&subs)), Ok(format!("warn\t1 of 2 sessions: nested\t{dir}")));
    let tab = f.join("a\tb");
    assert_eq!(reconcile_line(Some(&tab)), Ok(format!("skip\tno session logs\t{}", tab.display())));
}

/// #1946: a folder whose path holds a newline cannot be one line: the line is refused, and says
/// why.
#[test]
fn reconcile_line_refuses_a_folder_whose_path_holds_a_newline() {
    let f = fixture("rec-newline");
    let got = reconcile_line(Some(&f.join("a\nb").join("subs")));
    assert!(got.as_ref().is_err_and(|e| e.contains("holds a newline")), "{got:?}");
}

/// #1946: `cockpit-tui subs` takes `reconcile` alone, and refuses any other call with 2.
#[test]
fn subs_takes_reconcile_alone() {
    let call = |a: &[&str]| cockpit_tui::data::subagents::main(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!([call(&[]), call(&["reconcile", "x"]), call(&["list"])], [2, 2, 2]);
}

/// #407, #1946: the log is append-only, so its last bail is the newest and decides: a bail, a set,
/// then a newer bail has bailed.
#[test]
fn reconcile_takes_each_logs_newest_bail() {
    let (_f, subs) = private_subs("rec-newest");
    std::fs::write(subs.join("s1.log"), "3\tbail\tnested\n5\tbail\tbound\n").unwrap();
    std::fs::write(subs.join("s1.live"), "4\ta1\n").unwrap();
    let want = Reconcile {
        sessions: 1,
        bailed: 1,
        why: "bound".into(),
    };
    assert_eq!(reconcile(&subs), Ok(want));
}

/// #1946: a log or a `.live` the doctor cannot read is the `Err`, naming the file, never a
/// session read with no bail or no set. The control: the same files, readable, are read.
#[test]
fn reconcile_gives_the_error_for_a_file_it_cannot_read() {
    if cockpit_tui::store::euid() == 0 {
        return; // root reads a mode 000 file
    }
    let (_f, subs) = private_subs("rec-unreadable");
    let (log, live) = (subs.join("s1.log"), subs.join("s1.live"));
    std::fs::write(&log, "5\tbail\tnested\n").unwrap();
    std::fs::write(&live, "6\ta1\n").unwrap();
    let mode = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    let says = |p: &Path| format!("cannot read {}: ", cockpit_tui::store::shown(p));
    mode(&log, 0o000);
    let got = reconcile(&subs);
    assert!(got.as_ref().is_err_and(|e| e.starts_with(&says(&log))), "the log: {got:?}");
    mode(&log, 0o600);
    mode(&live, 0o000);
    let got = reconcile(&subs);
    assert!(got.as_ref().is_err_and(|e| e.starts_with(&says(&live))), "the .live: {got:?}");
    mode(&live, 0o600);
    assert_eq!(reconcile(&subs).map(|r| (r.sessions, r.bailed)), Ok((1, 0)), "both readable");
}

/// #2038: a folder at a session log's path is the `Err` in the reader's words, as the board's
/// footer names it (#1954), never a folder passed over. The control: once it is a log, it is read.
#[test]
fn reconcile_gives_the_error_for_a_log_path_that_is_not_a_file() {
    let (_f, subs) = private_subs("rec-log-dir");
    let log = subs.join("s1.log");
    std::fs::create_dir(&log).unwrap();
    let want = format!("cannot read {}: not a regular file", cockpit_tui::store::shown(&log));
    assert_eq!(reconcile(&subs), Err(want), "a folder");
    std::fs::remove_dir(&log).unwrap();
    std::fs::write(&log, "5\tbail\tnested\n").unwrap();
    assert_eq!(reconcile(&subs).map(|r| (r.sessions, r.bailed)), Ok((1, 1)), "a log");
}

/// #2038: a FIFO or a folder at a `.live`'s path, for a session with no log, is the `Err` too.
/// #1946's rows reach a `.live` only through its log's bail. It is not opened: the call runs on a
/// thread under a timeout, so a hang fails the row.
#[test]
fn reconcile_gives_the_error_for_a_live_path_that_is_not_a_file() {
    let (_f, subs) = private_subs("rec-live-kind");
    let live = subs.join("s1.live");
    let want = Err(format!("cannot read {}: not a regular file", cockpit_tui::store::shown(&live)));
    assert!(
        std::process::Command::new("mkfifo").arg(&live).status().unwrap().success(),
        "mkfifo"
    );
    let s = subs.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(reconcile(&s)).unwrap());
    let got = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("the FIFO hung the read");
    assert_eq!(got, want, "a FIFO");
    std::fs::remove_file(&live).unwrap();
    std::fs::create_dir(&live).unwrap();
    assert_eq!(reconcile(&subs), want, "a folder");
}

/// #2038: a log or a `.live` the stat cannot reach, a link loop here, is the `Err` in the stat's
/// words, as one it cannot open is (#1946), never a file passed over.
#[test]
fn reconcile_gives_the_error_for_a_file_it_cannot_stat() {
    let (_f, subs) = private_subs("rec-loop");
    let says = |p: &Path| -> Result<Reconcile, String> {
        let shown = cockpit_tui::store::shown(p);
        Err(format!("cannot read {shown}: Too many levels of symbolic links (os error 40)"))
    };
    for n in ["s1.log", "s1.live"] {
        let p = subs.join(n);
        std::os::unix::fs::symlink(&p, &p).unwrap();
        assert_eq!(reconcile(&subs), says(&p), "{n}");
        std::fs::remove_file(&p).unwrap();
    }
}

/// #2038: a `subs/` folder the store lets through, private, that cannot be listed, mode 0300 here,
/// is the `Err` in the reader's words, as each file in it is.
#[test]
fn reconcile_words_a_folder_it_cannot_list_as_the_reader_does() {
    if cockpit_tui::store::euid() == 0 {
        return; // root lists a mode 0300 folder
    }
    let (_f, subs) = private_subs("rec-unlisted");
    std::fs::set_permissions(&subs, std::fs::Permissions::from_mode(0o300)).unwrap();
    let got = reconcile(&subs);
    std::fs::set_permissions(&subs, std::fs::Permissions::from_mode(0o700)).unwrap();
    let want = format!("cannot read {}: Permission denied (os error 13)", cockpit_tui::store::shown(&subs));
    assert_eq!(got, Err(want));
}

/// #2038: only a session's file, a log or a `.live` by a plain id, is looked at. A folder or a FIFO
/// by any other name, and a folder at the hook's temp name `.<name>.<pid>`, are passed over, and
/// the log beside them is read.
#[test]
fn reconcile_looks_at_no_entry_that_names_no_session() {
    let (_f, subs) = private_subs("rec-others");
    std::fs::create_dir(subs.join("x.y.log")).unwrap();
    std::fs::create_dir(subs.join(".s1.live.123")).unwrap();
    let fifo = subs.join("notes");
    assert!(
        std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success(),
        "mkfifo"
    );
    std::fs::write(subs.join("s1.log"), "5\tbail\tnested\n").unwrap();
    let want = Reconcile {
        sessions: 1,
        bailed: 1,
        why: "nested".into(),
    };
    assert_eq!(reconcile(&subs), Ok(want));
}

/// #1946: a `.live` is read as the board reads it, so an epoch with no ids field is no set, and
/// an older bail counts. The control: a set at that epoch is newer than the bail.
#[test]
fn reconcile_reads_a_live_with_no_ids_as_no_set() {
    let (_f, subs) = private_subs("rec-live-no-ids");
    std::fs::write(subs.join("s1.log"), "5\tbail\tnested\n").unwrap();
    std::fs::write(subs.join("s1.live"), "6\n").unwrap();
    assert_eq!(reconcile(&subs).map(|r| r.bailed), Ok(1), "no ids field");
    std::fs::write(subs.join("s1.live"), "6\ta1\n").unwrap();
    assert_eq!(reconcile(&subs).map(|r| r.bailed), Ok(0), "a set");
}

/// #1946: a log is read as the board reads it, its last 64 KB: a bail before them is not read.
/// The control: the same bail after them is.
#[test]
fn reconcile_reads_a_logs_last_64_kb() {
    let (_f, subs) = private_subs("rec-log-tail");
    let pad = "2\tstart\ta1\n".repeat(64 * 1024 / 11 + 1);
    let bail = "5\tbail\tnested\n";
    std::fs::write(subs.join("s1.log"), format!("{bail}{pad}")).unwrap();
    assert_eq!(reconcile(&subs).map(|r| (r.sessions, r.bailed)), Ok((1, 0)), "before");
    std::fs::write(subs.join("s1.log"), format!("{pad}{bail}")).unwrap();
    assert_eq!(reconcile(&subs).map(|r| (r.sessions, r.bailed)), Ok((1, 1)), "after");
}

/// #1946: only a regular file is read. A FIFO named for a session's `.live` is the `Err`, at once:
/// opened, it would hang the doctor until a writer came. The read runs on a thread under a timeout,
/// so a hang fails the row. The control: a regular `.live` is read.
#[test]
fn reconcile_gives_the_error_for_a_fifo_live_without_hanging() {
    let (_f, subs) = private_subs("rec-live-fifo");
    std::fs::write(subs.join("s1.log"), "5\tbail\tnested\n").unwrap();
    let live = subs.join("s1.live");
    assert!(
        std::process::Command::new("mkfifo").arg(&live).status().unwrap().success(),
        "mkfifo"
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let d = subs.clone();
    std::thread::spawn(move || tx.send(reconcile(&d)).unwrap());
    let got = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("the FIFO hung the read");
    let shown = cockpit_tui::store::shown(&live);
    assert_eq!(got, Err(format!("cannot read {shown}: not a regular file")), "a FIFO");
    std::fs::remove_file(&live).unwrap();
    std::fs::write(&live, "6\ta1\n").unwrap();
    assert_eq!(reconcile(&subs).map(|r| r.bailed), Ok(0), "a regular file");
}

/// #1946: a folder named for a session's `.live` is not a regular file either, so it is the same
/// `Err`. The control: a regular `.live` is read.
#[test]
fn reconcile_gives_the_error_for_a_folder_live() {
    let (_f, subs) = private_subs("rec-live-folder");
    std::fs::write(subs.join("s1.log"), "5\tbail\tnested\n").unwrap();
    let live = subs.join("s1.live");
    std::fs::create_dir(&live).unwrap();
    let shown = cockpit_tui::store::shown(&live);
    assert_eq!(
        reconcile(&subs),
        Err(format!("cannot read {shown}: not a regular file")),
        "a folder"
    );
    std::fs::remove_dir(&live).unwrap();
    std::fs::write(&live, "6\ta1\n").unwrap();
    assert_eq!(reconcile(&subs).map(|r| r.bailed), Ok(0), "a regular file");
}

/// #1954: a log or `.live` the board cannot read is no hook data, and the first such file of a
/// read is kept for the footer in the reader's words, once: taken, it is gone. The error is not
/// cached, so each read tries the file again, and once it reads, it is read. A missing `.live` is
/// nothing. Of two it cannot read, the first it read, the log, is the one kept.
#[test]
fn a_hook_file_the_board_cannot_read_is_its_first_unread_file() {
    if cockpit_tui::store::euid() == 0 {
        return; // root reads a mode 000 file
    }
    let (f, subs) = private_subs("unread");
    let dir = f.join("s1").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    let (log, live) = (subs.join("s1.log"), subs.join("s1.live"));
    let mode = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    let named = |p: &Path| {
        let says = format!("cannot read {}: ", cockpit_tui::store::shown(p));
        take_unread().is_some_and(|e| e.starts_with(&says))
    };
    std::fs::write(&log, "5\tbail\tnested\n").unwrap();
    mode(&log, 0o000);
    read_in(&dir, T0, &subs);
    assert!(named(&log), "the log");
    assert_eq!(take_unread(), None, "taken");
    read_in(&dir, T0, &subs);
    assert!(named(&log), "tried again");
    mode(&log, 0o600);
    let before = reads();
    read_in(&dir, T0, &subs);
    assert_eq!((take_unread(), reads() - before), (None, 1), "read once it reads");
    std::fs::write(&live, "6\ta1\n").unwrap();
    mode(&live, 0o000);
    read_in(&dir, T0, &subs);
    assert!(named(&live), "the .live");
    std::fs::write(&log, "5\tbail\tnested\n7\tbail\tbound\n").unwrap();
    mode(&log, 0o000);
    read_in(&dir, T0, &subs);
    assert!(named(&log), "the first of two");
    mode(&log, 0o600);
    mode(&live, 0o600);
}

/// #1984: a `subagents/` folder that is there but cannot be listed is no subagents, and it is
/// kept as an unreadable hook log is (#1954), for the footer and for `accounts switch`, in the
/// reader's words. A folder that is not there is no subagents and nothing kept.
#[test]
fn a_subagents_folder_the_board_cannot_list_is_its_unread_file() {
    if cockpit_tui::store::euid() == 0 {
        return; // root lists a mode 000 folder
    }
    let (f, subs) = private_subs("unread-dir");
    let dir = f.join("s1").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    meta(&dir, "a", r#"{"agentType":"Explore","description":"d"}"#);
    let mode = |m: u32| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    let got = (read_in(&dir, T0, &subs), take_unread());
    mode(0o755);
    let want = format!("cannot read {}: Permission denied (os error 13)", cockpit_tui::store::shown(&dir));
    assert_eq!(got, (vec![], Some(want)), "a folder it cannot list");
    let gone = f.join("s2").join("subagents");
    let none = (read_in(&gone, T0, &subs), take_unread());
    assert_eq!(none, (vec![], None), "a folder that is not there");
}

/// #1984: a meta file that is there but cannot be read leaves its subagent out, and it is kept as
/// an unreadable hook log is (#1954), for the footer and for `accounts switch`, in the reader's
/// words. The next read tries it again, and once it reads, its subagent is back and nothing is
/// kept.
#[test]
fn a_meta_file_the_board_cannot_read_is_its_unread_file() {
    if cockpit_tui::store::euid() == 0 {
        return; // root reads a mode 000 file
    }
    let (f, subs) = private_subs("unread-meta");
    let dir = f.join("s1").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    meta(&dir, "a", r#"{"agentType":"Explore","description":"d"}"#);
    let p = dir.join("agent-a.meta.json");
    let mode = |m: u32| std::fs::set_permissions(&p, std::fs::Permissions::from_mode(m)).unwrap();
    let ids = |v: Vec<Sub>| v.into_iter().map(|s| s.id).collect::<Vec<_>>();
    mode(0o000);
    let want = format!("cannot read {}: Permission denied (os error 13)", cockpit_tui::store::shown(&p));
    let kept = (ids(read_in(&dir, T0, &subs)), take_unread());
    assert_eq!(kept, (vec![], Some(want)), "left out and kept");
    mode(0o600);
    let back = (ids(read_in(&dir, T0, &subs)), take_unread());
    assert_eq!(back, (vec!["a".to_string()], None), "read once it reads");
}

/// #1984: a meta file the listing names and the stat cannot reach, in a `subagents/` folder at
/// mode 0444 that lists its files and lets none be looked up, leaves its subagent out, and it is
/// kept as a meta file it cannot open is. Once the folder opens, its subagent is back and nothing
/// is kept.
#[test]
fn a_meta_file_the_board_cannot_stat_is_its_unread_file() {
    if cockpit_tui::store::euid() == 0 {
        return; // root looks up a file in a mode 0444 folder
    }
    let (f, subs) = private_subs("unstat-meta");
    let dir = f.join("s1").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    meta(&dir, "a", r#"{"agentType":"Explore","description":"d"}"#);
    let mode = |m: u32| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
    let ids = |v: Vec<Sub>| v.into_iter().map(|s| s.id).collect::<Vec<_>>();
    mode(0o444);
    let kept = (ids(read_in(&dir, T0, &subs)), take_unread());
    mode(0o755);
    let p = dir.join("agent-a.meta.json");
    let want = format!("cannot read {}: Permission denied (os error 13)", cockpit_tui::store::shown(&p));
    assert_eq!(kept, (vec![], Some(want)), "left out and kept when its stat fails");
    let back = (ids(read_in(&dir, T0, &subs)), take_unread());
    assert_eq!(back, (vec!["a".to_string()], None), "back once the folder opens");
}

/// #1984: a meta file the listing names and the stat finds nothing at, a link to nothing as one
/// that went between the listing and the stat, is no subagent and nothing kept.
#[test]
fn a_meta_link_to_nothing_is_no_subagent_and_nothing_kept() {
    let (f, subs) = private_subs("gone-meta");
    let dir = f.join("s1").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(dir.join("gone"), dir.join("agent-a.meta.json")).unwrap();
    assert_eq!((read_in(&dir, T0, &subs), take_unread()), (vec![], None), "a link to nothing");
}

/// #2026: the ids `read_in` lists in `dir`, and what it kept for the footer and the switch.
fn ids_and_kept(dir: &Path, subs: &Path) -> (Vec<String>, Option<String>) {
    (read_in(dir, T0, subs).into_iter().map(|s| s.id).collect(), take_unread())
}

/// #2026: a folder at a meta file's path is no meta. It leaves its subagent out and is kept, for
/// the footer and for `accounts switch`, as a hook file that is not a regular file is (#1954), and
/// it is not opened. Once a meta is there, its subagent is back and nothing is kept.
#[test]
fn a_meta_path_that_is_not_a_file_is_its_unread_file() {
    let (f, subs) = private_subs("meta-dir");
    let dir = f.join("s1").join("subagents");
    let p = dir.join("agent-a.meta.json");
    std::fs::create_dir_all(&p).unwrap();
    let want = format!("cannot read {}: not a regular file", cockpit_tui::store::shown(&p));
    assert_eq!(ids_and_kept(&dir, &subs), (vec![], Some(want)), "left out and kept");
    std::fs::remove_dir(&p).unwrap();
    meta(&dir, "a", r#"{"agentType":"Explore","description":"d"}"#);
    assert_eq!(ids_and_kept(&dir, &subs), (vec!["a".to_string()], None), "back once it is a meta");
}

/// #2026: a meta file over 64 KB is no meta claude writes. It leaves its subagent out and is kept
/// for the footer and the switch, off its stat: it is not opened. Once it is a meta, its subagent
/// is back and nothing is kept.
#[test]
fn a_meta_file_over_64_kb_is_its_unread_file() {
    let (f, subs) = private_subs("meta-long");
    let dir = f.join("s1").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    meta(
        &dir,
        "a",
        &format!(r#"{{"agentType":"Explore","description":"{}"}}"#, "d".repeat(64 * 1024)),
    );
    let want = format!(
        "cannot read {}: over 64 KB",
        cockpit_tui::store::shown(&dir.join("agent-a.meta.json"))
    );
    let before = reads();
    assert_eq!(
        (ids_and_kept(&dir, &subs), reads() - before),
        ((vec![], Some(want)), 0),
        "kept, not opened"
    );
    meta(&dir, "a", r#"{"agentType":"Explore","description":"d"}"#);
    assert_eq!(ids_and_kept(&dir, &subs), (vec!["a".to_string()], None), "back once it is a meta");
}

/// #2026: a meta file whose text is not a JSON object is no meta: text that does not parse, an
/// empty file, and JSON that is an array or a string. Each leaves its subagent out and is kept for
/// the footer and the switch. Once it is a meta, its subagent is back and nothing is kept.
#[test]
fn a_meta_file_that_is_not_a_json_object_is_its_unread_file() {
    let (f, subs) = private_subs("meta-text");
    let dir = f.join("s1").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    let want = format!(
        "cannot read {}: not a JSON object",
        cockpit_tui::store::shown(&dir.join("agent-a.meta.json"))
    );
    for text in ["nope", "", "[1]", "\"a\""] {
        meta(&dir, "a", text);
        assert_eq!(ids_and_kept(&dir, &subs), (vec![], Some(want.clone())), "{text:?}");
    }
    meta(&dir, "a", r#"{"agentType":"Explore","description":"d"}"#);
    assert_eq!(ids_and_kept(&dir, &subs), (vec!["a".to_string()], None), "back once it is a meta");
}

/// #2026: a transcript the stat cannot reach, a link loop here, is kept for the footer and the
/// switch, as a meta file it cannot stat is (#1984): with no last write, a subagent that runs could
/// read as end-unknown. Its subagent stays, off its meta. A transcript that is not there has
/// written nothing yet, and nothing is kept.
#[test]
fn a_transcript_the_board_cannot_stat_is_its_unread_file() {
    let (f, subs) = private_subs("rows-loop");
    let dir = f.join("s1").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    meta(&dir, "a", r#"{"agentType":"Explore","description":"d"}"#);
    assert_eq!(ids_and_kept(&dir, &subs), (vec!["a".to_string()], None), "no transcript yet");
    let p = dir.join("agent-a.jsonl");
    std::os::unix::fs::symlink(&p, &p).unwrap();
    let want = format!(
        "cannot read {}: Too many levels of symbolic links (os error 40)",
        cockpit_tui::store::shown(&p)
    );
    assert_eq!(ids_and_kept(&dir, &subs), (vec!["a".to_string()], Some(want)), "a link loop");
}

/// #2026: a folder at a transcript's path is kept for the footer and the switch, as a meta path
/// that is not a regular file is, and it is not opened. Its subagent stays, off its meta.
#[test]
fn a_transcript_path_that_is_not_a_file_is_its_unread_file() {
    let (f, subs) = private_subs("rows-dir");
    let dir = f.join("s1").join("subagents");
    let p = dir.join("agent-a.jsonl");
    std::fs::create_dir_all(&p).unwrap();
    meta(&dir, "a", r#"{"agentType":"Explore","description":"d"}"#);
    let want = format!("cannot read {}: not a regular file", cockpit_tui::store::shown(&p));
    assert_eq!(ids_and_kept(&dir, &subs), (vec!["a".to_string()], Some(want)), "a folder");
}

/// #1954: a FIFO or a folder named for a `.live` is a file the board cannot read too, in the
/// doctor's words. The board does not open it: the FIFO's read runs on a thread under a timeout,
/// so a hang fails the row.
#[test]
fn a_fifo_or_a_folder_named_for_a_live_is_an_unread_file_too() {
    let (f, subs) = private_subs("unread-kind");
    let dir = f.join("s1").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(subs.join("s1.log"), "5\tbail\tnested\n").unwrap();
    let live = subs.join("s1.live");
    let want = Some(format!("cannot read {}: not a regular file", cockpit_tui::store::shown(&live)));
    assert!(
        std::process::Command::new("mkfifo").arg(&live).status().unwrap().success(),
        "mkfifo"
    );
    let (d, s) = (dir.clone(), subs.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        read_in(&d, T0, &s);
        tx.send(take_unread()).unwrap();
    });
    let got = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("the FIFO hung the read");
    assert_eq!(got, want, "a FIFO");
    std::fs::remove_file(&live).unwrap();
    std::fs::create_dir(&live).unwrap();
    read_in(&dir, T0, &subs);
    assert_eq!(take_unread(), want, "a folder");
}
