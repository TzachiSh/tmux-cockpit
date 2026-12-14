//! The one second copy of the state call (#2112, Q10 of the S3 plan): scripts/agent-state builds
//! the guarded call for the hook verbs alone, and every request (each of the eight verbs, whether
//! cockpit-event or review-gate sends it) and the poller's come from [`cockpit_tui::panestate`].
//! Until S3 moves the last verb, these rows hold the two equal for each verb, byte for byte: the
//! guard's wrapper, the clauses both write, the formats, their stamp, the sums and the board wake.
//! The hook verbs keep rules of their own, which the poller does not share: error and done are
//! sticky (#1331), running drops the review mark, off drops the review marks and the counts, and
//! only running and off drop the ask. needs-input has none, so its whole call is the poller's. S3h
//! deletes the shell copy and these rows together.
mod fake;

use cockpit_tui::panestate::{Req, State, ask_unset, guard, off_unset, poll_call, request_call, since_clear, stamp, tail};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The number of each [`shell_words`] run in this process, so two rows of one verb on parallel
/// test threads never share a scratch folder: one's fresh folder would clear the other's mid-run.
static RUN: AtomicUsize = AtomicUsize::new(0);

/// agent-state `verb` on pane %1 with stdin from /dev/null and no TMUX_PANE, so no gate runs and
/// no own pane part is built, through a stand-in tmux that logs each argument on a line and ends
/// each call with a line of its own: every word it sent, each call ended by END. Its scratch folder
/// is its own, named by the pid and the run's number ([`RUN`]).
fn shell_words(verb: &str) -> Vec<String> {
    let n = RUN.fetch_add(1, Ordering::Relaxed);
    let s = fake::Scratch::fresh(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("panestate-pin-{verb}-{}-{n}", std::process::id())));
    let d = s.display().to_string();
    fake::stub_tmux(
        &s.join("tmux"),
        &format!("for a in \"$@\"; do printf '%s\\n' \"$a\" >> {d}/calls; done\nprintf 'END\\n' >> {d}/calls\n"),
    );
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/agent-state");
    let st = Command::new(&script)
        .args([verb, "%1"])
        .env("PATH", format!("{d}:{}", std::env::var("PATH").unwrap_or_default()))
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("TMUX_COCKPIT_DIR")
        .env_remove("CLAUDE_CODE_SESSION_KIND")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success(), "agent-state {verb}: {st}");
    let calls = std::fs::read_to_string(s.join("calls")).unwrap_or_default();
    calls.lines().map(String::from).collect()
}

/// [`shell_words`]'s guarded call: the 7 words from if-shell to the quoted inner command. The hook
/// path's unmark, subs_cmd and auto around it are left out.
fn shell_call(verb: &str) -> Vec<String> {
    let words = shell_words(verb);
    let calls = words.join("\n");
    let i = (0..words.len().saturating_sub(6))
        .rev()
        .find(|&i| words[i] == "if-shell" && words[i + 6].starts_with("if -F -t ") && !words[i..i + 7].iter().any(|w| w == "END"))
        .unwrap_or_else(|| panic!("agent-state {verb} sent no guarded call:\n{calls}"));
    words[i..i + 7].to_vec()
}

/// The call's wrapper is [`guard`]'s for its own test and body, its body ends with the core's
/// tail, and the formats' write in it names the core's stamp. The body, as it stands in tmux's
/// double quotes.
fn body_of(verb: &str, c: &[String]) -> String {
    let when = c[4]
        .strip_prefix("#{?#{==:")
        .and_then(|w| w.strip_suffix(",1},0,1}"))
        .unwrap_or_else(|| panic!("agent-state {verb}'s skip test is not the core's: {}", c[4]));
    let body = c[6]
        .split_once(" '' \"")
        .and_then(|(_, b)| b.strip_suffix('"'))
        .unwrap_or_else(|| panic!("agent-state {verb}'s inner call has no quoted body: {}", c[6]));
    assert_eq!(
        c.to_vec(),
        guard("%1", when, body),
        "agent-state {verb}'s wrapper is not the core's"
    );
    assert!(
        body.ends_with(&tail("%1")),
        "agent-state {verb}'s tail is not the core's:\n{body}\n{}",
        tail("%1")
    );
    let v = format!("set-option -g @cockpit_fmt_v {} }}", stamp());
    assert!(
        body.contains(&v),
        "agent-state {verb}'s stamp is not the core's {}:\n{body}",
        stamp()
    );
    body.to_string()
}

