//! Explain wired to the what-changed collector (#1000, step 2 of #935): the
//! collect starts when the question list opens, the call waits for it up to
//! Looks' own limit and carries it as `<changes>` (#1633), the first answer
//! draws it at its top, and last-seen moves once a frame showed it there.
//! Fixture repos under the temp dir, never the user's; the rig's own `gh` and
//! `claude`, each started by its full path, so no row reaches a real one.
mod fake;
use cockpit_tui::data::workdir::WorkDir;
use cockpit_tui::panel::app::{App, QUICK, Tile, View};
use cockpit_tui::panel::capture::Capture;
use cockpit_tui::panel::changes::{Changes, Collector, Gh, Note, Seen};
use cockpit_tui::panel::changes::{mark_seen, read_seen, repo_key};
use cockpit_tui::panel::look::{Looks, mark_at};
use cockpit_tui::panel::prompts::EXPLAIN;
use cockpit_tui::panel::request::{Call, Effort};
use cockpit_tui::panel::view::render;
use cockpit_tui::theme::Theme;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use fake::{Scratch, assert_gh_is_the_rigs, rig_path, write_exec};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// 2025-11-13T02:13:20Z: when the user last looked, in every row.
const T0: u64 = 1_763_000_000;
const SINCE: &str = "2025-11-13T02:13:20Z";
/// The rig's clock while the panel collects.
const T1: u64 = T0 + 100;

/// A stand-in gh: counts its starts, holds while `gh.hold` exists, prints the
/// file named after its first word, and exits with the code in `gh.exit`.
const GH: &str = r#"#!/bin/sh
echo x >> "$0.started"
while [ -e "$0.hold" ]; do sleep 0.05; done
cat "$0.$1"
exit "$(cat "$0.exit" 2>/dev/null || echo 0)"
"#;

/// A stand-in claude that reads the prompt and answers. A local Explain reads the folder,
/// so the answer is claude's result event, the line a reading call's answer comes from
/// (#1881).
const ANSWERS: &str = "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '{\"type\":\"result\",\"is_error\":false,\"result\":\"it is\"}'\n";

/// A stand-in claude that keeps the prompt it was sent in the file beside it,
/// `claude.in`, and answers as [`ANSWERS`] does.
const KEEPS: &str = "#!/bin/sh\ncat > \"$0.in\"\nprintf '%s\\n' '{\"type\":\"result\",\"is_error\":false,\"result\":\"it is\"}'\n";

/// What `<changes>` says when a collect under way gave no list (#1633).
const NOT_IN: &str = "<changes>not in: the list of what changed did not come in time</changes>";

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// A commit with `msg` as its subject, and its full sha.
fn commit(dir: &Path, msg: &str) -> String {
    git(dir, &["commit", "-q", "--allow-empty", "-m", msg]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A commit that writes each of `files`, their folders made, and its full sha.
fn commit_files(dir: &Path, msg: &str, files: &[&str]) -> String {
    for f in files {
        let p = dir.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, format!("{msg}\n")).unwrap();
    }
    git(dir, &[&["add", "--"][..], files].concat());
    commit(dir, msg)
}

fn short(sha: &str) -> String {
    sha[..12].to_string()
}

struct Rig {
    s: Scratch,
    bin: PathBuf,
    path: OsString,
    clock: Arc<AtomicU64>,
    repo: PathBuf,
    /// The repo's first commit: what the user last saw, at [`T0`].
    first: String,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let name = format!("cockpit-wired-{tag}-{}", std::process::id());
        let s = Scratch::fresh(std::env::temp_dir().join(name));
        let bin = s.join("rig/bin");
        std::fs::create_dir_all(&bin).unwrap();
        write_exec(&bin.join("gh"), GH);
        for w in ["pr", "issue", "run"] {
            std::fs::write(bin.join(format!("gh.{w}")), "[]").unwrap();
        }
        let path = OsString::from(rig_path(&bin));
        assert_gh_is_the_rigs(&path, &s.join("rig"));
        let repo = s.join("r");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["remote", "add", "origin", "https://github.com/o/r.git"]);
        let first = commit(&repo, "first");
        let clock = Arc::new(AtomicU64::new(T1));
        let r = Rig {
            s,
            bin,
            path,
            clock,
            repo,
            first,
        };
        r.seen(&r.first, T0);
        r
    }

    fn seen(&self, head: &str, at: u64) {
        mark_seen(&self.store(), &self.key(), head, at).unwrap();
    }

    fn read(&self) -> Option<Seen> {
        read_seen(&self.store(), &self.key())
    }

    fn key(&self) -> String {
        repo_key(self.repo.to_str().unwrap())
    }

    fn store(&self) -> PathBuf {
        self.s.join("store")
    }

    fn collector(&self, budget: Duration) -> Collector {
        let gh = Gh {
            program: self.bin.join("gh").into_os_string(),
            path: Some(self.path.clone()),
            budget,
        };
        let clock = self.clock.clone();
        Collector::new(gh, Some(self.store()), Box::new(move || clock.load(Ordering::SeqCst)))
    }

    /// The panel on a pane running `cmd` in the repo, with the rig's collector.
    fn app_with(&self, cmd: &str, budget: Duration) -> App {
        fake::fixed_env();
        let cap = Capture {
            name: "w".into(),
            cmd: cmd.into(),
            path: self.repo.display().to_string(),
            work: WorkDir {
                dir: self.repo.display().to_string(),
                ..Default::default()
            },
            screen: "$ ".into(),
            ..Default::default()
        };
        let mut a = App::new("%3", cap);
        a.changes = Some(Looks::new(self.collector(budget)));
        a
    }

    fn app(&self) -> App {
        self.app_with("bash", Duration::from_secs(20))
    }

    fn starts(&self) -> usize {
        let s = std::fs::read_to_string(self.bin.join("gh.started"));
        s.map(|s| s.lines().count()).unwrap_or(0)
    }

    /// A claude by its full path, with `body`.
    fn claude(&self, body: &str) -> Call {
        let bin = self.s.join("claude");
        write_exec(&bin, body);
        Call {
            claude: bin.display().to_string(),
            timeout: Duration::from_secs(30),
            dir: Some(self.s.join("cache")),
            effort: Effort::Medium,
        }
    }
}

