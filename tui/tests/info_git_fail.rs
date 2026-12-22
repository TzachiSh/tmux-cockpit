//! The info screen's root and base rows when a git read fails (#2572): the root reads as
//! tmux-review's `git_root` does, and a base read that fails is said, never taken for empty
//! output. Pane %1 is a shell on a stub tmux, and a stand-in git first on PATH fails the call a
//! row names and runs the real git for the rest. Each row's walk up ends at a ceiling at its
//! scratch folder or below, or at a `.git` inside that folder, so a `.git` above it changes no
//! row, and each row writes the environment under fake's lock.
mod fake;

use cockpit_tui::data::info::gather;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The root row of a repo git cannot read, as tmux-review words it.
fn unread(dir: &str) -> String {
    format!("git could not read the repo at {dir}")
}

/// The base row of a base read that failed.
const NO_BASE: &str = "git could not read the review base";

/// A scratch folder under cargo's own scratch dir, removed on drop.
fn scratch(tag: &str) -> fake::Scratch {
    let name = format!("info-git-fail-{tag}-{}", std::process::id());
    fake::Scratch::fresh(PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name))
}

fn git(dir: &Path, args: &[&str]) {
    let st = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@e", "-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status();
    assert!(st.unwrap().success(), "git {args:?}");
}

/// `s/name`, a repo on main with one commit.
fn repo(s: &Path, name: &str) -> PathBuf {
    let d = s.join(name);
    git(s, &["init", "-q", "-b", "main", d.to_str().unwrap()]);
    git(&d, &["commit", "-q", "--allow-empty", "-m", "main"]);
    d
}

/// `s/r` on branch topic, one commit past main: its base is "vs main".
fn topic(s: &Path) -> PathBuf {
    let d = repo(s, "r");
    git(&d, &["checkout", "-q", "-b", "topic"]);
    std::fs::write(d.join("f"), "a\n").unwrap();
    git(&d, &["add", "f"]);
    git(&d, &["commit", "-q", "-m", "topic"]);
    d
}

/// A git in `s/bin` that runs the sh line `then` for a call whose arguments, as ` $* `, match the
/// sh case pattern `pat`, and the real git otherwise. No core file is written when `then`
/// kills it.
fn stand_in(s: &Path, pat: &str, then: &str) {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let real = std::env::split_paths(&path).map(|p| p.join("git")).find(|p| p.is_file());
    let real = real.expect("a git on PATH");
    std::fs::create_dir_all(s.join("bin")).unwrap();
    let body = format!(
        "#!/bin/sh\nulimit -c 0\ncase \" $* \" in {pat}) {then} ;; esac\nexec '{}' \"$@\"\n",
        real.display()
    );
    fake::write_exec(&s.join("bin/git"), &body);
}

/// Pane %1, a shell in `dir`, on a stub tmux in `s` that answers info's own read alone, with
/// `s/bin` first on PATH and GIT_CEILING_DIRECTORIES `ceiling`: the environment to gather it in.
fn rig(s: &Path, dir: &Path, ceiling: &Path) -> Vec<(&'static str, OsString)> {
    let row = fake::info_row(&["%1", "w:0 win", "bash", dir.to_str().unwrap()]);
    std::fs::write(s.join("display"), row).unwrap();
    let sh = format!(
        "case \"$1\" in\ndisplay-message) case \"$5\" in *cockpit_tui_version*) cat '{}/display' ;; esac ;;\nesac\n",
        s.display()
    );
    fake::stub_tmux(&s.join("tmux"), &sh);
    vec![
        ("COCKPIT_TMUX", s.join("tmux").into()),
        ("PATH", fake::rig_path(&s.join("bin")).into()),
        ("HOME", s.join("home").into()),
        ("COCKPIT_READONLY", "1".into()),
        ("GIT_CEILING_DIRECTORIES", ceiling.into()),
    ]
}

