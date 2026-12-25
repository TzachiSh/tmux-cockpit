//! #2700: a tick's pane listing that tmux's format time limit cut is read again, and a listing cut
//! at each read ends that tick only, as one with no answer in time does (#2372), never the poller.
//! An empty listing still ends it with E_PANES. Here through --once and a stand-in tmux that logs
//! each call and answers the n-th list-panes with the n-th answer given, the last for any later
//! one. One pane, as with more a cut row leaves others to read. Its own test binary: COCKPIT_TMUX
//! is process-wide, so each row holds the env lock for its whole run. #2711: a whole listing's pane
//! whose claude is gone loses its state, under a fake proc root.
mod fake;

use cockpit_tui::poll::poll_main;
use std::path::Path;

/// A pane's row as the tick's listing asks it (data::pane_listing): 17 tab-separated fields,
/// whether it is no cockpit popup first, the pane second, the title last, ended by \x1f and the
/// server's pid. `state` is its @panestate, `mark` its @cockpit_claude_pid, and the held ids and
/// the transcript after it are empty (#1565).
#[allow(clippy::too_many_arguments)]
fn row(id: &str, shown: &str, cmd: &str, glob: &str, view: &str, job: &str, state: &str, mark: &str) -> String {
    let f = [
        shown,
        id,
        cmd,
        glob,
        view,
        "",
        job,
        if job.is_empty() { "" } else { "j" },
        "",
        "",
        state,
        "",
        "",
        mark,
        "",
        "",
        "t",
    ];
    format!("{}\u{1f}4242\n", f.join("\t"))
}

/// Pane %1's row, whole.
fn whole(cmd: &str, glob: &str, view: &str, job: &str, state: &str, mark: &str) -> String {
    row("%1", "1", cmd, glob, view, job, state, mark)
}

/// A row cut in its third field, as tmux leaves it: the popup test, the pane id and two tabs
/// (#2700's triage).
const CUT: &str = "1\t%1\t\n";

/// A row cut at its title: all 17 fields, the title empty and no end after it.
const TITLE_CUT: &str = "1\t%1\tsleep\t0\t\t\t\t\t\t\t\t\t\t\t\t\t\n";

/// One tick of the poller (--once) on the stand-in, with `procs`, each a pid and its stat line, under
/// a fake proc root. Its list-panes calls, and whether it wrote E_LATE and E_PANES to
/// @cockpit_poll_err.
fn tick(name: &str, answers: &[&str], procs: &[(&str, &str)]) -> (usize, bool, bool, String) {
    let (n, late, panes, calls, _) = tick_log(name, answers, procs);
    (n, late, panes, calls)
}

/// [`tick`], with the lines the tick wrote to its log, `COCKPIT_LOG` (#2699).
fn tick_log(name: &str, answers: &[&str], procs: &[(&str, &str)]) -> (usize, bool, bool, String, String) {
    let held = fake::env_lock();
    let s = fake::Scratch::fresh(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("poll-cut-{name}-{}", std::process::id())));
    let d = s.display().to_string();
    for (i, a) in answers.iter().enumerate() {
        std::fs::write(s.join(format!("l{}", i + 1)), a).unwrap();
    }
    std::fs::write(s.join("last"), answers.last().copied().unwrap_or_default()).unwrap();
    // The poller asks `claude agents --json --all` for a pane that runs an agent: this rig's own
    // claude answers with no agents, so no developer's claude starts (#972).
    let path = fake::rig_path(&s.join("bin"));
    fake::write_exec(&s.join("bin/claude"), "#!/bin/sh\nprintf '[]'\n");
    for (pid, stat) in procs {
        std::fs::create_dir_all(s.join("proc").join(pid)).unwrap();
        std::fs::write(s.join("proc").join(pid).join("stat"), stat).unwrap();
    }
    // Not named tmux: the test guard refuses a program named tmux under TMUX with no -L or -S.
    // The option reads, one show-options -g -F with no name (#2608), give the status record, as
    // real tmux always has global options to print. Any other call prints nothing.
    fake::stub_tmux(
        &s.join("stub-tmux"),
        &format!(
            "printf '%s\\n' \"$*\" >> {d}/calls\n\
             case \"$1\" in\n\
             show-options) printf 'status\\037on\\0371\\n' ;;\n\
             list-panes) n=$(($(cat {d}/n 2>/dev/null || echo 0) + 1)); echo \"$n\" > {d}/n\n\
               if [ -e {d}/l$n ]; then cat {d}/l$n; else cat {d}/last; fi ;;\n\
             esac\n"
        ),
    );
    // SAFETY: under the lock, held for the whole tick, so no other row of this binary runs then.
    unsafe {
        fake::set_var(&held, "COCKPIT_TMUX", format!("{d}/stub-tmux"));
        fake::set_var(&held, "COCKPIT_LOG", format!("{d}/log"));
        fake::set_var(&held, "COCKPIT_PROC_DIR", format!("{d}/proc"));
        fake::set_var(&held, "PATH", path);
        fake::remove_var(&held, "COCKPIT_POLL_KEY");
        fake::remove_var(&held, "COCKPIT_READONLY");
        fake::remove_var(&held, "CLAUDE_CONFIG_DIR");
    }
    fake::assert_claude_is_the_rigs(&s);
    assert_eq!(poll_main(&["--once".into()]), 0);
    drop(held);
    let calls = std::fs::read_to_string(s.join("calls")).unwrap_or_default();
    let wrote = |why: &str| calls.contains(&format!("set-option -g @cockpit_poll_err {why}\n"));
    (
        calls.lines().filter(|l| l.starts_with("list-panes ")).count(),
        wrote("tmux was slow to answer the poller"),
        wrote("tmux gave the poller no panes"),
        calls,
        std::fs::read_to_string(s.join("log")).unwrap_or_default(),
    )
}

