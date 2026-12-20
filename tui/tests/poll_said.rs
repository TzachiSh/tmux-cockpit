//! The poller's two faults that went unsaid (#2356): a start whose read of @cockpit_poll_err fails,
//! and a tick whose list-panes fails. Each writes its text to @cockpit_poll_err and says it in a
//! message, by poll.rs's one rule, here through a stand-in tmux that logs each call. Its own test
//! binary: COCKPIT_TMUX is process-wide.
mod fake;

use cockpit_tui::poll::poll_main;
use std::path::Path;

#[test]
fn a_failed_start_read_or_pane_list_is_written_and_said() {
    let s = fake::Scratch::fresh(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("poll-said-{}", std::process::id())));
    let d = s.display().to_string();
    // Each call's words go to calls. Every option read, one show-options -g -F with no name
    // (#2608), gives the status record, as real tmux always has global options to print, and
    // fails while held-fails is there, so the start's first, of @cockpit_poll_err, fails,
    // and every list-panes fails, with tmux's words on stderr.
    fake::stub_tmux(
        &s.join("tmux"),
        &format!(
            "printf '%s\\n' \"$*\" >> {d}/calls\n\
             case \"$*\" in\n\
             'show-options -g -F '*) [ ! -e {d}/held-fails ] || {{ echo no option >&2; exit 1; }}\n\
               printf 'status\\037on\\0371\\n' ;;\n\
             *list-panes*) echo no panes here >&2; exit 1 ;;\n\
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
    let poll = || {
        let _ = std::fs::remove_file(s.join("calls"));
        let rc = poll_main(&["--once".into()]);
        (rc, std::fs::read_to_string(s.join("calls")).unwrap_or_default())
    };
    let wrote = |calls: &str, why: &str| {
        let said = format!("display-message -l tmux-cockpit: the agent view cannot poll: {why}");
        (
            calls.contains(&format!("set-option -g @cockpit_poll_err {why}\n")),
            calls.contains(&said),
        )
    };

    std::fs::write(s.join("held-fails"), "").unwrap();
    let (rc, calls) = poll();
    let e_held = "tmux did not give the poller @cockpit_poll_err";
    assert_eq!((rc, wrote(&calls, e_held)), (0, (true, true)), "{calls}");
    assert!(
        !calls.contains("list-panes"),
        "a start that cannot read the option runs no tick: {calls}"
    );

    std::fs::remove_file(s.join("held-fails")).unwrap();
    let (rc, calls) = poll();
    assert_eq!((rc, wrote(&calls, "tmux gave the poller no panes")), (0, (true, true)), "{calls}");
}