/// agent-state `verb`'s one tmux call, whole: every word between its END lines, with no unmark,
/// subs_cmd or auto around it but what the call itself holds.
fn shell_one_call(verb: &str) -> Vec<String> {
    let words = shell_words(verb);
    let calls: Vec<&[String]> = words.split(|w| w == "END").filter(|c| !c.is_empty()).collect();
    assert_eq!(calls.len(), 1, "agent-state {verb} sent one tmux call:\n{words:?}");
    calls[0].to_vec()
}

/// Each request (#2112) whose verb a hook still sends is agent-state's whole tmux call for that
/// verb with no payload and no pane of its own, byte for byte: running, error, done with its
/// counts' clear ahead of the guard, and off. wake has no shell verb since #2112: TeammateIdle's is
/// the pane-state plugin's, through the same request_call.
#[test]
fn each_request_is_agent_state_verbs_whole_call() {
    for (verb, r) in [
        ("running", Req::Running),
        ("error", Req::Error),
        ("done", Req::Done),
        ("off", Req::Off),
    ] {
        assert_eq!(
            shell_one_call(verb),
            request_call("%1", r, None),
            "the {verb} request is not agent-state's call"
        );
    }
}

/// The needs-input request is agent-state needs-input's whole call, its stamp the second agent-state
/// took within the run, as the needs-input row below reads it.
#[test]
fn the_needs_input_request_is_agent_state_needs_inputs_whole_call() {
    let secs = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let t0 = secs();
    let c = shell_one_call("needs-input");
    let t1 = secs();
    let n: u64 = c[6]
        .split_once("@panestate_since ")
        .and_then(|(_, r)| r.split(' ').next())
        .and_then(|d| d.parse().ok())
        .unwrap_or_else(|| panic!("needs-input stamps no second:\n{c:?}"));
    assert!(
        (t0..=t1).contains(&n),
        "needs-input's second {n} is not within the run, {t0} to {t1}"
    );
    assert_eq!(
        c,
        request_call("%1", Req::NeedsInput, Some(n)),
        "the needs-input request is not agent-state's call"
    );
}

/// running: the since clear and the ask's unset are the core's.
#[test]
fn agent_state_running_sends_the_cores_call() {
    let body = body_of("running", &shell_call("running"));
    assert!(
        body.contains(&since_clear("%1")),
        "running's since clear is not the core's:\n{body}"
    );
    assert!(body.contains(&ask_unset("%1")), "running's ask unset is not the core's:\n{body}");
}

/// needs-input: the whole call is the poller's for NeedsInput. agent-state stamps the second from
/// bash's EPOCHSECONDS, which a stand-in date cannot reach and the test cannot fix, so the row takes
/// that second from the call itself, after a check that it falls within the run, and builds the
/// core's call with it. No sleep, and no second clock in the compare.
#[test]
fn agent_state_needs_input_sends_the_cores_call() {
    let secs = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let t0 = secs();
    let c = shell_call("needs-input");
    let t1 = secs();
    let body = body_of("needs-input", &c);
    let n: u64 = body
        .split_once("@panestate_since ")
        .and_then(|(_, r)| r.split(' ').next())
        .and_then(|d| d.parse().ok())
        .unwrap_or_else(|| panic!("needs-input stamps no second:\n{body}"));
    assert!(
        (t0..=t1).contains(&n),
        "needs-input's second {n} is not within the run, {t0} to {t1}"
    );
    assert_eq!(
        c,
        poll_call("%1", State::NeedsInput, Some(n)),
        "needs-input's call is not the core's"
    );
}

/// error: the since clear is the core's.
#[test]
fn agent_state_error_sends_the_cores_call() {
    let body = body_of("error", &shell_call("error"));
    assert!(body.contains(&since_clear("%1")), "error's since clear is not the core's:\n{body}");
}

/// done: the since clear is the core's.
#[test]
fn agent_state_done_sends_the_cores_call() {
    let body = body_of("done", &shell_call("done"));
    assert!(body.contains(&since_clear("%1")), "done's since clear is not the core's:\n{body}");
}

/// off: the body opens with the core's unset, and the since clear and the ask's unset are the
/// core's.
#[test]
fn agent_state_off_sends_the_cores_call() {
    let body = body_of("off", &shell_call("off"));
    assert!(body.starts_with(&off_unset("%1")), "off's unset is not the core's:\n{body}");
    assert!(body.contains(&since_clear("%1")), "off's since clear is not the core's:\n{body}");
    assert!(body.contains(&ask_unset("%1")), "off's ask unset is not the core's:\n{body}");
}
