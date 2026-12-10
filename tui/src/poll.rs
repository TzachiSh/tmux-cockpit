//! The agent-view poller's read of the background jobs (#174, #448, #2255).
//!
//! `cockpit-tui poll-jobs` is scripts/agent-poll's one read of `claude agents --json --all`: it
//! runs claude through the board's runner ([`crate::data::agents::claude_agents`]) under its own
//! deadline, and prints what each pane whose screen shows a job marker binds. The bind rule: the
//! marker names one background job by its sessionId, and nothing else binds.

use crate::data::agents::claude_agents;
use crate::out;
use serde_json::Value;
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

#[cfg(test)]
mod tests {
    use super::jobs;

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
}
