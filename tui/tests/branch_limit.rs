//! The branch popup's git under its time limits (#2367), and `cockpit-tui git-flags`'s config
//! read: a git that hangs is killed with its process group, and the timeout is said instead of
//! waited on. A stand-in git first
//! on PATH hangs for one subcommand and runs the real git for the rest. Each test writes PATH
//! under the lock.
mod fake;

use cockpit_tui::{branch, data::branches::Branch};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// A sleep only these rows start. A pid the stand-in writes is read as that sleep only while
/// its command line holds this, so no row reads or signals a pid the kernel gave to another
/// process.
const NAP: &str = "61.2367";

fn git(dir: &Path, args: &[&str]) {
    let mut c = Command::new("git");
    c.arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@e", "-c", "commit.gpgsign=false"])
        .args(args);
    assert!(c.status().unwrap().success(), "git {args:?}");
}

/// A scratch folder holding a repo `r` on main with one commit and a branch conf, and a
/// stand-in git in `bin` that, for `verb`, writes its pid to `bin/pid` and becomes a sleep of
/// [`NAP`].
struct Hung {
    root: fake::Scratch,
    path: OsString,
}

impl Hung {
    fn new(tag: &str, verb: &str) -> Hung {
        let root = fake::Scratch::fresh(std::env::temp_dir().join(format!("cockpit-branch-limit-{tag}-{}", std::process::id())));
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
            "#!/bin/sh\nfor a; do [ \"$a\" = {verb} ] && {{ cd '{}' || exit 1; echo $$ > pid; exec sleep {NAP}; }}; done\nexec '{}' \"$@\"\n",
            bin.display(),
            real.display()
        );
        fake::write_exec(&bin.join("git"), &body);
        let first = std::iter::once(bin).chain(std::env::split_paths(&path));
        let path = std::env::join_paths(first).unwrap();
        Hung { root, path }
    }

    fn repo(&self) -> String {
        self.root.join("r").to_str().unwrap().to_string()
    }

    fn pid_file(&self) -> PathBuf {
        self.root.join("bin/pid")
    }

    /// The pid the stand-in wrote, once it wrote one.
    fn pid(&self) -> Option<i32> {
        std::fs::read_to_string(self.pid_file()).ok()?.trim().parse().ok()
    }

    /// Whether the stand-in's sleep is gone within 3 s: no pid written means no sleep ran.
    fn gone(&self) -> bool {
        let Some(pid) = self.pid() else { return true };
        let t = Instant::now();
        while nap(pid) {
            if t.elapsed() > Duration::from_secs(3) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }
}

impl Hung {
    /// `f` on a thread with PATH set to the stand-in's, waited for up to 15 s.
    fn call<T: Send + 'static>(&self, held: &fake::EnvHeld, f: impl FnOnce() -> T + Send + 'static) -> T {
        let path = std::env::var_os("PATH").unwrap_or_default();
        // SAFETY: every test of this binary writes PATH under the lock it holds
        unsafe { fake::set_var(held, "PATH", &self.path) };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        let got = rx.recv_timeout(Duration::from_secs(15));
        unsafe { fake::set_var(held, "PATH", &path) };
        got.expect("still waiting on git after 15 s")
    }
}

/// Whether `pid` is a live sleep of [`NAP`].
fn nap(pid: i32) -> bool {
    let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    line.windows(NAP.len()).any(|w| w == NAP.as_bytes())
}

/// The stand-in's sleep, if it is still that sleep, is killed, so no row leaves one behind.
impl Drop for Hung {
    fn drop(&mut self) {
        if let Some(p) = self.pid()
            && nap(p)
        {
            // SAFETY: kill takes two integers and touches no memory; p was just checked to be
            // this row's sleep
            unsafe { libc::kill(p, libc::SIGKILL) };
        }
    }
}

