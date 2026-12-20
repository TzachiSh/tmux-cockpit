//! The branch popup's reads when git fails (#2582): each takes as an answer only the exits its
//! command gives one, and says any other in git's words, never reading it as empty output. A
//! stand-in git first on PATH answers one subcommand as a test asks and runs the real git for the
//! rest. Each test writes PATH under the lock.
mod fake;

use cockpit_tui::data::branches::{self, Branch};
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let mut c = Command::new("git");
    c.arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@e", "-c", "commit.gpgsign=false"])
        .args(args);
    assert!(c.status().unwrap().success(), "git {args:?}");
}

/// A scratch folder with a repo `r` on main, one commit and a branch conf, and a PATH whose
/// git, for an argument equal to `word`, runs `then` in sh and exits with its status.
struct Stand {
    root: fake::Scratch,
    path: OsString,
}

impl Stand {
    fn new(tag: &str, word: &str, then: &str) -> Stand {
        let root = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-branch-exit-{tag}-{}", std::process::id())));
        let d = root.join("r");
        git(&root, &["init", "-q", "-b", "main", d.to_str().unwrap()]);
        git(&d, &["commit", "-q", "--allow-empty", "-m", "main"]);
        git(&d, &["branch", "conf"]);
        let path = std::env::var_os("PATH").unwrap_or_default();
        let real = std::env::split_paths(&path).map(|p| p.join("git")).find(|g| g.is_file());
        let real = real.expect("git on PATH");
        let bin = root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let body = format!(
            "#!/bin/sh\nfor a; do [ \"$a\" = {word} ] && {{ {then}; }}; done\nexec '{}' \"$@\"\n",
            real.display()
        );
        fake::write_exec(&bin.join("git"), &body);
        let first = std::iter::once(bin).chain(std::env::split_paths(&path));
        let path = std::env::join_paths(first).unwrap();
        Stand { root, path }
    }

    fn repo(&self) -> String {
        self.root.join("r").to_str().unwrap().to_string()
    }

    /// `f` with PATH set to `path`, under the lock `held` holds.
    fn under<T>(held: &fake::EnvHeld, path: &std::ffi::OsStr, f: impl FnOnce() -> T) -> T {
        let was = std::env::var_os("PATH").unwrap_or_default();
        // SAFETY: every test of this binary writes PATH under the lock it holds
        unsafe { fake::set_var(held, "PATH", path) };
        let got = f();
        unsafe { fake::set_var(held, "PATH", &was) };
        got
    }

    fn with<T>(&self, held: &fake::EnvHeld, f: impl FnOnce(&str) -> T) -> T {
        let dir = self.repo();
        Stand::under(held, &self.path, || f(&dir))
    }
}

/// #2582: a repo git refuses (dubious ownership, exit 128) is said in git's words, not read as no
/// repository.
#[test]
fn is_repo_says_a_refusal_that_is_not_no_repository() {
    let held = fake::env_lock();
    let s = Stand::new(
        "refused",
        "rev-parse",
        "echo \"fatal: detected dubious ownership in repository at '/x'\" >&2; exit 128",
    );
    let got = s.with(&held, branches::is_repo);
    assert_eq!(got, Err("fatal: detected dubious ownership in repository at '/x'".to_string()));
}

/// #2582: a folder in no repository is still no repository: git says so, exit 128.
#[test]
fn is_repo_reads_git_s_no_repository_as_false() {
    let _held = fake::env_lock();
    let d = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-branch-exit-norepo-{}", std::process::id())));
    assert_eq!(branches::is_repo(d.to_str().unwrap()), Ok(false));
}

/// #2582: a git that cannot start is said, not read as no repository.
#[test]
fn is_repo_says_a_git_that_cannot_start() {
    let held = fake::env_lock();
    let s = Stand::new("nogit", "-", "exit 0");
    let empty = s.root.join("empty");
    std::fs::create_dir(&empty).unwrap();
    let dir = s.repo();
    let got = Stand::under(&held, empty.as_os_str(), || branches::is_repo(&dir));
    assert!(matches!(&got, Err(e) if !e.is_empty()), "{got:?}");
}

