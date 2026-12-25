//! #1984: `account_bill_at`, the one-pane read, names the pane's account and opens
//! no subagent file, though the pane's session has a subagent that runs: only `accounts switch`'s
//! read fills the subagents. The count is [`subagents::reads`], the files the subagent reader has
//! opened on this thread. Its own test binary, as `subs_fields.rs` is: the reads, the reader's
//! cache and `list_panes`'s caches are thread-locals, and the env is process-wide, so each test
//! holds fake's env lock while it sets and reads the env. #2013: the read also names a claude whose
//! `@panestate` agent-state unset, and #2050 one off the agent list, by its process tree.
mod fake;

use cockpit_tui::data::subagents::{self, SubState};
use cockpit_tui::data::{Field, account_bill_at, list_panes};
use fake::write_exec;

#[test]
fn the_hooks_account_read_opens_no_subagent_file() {
    // first, before the rig's folder: the runner unset the caller's
    // agents cache and state folder, which a lookup uses (#1066)
    fake::checked_state();
    let dir = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-tui-account-at-{}", std::process::id())));
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let d = dir.display().to_string();
    // the one account, `2`, a ~/.claude-<name> folder (#1814, #1846), and in it the session's
    // transcript with a subagent beside it whose meta file says it runs
    let cfg = dir.join(".claude-2");
    let pj = cfg.join("projects/-w");
    std::fs::create_dir_all(pj.join("s1/subagents")).unwrap();
    std::fs::write(pj.join("s1.jsonl"), "").unwrap();
    std::fs::write(
        pj.join("s1/subagents/agent-a1.meta.json"),
        r#"{"agentType":"Explore","description":"bg"}"#,
    )
    .unwrap();
    let (cfg, t) = (cfg.display().to_string(), pj.join("s1.jsonl").display().to_string());
    // pane %5, done on that account, its @cockpit_transcript (Field::Transcript) the session's, its
    // @cockpit_cfg (Field::Cfg) the account's dir
    let row = fake::board_row_at(&[
        (Field::Id, "%5"),
        (Field::Wher, "w:0"),
        (Field::Name, "win"),
        (Field::Cmd, "claude"),
        (Field::State, "done"),
        (Field::Title, "-"),
        (Field::Msg, "-"),
        (Field::Sess, "s1"),
        (Field::Path, "/w"),
        (Field::Pid, "100"),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
        (Field::Transcript, t.as_str()),
        (Field::Cfg, cfg.as_str()),
    ]);
    std::fs::write(dir.join("row"), row + "\n").unwrap();
    fake::stub_tmux(
        &dir.join("bin/tmux"),
        &format!(
            "{}case \"$1\" in display-message) cat {d}/row ;; list-panes) listed \"$@\" < {d}/row ;; esac\n",
            fake::LISTED
        ),
    );
    write_exec(&dir.join("bin/git"), "#!/bin/sh\nexit 1\n");
    write_exec(&dir.join("bin/ps"), "#!/bin/sh\n");
    let held = fake::env_lock();
    let path = fake::rig_path(&dir.join("bin"));
    // SAFETY: the lock is held to the test's end, so the other test of this binary neither reads
    // nor writes the env meanwhile (#2013).
    unsafe {
        fake::set_var(&held, "PATH", path);
        fake::set_var(&held, "COCKPIT_TMUX", format!("{d}/bin/tmux"));
        fake::set_var(&held, "HOME", &d);
        fake::remove_var(&held, "CLAUDE_CONFIG_DIR");
        fake::set_var(&held, "COCKPIT_READONLY", "1");
        // #505: no proc under it, so the walk asks the fake ps, not the live pid of the same number
        fake::set_var(&held, "COCKPIT_PROC_DIR", format!("{d}/proc"));
    }
    fake::assert_claude_is_the_rigs(&dir);

    // the hook's read first, while the reader's cache of the folder is cold
    let before = subagents::reads();
    assert_eq!(
        account_bill_at("%5").map(|(n, _)| n).as_deref(),
        Some("2"),
        "the hook's read names the pane's account"
    );
    assert_eq!(subagents::reads() - before, 0, "the hook's read opens no subagent file");
    // the fetch's read of the same row finds the folder and opens the subagent's file
    let ps = list_panes().unwrap();
    let states: Vec<SubState> = ps.iter().flat_map(|p| p.subs.iter().map(|s| s.state)).collect();
    assert_eq!(states, [SubState::Running], "the fetch fills the subagent that runs");
    assert!(subagents::reads() > before, "the fetch opens the subagent's file");
}

