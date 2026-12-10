//! The agent-view poller's read of the background jobs (#174, #448, #2255).
//!
//! `cockpit-tui poll-jobs` is scripts/agent-poll's one read of `claude agents --json --all`: it
//! runs claude through the board's runner ([`crate::data::agents::claude_agents`]) under its own
//! deadline, and prints what each pane whose screen shows a job marker binds. The bind rule: the
//! marker names one background job by its sessionId, and nothing else binds.

use crate::data::agents::claude_agents;
use crate::data::{tmux, tmux_set};
use crate::out;
use serde_json::Value;
use std::fs;
use std::io::{ErrorKind, Read};
use std::time::Duration;

/// How long claude has to answer. It takes about 0.3 s, and one that hangs must not hold the
/// poller's tick (#746).
const DEADLINE: Duration = Duration::from_secs(5);

/// Exit codes agent-poll reads, each its own `@cockpit_poll_err` text there (E_CLAUDE, E_FAIL and
/// E_JSON). Any other code, as an older binary's 2 for an unknown verb, is its E_TUI.
const NO_CLAUDE: i32 = 3;
const FAILED: i32 = 4;
const BAD_JSON: i32 = 5;

/// The chars of a job's name a bind keeps.
const NAME_MAX: usize = 120;

/// `cockpit-tui poll-jobs`: stdin holds one `<pane> TAB <marker's session id>` line per pane
/// whose screen shows a marker, and stdout gets [`jobs`]'s lines. 0 with the lines, NO_CLAUDE
/// when no claude is on PATH, FAILED when claude could not run, exited non-zero or ran past
/// DEADLINE, BAD_JSON when its answer is no JSON array of objects. 2 for an argument.
pub fn jobs_main(args: &[String]) -> i32 {
    if !args.is_empty() {
        out::err_line("cockpit-tui poll-jobs: takes no argument");
        return 2;
    }
    let mut panes = String::new();
    if let Err(e) = std::io::stdin().read_to_string(&mut panes) {
        out::err_line(format_args!("cockpit-tui poll-jobs: cannot read the panes on stdin: {e}"));
        return 2;
    }
    let answer = match claude_agents(true, DEADLINE) {
        Ok(a) => a,
        Err(e) if e.kind() == ErrorKind::NotFound => return NO_CLAUDE,
        Err(_) => return FAILED,
    };
    let Some(json) = answer.out.filter(|_| answer.ok) else {
        return FAILED;
    };
    match jobs(&json, &panes) {
        Some(lines) => {
            for l in lines {
                out::line(l);
            }
            0
        }
        None => BAD_JSON,
    }
}

/// One background job as a bind names it.
struct Job {
    id: String,
    state: String,
    name: String,
    sid: String,
}

/// jq's `a // b`: `a` unless it is null or false.
fn alt(v: &Value) -> Option<&Value> {
    match v {
        Value::Null | Value::Bool(false) => None,
        v => Some(v),
    }
}

/// A string as it is, any other value as its JSON text.
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

/// `s` with each control character (0x00 to 0x1f, 0x7f) a space: a field holds no tab and a
/// line no newline.
fn scrub(s: &str) -> String {
    s.chars().map(|c| if c < ' ' || c == '\x7f' { ' ' } else { c }).collect()
}

/// [`text`], scrubbed.
fn clean(v: &Value) -> String {
    scrub(&text(v))
}

