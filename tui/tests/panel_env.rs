//! What the environment drives: the child's env, `Call::from_env`, overrides and
//! the capture. Env vars are process-global, so every test holds fake's environment lock.
mod fake;

use cockpit_tui::data::gitsafe::PATHSPEC;
use cockpit_tui::data::{subagents, transcript};
use cockpit_tui::panel::capture::{GONE, capture, capture_within, repo_state_within};
use cockpit_tui::panel::envelope::{Flow, OutType};
use cockpit_tui::panel::prompts::{self, Ctx};
use cockpit_tui::panel::request::{Call, Effort, Fail, Profile, Request, read_denied};
use cockpit_tui::panel::route::route;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What a row checking the repo block's parts waits for it. The panel's 300 ms
/// `REPO_BUDGET` leaves a part out on a loaded box (#596).
const BUDGET: Duration = Duration::from_secs(10);
/// The time-out rows' budget. Their hung part runs to it every time, so it stays
/// short; 2 s, about 7 times the panel's, gives the parts that do answer, and a
/// fake git's shell start-up, room on most boxes; [`growing`] doubles it for a box
/// loaded past that.
const HUNG_BUDGET: Duration = Duration::from_secs(2);

struct Env {
    old: Vec<(&'static str, Option<String>)>,
    dir: PathBuf,
    held: fake::EnvHeld,
}

impl Env {
    /// `None` unsets the variable for the test. The dir's name holds a space, as a
    /// TMPDIR with one would give it, so a `$D` left unquoted in a fake's body
    /// fails the row that runs that fake (#757).
    fn new(tag: &str, vars: &[(&'static str, Option<String>)]) -> Env {
        let lock = fake::env_lock();
        let dir = std::env::temp_dir().join(format!("cockpit panel-env-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = vars.iter().map(|(k, _)| (*k, std::env::var(k).ok())).collect();
        for (k, v) in vars {
            // SAFETY: the lock is held for the guard's lifetime and every test here takes it.
            unsafe {
                match v {
                    Some(v) => fake::set_var(&lock, k, v.replace("$D", &dir.display().to_string())),
                    None => fake::remove_var(&lock, k),
                }
            }
        }
        Env { old, dir, held: lock }
    }

    fn exec(&self, name: &str, body: &str) -> String {
        let p = self.dir.join(name);
        fake::write_exec(&p, &format!("#!/bin/sh\n{}", self.body(body)));
        p.display().to_string()
    }

    /// The stub `tmux`: [`fake::stub_tmux`] with `body` as [`Env::exec`] takes it.
    fn tmux(&self, body: &str) {
        fake::stub_tmux(&self.dir.join("tmux"), &self.body(body));
    }

    /// `body` with `$D` as this dir, ended by a newline.
    fn body(&self, body: &str) -> String {
        format!("{}\n", body.replace("$D", &self.dir.display().to_string()))
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        for (k, v) in &self.old {
            // SAFETY: as above.
            unsafe {
                match v {
                    Some(v) => fake::set_var(&self.held, k, v),
                    None => fake::remove_var(&self.held, k),
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn until(mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..1000 {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// The whole note for an override at `p` that exists and cannot be read. `p` is
/// there in full, so the file's name is compared at its place in the path and a
/// temp folder of that name cannot stand in for it (#910). The error is the one
/// the test's own read of `p` gives, whichever way the file was made unreadable.
fn unread(p: &Path) -> String {
    let e = std::fs::read_to_string(p).expect_err("the test can read the override");
    format!("cannot read {}: {e}; using the shipped prompt", p.display())
}

fn fake_tmux(e: &Env, display: &str) {
    let body = format!(
        ": > \"$D/ran\"\ncase \"$1\" in\ndisplay) printf '{display}' ;;\n\
         capture-pane) echo \"$@\" > \"$D/args\"; printf 'line1\\n\\nline2\\n  \\n\\n' ;;\n\
         display-message|show-option) ;;\n\
         *) exit 1 ;;\nesac"
    );
    e.tmux(&body);
}

/// The vars for a row with a fake tmux: COCKPIT_TMUX is the bare name, the
/// production default, found first on a PATH that starts with `$D`. The variable
/// itself is an argv split on whitespace (`data::tmux_argv`), so it cannot hold
/// the path of a fake in a dir with a space. With no TMUX and TMUX_TMPDIR in `$D`,
/// a real tmux reached by mistake finds no server, never the user's. [`Env`]
/// restores all four on drop.
fn tmux_on_path() -> [(&'static str, Option<String>); 4] {
    let path = format!("$D:{}", std::env::var("PATH").unwrap_or_default());
    [
        ("COCKPIT_TMUX", Some("tmux".into())),
        ("PATH", Some(path)),
        ("TMUX", None),
        ("TMUX_TMPDIR", Some("$D".into())),
    ]
}

/// Whether [`fake_tmux`]'s fake ran since the last ask; its marker is taken, so
/// the next ask in a loop starts fresh. A row whose asserts a real tmux could
/// also meet (a block that is "") checks it.
fn ran(e: &Env) -> bool {
    std::fs::remove_file(e.dir.join("ran")).is_ok()
}

/// `n` threads outside the lock that fork until the storm is stopped or dropped, as capture()'s
/// repo worker does after its test returns (#544 moved it out of the test).
struct ForkStorm {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl ForkStorm {
    fn start(n: usize) -> Self {
        use std::os::unix::process::CommandExt;
        use std::sync::atomic::{AtomicBool, Ordering};
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let threads = (0..n)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let mut c = std::process::Command::new("true");
                        // SAFETY: the closure does nothing; it only makes std fork,
                        // not posix_spawn.
                        unsafe { c.pre_exec(|| Ok(())) };
                        let _ = c.status();
                    }
                })
            })
            .collect();
        ForkStorm { stop, threads }
    }

    /// The storm's end, said where a test means it; the work is in Drop.
    fn stop(self) {}
}

/// Stops and joins the threads on every exit path, a failed assert's unwind
/// included, so a panicking test does not leave forks running (review-510).
impl Drop for ForkStorm {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let joined = t.join();
            // a storm thread's own panic fails the test, unless one is unwinding
            if !std::thread::panicking() {
                joined.unwrap();
            }
        }
    }
}

fn git_init(dir: &Path) {
    let ok = std::process::Command::new("git")
        .args(["-c", "init.defaultBranch=main", "init", "-q"])
        .arg(dir)
        .status()
        .unwrap();
    assert!(ok.success());
}

/// A fake git on PATH: `body` runs for `sub`, the other subcommands answer as a
/// repo on `main` with one commit.
fn fake_git(e: &Env, sub: &str, body: &str) {
    e.exec(
        "git",
        &format!(
            "[ \"$2\" = \"$D\" ] || exit 1\n\
             for a; do case $a in config|rev-parse|status|log|diff) s=$a; break ;; esac; done\n\
             if [ \"$s\" = {sub} ]; then {body}; fi\n\
             case $s in\nconfig) exit 1 ;;\nrev-parse) echo /r ;;\nstatus) echo '## main' ;;\n\
             log) echo 'abc1234 first' ;;\nesac"
        ),
    );
}

/// The first of `run`'s results that `ok` takes, from `first` and twice and four
/// times it, or all three misses. A hung part costs each try its whole budget, so
/// one `first` is the usual cost; a box too loaded for the parts that do answer
/// to answer within it gets the larger ones before the row fails (#717).
fn growing<T>(first: Duration, run: impl Fn(Duration) -> T, ok: impl Fn(&T) -> bool) -> Result<T, Vec<T>> {
    let mut misses = Vec::new();
    for budget in [first, first * 2, first * 4] {
        let got = run(budget);
        if ok(&got) {
            return Ok(got);
        }
        misses.push(got);
    }
    Err(misses)
}

/// What an inherited environment could point git at instead of the pane's repo.
const REDIRECT: [&str; 4] = ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE"];

/// git in `dir` as the test's own setup, none of [`REDIRECT`] inherited.
fn setup_git(dir: &Path, args: &[&str]) {
    let mut c = std::process::Command::new("git");
    REDIRECT.iter().for_each(|v| _ = c.env_remove(v));
    let id = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
    let ok = c.arg("-C").arg(dir).args(id).args(args).status().unwrap();
    assert!(ok.success(), "git {args:?}");
}

/// `$D/pane` on main and `$D/other` on elsewhere, one different commit each.
fn pane_and_other(e: &Env) -> String {
    for (name, branch, file) in [("pane", "main", "a"), ("other", "elsewhere", "b")] {
        let d = e.dir.join(name);
        std::fs::create_dir_all(&d).unwrap();
        setup_git(&d, &["init", "-q", "-b", branch]);
        std::fs::write(d.join(file), "x\n").unwrap();
        setup_git(&d, &["add", "-A"]);
        setup_git(&d, &["commit", "-q", "-m", &format!("{name} commit")]);
    }
    e.dir.join("pane").display().to_string()
}

// --- #429: the repo block goes only where the shell runs here ---

/// The word after `--effort` in an argv written one per line.
fn effort_in(argv: &str) -> Option<&str> {
    let mut lines = argv.lines();
    lines.position(|l| l == "--effort")?;
    lines.next()
}

/// A pane running `cmd` in `dir`, empty for a pane tmux gives no folder.
fn pane(cmd: &str, dir: &str) -> cockpit_tui::panel::capture::Capture {
    cockpit_tui::panel::capture::Capture {
        cmd: cmd.into(),
        path: dir.into(),
        work: cockpit_tui::data::workdir::WorkDir {
            dir: dir.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

// --- #711: a write's prompt hash is of the text it loaded ---

/// An override folder under `e` holding `files`, each `(name, text)`.
fn overrides(e: &Env, files: &[(&str, &str)]) -> PathBuf {
    let d = e.dir.join("cfg/tmux-cockpit/prompts");
    std::fs::create_dir_all(&d).unwrap();
    for (name, text) in files {
        std::fs::write(d.join(format!("{name}.txt")), text).unwrap();
    }
    d
}

fn shipped_examples() -> &'static str {
    prompts::WRITE_EXAMPLES.trim_end_matches('\n')
}

// --- #853: the panel's calls start with telemetry, updates and error reports off ---

/// The three variables of #853, unset in the panel's env unless a row sets one.
const QUIET: [&str; 3] = ["DISABLE_TELEMETRY", "DISABLE_AUTOUPDATER", "DISABLE_ERROR_REPORTING"];

/// The env lines of one call made under `set`, with the rest of [`QUIET`] unset,
/// and the panel's own values of [`QUIET`] once the call is done, read before
/// [`Env`]'s drop puts the old ones back.
fn call_env(tag: &str, set: &[(&'static str, &str)]) -> (Vec<String>, Vec<Option<String>>) {
    let mut vars: Vec<(&'static str, Option<String>)> = QUIET
        .iter()
        .map(|k| (*k, set.iter().find(|(s, _)| s == k).map(|(_, v)| v.to_string())))
        .collect();
    vars.extend([
        ("COCKPIT_CLAUDE", Some("$D/claude".into())),
        ("XDG_CACHE_HOME", Some("$D/cache".into())),
    ]);
    let e = Env::new(tag, &vars);
    e.exec("claude", "env > \"$D/env\"\necho ok");
    let mut req = Request::spawn(&Call::from_env(), "S", "p", "haiku");
    assert!(until(|| req.poll().is_some()));
    let own = QUIET.iter().map(|k| std::env::var(k).ok()).collect();
    (
        std::fs::read_to_string(e.dir.join("env"))
            .unwrap()
            .lines()
            .map(String::from)
            .collect(),
        own,
    )
}

// --- #970: an ask's walk up for a `.git` stops at the user's HOME ---

// ---------------------------------------------------------------- CLAUDE_CONFIG_DIR (#1428)

/// The read-only profile's `--disallowedTools` word at `research`.
fn deny_word(research: bool) -> String {
    let a = Profile::read_only(PathBuf::from("/r"), research, 0.5, Duration::from_secs(300)).argv(Effort::Medium);
    let at = a.iter().position(|x| x == "--disallowedTools").expect("a deny list");
    a[at + 1].clone()
}

/// The `.credentials.json` rules of the read-only profile's `--disallowedTools` at
/// `research`, in their order there.
fn credential_denies(research: bool) -> Vec<String> {
    deny_word(research)
        .split(',')
        .filter(|r| r.contains(".credentials.json"))
        .map(String::from)
        .collect()
}

/// Claude Code keeps its credentials under CLAUDE_CONFIG_DIR when that is set. A
/// read-only call denies that file, and still the one under `~/.claude`: one box can
/// hold both dirs, and denying more fails closed.
#[test]
fn a_set_config_dir_denies_its_credentials_beside_homes() {
    let _e = Env::new("cfg-set", &[("CLAUDE_CONFIG_DIR", Some("/c/cfg".into()))]);
    for research in [false, true] {
        let want = ["Read(~/.claude/.credentials.json)", "Read(//c/cfg/.credentials.json)"];
        assert_eq!(credential_denies(research), want, "research {research}");
    }
}

/// The line a read-only call answers with, CLAUDE_CONFIG_DIR set to the bytes
/// `dir`. The claude it would start does not exist, so a call that is not refused
/// answers with some other line.
fn config_dir_refusal(tag: &str, dir: &[u8]) -> String {
    let e = Env::new(tag, &[("CLAUDE_CONFIG_DIR", None)]);
    // SAFETY: the Env holds the lock for the row, and every test here takes it.
    unsafe { fake::set_var(&e.held, "CLAUDE_CONFIG_DIR", OsStr::from_bytes(dir)) };
    let call = Call {
        claude: e.dir.join("no-claude").display().to_string(),
        timeout: Duration::from_secs(30),
        dir: Some(e.dir.join("cache")),
        effort: Effort::Medium,
    };
    let p = Profile::read_only(PathBuf::from("/r"), false, 0.5, Duration::from_secs(300));
    let mut req = Request::spawn_with(&call, &p, "S", "p", "default");
    let mut got = None;
    assert!(
        until(|| {
            got = req.poll();
            got.is_some()
        }),
        "{tag}: no answer"
    );
    match got.unwrap() {
        Err(Fail::Failed(l)) => l,
        other => panic!("{tag}: {other:?}"),
    }
}

/// The end of the line that refuses a read-only call for a CLAUDE_CONFIG_DIR, after
/// the quoted dir: `why`, then what it costs.
fn refused_for(why: &str) -> String {
    format!(" {why}, so no rule keeps its credentials from a read; refused")
}

// --- #1597: with no HOME and a relative XDG variable there is no XDG base folder ---

/// #2459: a repo whose clean filter touches `marker`, its filtered file modified, so a status or a
/// diff there would run the filter. The repo is `dir/r`.
fn filtered_repo(dir: &Path, marker: &Path) -> PathBuf {
    let r = dir.join("r");
    git_init(&r);
    std::fs::write(r.join("f"), "one\n").unwrap();
    setup_git(&r, &["add", "f"]);
    setup_git(&r, &["commit", "-q", "-m", "one"]);
    let clean = format!("touch '{}'; cat", marker.display());
    setup_git(&r, &["config", "filter.mark.clean", &clean]);
    std::fs::write(r.join(".gitattributes"), "f filter=mark\n").unwrap();
    std::fs::write(r.join("f"), "two\n").unwrap();
    r
}

/// #2459: this test binary run again as its own child, for [`repo_block_child`] alone, on `repo`.
/// `path` is the child's PATH. `ignore_chld` sets SIGCHLD to SIG_IGN in the child, which no other
/// test in this process sees.
fn block_in_child(repo: &Path, path: Option<&OsStr>, ignore_chld: bool) -> std::process::Output {
    use std::os::unix::process::CommandExt;
    let mut c = std::process::Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "repo_block_child", "--test-threads=1", "--nocapture"])
        .env("REPO_BLOCK_CHILD", repo)
        .stdin(std::process::Stdio::null());
    if let Some(p) = path {
        c.env("PATH", p);
    }
    if ignore_chld {
        // SAFETY: signal is async-signal-safe and takes no handler here.
        unsafe {
            c.pre_exec(|| {
                libc::signal(libc::SIGCHLD, libc::SIG_IGN);
                Ok(())
            })
        };
    }
    c.output().unwrap()
}
