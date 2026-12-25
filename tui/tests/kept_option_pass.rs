//! #2371: a read of `@cockpit_agents_glob` that tmux does not answer is asked at most once a read
//! pass. The rows after it in that pass take the same no answer without a call, so they are
//! judged as the first was, and the next pass asks again. `one_row`'s read of one pane is a pass
//! of its own, however many processes its tree holds; the panel's open of a pane is one pass,
//! and so is a capture on its own, as a refresh's (#2518), and so are `label_of` and `workdir --set`
//! (#2683). Its own test binary: the list is a thread-local, the env process-wide.
mod fake;

use cockpit_tui::data::{Field, NoLabel, account_bill_at, label_of, list_panes, pane_dirs};
use cockpit_tui::panel::capture::capture;
use cockpit_tui::panel::open;
use fake::write_exec;

#[test]
fn an_unanswered_agent_list_is_asked_once_a_pass() {
    // first, before the rig's folder: the runner unset the caller's
    // agents cache and state folder, which a lookup uses (#1066)
    fake::checked_state();
    // removed when it drops, on a pass and on a failing assert's unwind alike (#1853)
    let dir = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-tui-kept-pass-{}", std::process::id())));
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let d = dir.display().to_string();
    let row_as = |id: &str, pid: &str, state: &str| {
        fake::board_row_at(&[
            (Field::Id, id),
            (Field::Wher, "w:0"),
            (Field::Name, "win"),
            (Field::Cmd, "bash"),
            (Field::State, state),
            (Field::Title, "-"),
            (Field::Msg, "-"),
            (Field::Sess, "-"),
            (Field::Path, "/w"),
            (Field::Pid, pid),
            (Field::Review, "-"),
            (Field::Queued, "-"),
            (Field::Win, "@1"),
        ])
    };
    let row = |id: &str, pid: &str| row_as(id, pid, "-");
    let rows = [row("%1", "101"), row("%2", "102"), row("%3", "103")].join("\n");
    let rows_all = rows + "\n";
    std::fs::write(dir.join("rows"), &rows_all).unwrap();
    // every read of the list fails, as a tmux that does not answer, and leaves a line in `calls`,
    // until the test makes `answer`: then it names claude, as cockpit.tmux sets it (#2683).
    // list-panes gives the rows as each listing asks for them (#2718).
    // `$*`: the option a show-option reads is a later word than the command
    fake::stub_tmux(
        &dir.join("bin/tmux"),
        &format!(
            "{listed}case \"$*\" in\n\
             *@cockpit_agents_glob*) [ -e {d}/answer ] && {{ echo '|claude|'; exit 0; }}; echo g >> {d}/calls; exit 1 ;;\n\
             *'display -p'*) printf 'win\\thtop\\t/w\\n' ;;\n\
             *capture-pane*) echo '$ htop' ;;\n\
             *list-panes*) listed \"$@\" < {d}/rows ;;\n\
             *display-message*) head -n 1 {d}/rows ;;\n\
             esac\n",
            listed = fake::LISTED
        ),
    );
    // no agent in any pane's process tree, and %1's holds three processes
    write_exec(
        &dir.join("bin/ps"),
        "#!/bin/sh\necho '101 1 bash'\necho '201 101 sleep'\necho '202 201 vim'\n",
    );
    write_exec(&dir.join("bin/git"), "#!/bin/sh\nexit 1\n");
    let path = fake::rig_path(&dir.join("bin"));
    let held = fake::env_lock();
    // SAFETY: the one test of this binary that writes the env. The other reads it only
    // in its spawn, which std orders with these writes (fake::run_by_hand).
    unsafe {
        fake::set_var(&held, "PATH", path);
        fake::set_var(&held, "COCKPIT_TMUX", format!("{d}/bin/tmux"));
        fake::set_var(&held, "HOME", &d);
        fake::set_var(&held, "COCKPIT_READONLY", "1");
        // no proc under it, so the walk asks the fake ps (#505)
        fake::set_var(&held, "COCKPIT_PROC_DIR", format!("{d}/proc"));
    }
    drop(held);
    fake::assert_claude_is_the_rigs(&dir);

    let calls = || std::fs::read_to_string(dir.join("calls")).unwrap_or_default().lines().count();
    let ids = || list_panes().unwrap().into_iter().map(|p| p.id).collect::<Vec<_>>();
    assert_eq!(ids(), Vec::<String>::new(), "with the list unread, no bash row is an agent's");
    assert_eq!(calls(), 1, "one pass asks for the list once, whatever its rows");
    assert_eq!(ids(), Vec::<String>::new(), "the next pass judges its rows the same");
    assert_eq!(calls(), 2, "the next pass asks again");
    let dirs = pane_dirs().unwrap();
    let agents: Vec<_> = dirs.iter().map(|p| (p.id.as_str(), p.agent)).collect();
    assert_eq!(
        agents,
        [("%1", false), ("%2", false), ("%3", false)],
        "pane_dirs judges them the same"
    );
    assert_eq!(calls(), 3, "pane_dirs is a pass of its own and asks once");
    let labels: Vec<_> = dirs.iter().map(|p| p.label.clone()).collect();
    assert_eq!(labels, [None, None, None], "with the list unread, no pane has a label (#2683)");
    // one_row's read, the hook's: the row's command and each of the three processes under it
    // test the list
    assert_eq!(account_bill_at("%1"), None, "with the list unread, %1 is no agent's");
    assert_eq!(calls(), 4, "one_row's read asks for the list once, whatever its tree");
    // the panel's open of %1, whose window runs htop, a command not in LOCAL_CMDS: the board's
    // facts, is_local, the label and App::new each want the list (#2518). %1 is marked with
    // @panestate here, an agent's without the list, so its folder is known and the open goes on
    // (#2467): an unmarked pane's open would stop at its folder, before the other reads.
    std::fs::write(dir.join("rows"), row_as("%1", "101", "running") + "\n").unwrap();
    assert_eq!(open("%1").err(), None, "%1 read as gone");
    assert_eq!(calls(), 5, "the panel's open asks for the list once");
    // a capture outside the open, as a refresh's, wants it for all but App::new
    assert_eq!(capture("%1").err(), None, "%1 read as gone");
    assert_eq!(calls(), 6, "a capture on its own asks for the list once");
    std::fs::write(dir.join("rows"), &rows_all).unwrap();
    // label_of, review-gate's hook line's: the row's agent test and the list's own read take one
    // no answer (#2683)
    assert_eq!(label_of("%1"), Err(NoLabel::ListUnread), "with the list unread, %1 has no label");
    assert_eq!(calls(), 7, "label_of asks for the list once");
    // workdir --set's read of %1, the hook's dispatch's too: its agent test and its label take one
    // no answer. The env above is the child's, COCKPIT_READONLY refusing its write (#2683)
    let set = std::process::Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["workdir", "--set", &format!("{d}/bin"), "%1"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&set.stderr).into_owned();
    assert_eq!(
        (set.status.code(), said.as_str()),
        (Some(1), "cockpit-tui: workdir --set: COCKPIT_READONLY is set\n")
    );
    assert_eq!(calls(), 8, "workdir --set asks for the list once");
    // #2683: with the list read, who's labels name a pane by its window, and an agent, %4 by its
    // @panestate, by its own name, which is not its window's
    std::fs::write(dir.join("answer"), "").unwrap();
    let agent = fake::board_row_at(&[
        (Field::Id, "%4"),
        (Field::Wher, "w:1"),
        (Field::Name, "win"),
        (Field::AgentName, "fixer"),
        (Field::Cmd, "bash"),
        (Field::State, "idle"),
        (Field::Title, "-"),
        (Field::Msg, "-"),
        (Field::Sess, "-"),
        (Field::Path, "/w"),
        (Field::Pid, "104"),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@2"),
    ]);
    std::fs::write(dir.join("rows"), [row("%1", "101"), agent].join("\n") + "\n").unwrap();
    let dirs = pane_dirs().unwrap();
    let labels: Vec<_> = dirs
        .iter()
        .map(|p| (p.id.as_str(), p.agent, p.label.as_ref().map(|l| l.spelled("·"))))
        .collect();
    let named = |s: &str| Some(s.to_string());
    assert_eq!(labels, [("%1", false, named("w:0 · win")), ("%4", true, named("w:1 · fixer"))]);
}

/// #1066: started by hand with a caller's XDG_CACHE_HOME kept, this binary's rig
/// refuses before a lookup can read or write the agents cache there.
#[test]
fn a_kept_agents_cache_is_refused() {
    let kept = [("XDG_CACHE_HOME", "/canary-1066/cache")];
    let (code, said) = fake::run_by_hand("an_unanswered_agent_list_is_asked_once_a_pass", &kept);
    let refused = said.contains("the caller's state refused (#1066): XDG_CACHE_HOME set. ");
    assert_eq!((code, refused), (Some(101), true), "{said}");
}
