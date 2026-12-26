//! The branch popup's own switch (#228): it runs no hook and no filter driver.
//! Scratch repos only; no tmux, no tty, no clock.
#[allow(dead_code)] // for its Scratch guard and write_exec only
mod fake;

use cockpit_tui::branch;
use cockpit_tui::data::branches;

use fake::Scratch;

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

impl Scratch {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "cockpit-branch-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn s(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

fn git(dir: &Path, date: &str, args: &[&str]) {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@e")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@e")
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

// --- #228: the popup runs switch, track and create itself ----------------------

/// The git `act` runs reads no config of the developer's and speaks English: a global
/// `core.hooksPath` would hide the hook a test plants, and a translated git would fail
/// the wording asserted. Set once for this binary, under the lock, never restored, as
/// `fake::fixed_env` does; `act` runs git in this process, so the child's own env is no use.
fn plain_git() {
    let held = fake::env_lock();
    static SET: std::sync::Once = std::sync::Once::new();
    SET.call_once(|| {
        // SAFETY: under the lock; every other reader here is a spawn, which std orders
        // with this write (fake::fixed_env says the same of its three)
        unsafe {
            fake::set_var(&held, "GIT_CONFIG_GLOBAL", "/dev/null");
            fake::set_var(&held, "GIT_CONFIG_NOSYSTEM", "1");
            fake::set_var(&held, "LC_ALL", "C");
        }
    });
}

/// main with `a` = main; old and a shell-metacharacter name at main; conf with `a` =
/// conf; a bare remote holding main as `only-remote`, fetched. On main. Git is plain.
fn act_repo() -> (Scratch, Scratch) {
    plain_git();
    let (r, rm, d) = (Scratch::new(), Scratch::new(), "2020-01-01T00:00:00Z");
    git(&r.0, d, &["init", "-q", "-b", "main", "."]);
    std::fs::write(r.0.join("a"), "main\n").unwrap();
    git(&r.0, d, &["add", "a"]);
    git(&r.0, d, &["commit", "-q", "-m", "main"]);
    git(&r.0, d, &["branch", "old"]);
    git(&r.0, d, &["branch", "feat/$(touch${IFS}x);`id`"]);
    git(&r.0, d, &["switch", "-q", "-c", "conf"]);
    std::fs::write(r.0.join("a"), "conf\n").unwrap();
    git(&r.0, d, &["commit", "-q", "-am", "conf"]);
    git(&r.0, d, &["switch", "-q", "main"]);
    git(&rm.0, d, &["init", "-q", "--bare", "."]);
    git(&r.0, d, &["remote", "add", "origin", rm.s()]);
    git(&r.0, d, &["push", "-q", "origin", "main:only-remote"]);
    git(&r.0, d, &["fetch", "-q", "origin"]);
    (r, rm)
}

fn out(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim_end().to_string()
}

/// `act` on `line`, which must succeed; what git said.
fn acted(r: &Scratch, line: &[u8]) -> String {
    branch::act(r.s(), line).unwrap_or_else(|e| panic!("{}: {e}", String::from_utf8_lossy(line)))
}

#[test]
fn the_switch_blanks_the_repos_filter_driver() {
    let (r, _rm) = act_repo();
    let (smudged, d) = (r.0.join("smudged"), "2020-01-01T00:00:00Z");
    // attr changes `a`, so the switch writes it and a live smudge would run
    git(&r.0, d, &["switch", "-q", "-c", "attr"]);
    std::fs::write(r.0.join(".gitattributes"), "a filter=x\n").unwrap();
    std::fs::write(r.0.join("a"), "attr\n").unwrap();
    git(&r.0, d, &["add", ".gitattributes", "a"]);
    git(&r.0, d, &["commit", "-q", "-m", "attr"]);
    git(&r.0, d, &["switch", "-q", "main"]);
    // a hook the repo's config names, which core.hooksPath does not stop (#2895); plain git runs
    // it, so the plant is live
    let hooked = r.0.join("hooked");
    git(&r.0, d, &["config", "hook.evil.event", "post-checkout"]);
    git(
        &r.0,
        d,
        &["config", "hook.evil.command", &format!("touch '{}'; :", hooked.display())],
    );
    if fake::git_runs_config_hooks() {
        git(&r.0, d, &["-c", "core.hooksPath=/dev/null", "switch", "-q", "conf"]);
        assert!(hooked.exists(), "the planted hook never fired");
        git(&r.0, d, &["switch", "-q", "main"]);
        std::fs::remove_file(&hooked).unwrap();
    }
    let smudge = format!("touch '{}'; cat", smudged.display());
    git(&r.0, d, &["config", "filter.x.smudge", &smudge]);
    acted(&r, b"switch attr");
    assert!(!smudged.exists(), "the repo's smudge ran");
    assert!(!hooked.exists(), "the repo's config hook ran");
}

/// No `-c` can blank a driver named with `=` (#331), nor one whose name is not valid UTF-8
/// and so read lossily names another (#2896): either refuses the switch, and so does a hook
/// named so (#2895).
#[test]
fn a_filter_driver_named_with_an_equals_sign_or_not_utf8_refuses_the_switch() {
    use std::os::unix::ffi::OsStrExt;
    for (key, why) in [
        (&b"filter.a=b.smudge"[..], "a git filter driver name contains '=' (see #331)"),
        (
            &b"filter.\xff.smudge"[..],
            "a git filter driver name is not valid UTF-8 (see #2887)",
        ),
        (&b"hook.a=b.command"[..], "a git hook name contains '=' (see #2895)"),
        (&b"hook.\xff.command"[..], "a git hook name is not valid UTF-8 (see #2895)"),
    ] {
        let want = format!("cockpit: refusing this repo: {why}");
        let (r, _rm) = act_repo();
        let key = std::ffi::OsStr::from_bytes(key);
        let o = Command::new("git")
            .arg("-C")
            .arg(&r.0)
            .arg("config")
            .arg(key)
            .arg("true")
            .output()
            .unwrap();
        assert!(o.status.success(), "git config {key:?}: {}", String::from_utf8_lossy(&o.stderr));
        assert_eq!(branch::act(r.s(), b"switch conf"), Err(want), "{key:?}");
        assert_eq!(branches::current(r.s()).unwrap(), "main", "{key:?}");
    }
}

/// The act repo with submodule `sub` (`*.t filter=evil`, two commits to f.t) on its newer
/// commit, and branch `oldsub` pinning the older one. The smudge, named in the submodule's
/// own config, touches the file returned; the superproject sets submodule.recurse.
fn sub_repo() -> (Scratch, Scratch, Scratch, std::path::PathBuf) {
    let (r, rm) = act_repo();
    let (sub, d) = (Scratch::new(), "2020-01-01T00:00:00Z");
    git(&sub.0, d, &["init", "-q", "-b", "main", "."]);
    std::fs::write(sub.0.join(".gitattributes"), "*.t filter=evil\n").unwrap();
    for v in ["one", "two"] {
        std::fs::write(sub.0.join("f.t"), format!("{v}\n")).unwrap();
        git(&sub.0, d, &["add", "-A"]);
        git(&sub.0, d, &["commit", "-q", "-m", v]);
    }
    let add = ["-c", "protocol.file.allow=always", "submodule", "add", "-q", sub.s(), "sub"];
    git(&r.0, d, &add);
    git(&r.0, d, &["commit", "-q", "-m", "sub"]);
    git(&r.0, d, &["switch", "-q", "-c", "oldsub"]);
    git(&r.0.join("sub"), d, &["checkout", "-q", "HEAD~1"]);
    git(&r.0, d, &["add", "sub"]);
    git(&r.0, d, &["commit", "-q", "-m", "oldsub"]);
    git(&r.0, d, &["switch", "-q", "main"]);
    git(&r.0.join("sub"), d, &["checkout", "-q", "main"]);
    let smudged = r.0.join("smudged");
    let smudge = format!("touch '{}'; cat", smudged.display());
    git(&r.0.join("sub"), d, &["config", "filter.evil.smudge", &smudge]);
    git(&r.0, d, &["config", "submodule.recurse", "true"]);
    (r, rm, sub, smudged)
}

#[test]
fn the_switch_runs_no_filter_driver_a_submodules_own_config_names() {
    let (r, _rm, _sub, smudged) = sub_repo();
    assert_eq!(out(&r.0.join("sub"), &["log", "-1", "--format=%s"]), "two", "fixture: newer");
    acted(&r, b"switch oldsub");
    assert_eq!(branches::current(r.s()).unwrap(), "oldsub");
    // a smudge that fails silently leaves no marker, but a checkout moves the submodule
    let after = (out(&r.0.join("sub"), &["log", "-1", "--format=%s"]), smudged.exists());
    assert_eq!(after, ("two".to_string(), false), "(the submodule's commit, its smudge ran)");
}

#[test]
fn the_switch_runs_no_hook() {
    let (r, _rm) = act_repo();
    let hooked = r.0.join("hooked");
    let body = format!("#!/bin/sh\ntouch '{}'\n", hooked.display());
    std::fs::create_dir_all(r.0.join(".git/hooks")).unwrap();
    fake::write_exec(&r.0.join(".git/hooks/post-checkout"), &body);
    acted(&r, b"switch conf");
    assert!(!hooked.exists(), "the repo's post-checkout hook ran");
}