/// [`clean`] with each run of white space one space, and none at either end.
fn norm(v: &Value) -> String {
    clean(v).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What `claude agents --json --all`'s answer `json` says to `panes`, tab-separated lines:
/// first `W <worst> <blocked job's name>`, the worst state of every background job (blocked,
/// failed, working, done, else idle) and, when blocked, the first blocked job's name, else its id,
/// else "session". Then `M <pane> <job id> <state> .<sessionId> <name>` for each pane whose
/// marker's session id is exactly one job's. A job with no id or no name binds nothing, and the
/// "." keeps an empty sessionId a field. `None` when `json` is not an array, or holds an entry
/// that is neither an object nor null.
pub fn jobs(json: &[u8], panes: &str) -> Option<Vec<String>> {
    let v: Value = serde_json::from_slice(json).ok()?;
    let mut bg = Vec::new();
    for r in v.as_array()? {
        match r {
            Value::Object(_) if r["kind"] == "background" => bg.push(r),
            Value::Object(_) | Value::Null => {}
            _ => return None,
        }
    }
    let any = |s: &str| bg.iter().any(|r| r["state"] == s);
    let blocked = bg.iter().find(|r| r["state"] == "blocked");
    let worst = match blocked {
        Some(_) => "blocked",
        None if any("failed") => "failed",
        None if any("working") => "working",
        None if any("done") => "done",
        None => "idle",
    };
    let wname = blocked.map_or(String::new(), |r| alt(&r["name"]).or(alt(&r["id"])).map_or("session".into(), clean));
    let none = Value::String("none".into());
    let empty = Value::String(String::new());
    let jobs: Vec<Job> = bg
        .iter()
        .filter_map(|r| {
            let id = r["id"].as_str().filter(|s| !s.is_empty())?;
            let name = norm(alt(&r["name"]).unwrap_or(&empty));
            (!name.is_empty()).then(|| Job {
                id: scrub(id),
                state: clean(alt(&r["state"]).unwrap_or(&none)),
                name,
                sid: text(alt(&r["sessionId"]).unwrap_or(&empty)),
            })
        })
        .collect();
    let mut lines = vec![format!("W\t{worst}\t{wname}")];
    for l in panes.split('\n').filter(|l| !l.is_empty()) {
        let mut f = l.split('\t');
        let (Some(pane), Some(sid)) = (f.next(), f.next()) else {
            continue;
        };
        if let [j] = jobs.iter().filter(|j| j.sid == sid).collect::<Vec<_>>()[..] {
            let name: String = j.name.chars().take(NAME_MAX).collect();
            lines.push(format!("M\t{pane}\t{}\t{}\t.{}\t{name}", j.id, j.state, j.sid));
        }
    }
    Some(lines)
}

// The poller's slot (#174, #194, #2219): one poller per tmux server and Claude config dir, its
// pid in the global @cockpit_poll_pid, or @cockpit_poll_pid_<key> for a dir's (COCKPIT_POLL_KEY,
// the dir's cksum). scripts/agent-poll takes it with `cockpit-tui poll-claim`, lets go of it
// with `cockpit-tui poll-release` and makes its wake FIFO with `cockpit-tui poll-wake`. The three
// verbs are interim, with agent-poll their one caller: #2255 PR 3b-1b moves the poller's loop
// into cockpit-tui and removes them.

/// What /proc/<pid>/comm reads for a live poller: scripts/agent-poll runs by its own path
/// (#!/bin/bash), so the kernel names the process after it. lib/hook.sh's poll_alive is the
/// same check for the sweeps. AGENTS.md:115-117 asks a reader of the slot to call poll_alive
/// rather than write a copy. This is a copy because the claim runs here, in the binary, which
/// cannot call a shell function: keep the two in step.
const POLLER: &[u8] = b"agent-poll";

/// The three verbs' usage lines, each with the PR that removes it.
fn usage(verb: &str) {
    let gone = "agent-poll's; #2255 PR 3b-1b removes it";
    out::err_line(format_args!("usage: cockpit-tui {verb}  ({gone})"));
}
const CLAIM: &str = "poll-claim <pid> <clash message>";
const RELEASE: &str = "poll-release <pid> <clash message> <read error>";

/// lib/hook.sh's POLL_ERR_UNSET.
const POLL_ERR_UNSET: &str = "set-option -gu @cockpit_poll_err";

/// COCKPIT_POLL_KEY: "" for the default dir, else the dir's cksum. None when it is not digits.
fn poll_key() -> Option<String> {
    let key = std::env::var("COCKPIT_POLL_KEY").unwrap_or_default();
    digits(&key).then_some(key)
}

/// Only ASCII digits, "" included.
fn digits(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit())
}

/// The slot of the dir whose key is `key`.
fn slot(key: &str) -> String {
    if key.is_empty() {
        "@cockpit_poll_pid".into()
    } else {
        format!("@cockpit_poll_pid_{key}")
    }
}

