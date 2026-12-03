//! #1984: `account_at`, the acct-note hook's read of one pane, names the pane's account and opens
//! no subagent file, though the pane's session has a subagent that runs: only `accounts switch`'s
//! read fills the subagents. The count is [`subagents::reads`], the files the subagent reader has
//! opened on this thread. Its own test binary, as `subs_fields.rs` is: the reads, the reader's
//! cache and `list_panes`'s caches are thread-locals, and the env is process-wide.
mod fake;

use cockpit_tui::data::subagents::{self, SubState};
use cockpit_tui::data::{account_at, list_panes};
use fake::write_exec;

#[test]
fn the_hooks_account_read_opens_no_subagent_file() {
    // first, before the rig's folder: the runner unset the caller's
    // agents cache and state folder, which a lookup uses (#1066)
    fake::checked_state();
    let dir = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-tui-account-at-{}", std::process::id())));
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let d = dir.display().to_string();
    // the one account, `2`, logged in (#1814), and in it the session's transcript with a
    // subagent beside it whose meta file says it runs
    let cfg = dir.join(".claude-2");
    let pj = cfg.join("projects/-w");
    std::fs::create_dir_all(pj.join("s1/subagents")).unwrap();
    std::fs::write(cfg.join(".credentials.json"), "").unwrap();
    std::fs::write(pj.join("s1.jsonl"), "").unwrap();
    std::fs::write(
        pj.join("s1/subagents/agent-a1.meta.json"),
        r#"{"agentType":"Explore","description":"bg"}"#,
    )
    .unwrap();
    let (cfg, t) = (cfg.display().to_string(), pj.join("s1.jsonl").display().to_string());
    // pane %5, done on that account, its @cockpit_transcript (15) the session's, its
    // @cockpit_cfg (22) the account's dir
    let mut row = vec!["%5", "w:0", "win", "claude", "done", "-", "-", "s1", "/w", "100", "-", "-", "@1"];
    row.resize(23, "");
    (row[15], row[22]) = (t.as_str(), cfg.as_str());
    std::fs::write(dir.join("row"), fake::board_row(&row) + "\n").unwrap();
    fake::stub_tmux(
        &dir.join("bin/tmux"),
        &format!("case \"$1\" in display-message|list-panes) cat {d}/row ;; esac\n"),
    );
    write_exec(&dir.join("bin/git"), "#!/bin/sh\nexit 1\n");
    write_exec(&dir.join("bin/ps"), "#!/bin/sh\n");
    let path = fake::rig_path(&dir.join("bin"));
    let held = fake::env_lock();
    // SAFETY: the one test of this binary, and the env is written before any read of it.
    unsafe {
        fake::set_var(&held, "PATH", path);
        fake::set_var(&held, "COCKPIT_TMUX", format!("{d}/bin/tmux"));
        fake::set_var(&held, "HOME", &d);
        fake::remove_var(&held, "CLAUDE_CONFIG_DIR");
        fake::set_var(&held, "COCKPIT_READONLY", "1");
        // #505: no proc under it, so the walk asks the fake ps, not the live pid of the same number
        fake::set_var(&held, "COCKPIT_PROC_DIR", format!("{d}/proc"));
    }
    drop(held);
    fake::assert_claude_is_the_rigs(&dir);

    // the hook's read first, while the reader's cache of the folder is cold
    let before = subagents::reads();
    assert_eq!(account_at("%5").as_deref(), Some("2"), "the hook's read names the pane's account");
    assert_eq!(subagents::reads() - before, 0, "the hook's read opens no subagent file");
    // the fetch's read of the same row finds the folder and opens the subagent's file
    let ps = list_panes().unwrap();
    let states: Vec<SubState> = ps.iter().flat_map(|p| p.subs.iter().map(|s| s.state)).collect();
    assert_eq!(states, [SubState::Running], "the fetch fills the subagent that runs");
    assert!(subagents::reads() > before, "the fetch opens the subagent's file");
}