/// #2013: the hook's read names the account of a claude whose @panestate agent-state unset, as the
/// fetch does: the pane runs claude and holds a session id.
#[test]
fn the_hooks_account_read_names_a_claude_with_no_panestate() {
    fake::checked_state();
    let dir = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-tui-account-at-unset-{}", std::process::id())));
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let d = dir.display().to_string();
    // the one account, `2`, a ~/.claude-<name> folder (#1814, #1846)
    let cfg = dir.join(".claude-2");
    std::fs::create_dir_all(&cfg).unwrap();
    let cfg = cfg.display().to_string();
    // pane %5 runs claude, its @panestate (Field::State) unset, its @cockpit_session (Field::Sess)
    // a session id and its @cockpit_cfg (Field::Cfg) the account's dir
    let sid = "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";
    let row = fake::board_row_at(&[
        (Field::Id, "%5"),
        (Field::Wher, "w:0"),
        (Field::Name, "win"),
        (Field::Cmd, "claude"),
        (Field::State, "-"),
        (Field::Title, "-"),
        (Field::Msg, "-"),
        (Field::Sess, sid),
        (Field::Path, "/w"),
        (Field::Pid, "100"),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
        (Field::Cfg, cfg.as_str()),
    ]);
    std::fs::write(dir.join("row"), row + "\n").unwrap();
    // the agent list names claude, so the board takes the row for an agent's by its command
    fake::stub_tmux(
        &dir.join("bin/tmux"),
        &format!("case \"$1\" in display-message) cat {d}/row ;; show-option) printf '|claude|' ;; esac\n"),
    );
    let held = fake::env_lock();
    let path = fake::rig_path(&dir.join("bin"));
    // SAFETY: the lock is held to the test's end, so the other test of this binary neither reads
    // nor writes the env meanwhile.
    unsafe {
        fake::set_var(&held, "PATH", path);
        fake::set_var(&held, "COCKPIT_TMUX", format!("{d}/bin/tmux"));
        fake::set_var(&held, "HOME", &d);
        fake::remove_var(&held, "CLAUDE_CONFIG_DIR");
        fake::set_var(&held, "COCKPIT_READONLY", "1");
    }
    fake::assert_claude_is_the_rigs(&dir);
    assert_eq!(
        account_bill_at("%5").map(|(n, _)| n).as_deref(),
        Some("2"),
        "the hook's read names the claude's account"
    );
}

/// #2050: a claude off the agent list with its `@panestate` unset is the board's agent by its
/// process tree, where its version title runs under the pane's shell. The hook's read names its
/// account, as the rule of a running session takes the tree half of the agent test. With no agent
/// in the tree the pane is no agent's, and no account is named.
#[test]
fn the_hooks_account_read_names_a_claude_off_the_agent_list_by_its_tree() {
    fake::checked_state();
    let dir = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-tui-account-at-tree-{}", std::process::id())));
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let d = dir.display().to_string();
    // the one account, `2`, a ~/.claude-<name> folder (#1814, #1846)
    let cfg = dir.join(".claude-2");
    std::fs::create_dir_all(&cfg).unwrap();
    let cfg = cfg.display().to_string();
    // pane %5 runs claude with pane pid 100, its @panestate (Field::State) unset, its
    // @cockpit_session (Field::Sess) a session id and its @cockpit_cfg (Field::Cfg) the account's
    // dir
    let sid = "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";
    let row = fake::board_row_at(&[
        (Field::Id, "%5"),
        (Field::Wher, "w:0"),
        (Field::Name, "win"),
        (Field::Cmd, "claude"),
        (Field::State, "-"),
        (Field::Title, "-"),
        (Field::Msg, "-"),
        (Field::Sess, sid),
        (Field::Path, "/w"),
        (Field::Pid, "100"),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
        (Field::Cfg, cfg.as_str()),
    ]);
    std::fs::write(dir.join("row"), row + "\n").unwrap();
    // the agent list leaves claude out
    fake::stub_tmux(
        &dir.join("bin/tmux"),
        &format!("case \"$1\" in display-message) cat '{d}/row' ;; show-option) printf '|codex|' ;; esac\n"),
    );
    // the pane's tree as the walk reads it under COCKPIT_PROC_DIR (#1715): the shell, 100, and
    // under it 101, named as Claude Code's version title
    for (pid, kids, name) in [("100", "101 ", "zsh"), ("101", "", "2.1.318")] {
        let task = dir.join("proc").join(pid).join("task").join(pid);
        std::fs::create_dir_all(&task).unwrap();
        std::fs::write(task.join("children"), kids).unwrap();
        std::fs::write(dir.join("proc").join(pid).join("comm"), format!("{name}\n")).unwrap();
    }
    std::fs::create_dir_all(dir.join("proc/self/task")).unwrap();
    let held = fake::env_lock();
    let path = fake::rig_path(&dir.join("bin"));
    // SAFETY: the lock is held to the test's end, so no other test of this binary reads or
    // writes the env meanwhile.
    unsafe {
        fake::set_var(&held, "PATH", path);
        fake::set_var(&held, "COCKPIT_TMUX", format!("{d}/bin/tmux"));
        fake::set_var(&held, "HOME", &d);
        fake::remove_var(&held, "CLAUDE_CONFIG_DIR");
        fake::set_var(&held, "COCKPIT_READONLY", "1");
        fake::set_var(&held, "COCKPIT_PROC_DIR", format!("{d}/proc"));
    }
    fake::assert_claude_is_the_rigs(&dir);
    assert_eq!(
        account_bill_at("%5").map(|(n, _)| n).as_deref(),
        Some("2"),
        "the hook's read names the claude's account"
    );
    std::fs::write(dir.join("proc/101/comm"), "bash\n").unwrap();
    assert_eq!(account_bill_at("%5"), None, "with no agent in its tree the pane is no agent's");
}
