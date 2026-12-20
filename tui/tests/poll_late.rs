//! #2372: a tick whose list-panes gives no answer in TMUX_WAIT ends that tick, not the poller: it
//! writes no E_PANES. The tick reads its interval first (#2377), so the start's interval read and
//! the tick's both come before its list-panes. Here through --once and a stand-in tmux that logs
//! each call and holds list-panes past the wait. Its own test binary: COCKPIT_TMUX is process-wide.
mod fake;

use cockpit_tui::poll::poll_main;
use std::path::Path;

#[test]
fn a_list_panes_with_no_answer_ends_the_tick_not_the_poller() {
    let s = fake::Scratch::fresh(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("poll-late-{}", std::process::id())));
    let d = s.display().to_string();
    // Each call's words go to calls; the option read, one show-options -g -F with no name (#2608),
    // gives the status record, as real tmux always has global options to print; list-panes waits
    // 10 s, and is killed at TMUX_WAIT.
    fake::stub_tmux(
        &s.join("tmux"),
        &format!(
            "printf '%s\\n' \"$*\" >> {d}/calls\n\
             case \"$*\" in\n\
             'show-options -g -F '*) printf 'status\\037on\\0371\\n' ;;\n\
             *list-panes*) exec sleep 10 ;;\n\
             esac\n"
        ),
    );
    let held = fake::env_lock();
    // SAFETY: the one test of this binary, and it writes the env under the lock.
    unsafe {
        fake::set_var(&held, "COCKPIT_TMUX", format!("{d}/tmux"));
        fake::remove_var(&held, "COCKPIT_POLL_KEY");
        fake::remove_var(&held, "COCKPIT_READONLY");
    }
    drop(held);
    let rc = poll_main(&["--once".into()]);
    let calls = std::fs::read_to_string(s.join("calls")).unwrap_or_default();
    let (before, _) = calls.split_once("list-panes").unwrap_or_default();
    assert_eq!(rc, 0);
    assert!(!calls.contains("tmux gave the poller no panes"), "{calls}");
    assert_eq!(
        before.matches("@cockpit_bg_poll").count(),
        2,
        "not the start's and the tick's interval reads first: {calls}"
    );
}