/// #2582: a branch list whose for-each-ref fails is said, not an empty list.
#[test]
fn list_says_a_failed_for_each_ref() {
    let held = fake::env_lock();
    let s = Stand::new("refs", "for-each-ref", "echo 'fatal: refs are broken' >&2; exit 128");
    let got = s.with(&held, branches::list).map(|bs| bs.len());
    assert_eq!(got, Err("fatal: refs are broken".to_string()));
}

/// #2582: goto's worktree list, failing in both forms, is said, not an empty list.
#[test]
fn worktree_paths_says_a_failed_worktree_list() {
    let held = fake::env_lock();
    let s = Stand::new("wt", "worktree", "echo 'fatal: worktrees are broken' >&2; exit 128");
    let got = s.with(&held, branches::worktree_paths);
    assert_eq!(got, Err("fatal: worktrees are broken".to_string()));
}

/// #2582 keeps the old-git path as it was: a `worktree list -z` that exits non-zero, as git
/// before 2.36 does, falls to the plain listing.
#[test]
fn worktree_paths_falls_to_the_plain_list_when_z_is_refused() {
    let held = fake::env_lock();
    let s = Stand::new("oldz", "-z", "echo 'error: unknown switch' >&2; exit 129");
    let dir = std::fs::canonicalize(s.repo()).unwrap().to_str().unwrap().to_string();
    let got = s.with(&held, branches::worktree_paths);
    assert_eq!(got, Ok(vec![dir]));
}

/// #2582: a name check killed by a signal is said, not read as an invalid name.
#[test]
fn valid_name_says_a_check_that_did_not_exit() {
    let held = fake::env_lock();
    let s = Stand::new("killed", "check-ref-format", "kill -KILL $$");
    let got = s.with(&held, |d| branches::valid_name(d, "fresh"));
    assert_eq!(got, Err("git was killed by signal 9".to_string()));
}

/// #2582: a name check that dies with another line than git's bad-name one is said, not read as
/// an invalid name.
#[test]
fn valid_name_says_a_failure_that_is_not_a_bad_name() {
    let held = fake::env_lock();
    let s = Stand::new("refail", "check-ref-format", "echo 'fatal: unable to read config' >&2; exit 128");
    let got = s.with(&held, |d| branches::valid_name(d, "fresh"));
    assert_eq!(got, Err("fatal: unable to read config".to_string()));
}

/// #2582: a worktree list -z that did not exit is said, not taken for an old git's refusal.
#[test]
fn worktree_paths_says_a_z_list_that_did_not_exit() {
    let held = fake::env_lock();
    let s = Stand::new("zkilled", "-z", "kill -KILL $$");
    let got = s.with(&held, branches::worktree_paths);
    assert_eq!(got, Err("git was killed by signal 9".to_string()));
}

/// #2582: symbolic-ref's quiet exit 1 is a detached HEAD, "" as before.
#[test]
fn current_reads_exit_1_as_detached() {
    let held = fake::env_lock();
    let s = Stand::new("detached", "symbolic-ref", "exit 1");
    assert_eq!(s.with(&held, branches::current), Ok(String::new()));
}

/// #2582: any other failed symbolic-ref is said, not read as a detached HEAD.
#[test]
fn current_says_any_other_failure() {
    let held = fake::env_lock();
    let s = Stand::new("headbad", "symbolic-ref", "echo 'fatal: HEAD is broken' >&2; exit 128");
    assert_eq!(s.with(&held, branches::current), Err("fatal: HEAD is broken".to_string()));
}

/// #2582: a folder in no repository has no branch: said, not "".
#[test]
fn current_says_no_repository() {
    let _held = fake::env_lock();
    let d = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-branch-exit-nocur-{}", std::process::id())));
    let dir = d.to_str().unwrap().to_string();
    assert_eq!(branches::current(&dir), Err(format!("{dir} is in no git repository")));
}

/// #2582: a graph whose git log fails gives git's words as its text, not an empty graph.
#[test]
fn graph_says_a_failed_log() {
    let held = fake::env_lock();
    let s = Stand::new("log", "log", "echo 'fatal: bad revision' >&2; exit 128");
    let conf = Branch {
        name: "conf".to_string(),
        remote: false,
        age: String::new(),
        current: false,
        elsewhere: None,
    };
    assert_eq!(s.with(&held, |d| branches::graph(d, &conf)), Err("fatal: bad revision".to_string()));
}
