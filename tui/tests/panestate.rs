//! The pane's own part and the state calls it rides in (#2112), from [`cockpit_tui::panestate`]: a
//! config dir the own part cannot record, and a PermissionRequest's whole call. Every state call
//! is built there, the hook's, a request's and the poller's, so no script holds a copy to pin.

use cockpit_tui::panestate::{CFG_BAD, Caller, Own, Req, State, own_call, own_part, poll_call};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

/// #2112, #2401: a CLAUDE_CONFIG_DIR that is not UTF-8 is a dir the own part cannot record: its
/// whole call is a control character's, with CFG_BAD written, `@cockpit_cfg` unset and `@cockpit_cfg_unseen`
/// `bad`.
#[test]
fn a_config_dir_that_is_not_utf8_is_one_the_own_part_cannot_record() {
    let raw = OsStr::from_bytes(b"/c/\xffx");
    let c = own_call("%1", Req::Prompt, 7, &Own::from_env(Some(raw), None), None);
    let bad = own_call("%1", Req::Prompt, 7, &Own::from_env(Some(OsStr::new("/c/\u{1}x")), None), None);
    assert_eq!(c, bad);
    let j = c.join(" ");
    let want = format!("set-option -pqu -t %1 @cockpit_cfg ; set-option -gq @cockpit_poll_err {CFG_BAD} ;");
    assert!(
        j.contains(&want) && j.contains("set-option -pq -t %1 @cockpit_cfg_unseen bad ;"),
        "{j}"
    );
}

/// #2112, #1330, #1403: a PermissionRequest's call on its own pane is its ask's writes, each set
/// with -q and ended by tmux's `;`, then the pane's own part, then needs-input's call, the
/// poller's, with `@cockpit_fg` refreshed inside the guard after the stamp, only when the job marks
/// read empty (#810). The key is the caller's id, empty on the main thread, a slash and the tool. A
/// refused id unsets the key and still writes the text, and an ask with no tool unsets the key
/// alone.
#[test]
fn a_permission_requests_call_is_its_ask_the_own_part_and_needs_inputs_call() {
    use cockpit_tui::panestate::Ask;
    let n = 1_700_000_000;
    let own = Own::default();
    let since = format!(" ; set-option -pq -t %1 @panestate_since {n}");
    let jobs = "#{@cockpit_job}#{@cockpit_job_name}#{@cockpit_job_state}#{@cockpit_job_session}";
    let fg = format!("if -F -t %1 '#{{?#{{==:{jobs},}},1,0}}' {{ set-option -pq -t %1 @cockpit_fg {n} }}");
    let needs: Vec<String> = poll_call("%1", State::NeedsInput, Some(n))
        .into_iter()
        .map(|w| w.replace(&since, &format!("{since} ; {fg}")))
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
        assert_eq!(own_call("%1", r.clone(), n, &own, None), want, "{r:?}");
    }
}
