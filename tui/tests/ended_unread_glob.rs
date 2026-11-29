//! A row reads `@cockpit_agents_glob` once. While that read fails the row keeps no tree verdict
//! and is not ended, so a read that answers later in the row, or in the next fetch, cannot pair
//! a tree walked with no list with an `ended` judged with one; the failure is logged once. Its
//! own test binary: the list and the tree verdicts are thread-locals, the env process-wide.
mod fake;

use cockpit_tui::data::list_panes;
use fake::write_exec;

#[test]
fn a_row_judged_with_the_agent_list_unread_is_not_ended() {
    // first, before the rig's folder: the runner unset the caller's
    // log, agents cache and state folder, which a lookup uses (#1066)
    fake::checked_state();
    let dir = std::env::temp_dir().join(format!("cockpit-tui-ended-unread-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let d = dir.display().to_string();
    // a marked wrapper with claude under it: only the list, read for the tree, names it live
    let row = fake::board_row(&[
        "%1",
        "w:0",
        "win",
        "wrapper",
        "needs-input",
        "-",
        "-",
        "s1",
        "/w",
        "100",
        "-",
        "-",
        "@1",
    ]);
    std::fs::write(dir.join("rows"), row + "\n").unwrap();
    // the list's first 4 reads fail, as a tmux that does not answer, and later ones answer.
    // `$*`, not `$1`: a tmux flag before the command moves nothing here
    write_exec(
        &dir.join("bin/tmux"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n\
             *@cockpit_agents_glob*) echo x >> {d}/reads; [ \"$(wc -l < {d}/reads)\" -gt 4 ] || exit 1; printf '|claude|' ;;\n\
             *list-panes*) cat {d}/rows ;;\n\
             esac\n"
        ),
    );
    write_exec(&dir.join("bin/ps"), "#!/bin/sh\nprintf '100 1 wrapper\\n101 100 claude\\n'\n");
    write_exec(&dir.join("bin/git"), "#!/bin/sh\nexit 1\n");
    let path = fake::rig_path(&dir.join("bin"));
    let held = fake::env_lock();
    // SAFETY: the one test of this binary that writes the env. The others read it only
    // in their spawn, which std orders with these writes (fake::run_by_hand).
    unsafe {
        fake::set_var(&held, "PATH", path);
        fake::set_var(&held, "COCKPIT_TMUX", format!("{d}/bin/tmux"));
        fake::set_var(&held, "HOME", &d);
        fake::set_var(&held, "COCKPIT_LOG", format!("{d}/log"));
        fake::set_var(&held, "COCKPIT_READONLY", "1");
        // no proc under it, so the walk asks the fake ps (#505)
        fake::set_var(&held, "COCKPIT_PROC_DIR", format!("{d}/proc"));
    }
    drop(held);
    fake::assert_claude_is_the_rigs(&dir);

    let ended = || {
        let ps = list_panes().unwrap();
        assert_eq!(ps.len(), 1, "the marked pane is listed");
        ps[0].ended
    };
    let reads = || std::fs::read_to_string(dir.join("reads")).map(|s| s.lines().count()).unwrap_or(0);
    // three fetches: the list unread; unread for the row but read for its command; read
    let (e1, r1) = (ended(), reads());
    let (e2, r2) = (ended(), reads());
    let (e3, r3) = (ended(), reads());
    assert_eq!([e1, e2, e3], [false; 3], "a row judged with the list unread was ended");
    let why = "each row reads the list, then its command reads it again while it is unread; \
               a list that answered is not read again";
    assert_eq!([r1, r2, r3], [2, 4, 5], "{why}");
    let log = std::fs::read_to_string(dir.join("log")).unwrap_or_default();
    let said = log.lines().filter(|l| l.contains("@cockpit_agents_glob could not be read")).count();
    assert_eq!(said, 1, "4 failed reads log one line: {log}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #1066: started by hand with a caller's COCKPIT_LOG kept, this binary's rig
/// refuses before a lookup can write a line there. The runner unsets it.
#[test]
fn a_kept_cockpit_log_is_refused() {
    let kept = [("COCKPIT_LOG", "/canary-1066/log")];
    let (code, said) = fake::run_by_hand("a_row_judged_with_the_agent_list_unread_is_not_ended", &kept);
    let refused = said.contains("the caller's state refused (#1066): COCKPIT_LOG set. ");
    assert_eq!((code, refused), (Some(101), true), "{said}");
}

/// #1066: started by hand with a caller's XDG_CACHE_HOME kept, this binary's rig
/// refuses before a lookup can read or write the agents cache there.
#[test]
fn a_kept_agents_cache_is_refused() {
    let kept = [("XDG_CACHE_HOME", "/canary-1066/cache")];
    let (code, said) = fake::run_by_hand("a_row_judged_with_the_agent_list_unread_is_not_ended", &kept);
    let refused = said.contains("the caller's state refused (#1066): XDG_CACHE_HOME set. ");
    assert_eq!((code, refused), (Some(101), true), "{said}");
}
