//! A fetch is one `tmux list-panes`: `@cockpit_dir` rides on it, so the git
//! facts no longer fork a second `list-panes -a` per tick. Its own test binary,
//! as `forks.rs` is: `list_panes` keeps thread-local caches and reads the env.
mod fake;

use cockpit_tui::data::{Field, list_panes};
use fake::write_exec;

#[test]
fn one_fetch_is_one_tmux_call_and_cockpit_dir_comes_off_it() {
    // first, before the rig's folder: the runner unset the caller's
    // agents cache and state folder, which a lookup uses (#1066)
    fake::checked_state();
    let dir = std::env::temp_dir().join(format!("cockpit-tui-forks-dirs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::create_dir_all(dir.join("wt")).unwrap();
    let d = dir.display().to_string();
    // %1 names a tree that exists, %2 one that does not
    let row = |id: &str, cwd: &str, opt: &str| {
        fake::board_row_at(&[
            (Field::Id, id),
            (Field::Wher, "w:0"),
            (Field::Name, "win"),
            (Field::Cmd, "claude"),
            (Field::State, "running"),
            (Field::Title, "-"),
            (Field::Msg, "-"),
            (Field::Sess, "s1"),
            (Field::Path, cwd),
            (Field::Pid, "100"),
            (Field::Review, "-"),
            (Field::Queued, "-"),
            (Field::Win, "@1"),
            (Field::Dir, opt),
        ])
    };
    let wt = format!("{d}/wt");
    let rows = [row("%1", "/main/one", &wt), row("%2", "/main/two", "/no/such/tree")].join("\n");
    std::fs::write(dir.join("rows"), rows + "\n").unwrap();
    fake::stub_tmux(
        &dir.join("bin/tmux"),
        &format!(
            "{}echo \"$1\" >> {d}/tmux\ncase \"$1\" in list-panes) listed \"$@\" < {d}/rows ;; esac\n",
            fake::LISTED
        ),
    );
    // records the tree each probe ran in: `git -C <dir> ...`
    write_exec(&dir.join("bin/git"), &format!("#!/bin/sh\necho \"$2\" >> {d}/git\nexit 1\n"));
    write_exec(&dir.join("bin/ps"), "#!/bin/sh\n");
    let path = fake::rig_path(&dir.join("bin"));
    let held = fake::env_lock();
    // SAFETY: the one test of this binary that writes the env. The other reads it only
    // in its spawn, which std orders with these writes (fake::run_by_hand).
    unsafe {
        fake::set_var(&held, "PATH", path);
        fake::set_var(&held, "COCKPIT_TMUX", format!("{d}/bin/tmux"));
        fake::set_var(&held, "HOME", &d);
        fake::set_var(&held, "COCKPIT_READONLY", "1");
        // #505: no proc under it, so the walk asks the fake ps, not the live pid of the same number
        fake::set_var(&held, "COCKPIT_PROC_DIR", format!("{d}/proc"));
    }
    drop(held);
    fake::assert_claude_is_the_rigs(&dir);

    assert_eq!(list_panes().unwrap().len(), 2);
    assert_eq!(list_panes().unwrap().len(), 2);

    // #301 reads the agent list for every row, so the first fetch also makes the thread's one
    // `show-option`; the accounts are folders, which no tmux call reads (#1814); every fetch after
    // is one call
    let calls = std::fs::read_to_string(dir.join("tmux")).unwrap_or_default();
    assert_eq!(calls, "list-panes\nshow-option\nlist-panes\n", "one tmux call per fetch");
    let mut trees: Vec<String> = std::fs::read_to_string(dir.join("git"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    trees.sort();
    let mut want = vec![wt, "/main/two".to_string()];
    want.sort();
    assert_eq!(trees, want, "@cockpit_dir when it is a directory, else the cwd");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #1066: started by hand with a caller's XDG_CACHE_HOME kept, this binary's rig
/// refuses before a lookup can read or write the agents cache there.
#[test]
fn a_kept_agents_cache_is_refused() {
    let kept = [("XDG_CACHE_HOME", "/canary-1066/cache")];
    let (code, said) = fake::run_by_hand("one_fetch_is_one_tmux_call_and_cockpit_dir_comes_off_it", &kept);
    let refused = said.contains("the caller's state refused (#1066): XDG_CACHE_HOME set. ");
    assert_eq!((code, refused), (Some(101), true), "{said}");
}