/// A format that reads 1 while `slot` holds `pid`.
fn holds(slot: &str, pid: &str) -> String {
    format!("#{{==:#{{{slot}}},{pid}}}")
}

/// lib/hook.sh's poll_err_back with a guard, as release needs it: the if-shell test that reads 1
/// while @cockpit_poll_err holds exactly `msg` and `guard` reads 1. The server reads both in one
/// command, so a message written since stays (#1978).
fn err_back_test(msg: &str, guard: &str) -> String {
    format!("#{{?{guard},#{{==:#{{@cockpit_poll_err}},{msg}}},0}}")
}

/// A tmux answer as $(...) reads it: no trailing newline, and empty when tmux failed.
fn value(args: &[&str]) -> String {
    tmux(args).map(|s| s.trim_end_matches('\n').to_string()).unwrap_or_default()
}

/// Whether `pid` is a live poller: its /proc comm is [`POLLER`]. A pid published in a tmux option
/// outlives its process and the kernel hands the number on (AGENTS.md).
fn alive(pid: &str) -> bool {
    let comm = format!("/proc/{pid}/comm");
    !pid.is_empty() && digits(pid) && fs::read(comm).is_ok_and(|c| c.trim_ascii_end() == POLLER)
}

/// `cockpit-tui poll-claim <pid> <clash message>`: takes the slot for `pid`, agent-poll's own,
/// by a compare-and-set inside the tmux server, which runs one command at a time: taken only if it
/// still holds what was read, nothing or a dead poller's pid, so two pollers racing for it cannot
/// both win. agent-poll rechecks it every tick, so a wrong answer from [`alive`] costs one tick.
/// 0 when the slot is `pid`'s, 1 when not, 2 for an argument. `clash message` is lib/hook.sh's
/// KEY_CLASH.
pub fn claim_main(args: &[String]) -> i32 {
    let ([pid, clash], Some(key)) = (args, poll_key()) else {
        usage(CLAIM);
        return 2;
    };
    if pid.is_empty() || !digits(pid) {
        usage(CLAIM);
        return 2;
    }
    let slot = slot(&key);
    // A dir's slot is that dir's alone: two dirs on one cksum never share it (#194).
    if !key.is_empty() {
        let mine = std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default();
        if value(&["show-option", "-gqv", &format!("@cockpit_poll_dir_{key}")]) != mine {
            tmux_set(&["set-option", "-g", "@cockpit_poll_err", &format!("{clash} {key}")]);
            return 1;
        }
    }
    let mut cur = value(&["show-option", "-gqv", &slot]);
    if !cur.is_empty() && cur != *pid && alive(&cur) {
        return 1;
    }
    // Not a pid: clear it, then compete for the empty slot like everyone else.
    if !digits(&cur) {
        tmux_set(&["set-option", "-gu", &slot]);
        cur.clear();
    }
    tmux_set(&["if-shell", "-F", &holds(&slot, &cur), &format!("set-option -g {slot} {pid}")]);
    i32::from(value(&["show-option", "-gqv", &slot]) != *pid)
}

/// `cockpit-tui poll-release <pid> <clash message> <read error>`: lets go of the slot, only while
/// it holds `pid` (a later poller's stays). Harmless before a claim. agent-poll runs it from its
/// traps, which ignore HUP, INT and TERM, and so does this process, which inherits that (#1411).
/// 0, or 2 for an argument.
pub fn release_main(args: &[String]) -> i32 {
    let ([pid, clash, lasterr], Some(key)) = (args, poll_key()) else {
        usage(RELEASE);
        return 2;
    };
    if pid.is_empty() || !digits(pid) {
        usage(RELEASE);
        return 2;
    }
    let slot = slot(&key);
    let mine = holds(&slot, pid);
    // A dir refused for sharing this key may take the slot now, so that message goes, but only
    // while the slot is still ours: a poller refused at its claim keeps the message it wrote
    // (#1978). First, as the drop below empties the slot.
    if !key.is_empty() {
        let msg = format!("{clash} {key}");
        tmux_set(&["if-shell", "-F", &err_back_test(&msg, &mine), POLL_ERR_UNSET]);
    }
    // Its own read error goes with it, on the same terms (#2009): another poller that fails the
    // same way puts it back at its next failing tick (#1997). A poller refused at its claim keeps
    // the one it took on at its start.
    if !lasterr.is_empty() {
        tmux_set(&["if-shell", "-F", &err_back_test(lasterr, &mine), POLL_ERR_UNSET]);
    }
    let mut drop = format!("set-option -gu {slot}");
    if !key.is_empty() {
        drop += &format!(" ; set-option -gu @cockpit_poll_dir_{key}");
    }
    tmux_set(&["if-shell", "-F", &mine, &drop]);
    0
}

