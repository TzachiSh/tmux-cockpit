//! The one second copy of the state call (#2112, Q10 of the S3 plan): scripts/agent-state builds
//! the guarded call for the hook verbs alone, and every request (each of the eight verbs, whether
//! cockpit-event or review-gate sends it) and the poller's come from [`cockpit_tui::panestate`].
//! Until S3 moves the last verb, these rows hold the two equal for each verb, byte for byte: the
//! guard's wrapper, the clauses both write, the formats, their stamp, the sums and the board wake.
//! The hook verbs keep rules of their own, which the poller does not share: error and done are
//! sticky (#1331), a failed tool's running, error's on PostToolUseFailure, drops the review mark,
//! off drops the review marks and the counts, and only running and off drop the ask. needs-input,
//! which notify's permission_prompt writes since PermissionRequest's moved into the hook (#2112), has
//! none, so its whole call is the poller's. S3h
//! deletes the shell copy and these rows together.
mod fake;

use cockpit_tui::panestate::{
    CFG_BAD, Caller, Own, Req, State, ask_unset, guard, off_unset, own_call, poll_call, request_call, since_clear, stamp, tail,
};
use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The number of each [`shell_words`] run in this process, so two rows of one verb on parallel
/// test threads never share a scratch folder: one's fresh folder would clear the other's mid-run.
static RUN: AtomicUsize = AtomicUsize::new(0);

/// agent-state `verb` on pane %1 fed `payload` and no TMUX_PANE, so no gate runs and no own pane part
/// is built, through a stand-in tmux that logs each argument on a line and ends each call with a
/// line of its own: every word it sent, each call ended by END. Its scratch folder is its own, named
/// by the pid and the run's number ([`RUN`]).
fn shell_words(verb: &str, payload: &str) -> Vec<String> {
    let n = RUN.fetch_add(1, Ordering::Relaxed);
    let s = fake::Scratch::fresh(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("panestate-pin-{verb}-{}-{n}", std::process::id())));
    let d = s.display().to_string();
    fake::stub_tmux(
        &s.join("tmux"),
        &format!("for a in \"$@\"; do printf '%s\\n' \"$a\" >> {d}/calls; done\nprintf 'END\\n' >> {d}/calls\n"),
    );
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/agent-state");
    let mut child = Command::new(&script)
        .args([verb, "%1"])
        .env("PATH", format!("{d}:{}", std::env::var("PATH").unwrap_or_default()))
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("TMUX_COCKPIT_DIR")
        .env_remove("CLAUDE_CODE_SESSION_KIND")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(payload.as_bytes()).unwrap();
    let st = child.wait().unwrap();
    assert!(st.success(), "agent-state {verb}: {st}");
    let calls = std::fs::read_to_string(s.join("calls")).unwrap_or_default();
    calls.lines().map(String::from).collect()
}

