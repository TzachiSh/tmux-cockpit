//! The branch popup (#246): what git is asked, which key gives which action
//! line, what the popup's own switch, track and create do (#228), and goldens at
//! 40/60/80/120 and the floor. Scratch repos only; no tmux, no tty, no clock --
//! commit dates are fixed and goldens use literal ages.
//!
//! COCKPIT_BLESS=1 cargo test  rewrites the goldens.
#[allow(dead_code)] // for its Scratch guard and write_exec only
mod fake;

use cockpit_tui::branch::{self, Ui};
use cockpit_tui::data::branches::{self, Branch};
use cockpit_tui::pick::Outcome;
use cockpit_tui::theme::Theme;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use fake::Scratch;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

fn golden(name: &str, got: &str) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");
    let path = format!("{dir}/{name}.txt");
    if std::env::var("COCKPIT_BLESS").as_deref() == Ok("1") {
        std::fs::write(&path, got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing golden {path}; run COCKPIT_BLESS=1 cargo test"));
    assert_eq!(want, got, "\n{name} changed:\n--- want ---\n{want}\n--- got ---\n{got}");
}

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

/// main (newest) and, older, old, held and a shell-metacharacter name; a bare remote holding
/// main and `only-remote`, fetched; a linked worktree on `held`.
fn repo() -> (Scratch, Scratch, Scratch) {
    let (r, rm, wt) = (Scratch::new(), Scratch::new(), Scratch::new());
    git(&r.0, "2020-01-01T00:00:00Z", &["init", "-q", "-b", "main", "."]);
    git(&r.0, "2020-01-01T00:00:00Z", &["commit", "-q", "--allow-empty", "-m", "init"]);
    git(&r.0, "2020-01-02T00:00:00Z", &["branch", "old"]);
    git(&r.0, "2020-01-02T00:00:00Z", &["branch", "feat/$(touch${IFS}x);`id`"]);
    git(&r.0, "2020-01-02T00:00:00Z", &["branch", "held"]);
    git(&r.0, "2020-01-03T00:00:00Z", &["commit", "-q", "--allow-empty", "-m", "second"]);
    git(&rm.0, "2020-01-01T00:00:00Z", &["init", "-q", "--bare", "."]);
    git(&r.0, "2020-01-01T00:00:00Z", &["remote", "add", "origin", rm.s()]);
    git(&r.0, "2020-01-01T00:00:00Z", &["branch", "only-remote"]);
    git(&r.0, "2020-01-01T00:00:00Z", &["push", "-q", "origin", "main", "only-remote"]);
    git(&r.0, "2020-01-01T00:00:00Z", &["branch", "-q", "-D", "only-remote"]);
    git(&r.0, "2020-01-01T00:00:00Z", &["fetch", "-q", "origin"]);
    std::fs::remove_dir_all(&wt.0).unwrap();
    git(&r.0, "2020-01-01T00:00:00Z", &["worktree", "add", "-q", wt.s(), "held"]);
    (r, rm, wt)
}

fn names(bs: &[Branch]) -> Vec<&str> {
    bs.iter().map(|b| b.name.as_str()).collect()
}

fn b(name: &str, remote: bool, age: &str) -> Branch {
    Branch {
        name: name.into(),
        remote,
        age: age.into(),
        current: false,
        elsewhere: None,
    }
}

fn fixture() -> Vec<Branch> {
    let mut v = vec![
        b("main", false, "2 hours ago"),
        b("feat/246-branch", false, "3 hours ago"),
        b("fix/Left-Click", false, "2 days ago"),
        b("wip/長い名前", false, "3 weeks ago"),
        b("origin/release/0.2", true, "5 weeks ago"),
    ];
    v[0].current = true;
    v[2].elsewhere = Some("/work/wt-fix".into());
    v
}

fn ui(bs: Vec<Branch>) -> Ui {
    Ui::new(".", bs, "on main · repo", &Theme::fixed().g, None)
}

const BIG: Rect = Rect::new(0, 0, 80, 24);

fn press(u: &mut Ui, code: KeyCode, m: KeyModifiers) -> Outcome {
    u.key(KeyEvent::new(code, m), BIG)
}

fn type_str(u: &mut Ui, s: &str) {
    for c in s.chars() {
        press(u, KeyCode::Char(c), KeyModifiers::NONE);
    }
}

fn choose(u: &mut Ui) -> String {
    match press(u, KeyCode::Enter, KeyModifiers::NONE) {
        Outcome::Choose(k) => String::from_utf8(k).unwrap(),
        o => panic!("not chosen: {o:?}"),
    }
}

fn draw(w: u16, h: u16, u: &Ui) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| branch::draw(f, f.area(), u, &Theme::fixed())).unwrap();
    t.backend().to_string()
}

fn shot(name: &str, w: u16, h: u16) {
    let mut u = ui(fixture());
    u.feed(
        "main".into(),
        "* dea82ca (HEAD -> main) Merge pull request #238\n|\\\n| * 3f1c2d0 Add a Rust picker\n|/\n* 9b8a7c6 Initial commit\n",
    );
    u.pick.clamp(Rect::new(0, 0, w, h));
    golden(name, &draw(w, h, &u));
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
    let smudge = format!("touch '{}'; cat", smudged.display());
    git(&r.0, d, &["config", "filter.x.smudge", &smudge]);
    acted(&r, b"switch attr");
    assert!(!smudged.exists(), "the repo's smudge ran");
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
