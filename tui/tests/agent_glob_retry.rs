//! A read of `@cockpit_agents_glob` that tmux fails keeps no empty list: once tmux answers, the
//! next fetch reads it again, and a claude the list names, with no @panestate and no claude in
//! its process tree, is an agent's from then on. Its own test binary: the list is a
//! thread-local, the env process-wide.
mod fake;

use cockpit_tui::data::{Field, list_panes};
use fake::write_exec;

#[test]
fn a_failed_agent_list_read_is_read_again() {
    // first, before the rig's folder: the runner unset the caller's
    // agents cache and state folder, which a lookup uses (#1066)
    fake::checked_state();
    let dir = std::env::temp_dir().join(format!("cockpit-tui-glob-retry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let d = dir.display().to_string();
    let row = fake::board_row_at(&[
        (Field::Id, "%1"),
        (Field::Wher, "w:0"),
        (Field::Name, "win"),
        (Field::Cmd, "claude"),
        (Field::State, "-"),
        (Field::Title, "-"),
        (Field::Msg, "-"),
        (Field::Sess, "-"),
        (Field::Path, "/w"),
        (Field::Pid, "100"),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
    ]);
    std::fs::write(dir.join("rows"), row + "\n").unwrap();
    // every read of the list fails, as a tmux that does not answer, until `up` is there.
    // `$*`: the option a show-option reads is a later word than the command
    fake::stub_tmux(
        &dir.join("bin/tmux"),
        &format!(
            "{listed}case \"$*\" in\n\
             *@cockpit_agents_glob*) [ -e {d}/up ] || exit 1; printf '|claude|' ;;\n\
             *list-panes*) listed \"$@\" < {d}/rows ;;\n\
             esac\n",
            listed = fake::LISTED
        ),
    );
    // no claude in the pane's process tree: only the list can name it
    write_exec(&dir.join("bin/ps"), "#!/bin/sh\n");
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

    let ids = || list_panes().unwrap().into_iter().map(|p| p.id).collect::<Vec<_>>();
    assert_eq!(ids(), Vec::<String>::new(), "with the list unread, the claude is no agent's");
    std::fs::write(dir.join("up"), "").unwrap();
    assert_eq!(ids(), ["%1"], "the list read again names it");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #1066: started by hand with a caller's XDG_CACHE_HOME kept, this binary's rig
/// refuses before a lookup can read or write the agents cache there.
#[test]
fn a_kept_agents_cache_is_refused() {
    let kept = [("XDG_CACHE_HOME", "/canary-1066/cache")];
    let (code, said) = fake::run_by_hand("a_failed_agent_list_read_is_read_again", &kept);
    let refused = said.contains("the caller's state refused (#1066): XDG_CACHE_HOME set. ");
    assert_eq!((code, refused), (Some(101), true), "{said}");
}