/// The screen's root, base and review dir rows for pane %1 under `env`, set for the read alone.
fn rows(held: &fake::EnvHeld, env: &[(&'static str, OsString)]) -> Vec<(String, String)> {
    fake::checked_state_held(held);
    let was: Vec<_> = env.iter().map(|(k, _)| (*k, std::env::var_os(k))).collect();
    // SAFETY: every row of this binary writes the environment under the lock it holds
    unsafe {
        for (k, v) in env {
            fake::set_var(held, k, v);
        }
    }
    let x = gather("%1");
    // SAFETY: as above, the environment back as it was
    unsafe {
        for (k, v) in was {
            match v {
                Some(v) => fake::set_var(held, k, v),
                None => fake::remove_var(held, k),
            }
        }
    }
    let g = &cockpit_tui::theme::Theme::fixed().g;
    let r = cockpit_tui::info::rows(&x.unwrap(), g, 400);
    let kept = ["root", "base", "review dir"];
    r.into_iter().filter(|(k, _)| kept.contains(&k.as_str())).collect()
}

/// The value of each row named `k` in `r`.
fn of(r: &[(String, String)], k: &str) -> Vec<String> {
    r.iter().filter(|(n, _)| n == k).map(|(_, v)| v.clone()).collect()
}

fn root(v: &str) -> Vec<(String, String)> {
    vec![("root".to_string(), v.to_string())]
}

/// The rows of a pane in `s/r/sub`, a subdir of a repo, under a git that runs `then` for
/// `rev-parse --show-toplevel`.
fn sub_rows(held: &fake::EnvHeld, tag: &str, then: &str) -> (Vec<(String, String)>, String) {
    let s = scratch(tag);
    let sub = repo(&s, "r").join("sub");
    std::fs::create_dir(&sub).unwrap();
    stand_in(&s, "*\" --show-toplevel \"*", then);
    let r = rows(held, &rig(&s, &sub, &s));
    (r, sub.to_str().unwrap().to_string())
}

/// #2572: --show-toplevel's 128 inside a repo is a repo git refuses or cannot read: said, never
/// the folder as the root, and nothing past it is read: no base and no review dir.
#[test]
fn a_root_read_that_exits_128_inside_a_repo_is_said() {
    let held = fake::env_lock();
    let (r, sub) = sub_rows(&held, "root128", "exit 128");
    assert_eq!(r, root(&unread(&sub)));
}

/// #2572: a root read killed by a signal is no answer either.
#[test]
fn a_root_read_killed_by_a_signal_is_said() {
    let held = fake::env_lock();
    let (r, sub) = sub_rows(&held, "rootsegv", "kill -SEGV $$");
    assert_eq!(r, root(&unread(&sub)));
}

/// #2572, a green control: git's 128 with no `.git` below the ceiling is no repo, and the root
/// row is the folder itself, though a repo sits above the ceiling. #2660: a folder in no repo
/// has no base to read, so no base row.
#[test]
fn a_folder_under_a_ceiling_is_its_own_root() {
    let held = fake::env_lock();
    let s = scratch("ceiling");
    let x = repo(&s, "up").join("x");
    let plain = x.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let r = rows(&held, &rig(&s, &plain, &x));
    assert_eq!(of(&r, "root"), [plain.to_str().unwrap()]);
    assert_eq!(of(&r, "base"), Vec::<String>::new());
}

/// The rows of a pane in `s/up/x/plain`, where `s/up` is a repo, under a git that exits 128
/// for --show-toplevel, with GIT_CEILING_DIRECTORIES what `ceiling` makes of `s`: the walk up
/// alone decides the root row. The second value is the pane's folder.
fn ceiling_rows(held: &fake::EnvHeld, tag: &str, ceiling: impl FnOnce(&Path) -> String) -> (Vec<(String, String)>, String) {
    let s = scratch(tag);
    let plain = repo(&s, "up").join("x/plain");
    std::fs::create_dir_all(&plain).unwrap();
    stand_in(&s, "*\" --show-toplevel \"*", "exit 128");
    let c = ceiling(&s);
    let r = rows(held, &rig(&s, &plain, Path::new(&c)));
    (r, plain.to_str().unwrap().to_string())
}

/// #2660: a ceiling taken as written, after an empty entry, still stops the walk when it is
/// written with a trailing `/`: one trailing `/` comes off, as the shell's `${c%/}` takes it.
/// A resolved entry never ends in `/`, so only one taken as written reaches that strip. Kept
/// whole, the entry would match no folder, and the walk would go on to the `.git` in `up`.
#[test]
fn a_ceiling_written_with_a_trailing_slash_stops_the_walk() {
    let held = fake::env_lock();
    let (r, plain) = ceiling_rows(&held, "ceilslash", |s| {
        let x = std::fs::canonicalize(s.join("up/x")).unwrap();
        format!(":{}/", x.display())
    });
    assert_eq!(of(&r, "root"), [plain]);
}

/// #2660: a relative ceiling entry is dropped, as git's setup.c drops it, so the walk goes on
/// past `x` to the `.git` in `up`, and git's 128 there cannot tell. The entry climbs to `/`
/// from any folder up to 64 deep and then names `x`: kept and resolved, it would stop the
/// walk at `x`, and the folder would read as in no repo.
#[test]
fn a_relative_ceiling_entry_is_dropped() {
    let held = fake::env_lock();
    let (r, plain) = ceiling_rows(&held, "ceilrel", |s| {
        let x = std::fs::canonicalize(s.join("up/x")).unwrap();
        let x = x.to_str().unwrap().trim_start_matches('/');
        format!("{}{x}:{}", "../".repeat(64), s.display())
    });
    assert_eq!(r, root(&unread(&plain)));
}

/// #2660: after an empty entry git takes the later entries as written, so a ceiling named
/// through a symlink to `x` matches no folder on the walk, which goes on to the `.git` in
/// `up`, and git's 128 there cannot tell. Resolved, the symlink would stop the walk at `x`.
#[test]
fn a_symlinked_ceiling_after_an_empty_entry_is_taken_as_written() {
    let held = fake::env_lock();
    let (r, plain) = ceiling_rows(&held, "ceillit", |s| {
        let cl = s.join("cl");
        std::os::unix::fs::symlink(s.join("up/x"), &cl).unwrap();
        format!(":{}", cl.display())
    });
    assert_eq!(r, root(&unread(&plain)));
}

/// The rows of a pane in `s/up/sub`, where `s/up/.git` is what `dot_git` makes, under the
/// ceiling `s`: real git all through.
fn under_a_dot_git(held: &fake::EnvHeld, tag: &str, dot_git: impl FnOnce(&Path)) -> (Vec<(String, String)>, String) {
    let s = scratch(tag);
    let sub = s.join("up/sub");
    std::fs::create_dir_all(&sub).unwrap();
    dot_git(&s.join("up/.git"));
    let r = rows(held, &rig(&s, &sub, &s));
    (r, sub.to_str().unwrap().to_string())
}

/// #2572: a `.git` file git rejects (exit 128) is a repo it cannot read, not a folder in none.
#[test]
fn a_dot_git_file_git_rejects_is_said() {
    let held = fake::env_lock();
    let (r, sub) = under_a_dot_git(&held, "gitfile", |g| std::fs::write(g, "no gitdir here\n").unwrap());
    assert_eq!(r, root(&unread(&sub)));
}

/// #2572: a `.git` symlink that dangles counts on the walk, as the shell's `[ -L ]` does, though
/// git walks past it to the ceiling and says "not a git repository".
#[test]
fn a_dangling_dot_git_symlink_is_said() {
    let held = fake::env_lock();
    let (r, sub) = under_a_dot_git(&held, "gitlink", |g| {
        std::os::unix::fs::symlink(g.with_file_name("nowhere"), g).unwrap()
    });
    assert_eq!(r, root(&unread(&sub)));
}

/// #2572, a green control: a bare repo has no work tree, and git's 128 with no `.git` on the walk
/// is no repo: the folder itself, with no base row (#2660).
#[test]
fn a_bare_repo_is_its_own_root() {
    let held = fake::env_lock();
    let s = scratch("bare");
    let b = s.join("b.git");
    git(&s, &["init", "-q", "--bare", b.to_str().unwrap()]);
    let r = rows(&held, &rig(&s, &b, &s));
    assert_eq!(of(&r, "root"), [b.to_str().unwrap()]);
    assert_eq!(of(&r, "base"), Vec::<String>::new());
}

/// #2572: inside a repo's `.git` git exits 128, and the `.git` on the walk makes it a repo it
/// cannot read.
#[test]
fn inside_a_dot_git_is_said() {
    let held = fake::env_lock();
    let s = scratch("indotgit");
    let g = repo(&s, "r").join(".git");
    let r = rows(&held, &rig(&s, &g, &s));
    assert_eq!(r, root(&unread(g.to_str().unwrap())));
}

/// #2572: a work dir that is gone does not resolve, so git's 128 there cannot tell.
#[test]
fn a_gone_work_dir_is_said() {
    let held = fake::env_lock();
    let s = scratch("gone");
    let gone = s.join("gone");
    let r = rows(&held, &rig(&s, &gone, &s));
    assert_eq!(r, root(&unread(gone.to_str().unwrap())));
}

/// #2660: a work dir with no search permission (mode 0600) cannot be entered, as the shell's
/// `cd -P` cannot, so git's 128 there cannot tell, though no `.git` sits below the ceiling.
#[test]
fn a_work_dir_that_cannot_be_searched_is_said() {
    let held = fake::env_lock();
    let s = scratch("nosearch");
    let shut = s.join("shut");
    std::fs::create_dir(&shut).unwrap();
    stand_in(&s, "*\" --show-toplevel \"*", "exit 128");
    let env = rig(&s, &shut, &s);
    let Some(_shut) = fake::Shut::at(&shut, 0o600) else {
        eprintln!("root searches every folder -- skipping");
        return;
    };
    let r = rows(&held, &env);
    assert_eq!(r, root(&unread(shut.to_str().unwrap())));
}

/// The base rows of a pane in `d`, a repo in `s`, under a git that runs `then` for a call
/// matching `pat`.
fn base_rows(held: &fake::EnvHeld, s: &Path, d: &Path, pat: &str, then: &str) -> Vec<String> {
    stand_in(s, pat, then);
    of(&rows(held, &rig(s, d, s)), "base")
}

/// #2572: a branch read that fails is no base, never the HEAD checkpoint's name.
#[test]
fn a_failed_branch_read_says_the_base() {
    let held = fake::env_lock();
    let s = scratch("abbrev");
    let d = topic(&s);
    assert_eq!(base_rows(&held, &s, &d, "*\" --abbrev-ref \"*", "exit 128"), [NO_BASE]);
}

/// #2572: a for-each-ref that fails is no base, never "uncommitted".
#[test]
fn a_failed_ref_read_says_the_base() {
    let held = fake::env_lock();
    let s = scratch("fer128");
    let d = topic(&s);
    assert_eq!(base_rows(&held, &s, &d, "*\" for-each-ref \"*", "exit 128"), [NO_BASE]);
}

/// #2572: a for-each-ref killed by a signal is no base either.
#[test]
fn a_killed_ref_read_says_the_base() {
    let held = fake::env_lock();
    let s = scratch("fersegv");
    let d = topic(&s);
    assert_eq!(base_rows(&held, &s, &d, "*\" for-each-ref \"*", "kill -SEGV $$"), [NO_BASE]);
}

/// #2572: a merge-base that fails is no base, never "uncommitted".
#[test]
fn a_failed_merge_base_says_the_base() {
    let held = fake::env_lock();
    let s = scratch("mb128");
    let d = topic(&s);
    assert_eq!(base_rows(&held, &s, &d, "*\" merge-base \"*", "exit 128"), [NO_BASE]);
}

/// #2572: on a detached HEAD the base reads HEAD's sha; a read that fails is no base.
#[test]
fn a_failed_head_sha_read_says_the_base() {
    let held = fake::env_lock();
    let s = scratch("headsha");
    let d = topic(&s);
    git(&d, &["checkout", "-q", "--detach"]);
    assert_eq!(base_rows(&held, &s, &d, "*\" rev-parse HEAD \"", "exit 128"), [NO_BASE]);
}

/// #2572, a green control: merge-base's exit 1, two histories with no merge base, is an answer:
/// the base is uncommitted.
#[test]
fn no_merge_base_is_uncommitted() {
    let held = fake::env_lock();
    let s = scratch("tworoots");
    let d = repo(&s, "r");
    git(&d, &["checkout", "-q", "--orphan", "other"]);
    git(&d, &["commit", "-q", "--allow-empty", "-m", "other"]);
    assert_eq!(base_rows(&held, &s, &d, "*\" no-such-call \"*", "exit 0"), ["uncommitted  (HEAD)"]);
}

/// #2572: `info --text` prints the same failed base row.
#[test]
fn info_text_says_a_failed_base_read() {
    let held = fake::env_lock();
    let s = scratch("text");
    let d = topic(&s);
    stand_in(&s, "*\" for-each-ref \"*", "exit 128");
    let env = rig(&s, &d, &s);
    fake::checked_state_held(&held);
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["info", "--text", "%1"])
        .envs(env.iter().cloned())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let base: Vec<&str> = text.lines().filter(|l| l.starts_with("base ")).collect();
    assert!(base.len() == 1 && base[0].ends_with(NO_BASE), "{text}");
}