#[test]
fn a_listing_cut_once_is_read_again_and_the_poller_goes_on() {
    let w = whole("sleep", "0", "", "", "", "");
    let (n, late, panes, calls) = tick("once", &[CUT, &w], &[]);
    assert_eq!((n, late, panes), (2, false, false), "read again: {calls}");
}

/// #2699: each cut listing writes the log's cut line, the scan's label with no pane.
#[test]
fn a_listing_cut_once_writes_its_cut_line() {
    let w = whole("sleep", "0", "", "", "", "");
    let (_, _, _, calls, log) = tick_log("once-log", &[CUT, &w], &[]);
    let cut: Vec<&str> = log.lines().filter(|l| l.contains("tmux cut ")).collect();
    assert_eq!(cut.len(), 1, "{log}{calls}");
    assert!(cut[0].ends_with("tmux cut poll scan -, try 1 of 3"), "{log}");
}

#[test]
fn a_listing_cut_at_each_read_ends_the_tick_not_the_poller() {
    let (n, late, panes, calls) = tick("thrice", &[CUT], &[]);
    assert_eq!((n, late, panes), (3, false, false), "read three times, the tick ended: {calls}");
}

#[test]
fn a_row_cut_at_its_title_is_read_again() {
    let w = whole("sleep", "0", "", "", "", "");
    let (n, late, panes, calls) = tick("title", &[TITLE_CUT, &w], &[]);
    assert_eq!((n, late, panes), (2, false, false), "read again: {calls}");
}

/// A listing of one empty line, as tmux prints a row whose format it cut before its first field, is
/// a cut: the line has no end.
#[test]
fn a_listing_of_one_empty_line_is_a_cut() {
    let (n, late, panes, calls) = tick("blank", &["\n"], &[]);
    assert_eq!((n, late, panes), (3, false, false), "read three times, the tick ended: {calls}");
}

/// The listing asks every pane, with no `-f` filter: tmux expands a filter apart from the row, and
/// one it cut drops the row whole, so a one-pane listing came back empty, as if no pane were there.
/// A cockpit popup is told by its row's first field instead, and the scan leaves it alone: its
/// view mark on a pane that runs no agent is not taken off.
#[test]
fn the_listing_asks_every_pane_and_skips_a_popup_by_its_row() {
    let w = format!(
        "{}{}",
        row("%2", "0", "sleep", "0", "1", "", "", ""),
        whole("sleep", "0", "", "", "", "")
    );
    let (_, _, panes, calls) = tick("popup", &[&w], &[]);
    let listing = calls.lines().find(|l| l.starts_with("list-panes ")).unwrap_or_default();
    let unmarked = calls.contains("set-option -pu -t %2 @cockpit_agentview");
    assert_eq!((listing.contains(" -f "), unmarked, panes), (false, false, false), "{calls}");
}

/// An empty listing is no cut: no row came back at all, and the poller ends with E_PANES.
#[test]
fn an_empty_listing_still_ends_the_poller() {
    let (n, late, panes, calls) = tick("empty", &[""], &[]);
    assert_eq!((n, late, panes), (1, false, true), "read once, E_PANES: {calls}");
}

/// A serious scan, a marked claude pane whose job shows no marker, is scanned again, and that
/// listing comes back cut at each read: the tick ends with E_LATE, and the poller goes on.
#[test]
fn a_rescan_cut_at_each_read_writes_e_late_not_e_panes() {
    let w = whole("claude", "1", "1", "j1", "", "");
    let (n, late, panes, calls) = tick("late", &[&w, CUT], &[]);
    assert_eq!((n, late, panes), (4, true, false), "E_LATE after three cut reads: {calls}");
}

/// #2711: a pane of this dir with a state, whose mark names a pid that runs another start time,
/// gets gone's call, which tests that mark again in the server; one whose mark is live gets none.
#[test]
fn a_pane_whose_claude_is_gone_loses_its_state_and_a_live_one_keeps_it() {
    let stat = "4242 (claude) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 777 0\n";
    let w = whole("bash", "0", "", "", "needs-input", "4242:9");
    let (_, _, _, calls) = tick("gone", &[&w], &[("4242", stat)]);
    assert!(calls.contains("#{==:#{@cockpit_claude_pid},4242:9}"), "gone's call: {calls}");
    let w = whole("bash", "0", "", "", "needs-input", "4242:777");
    let (_, _, _, calls) = tick("live", &[&w], &[("4242", stat)]);
    assert!(!calls.contains("#{==:#{@cockpit_claude_pid},"), "no call: {calls}");
}

/// #2711: a dead mark under a pane that runs an agent says nothing, as the mark outlives a claude
/// that exits clean: `claude agents` after it, by the glob, or a claude named by its version, gets
/// no call.
#[test]
fn a_pane_that_runs_an_agent_keeps_its_state_under_a_dead_mark() {
    let stat = "4242 (claude) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 777 0\n";
    for (cmd, glob) in [("claude", "1"), ("2.1.246", "0")] {
        let w = whole(cmd, glob, "", "", "needs-input", "4242:9");
        let (_, _, _, calls) = tick(&format!("agent{glob}"), &[&w], &[("4242", stat)]);
        assert!(!calls.contains("#{==:#{@cockpit_claude_pid},"), "{cmd}: no call: {calls}");
    }
}