/// `cockpit-tui poll-wake`: makes agent-poll's wake FIFO ([`crate::push::wake_make`]) for this
/// server and COCKPIT_POLL_KEY, and prints its path; agent-poll opens it. 1 with why on stderr,
/// 2 for an argument.
pub fn wake_main(args: &[String]) -> i32 {
    let (true, Some(key)) = (args.is_empty(), poll_key()) else {
        usage("poll-wake");
        return 2;
    };
    let state = std::env::var("XDG_STATE_HOME").ok();
    let home = std::env::var("HOME").ok();
    let made = crate::msg::state_root(state.as_deref(), home.as_deref()).and_then(|root| {
        let server = value(&["display-message", "-p", "#{pid}"]);
        if server.is_empty() || !digits(&server) {
            return Err("no tmux server pid".to_string());
        }
        crate::push::wake_make(&root.join("wake"), &server, &key)
    });
    match made {
        Ok(f) => {
            out::line(f.display());
            0
        }
        Err(e) => {
            out::err_line(format_args!("cockpit-tui poll-wake: {e}"));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{alive, digits, err_back_test, holds, jobs, slot};

    fn run(json: &str, panes: &str) -> Option<Vec<String>> {
        jobs(json.as_bytes(), panes)
    }

    fn job(id: &str, state: &str, name: &str, sid: &str) -> String {
        format!(r#"{{"kind":"background","id":"{id}","state":"{state}","name":"{name}","sessionId":"{sid}"}}"#)
    }

    #[test]
    fn the_worst_state_goes_blocked_failed_working_done_then_idle() {
        let rows = [
            (["blocked", "failed", "working", "done"], "blocked"),
            (["done", "failed", "working", "x"], "failed"),
            (["done", "working", "x", "x"], "working"),
            (["x", "done", "x", "x"], "done"),
            (["x", "x", "x", "x"], "idle"),
        ];
        for (states, want) in rows {
            let all: Vec<String> = states.iter().enumerate().map(|(i, s)| job(&format!("j{i}"), s, "n", "s")).collect();
            let got = run(&format!("[{}]", all.join(",")), "").unwrap();
            assert_eq!(got[0].split('\t').nth(1), Some(want), "{states:?}");
        }
        assert_eq!(run("[]", "").unwrap(), vec!["W\tidle\t".to_string()]);
    }

    #[test]
    fn a_blocked_job_is_named_by_its_name_else_its_id_else_session() {
        let w = |r: &str| run(&format!("[{r}]"), "").unwrap()[0].clone();
        assert_eq!(w(&job("j1", "blocked", "fix\\tit", "s")), "W\tblocked\tfix it");
        assert_eq!(w(r#"{"kind":"background","id":"j1","state":"blocked"}"#), "W\tblocked\tj1");
        assert_eq!(w(r#"{"kind":"background","state":"blocked","name":null}"#), "W\tblocked\tsession");
    }

    #[test]
    fn only_background_jobs_count() {
        let fg = r#"{"kind":"interactive","id":"j1","state":"blocked","name":"n","sessionId":"s"}"#;
        assert_eq!(run(&format!("[{fg}]"), "%1\ts").unwrap(), vec!["W\tidle\t".to_string()]);
    }

    #[test]
    fn a_pane_binds_the_one_job_its_marker_names() {
        let all = format!("[{},{}]", job("j1", "working", "a  b", "s1"), job("j2", "done", "c", "s2"));
        let got = run(&all, "%1\ts2\n%2\ts1\n%3\ts9\n%4\n").unwrap();
        assert_eq!(got[1..], ["M\t%1\tj2\tdone\t.s2\tc", "M\t%2\tj1\tworking\t.s1\ta b"]);
    }

    #[test]
    fn two_jobs_on_one_session_id_bind_none() {
        let all = format!("[{},{}]", job("j1", "working", "a", "s"), job("j2", "done", "b", "s"));
        assert_eq!(run(&all, "%1\ts").unwrap().len(), 1);
    }

    #[test]
    fn a_job_with_no_id_or_no_name_binds_nothing() {
        let rows = [
            r#"{"kind":"background","id":"","state":"done","name":"n","sessionId":"s"}"#,
            r#"{"kind":"background","id":7,"state":"done","name":"n","sessionId":"s"}"#,
            r#"{"kind":"background","id":"j","state":"done","name":" \t ","sessionId":"s"}"#,
            r#"{"kind":"background","id":"j","state":"done","sessionId":"s"}"#,
        ];
        for r in rows {
            assert_eq!(run(&format!("[{r}]"), "%1\ts").unwrap().len(), 1, "{r}");
        }
    }

    #[test]
    fn a_name_is_cut_to_120_chars_and_control_chars_are_spaces() {
        let long = "é".repeat(130);
        let all = format!("[{}]", job("j\\b", "wor\\nking", &long, "s"));
        let got = run(&all, "%1\ts").unwrap();
        assert_eq!(got[1], format!("M\t%1\tj \twor king\t.s\t{}", "é".repeat(120)));
    }

    #[test]
    fn a_missing_state_is_none_and_a_missing_session_id_matches_no_marker() {
        let r = r#"{"kind":"background","id":"j","name":"n","sessionId":"s"}"#;
        assert_eq!(run(&format!("[{r}]"), "%1\ts").unwrap()[1], "M\t%1\tj\tnone\t.s\tn");
        let r = r#"{"kind":"background","id":"j","state":"done","name":"n"}"#;
        assert_eq!(run(&format!("[{r}]"), "%1\ts").unwrap().len(), 1);
    }

    #[test]
    fn an_answer_that_is_no_array_of_objects_is_none() {
        for bad in ["", "{}", "\"x\"", "[1]", "[\"x\"]", "[[]]", "not json"] {
            assert_eq!(run(bad, ""), None, "{bad}");
        }
        assert!(run("[null]", "").is_some());
    }

    #[test]
    fn a_slot_and_its_guards_are_the_formats_the_server_reads() {
        assert_eq!(slot(""), "@cockpit_poll_pid");
        assert_eq!(slot("123"), "@cockpit_poll_pid_123");
        assert_eq!(holds("@cockpit_poll_pid", "42"), "#{==:#{@cockpit_poll_pid},42}");
        assert_eq!(holds("@cockpit_poll_pid", ""), "#{==:#{@cockpit_poll_pid},}");
        assert_eq!(
            err_back_test("no claude on PATH", "#{==:#{@cockpit_poll_pid},42}"),
            "#{?#{==:#{@cockpit_poll_pid},42},#{==:#{@cockpit_poll_err},no claude on PATH},0}"
        );
        assert!(digits("") && digits("0123") && !digits("1x") && !digits("-1"));
    }

    #[test]
    fn a_live_poller_is_a_pid_whose_comm_is_agent_poll() {
        assert!(!alive(""));
        assert!(!alive("1x"));
        assert!(!alive("../self"));
        // This test's own process runs, under the test binary's name.
        assert!(!alive(&std::process::id().to_string()));
        // The kernel names a process after the file it ran: a sleep run through a link named
        // agent-poll is a live poller by its comm.
        let d = std::env::temp_dir().join(format!("cockpit-alive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let sleep = ["/bin/sleep", "/usr/bin/sleep"]
            .into_iter()
            .find(|p| std::path::Path::new(p).exists())
            .unwrap();
        std::os::unix::fs::symlink(sleep, d.join("agent-poll")).unwrap();
        let mut child = std::process::Command::new(d.join("agent-poll")).arg("30").spawn().unwrap();
        let pid = child.id().to_string();
        let live = alive(&pid);
        child.kill().unwrap();
        child.wait().unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        assert!(live);
        assert!(!alive(&pid));
    }
}