/// #2367: the popup's first read, whether the folder is a repo, hangs: the popup exits 2 at
/// the 2 s limit and says why, before it opens a screen, and its git is gone.
#[test]
fn a_branch_popup_whose_first_git_hangs_exits_2_at_its_limit_and_says_so() {
    let held = fake::env_lock();
    let h = Hung::new("popup", "rev-parse");
    let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
    c.args(["branch", "-C", &h.repo()])
        .env("PATH", &h.path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let t = Instant::now();
    let mut child = fake::spawn_held(&held, &mut c).unwrap();
    let code = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st.code();
        }
        if t.elapsed() > Duration::from_secs(15) {
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let took = t.elapsed();
    let o = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(code, Some(2), "exit after {took:?}, stderr {err:?}");
    assert_eq!(err, "cockpit-tui: branch: git timed out after 2 s\n");
    assert!(
        took >= Duration::from_secs(2) && took < Duration::from_secs(5),
        "it ended after {took:?}"
    );
    assert!(h.gone(), "the stand-in git outlived the popup's limit");
}

/// #2367: a switch whose filter-config read hangs refuses at the read's 2 s limit, in the
/// timeout's words, and starts no write: the branch is still main.
#[test]
fn a_switch_whose_filter_config_read_hangs_refuses_and_starts_no_write() {
    let held = fake::env_lock();
    let h = Hung::new("switch", "config");
    let dir = h.repo();
    let got = h.call(&held, move || branch::act(&dir, b"switch conf"));
    assert_eq!(got, Err("cockpit: refusing this repo: git timed out after 2 s".to_string()));
    assert!(h.gone(), "the stand-in git outlived the read's limit");
    let head = Command::new("git")
        .args(["-C", &h.repo(), "symbolic-ref", "--short", "HEAD"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&head.stdout), "main\n");
}

/// #2367: a branch's graph, a `git log` under the 20 s limit, hangs: the worker gives the
/// timeout's words as the branch's text, and its git is gone.
#[test]
fn a_graph_whose_git_hangs_shows_the_timeout_as_its_text() {
    let held = fake::env_lock();
    let h = Hung::new("graph", "log");
    let conf = Branch {
        name: "conf".to_string(),
        remote: false,
        age: String::new(),
        current: false,
        elsewhere: None,
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    // SAFETY: every test of this binary writes PATH under the lock it holds
    unsafe { fake::set_var(&held, "PATH", &h.path) };
    let (tx, rx) = branch::worker(h.repo(), vec![conf]);
    tx.send("conf".to_string()).unwrap();
    let t = Instant::now();
    let got = rx.recv_timeout(Duration::from_secs(40));
    let took = t.elapsed();
    unsafe { fake::set_var(&held, "PATH", &path) };
    let got = got.expect("the graph still waited on git after 40 s");
    assert_eq!(got, ("conf".to_string(), "git timed out after 20 s".to_string()));
    assert!(
        took >= Duration::from_secs(20) && took < Duration::from_secs(30),
        "it ended after {took:?}"
    );
    assert!(h.gone(), "the stand-in git outlived the graph's limit");
}

/// #2367: `git-flags --filters` whose config read hangs refuses at the read's 2 s limit: exit 1,
/// the timeout's words on stderr and no flags, and its git is gone.
#[test]
fn git_flags_whose_config_read_hangs_refuses_at_its_limit() {
    let held = fake::env_lock();
    let h = Hung::new("flags", "config");
    let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
    c.args(["git-flags", "--filters", &h.repo()])
        .env("PATH", &h.path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let t = Instant::now();
    let child = fake::spawn_held(&held, &mut c).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let o = rx
        .recv_timeout(Duration::from_secs(15))
        .expect("git-flags still waited on its config read after 15 s");
    let o = o.unwrap();
    let took = t.elapsed();
    assert_eq!(
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).as_ref(),
            String::from_utf8_lossy(&o.stderr).as_ref()
        ),
        (Some(1), "", "cockpit-tui: refusing: git timed out after 2 s\n"),
        "after {took:?}"
    );
    assert!(h.gone(), "the stand-in git outlived the read's limit");
}

/// #2367: an action line's name check, `git check-ref-format`, hangs: the line is refused at
/// the 2 s limit, in the timeout's words.
#[test]
fn an_action_whose_name_check_hangs_is_refused_at_its_limit() {
    let held = fake::env_lock();
    let h = Hung::new("name", "check-ref-format");
    let dir = h.repo();
    let got = h.call(&held, move || branch::parse(&dir, b"switch conf"));
    assert_eq!(got, Err("cockpit: git timed out after 2 s".to_string()));
    assert!(h.gone(), "the stand-in git outlived the read's limit");
}

/// #2367: an action line's ref check, `git for-each-ref`, hangs: the line is refused at the
/// 2 s limit, in the timeout's words.
#[test]
fn an_action_whose_ref_check_hangs_is_refused_at_its_limit() {
    let held = fake::env_lock();
    let h = Hung::new("ref", "for-each-ref");
    let dir = h.repo();
    let got = h.call(&held, move || branch::parse(&dir, b"switch conf"));
    assert_eq!(got, Err("cockpit: git timed out after 2 s".to_string()));
    assert!(h.gone(), "the stand-in git outlived the read's limit");
}

/// #2367: goto's list of worktrees hangs: it is refused at the 2 s limit, in the timeout's
/// words, and goes nowhere.
#[test]
fn a_goto_whose_worktree_list_hangs_is_refused_at_its_limit() {
    let held = fake::env_lock();
    let h = Hung::new("goto", "worktree");
    let dir = h.repo();
    let got = h.call(&held, move || branch::goto(&dir, &dir, &branch::Origin::default()));
    assert_eq!(got, Err("cockpit: git timed out after 2 s".to_string()));
    assert!(h.gone(), "the stand-in git outlived the read's limit");
}

/// #2367: alt-↵'s name check hangs: the popup stays, and its note says the timeout.
#[test]
fn a_create_whose_name_check_hangs_notes_the_timeout() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let held = fake::env_lock();
    let h = Hung::new("create", "check-ref-format");
    let dir = h.repo();
    let (out, note) = h.call(&held, move || {
        let g = cockpit_tui::theme::Theme::fixed().g;
        let mut u = branch::Ui::new(&dir, vec![], "", &g, None);
        let area = ratatui::layout::Rect::new(0, 0, 80, 24);
        for c in "fresh".chars() {
            u.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE), area);
        }
        let out = u.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT), area);
        (out, u.pick.header.clone())
    });
    assert_eq!(out, cockpit_tui::pick::Outcome::Continue);
    // the note is the mark, `✕` or `x` by the glyphs, a space and the words
    assert_eq!(note.split_once(' ').map(|(_, t)| t), Some("git timed out after 2 s"), "{note}");
    assert!(h.gone(), "the stand-in git outlived the read's limit");
}
