//! The one second copy of the state call (#2112, Q10 of the S3 plan): scripts/agent-state builds
//! the guarded call for the agent view's relayed needs-input alone, and every request (each of the
//! eight verbs, whether cockpit-event or review-gate sends it), the hook's states and the poller's
//! come from [`cockpit_tui::panestate`]. Until S3h-2 moves that last one, these rows hold the two
//! equal, byte for byte: the guard's wrapper, the formats, their stamp, the sums and the board
//! wake. The relayed needs-input has no rule of its own, so its whole call is the poller's. S3h-2
//! deletes the shell copy and these rows together.
mod fake;

use cockpit_tui::panestate::{CFG_BAD, Caller, Own, Req, State, guard, own_call, own_part, poll_call, request_call, stamp, tail};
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

/// agent-state `verb` on pane %1, its TMUX_PANE, so the launch gate runs as for every notify, fed
/// `payload`, through this
/// build's cockpit-tui with no poller start (#1111), and a stand-in tmux that logs each argument on a line and ends each call with
/// a line of its own: every word it sent, each call ended by END. Its scratch folder is its own,
/// named by the pid and the run's number ([`RUN`]).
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
        .arg(verb)
        .env("PATH", format!("{d}:{}", std::env::var("PATH").unwrap_or_default()))
        .env("COCKPIT_TUI_BIN", env!("CARGO_BIN_EXE_cockpit-tui"))
        .env("COCKPIT_NO_AUTOSTART", "1")
        .env("TMUX_PANE", "%1")
        .env_remove("TMUX")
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

/// [`shell_words`]'s guarded call: the 7 words from if-shell to the quoted inner command. The agent
/// view's mark before it is left out.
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

/// An agent view's relayed agent_needs_input, the payload agent-state notify still writes needs-input
/// for (#174).
const RELAYED: &str = r#"{"hook_event_name":"Notification","notification_type":"agent_needs_input","message":"m"}"#;

/// The needs-input request is agent-state notify's last call for a relayed agent_needs_input,
/// whole, its stamp the second agent-state took within the run, as the needs-input row below reads
/// it. The calls before it mark the pane as an agent view and write the ask's text.
#[test]
fn the_needs_input_request_is_agent_state_notifys_whole_call_for_a_relayed_ask() {
    let secs = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let t0 = secs();
    let words = shell_words("notify", RELAYED);
    let t1 = secs();
    let c = words
        .split(|w| w == "END")
        .rfind(|c| !c.is_empty())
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

/// needs-input, through notify's relayed agent_needs_input: the whole call is the poller's for
/// NeedsInput.
/// agent-state stamps the second from bash's EPOCHSECONDS, which a stand-in date cannot reach and
/// the test cannot fix, so the row takes that second from the call itself, after a check that it
/// falls within the run, and builds the core's call with it. No sleep, and no second clock in the
/// compare.
#[test]
fn agent_state_notifys_relayed_ask_sends_the_cores_call() {
    let secs = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let t0 = secs();
    let c = shell_call("notify", RELAYED);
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

/// #2112, #1330, #1403: a PermissionRequest's call on its own pane is its ask's writes, each set
/// with -q and ended by tmux's `;`, then the pane's own part, then needs-input's call, the
/// poller's, with `@cockpit_fg` refreshed inside the guard after the stamp. The key is the caller's
/// id, empty on the main thread, a slash and the tool. A refused id unsets the key and still writes
/// the text, and an ask with no tool unsets the key alone.
#[test]
fn a_permission_requests_call_is_its_ask_the_own_part_and_needs_inputs_call() {
    use cockpit_tui::panestate::Ask;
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
        (Req::Asked(None), unkey),
    ] {
        let want: Vec<String> = head
            .into_iter()
            .chain(own_part("%1", &own.config, own.scrub, n))
            .chain(needs.clone())
            .collect();
        assert_eq!(own_call("%1", r.clone(), n, &own), want, "{r:?}");
    }
}
