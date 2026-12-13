//! #2372: a tick whose list-panes gives no answer in TMUX_WAIT ends that tick, not the poller. It
//! writes no E_PANES, and the poller goes on to the interval read that follows a tick it lives
//! through. Here through --once and a stand-in tmux that logs each call and holds list-panes past
//! the wait. Its own test binary: COCKPIT_TMUX is process-wide.
mod fake;

use cockpit_tui::poll::poll_main;
use std::path::Path;

#[test]
fn a_list_panes_with_no_answer_ends_the_tick_not_the_poller() {
    let s = fake::Scratch::fresh(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("poll-late-{}", std::process::id())));
    let d = s.display().to_string();
    // Each call's words go to calls; list-panes waits 10 s, and is killed at TMUX_WAIT.
    fake::stub_tmux(
        &s.join("tmux"),
        &format!(
            "printf '%s\\n' \"$*\" >> {d}/calls\n\
             case \"$*\" in\n\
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
    let rc = poll_main(&[d.clone(), "--once".into()]);
    let calls = std::fs::read_to_string(s.join("calls")).unwrap_or_default();
    let (_, after) = calls.split_once("list-panes").unwrap_or_default();
    assert_eq!(rc, 0);
    assert!(!calls.contains("tmux gave the poller no panes"), "{calls}");
    assert!(after.contains("@cockpit_bg_poll"), "no interval read after the tick: {calls}");
}