/// [`shell_words`]'s guarded call: the 7 words from if-shell to the quoted inner command. The hook
/// path's unmark, subs_cmd and auto around it are left out.
fn shell_call(verb: &str, payload: &str) -> Vec<String> {
    let words = shell_words(verb, payload);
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

/// agent-state `verb`'s one tmux call with no payload, whole: every word between its END lines, with
/// no unmark, subs_cmd or auto around it but what the call itself holds.
fn shell_one_call(verb: &str) -> Vec<String> {
    let words = shell_words(verb, "");
    let calls: Vec<&[String]> = words.split(|w| w == "END").filter(|c| !c.is_empty()).collect();
    assert_eq!(calls.len(), 1, "agent-state {verb} sent one tmux call:\n{words:?}");
    calls[0].to_vec()
}

/// agent-state error on pane %1 from the pane's own session (TMUX_PANE %1, so the launch gate runs
/// through this build's cockpit-tui and the own part is built), fed `payload`, with `config` as
/// CLAUDE_CONFIG_DIR and `scrub` as CLAUDE_CODE_SUBPROCESS_ENV_SCRUB, each unset when None: its last
/// tmux call, whole, by [`shell_words`]'s stand-in.
fn own_shell_call(config: Option<&str>, scrub: Option<&str>, payload: &str) -> Vec<String> {
    let n = RUN.fetch_add(1, Ordering::Relaxed);
    let s = fake::Scratch::fresh(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("panestate-own-{}-{n}", std::process::id())));
    let d = s.display().to_string();
    fake::stub_tmux(
        &s.join("tmux"),
        &format!("for a in \"$@\"; do printf '%s\\n' \"$a\" >> {d}/calls; done\nprintf 'END\\n' >> {d}/calls\n"),
    );
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/agent-state");
    let mut c = Command::new(&script);
    c.args(["error", "%1"])
        .env("PATH", format!("{d}:{}", std::env::var("PATH").unwrap_or_default()))
        .env("TMUX_PANE", "%1")
        .env("COCKPIT_TUI_BIN", env!("CARGO_BIN_EXE_cockpit-tui"))
        .env_remove("TMUX")
        .env_remove("TMUX_COCKPIT_DIR")
        .env_remove("CLAUDE_CODE_SESSION_KIND")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB");
    if let Some(v) = config {
        c.env("CLAUDE_CONFIG_DIR", v);
    }
    if let Some(v) = scrub {
        c.env("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB", v);
    }
    let mut child = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(payload.as_bytes()).unwrap();
    let st = child.wait().unwrap();
    assert!(st.success(), "agent-state error: {st}");
    let words: Vec<String> = std::fs::read_to_string(s.join("calls"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect();
    let calls: Vec<&[String]> = words.split(|w| w == "END").filter(|c| !c.is_empty()).collect();
    calls
        .last()
        .unwrap_or_else(|| panic!("agent-state error sent no call: {words:?}"))
        .to_vec()
}

/// #2112: the hook's state call for its own pane ([`own_call`]) on a PostToolUse is agent-state
/// error's whole call for a failed tool from the pane's own session, the running whose guard ends a
/// keyed ask only on the asking agent's call of the asked tool, byte for byte: call_key's test for
/// the main thread, an agent and a refused id (#1403, #1487), and the own part ahead of the guard (the agent view's
/// mark, `@cockpit_fg` with the job marks, the config dir by tmux's `;` rule or its refusal, the
/// scrub's note and `@cockpit_cfg_unseen`) and `@cockpit_fg`'s refresh inside it, for no dir, a dir,
/// one that ends in `;`, one with a control character, one with a C1 character and one with U+2028,
/// which the C locale's control class that cfg_unrecordable reads leaves out, so both are recorded, and the
/// scrub on with and without a dir.
/// The second is the one agent-state wrote, within the run. Until S3 moves the last hook verb that
/// writes the own part, this row holds the two copies equal, SCRUB_MSG and CFG_BAD with them (Q10).
#[test]
fn the_hooks_own_state_call_is_agent_state_errors_failed_tool_from_its_own_pane() {
    let secs = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let long = format!("a{}-0123456789abcdef", "x".repeat(64));
    let mut cases: Vec<(Option<&str>, Option<&str>, String, Caller)> = [
        (None, None),
        (Some("/c/x"), None),
        (Some("/c/x;"), None),
        (Some("/c/\u{1}x"), None),
        (Some("/c/\u{85}x"), None),
        (Some("/c/\u{2028}x"), None),
        (None, Some(" On ")),
        (Some("/c/x"), Some("1")),
    ]
    .into_iter()
    .map(|(config, scrub)| (config, scrub, String::new(), Caller::Main))
    .collect();
    cases.push((None, None, r#""agent_id":"a1","#.into(), Caller::Agent("a1".into())));
    cases.push((None, None, format!(r#""agent_id":"{long}","#), Caller::Refused));
    for (config, scrub, agent, caller) in cases {
        let p = format!(
            r#"{{"session_id":"s1",{agent}"hook_event_name":"PostToolUseFailure","tool_name":"Bash","tool_input":{{"command":"ls"}},"error":"Exit code 1","is_interrupt":false}}"#
        );
        let t0 = secs();
        let c = own_shell_call(config, scrub, &p);
        let t1 = secs();
        let n: u64 = c
            .iter()
            .find_map(|w| w.split_once("@cockpit_fg ").and_then(|(_, r)| r.split(' ').next()?.parse().ok()))
            .unwrap_or_else(|| panic!("no @cockpit_fg second for {config:?} {scrub:?}:\n{c:?}"));
        assert!((t0..=t1).contains(&n), "the second {n} is not within the run, {t0} to {t1}");
        let own = Own::from_env(config.map(OsStr::new), scrub.map(OsStr::new));
        assert_eq!(
            c,
            own_call("%1", Req::PostTool(caller, "Bash".into()), n, &own),
            "{config:?} {scrub:?} {agent}"
        );
    }
}

/// #2112: a CLAUDE_CONFIG_DIR that is not UTF-8 is a dir the own part cannot record: its whole call
/// is a control character's, with CFG_BAD written, `@cockpit_cfg` unset and `@cockpit_cfg_unseen`
/// `bad`. agent-state records such a dir as its bytes, a known difference tracked in #2401, so this
/// row pins the Rust side alone.
#[test]
fn a_config_dir_that_is_not_utf8_is_one_the_own_part_cannot_record() {
    let raw = OsStr::from_bytes(b"/c/\xffx");
    let c = own_call("%1", Req::Prompt, 7, &Own::from_env(Some(raw), None));
    let bad = own_call("%1", Req::Prompt, 7, &Own::from_env(Some(OsStr::new("/c/\u{1}x")), None));
    assert_eq!(c, bad);
    let j = c.join(" ");
    let want = format!("set-option -pqu -t %1 @cockpit_cfg ; set-option -gq @cockpit_poll_err {CFG_BAD} ;");
    assert!(
        j.contains(&want) && j.contains("set-option -pq -t %1 @cockpit_cfg_unseen bad ;"),
        "{j}"
    );
}

/// Each request (#2112) whose verb a hook still sends is agent-state's whole tmux call for that
/// verb with no payload and no pane of its own, byte for byte: error, done with its counts' clear
/// ahead of the guard, and off. wake and running have no shell verb since #2112: TeammateIdle's
/// wake and the tool calls' running are the pane-state plugin's, through the same request_call.
#[test]
fn each_request_is_agent_state_verbs_whole_call() {
    for (verb, r) in [("error", Req::Error), ("done", Req::Done), ("off", Req::Off)] {
        assert_eq!(
            shell_one_call(verb),
            request_call("%1", r, None),
            "the {verb} request is not agent-state's call"
        );
    }
}

/// A Notification's permission_prompt, the payload agent-state notify reads as needs-input.
const PROMPT: &str = r#"{"hook_event_name":"Notification","notification_type":"permission_prompt"}"#;

/// The needs-input request is agent-state notify's last call for a permission_prompt, whole, its
/// stamp the second agent-state took within the run, as the needs-input row below reads it. The calls
/// before it read the ask and unset the text a payload with no message leaves.
#[test]
fn the_needs_input_request_is_agent_state_notifys_whole_call_for_a_permission_prompt() {
    let secs = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let t0 = secs();
    let words = shell_words("notify", PROMPT);
    let t1 = secs();
    let c = words
        .split(|w| w == "END")
        .filter(|c| !c.is_empty())
        .last()
        .unwrap_or_else(|| panic!("agent-state notify sent no call: {words:?}"))
        .to_vec();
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

/// needs-input, through notify's permission_prompt: the whole call is the poller's for NeedsInput.
/// agent-state stamps the second from bash's EPOCHSECONDS, which a stand-in date cannot reach and the
/// test cannot fix, so the row takes that second from the call itself, after a check that it falls
/// within the run, and builds the core's call with it. No sleep, and no second clock in the compare.
#[test]
fn agent_state_notifys_permission_prompt_sends_the_cores_call() {
    let secs = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let t0 = secs();
    let c = shell_call("notify", PROMPT);
    let t1 = secs();
    let body = body_of("notify", &c);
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

/// #2112, #1330, #1403: a PermissionRequest's call on its own pane is its ask's writes, each set with
/// -q and ended by tmux's `;`, then the pane's own part, then needs-input's call, the poller's, with
/// `@cockpit_fg` refreshed inside the guard after the stamp. The key is the caller's id, empty on the
/// main thread, a slash and the tool. A refused id unsets the key and still writes the text, and an
/// ask with no tool unsets the key alone.
#[test]
fn a_permission_requests_call_is_its_ask_the_own_part_and_needs_inputs_call() {
    use cockpit_tui::panestate::{Ask, own_part};
    let n = 1_700_000_000;
    let own = Own::default();
    let since = format!(" ; set-option -pq -t %1 @panestate_since {n}");
    let needs: Vec<String> = poll_call("%1", State::NeedsInput, Some(n))
        .into_iter()
        .map(|w| w.replace(&since, &format!("{since} ; set-option -pq -t %1 @cockpit_fg {n}")))
        .collect();
    assert_ne!(needs, poll_call("%1", State::NeedsInput, Some(n)), "the fg refresh rides the guard");
    let words = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
    let ask = |caller| {
        Req::Asked(Some(Ask {
            caller,
            tool: "Bash".into(),
            text: "Bash: git".into(),
        }))
    };
    let unkey = words("set-option -pqu -t %1 @panestate_ask ;");
    let text = ["set-option", "-pq", "-t", "%1", "@panestate_msg", "Bash: git", ";"].map(String::from);
    let keyed = |k: &str| [words(&format!("set-option -pq -t %1 @panestate_ask {k} ;")), text.to_vec()].concat();
    for (r, head) in [
        (ask(Caller::Main), keyed("/Bash")),
        (ask(Caller::Agent("a1".into())), keyed("a1/Bash")),
        (ask(Caller::Refused), [unkey.clone(), text.to_vec()].concat()),
        (Req::Asked(None), unkey.clone()),
    ] {
        let want: Vec<String> = head
            .into_iter()
            .chain(own_part("%1", &own.config, own.scrub, n))
            .chain(needs.clone())
            .collect();
        assert_eq!(own_call("%1", r.clone(), n, &own), want, "{r:?}");
    }
}

/// error: the since clear is the core's.
#[test]
fn agent_state_error_sends_the_cores_call() {
    let body = body_of("error", &shell_call("error", ""));
    assert!(body.contains(&since_clear("%1")), "error's since clear is not the core's:\n{body}");
}

/// done: the since clear is the core's.
#[test]
fn agent_state_done_sends_the_cores_call() {
    let body = body_of("done", &shell_call("done", ""));
    assert!(body.contains(&since_clear("%1")), "done's since clear is not the core's:\n{body}");
}

/// off: the body opens with the core's unset, and the since clear and the ask's unset are the
/// core's.
#[test]
fn agent_state_off_sends_the_cores_call() {
    let body = body_of("off", &shell_call("off", ""));
    assert!(body.starts_with(&off_unset("%1")), "off's unset is not the core's:\n{body}");
    assert!(body.contains(&since_clear("%1")), "off's since clear is not the core's:\n{body}");
    assert!(body.contains(&ask_unset("%1")), "off's ask unset is not the core's:\n{body}");
}
