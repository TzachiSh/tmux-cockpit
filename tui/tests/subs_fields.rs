//! `@cockpit_subs` and `@cockpit_transcript` ride on the one `list-panes` (#313): Field::Subs is
//! the hook's running count, Field::Transcript names the session whose `subagents/` dir fills
//! `Pane.subs`. Its own test binary, as `forks_dirs.rs` is: `list_panes` keeps thread-local
//! caches and reads the env.
mod fake;

use cockpit_tui::data::{Field, Pane, list_panes};
use fake::write_exec;
use std::path::Path;

fn sub(dir: &Path, id: &str, desc: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let m = format!(r#"{{"agentType":"Explore","description":"{desc}"}}"#);
    std::fs::write(dir.join(format!("agent-{id}.meta.json")), m).unwrap();
}

fn descs(p: &Pane) -> Vec<String> {
    p.subs.iter().map(|s| s.desc.clone()).collect()
}

/// Removes the fixture when the test ends, pass or fail.
struct Gone(std::path::PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn field_14_is_the_count_and_the_subagents_dir_follows_the_transcript_then_the_session() {
    // first, before the rig's folder: the runner unset the caller's
    // agents cache and state folder, which a lookup uses (#1066)
    fake::checked_state();
    let dir = std::env::temp_dir().join(format!("cockpit-tui-subs-fields-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _gone = Gone(dir.clone());
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let d = dir.display().to_string();
    let pj = dir.join(".claude/projects");
    // %1 the transcript option; %2 no transcript, by session; %3 a count that is no
    // number; %4 a transcript outside the tree, so by session; %5 a session id that climbs.
    sub(&pj.join("-p/s1/subagents"), "a", "by transcript");
    std::fs::write(pj.join("-p/s1.jsonl"), "").unwrap();
    sub(&pj.join("-w-two/s2/subagents"), "a", "two");
    sub(&pj.join("-w-two/s2/subagents"), "b", "two more");
    sub(&dir.join("out/s4/subagents"), "a", "outside");
    std::fs::write(dir.join("out/s4.jsonl"), "").unwrap();
    sub(&pj.join("-w-four/s4/subagents"), "a", "by session");
    std::fs::create_dir_all(pj.join("-w-five")).unwrap();
    sub(&pj.join("x/subagents"), "a", "climbed");
    let row = |id: &str, sess: &str, cwd: &str, tail: &[(Field, &str)]| {
        let mut f = vec![
            (Field::Id, id),
            (Field::Wher, "w:0"),
            (Field::Name, "win"),
            (Field::Cmd, "claude"),
            (Field::State, "running"),
            (Field::Title, "-"),
            (Field::Msg, "-"),
            (Field::Sess, sess),
            (Field::Path, cwd),
            (Field::Pid, "100"),
            (Field::Review, "-"),
            (Field::Queued, "-"),
            (Field::Win, "@1"),
        ];
        f.extend_from_slice(tail);
        fake::board_row_at(&f)
    };
    let t1 = pj.join("-p/s1.jsonl").display().to_string();
    let t4 = dir.join("out/s4.jsonl").display().to_string();
    let rows = [
        row(
            "%1",
            "s1",
            "/w/one",
            &[(Field::Dir, ""), (Field::Subs, "3"), (Field::Transcript, t1.as_str())],
        ),
        row("%2", "s2", "/w/two", &[]),
        row("%3", "s3", "/w/three", &[(Field::Dir, ""), (Field::Subs, "x")]),
        row(
            "%4",
            "s4",
            "/w/four",
            &[(Field::Dir, ""), (Field::Subs, "1"), (Field::Transcript, t4.as_str())],
        ),
        row(
            "%5",
            "../x",
            "/w/five",
            &[(Field::Dir, ""), (Field::Subs, ""), (Field::Transcript, "")],
        ),
    ]
    .join("\n");
    std::fs::write(dir.join("rows"), rows + "\n").unwrap();
    fake::stub_tmux(
        &dir.join("bin/tmux"),
        &format!("{}case \"$1\" in list-panes) listed \"$@\" < {d}/rows ;; esac\n", fake::LISTED),
    );
    write_exec(&dir.join("bin/git"), "#!/bin/sh\nexit 1\n");
    write_exec(&dir.join("bin/ps"), "#!/bin/sh\n");
    let path = fake::rig_path(&dir.join("bin"));
    let held = fake::env_lock();
    // SAFETY: the one test of this binary that writes the env. The other reads it only
    // in its spawn, which std orders with these writes (fake::run_by_hand).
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

    let mut ps = list_panes().unwrap();
    ps.sort_by(|a, b| a.id.cmp(&b.id));
    let of = |p: &Pane| (p.id.clone(), p.subs_n, descs(p));
    let got: Vec<(String, u32, Vec<String>)> = ps.iter().map(of).collect();
    let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let want = vec![
        ("%1".to_string(), 3, v(&["by transcript"])),
        ("%2".to_string(), 0, v(&["two", "two more"])),
        ("%3".to_string(), 0, v(&[])),
        ("%4".to_string(), 1, v(&["by session"])),
        ("%5".to_string(), 0, v(&[])),
    ];
    assert_eq!(got, want);
}

/// #1066: started by hand with a caller's XDG_CACHE_HOME kept, this binary's rig
/// refuses before a lookup can read or write the agents cache there.
#[test]
fn a_kept_agents_cache_is_refused() {
    let kept = [("XDG_CACHE_HOME", "/canary-1066/cache")];
    let (code, said) = fake::run_by_hand(
        "field_14_is_the_count_and_the_subagents_dir_follows_the_transcript_then_the_session",
        &kept,
    );
    let refused = said.contains("the caller's state refused (#1066): XDG_CACHE_HOME set. ");
    assert_eq!((code, refused), (Some(101), true), "{said}");
}

/// #1066: started by hand with a caller's XDG_STATE_HOME kept, this binary's rig
/// refuses before it can read the hooks' subagent log there.
#[test]
fn a_kept_state_folder_is_refused() {
    let kept = [("XDG_STATE_HOME", "/canary-1066/state")];
    let (code, said) = fake::run_by_hand(
        "field_14_is_the_count_and_the_subagents_dir_follows_the_transcript_then_the_session",
        &kept,
    );
    let refused = said.contains("the caller's state refused (#1066): XDG_STATE_HOME set. ");
    assert_eq!((code, refused), (Some(101), true), "{said}");
}
