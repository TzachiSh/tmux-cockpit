//! #2467: the panel's capture, while tmux does not answer the read of the agent list. A pane the
//! board's test takes for no agent's may run one the list would name, so its folder is not known
//! and the capture says why; a pane marked with @panestate is an agent's without the list, and
//! its folder stands. Through a stand-in tmux. One test, as it sets COCKPIT_TMUX.
mod fake;

use cockpit_tui::data::{AGENTS_UNREAD, Field};
use cockpit_tui::panel::capture::capture;
use std::path::Path;

#[test]
fn with_the_agent_list_unread_an_unmarked_panes_capture_says_why() {
    let held = fake::env_lock();
    let t = fake::Scratch::fresh(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("capture-unread-{}", std::process::id())));
    let cwd = t.join("cwd");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(t.join("bin")).unwrap();
    std::fs::create_dir_all(t.join("proc")).unwrap();
    let (s, cwd) = (t.display().to_string(), cwd.display().to_string());
    fake::stub_tmux(
        &t.join("bin/tmux"),
        &format!(
            "case \"$1\" in\n\
             display) printf 'win\\tbash\\t%s\\037\\n' '{cwd}' ;;\n\
             display-message) cat '{s}/row' ;;\n\
             show-option) case \"$*\" in *@cockpit_agents_glob*) exit 1 ;; esac ;;\n\
             capture-pane) printf '$ \\n' ;;\n\
             esac\n"
        ),
    );
    // no agent in the pane's process tree: no proc under the root, and a ps that lists none
    fake::write_exec(&t.join("bin/ps"), "#!/bin/sh\n");
    let row = |state: &str| {
        let r = fake::board_row_at(&[
            (Field::Id, "%1"),
            (Field::Wher, "t:0"),
            (Field::Name, "win"),
            (Field::Cmd, "bash"),
            (Field::State, state),
            (Field::Path, &cwd),
            (Field::Pid, "999999999"),
            (Field::Win, "@1"),
        ]);
        std::fs::write(t.join("row"), r + "\n").unwrap();
    };
    // SAFETY: the one test of this binary, under the lock it holds for its body
    unsafe {
        fake::set_var(&held, "PATH", format!("{s}/bin:{}", std::env::var("PATH").unwrap_or_default()));
        fake::set_var(&held, "COCKPIT_TMUX", format!("{s}/bin/tmux"));
        fake::set_var(&held, "HOME", s.clone());
        fake::set_var(&held, "CLAUDE_CONFIG_DIR", format!("{s}/.claude"));
        fake::set_var(&held, "COCKPIT_PROC_DIR", format!("{s}/proc"));
        fake::remove_var(&held, "COCKPIT_LOG");
    }
    // written so it reads the same on a board before #2467, whose capture gave the plain folder
    row("-");
    let got = format!("{:?}", capture("%1").map(|c| c.work.dir));
    assert!(got.contains(AGENTS_UNREAD), "an unmarked pane: {got}");
    row("running");
    let mut c = capture("%1").into_iter().next().expect("a marked pane's capture");
    assert_eq!(c.work.dir, cwd, "a marked pane keeps its folder");
    let before = c.clone();
    row("-");
    let got = format!("{:?}", c.refresh("%1"));
    assert!(got.contains(AGENTS_UNREAD), "a refresh of the unmarked pane: {got}");
    assert_eq!(c, before, "a refresh that says why leaves the capture as it was");
}