fn key(a: &mut App, c: KeyCode) {
    a.key(KeyEvent::new(c, KeyModifiers::NONE));
}

/// Home's Explain tile, then the quick question `n`.
fn explain(a: &mut App, n: char) {
    let i = a.tiles().iter().position(|t| t.0 == Tile::Explain).unwrap();
    key(a, KeyCode::Char(char::from(b'1' + i as u8)));
    assert!(matches!(a.view, View::ExplainAsk { .. }), "{:?}", a.view);
    key(a, KeyCode::Char(n));
    assert_eq!(a.view, View::Busy);
}

/// Polls until the list is in or its wait is over: a count, never a clock.
fn settle(a: &mut App) {
    for _ in 0..6000 {
        let l = a.changes.as_mut().unwrap();
        l.poll();
        if !l.waiting() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the list never came");
}

/// The call goes out and its answer lands.
fn answered(a: &mut App, call: &Call) {
    a.launch(call);
    assert!(a.req.is_some(), "the call went out");
    for _ in 0..6000 {
        if a.poll() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no answer came");
}

/// Polls the panel as its loop does until the list is drawn: a count, never a clock.
fn landed(a: &mut App) -> (String, Vec<String>) {
    for _ in 0..6000 {
        a.poll();
        if let Some(s) = a.changes_shown() {
            return s;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the list never landed");
}

fn hold(r: &Rig) {
    std::fs::write(r.bin.join("gh.hold"), "").unwrap();
}

fn release(r: &Rig) {
    std::fs::remove_file(r.bin.join("gh.hold")).unwrap();
}

/// What the Answer draws atop the transcript: its heading and its lines.
fn shown(head: &str, lines: &[String]) -> Option<(String, Vec<String>)> {
    Some((head.to_string(), lines.to_vec()))
}

fn frame(a: &App, w: u16, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| drop(render(f, f.area(), a, &Theme::fixed(), 0))).unwrap();
    t.backend().to_string()
}

/// Launches as the panel's loop does, a count and never a clock, until the call
/// is out; whether the list was in by then. Panics if it never goes.
fn launched(a: &mut App, call: &Call) -> bool {
    for _ in 0..2000 {
        a.launch(call);
        if a.req.is_some() {
            return a.changes.as_ref().is_some_and(|l| l.shown().is_some());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the call never went out");
}

/// The answer to a call out, polled for as the loop does.
fn answer(a: &mut App) {
    for _ in 0..6000 {
        if a.poll() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no answer came");
}

/// The user prompt [`KEEPS`] was sent.
fn kept(r: &Rig) -> String {
    std::fs::read_to_string(r.s.join("claude.in")).unwrap()
}

/// A subject's secret was hidden where the collector read it: the part sends
/// that, never the subject as written, and Busy counts it as one in what
/// changed.
#[test]
fn a_secret_in_a_commit_subject_is_sent_hidden_and_counted() {
    let r = Rig::new("secret");
    let sha = commit(&r.repo, "rotate sk-ant-MADEUPFAKEFAKE00 today");
    let mut a = r.app();
    explain(&mut a, '1');
    settle(&mut a);
    assert!(launched(&mut a, &r.claude(KEEPS)), "the call went out without the list");
    let (counted, busy) = (a.sent_hidden().repo, frame(&a, 120, 20));
    answer(&mut a);
    let sent = kept(&r);
    let line = format!("{} rotate [hidden] today\n</changes>", short(&sha));
    assert!(sent.contains(&line) && !sent.contains("MADEUP"), "{sent}");
    assert_eq!(counted, 1, "the list's secret was not counted");
    assert!(busy.contains(", 1 in what changed"), "{busy}");
}
