//! #2467: the board asks git for a reftable repo's branch with the git dir named, so
//! safe.bareRepository=explicit refuses no linked worktree of a bare repo. Its own binary, as
//! the setting goes in the environment, which every row of a binary shares.
mod fake;

use cockpit_tui::data::git_facts;
use std::path::{Path, PathBuf};
use std::process::Command;

/// git in `dir` on no user config and no setting from the environment: true when it exits 0.
fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_CONFIG_COUNT")
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn a_bare_reftable_repos_worktree_reads_its_branch_under_explicit_bare_repos() {
    let d = fake::Scratch::fresh(PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("fleet-bare-{}", std::process::id())));
    if !git(&d, &["init", "-q", "-b", "main", "--ref-format=reftable", "r"]) {
        eprintln!("SKIP: this git cannot make a reftable repo (git init --ref-format=reftable)");
        return;
    }
    let made = git(&d.join("r"), &["commit", "-q", "--allow-empty", "-m", "i"])
        && git(&d, &["clone", "-q", "--bare", "--ref-format=reftable", "r", "b.git"])
        && git(&d.join("b.git"), &["worktree", "add", "-q", "../bw", "main"]);
    assert!(made, "the bare repo and its worktree");
    let held = fake::env_lock();
    // SAFETY: this binary's one row writes the environment, under the lock it holds
    unsafe {
        for (k, v) in [
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "safe.bareRepository"),
            ("GIT_CONFIG_VALUE_0", "explicit"),
        ] {
            fake::set_var(&held, k, v);
        }
    }
    let (loc, _, _) = git_facts(&d.join("bw").display().to_string());
    assert_eq!(loc, "b⑂main · wt bw");
}
