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

/// The space in [`Env::new`]'s dir is what makes the other rows check their
/// fakes' quoting: without it they pass with `$D` unquoted.
#[test]
fn every_env_dir_name_holds_a_space() {
    let e = Env::new("space", &[]);
    let name = e.dir.file_name().unwrap().to_string_lossy();
    assert!(name.contains(' '), "{}", e.dir.display());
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

#[test]
fn the_call_is_no_panes_agent_and_marks_itself() {
    let e = Env::new(
        "child",
        &[
            ("TMUX", Some("/tmp/tmux-1000/default,1,0".into())),
            ("TMUX_PANE", Some("%3".into())),
            ("COCKPIT_PANEL_CALL", None),
            ("COCKPIT_CLAUDE", Some("$D/claude".into())),
            ("COCKPIT_PANEL_TIMEOUT", Some("7".into())),
            ("XDG_CACHE_HOME", Some("$D/cache".into())),
        ],
    );
    e.exec("claude", "env > \"$D/env\"\necho ok");
    let call = Call::from_env();
    assert_eq!(call.claude, format!("{}/claude", e.dir.display()));
    assert_eq!(call.timeout, Duration::from_secs(7));
    assert_eq!(call.dir, Some(e.dir.join("cache/tmux-cockpit/panel")));

    let mut req = Request::spawn(&call, "S", "p", "haiku");
    let mut got = None;
    assert!(until(|| {
        got = req.poll();
        got.is_some()
    }));
    assert_eq!(got.unwrap(), Ok("ok\n".into()));
    let env = std::fs::read_to_string(e.dir.join("env")).unwrap();
    let lines: Vec<&str> = env.lines().collect();
    assert!(lines.contains(&"COCKPIT_PANEL_CALL=1"), "{env}");
    for k in ["TMUX=", "TMUX_PANE="] {
        assert!(!lines.iter().any(|l| l.starts_with(k)), "{k} leaked into the child:\n{env}");
    }
}

#[test]
fn the_call_defaults_without_its_variables() {
    let e = Env::new(
        "defaults",
        &[
            ("COCKPIT_CLAUDE", None),
            ("COCKPIT_PANEL_TIMEOUT", Some("soon".into())),
            ("XDG_CACHE_HOME", Some("relative/cache".into())),
            ("HOME", Some("$D".into())),
        ],
    );
    let call = Call::from_env();
    assert_eq!(call.claude, "claude");
    assert_eq!(call.timeout, Duration::from_secs(120), "an unparsable timeout is the default");
    assert_eq!(
        call.dir,
        Some(e.dir.join(".cache/tmux-cockpit/panel")),
        "a relative XDG_CACHE_HOME is ignored"
    );
}

#[test]
fn cockpit_panel_model_beats_every_choice() {
    let _e = Env::new("model", &[("COCKPIT_PANEL_MODEL", Some("opus".into()))]);
    let r = route(
        &Flow::Write {
            draft: "x".into(),
            out: OutType::Steps,
        },
        "haiku",
    );
    assert_eq!(
        (r.model.as_str(), r.why.as_str(), r.suggest),
        ("opus", "COCKPIT_PANEL_MODEL is set", None)
    );
}

#[test]
fn the_shipped_prompts_render_without_a_placeholder_left() {
    let _e = Env::new(
        "shipped",
        &[("XDG_CONFIG_HOME", Some("$D/cfg".into())), ("HOME", Some("/home/u".into()))],
    );
    let platform = prompts::platform();
    let write = prompts::write(&Ctx {
        window: "shell",
        ..Ctx::default()
    });
    for (name, text) in [("write", &write), ("explain", &prompts::explain()), ("fix", &prompts::fix())] {
        assert!(!text.contains("{{"), "{name} left a placeholder");
        assert!(text.contains(&platform), "{name} has no platform");
        assert!(!text.ends_with('\n'), "{name} keeps its trailing newline");
    }
    assert!(
        write.contains("<examples>\n<example>") && write.contains("@/home/u/bin/net-proxy"),
        "examples carry {{home}}"
    );
}

/// HOME is the test's own: the examples carry `{{home}}`, so a home folder whose
/// name holds a tag would answer the searches below (#910). Each prompt is first
/// checked to hold that HOME, so the text searched is the one rendered from it.
#[test]
fn the_shipped_write_prompt_never_asks_for_a_file_edit() {
    let vars = [("XDG_CONFIG_HOME", Some("$D/cfg".into())), ("HOME", Some("/home/u".into()))];
    let _e = Env::new("no-edit", &vars);
    for out in [OutType::Auto, OutType::Command, OutType::Format, OutType::Hint] {
        for window in ["claude", "shell", "ssh", "other"] {
            let w = prompts::write(&Ctx {
                out,
                window,
                ..Ctx::default()
            });
            assert!(w.contains("@/home/u/bin/net-proxy"), "{out:?} {window}: not this HOME's");
            for tag in ["<edit", "<need_file", "<file"] {
                assert!(!w.contains(tag), "{out:?} {window}: {tag}");
            }
        }
    }
}

#[test]
fn a_users_prompt_file_wins_over_the_shipped_one() {
    let e = Env::new("override", &[("XDG_CONFIG_HOME", Some("$D/cfg".into()))]);
    let d = e.dir.join("cfg/tmux-cockpit/prompts");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("fix.txt"), "Mine on {{platform}}\n\n").unwrap();
    std::fs::write(d.join("write.examples.txt"), "<example id=\"x\" core=\"1\">only mine</example>").unwrap();
    assert_eq!(prompts::fix(), format!("Mine on {}", prompts::platform()));
    assert!(
        prompts::explain().starts_with("You help a user understand"),
        "an absent override keeps the shipped text"
    );
    let write = prompts::write(&Ctx::default());
    assert!(write.ends_with("<examples>\n<example>only mine</example>\n</examples>"), "{write}");
}

#[test]
fn termux_is_named_by_either_variable() {
    let termux = |v: Option<&str>, p: Option<&str>| {
        let _e = Env::new(
            "termux",
            &[("TERMUX_VERSION", v.map(String::from)), ("PREFIX", p.map(String::from))],
        );
        (cockpit_tui::panel::is_termux(), prompts::platform())
    };
    for (v, p) in [(Some("0.118.0"), None), (None, Some("/data/data/com.termux/files/usr"))] {
        let (on, platform) = termux(v, p);
        assert!(on, "{v:?} {p:?}");
        assert!(
            platform.starts_with("an Android tablet or phone running Termux (tmux;"),
            "{platform}"
        );
    }
    let (on, platform) = termux(Some(""), Some("/usr"));
    assert!(!on);
    assert!(!platform.contains("Termux"), "{platform}");
}

/// The whole note for an override at `p` that exists and cannot be read. `p` is
/// there in full, so the file's name is compared at its place in the path and a
/// temp folder of that name cannot stand in for it (#910). The error is the one
/// the test's own read of `p` gives, whichever way the file was made unreadable.
fn unread(p: &Path) -> String {
    let e = std::fs::read_to_string(p).expect_err("the test can read the override");
    format!("cannot read {}: {e}; using the shipped prompt", p.display())
}

#[test]
fn a_broken_prompt_file_falls_back_and_says_why() {
    let e = Env::new("broken", &[("XDG_CONFIG_HOME", Some("$D/cfg".into()))]);
    let d = e.dir.join("cfg/tmux-cockpit/prompts");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("fix.txt"), b"bad \xff byte").unwrap();
    let (fix, note) = prompts::fix_noted();
    assert!(
        fix.starts_with("You correct a draft"),
        "invalid UTF-8 keeps the shipped text: {fix}"
    );
    assert_eq!(note, Some(unread(&d.join("fix.txt"))));

    let p = d.join("explain.txt");
    std::fs::write(&p, "Mine").unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads a mode-000 file anyway; a directory fails for everyone.
    if std::fs::read(&p).is_ok() {
        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
    }
    let (explain, note, _) = prompts::explain_noted();
    assert!(explain.starts_with("You help a user understand"), "{explain}");
    assert_eq!(note, Some(unread(&p)));
    assert_eq!(prompts::write_noted(&Ctx::default()).1, None, "an absent override is no note");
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

/// The fake answers no read of the board's, so the pane has no agent facts: a claude
/// there is not Claude Code to the panel and gets the 80 lines any pane gets (#1359).
/// panel_claude_depth.rs captures an agent's claude deeper, on a real tmux.
#[test]
fn a_claude_pane_without_the_boards_facts_is_captured_and_trimmed() {
    let e = Env::new("capture", &tmux_on_path());
    fake_tmux(&e, "claude\\tclaude\\t/w\\n");
    let c = capture("%5").unwrap();
    assert_eq!((c.name.as_str(), c.cmd.as_str(), c.path.as_str()), ("claude", "claude", "/w"));
    assert_eq!(c.screen, "line1\n\nline2");
    assert_eq!(
        std::fs::read_to_string(e.dir.join("args")).unwrap().trim(),
        "capture-pane -p -J -t %5 -S -80"
    );
}

#[test]
fn a_shell_pane_with_no_window_name_keeps_its_fields() {
    let e = Env::new("capture-shell", &tmux_on_path());
    fake_tmux(&e, "\\tbash\\t/home/u\\n");
    let c = capture("%6").unwrap();
    assert_eq!((c.name.as_str(), c.cmd.as_str(), c.path.as_str()), ("", "bash", "/home/u"));
    assert!(std::fs::read_to_string(e.dir.join("args")).unwrap().contains("-S -80"));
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

/// A test that panics before [`ForkStorm::stop`] still stops its storm: each
/// thread holds a clone of `stop`, so the count is back to 1 once all are joined.
#[test]
fn a_panic_before_stop_still_ends_the_storm() {
    let storm = ForkStorm::start(4);
    let stop = storm.stop.clone();
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _storm = storm;
        panic!("an assert failed");
    }));
    assert!(unwound.is_err());
    assert_eq!(std::sync::Arc::strong_count(&stop), 1, "a storm thread outlived the panic");
}

/// The child of a fork holds a copy of every fd the parent had open, a fake
/// being written among them, until it execs; the fake's own exec meanwhile is
/// ETXTBSY. 200 rewrites of one fake, each run at once, under four threads of
/// such forks.
#[test]
fn a_fresh_fake_execs_while_another_thread_forks() {
    let e = Env::new("busy", &[]);
    let storm = ForkStorm::start(4);
    let busy: Vec<String> = (0..200)
        .filter_map(|i| {
            let p = e.exec("fake", &format!("exit {}", i % 2));
            std::process::Command::new(&p).status().err().map(|err| format!("{i}: {err}"))
        })
        .collect();
    storm.stop();
    assert_eq!(busy, Vec::<String>::new(), "these execs failed");
}

#[test]
fn a_dead_pane_captures_nothing() {
    let e = Env::new("capture-dead", &tmux_on_path());
    e.exec("tmux", "touch \"$D/ran\"; exit 1");
    assert_eq!(capture("%7"), Err(GONE.to_string()));
    // a tmux that never started is None too: the marker tells the two apart
    assert!(e.dir.join("ran").exists(), "tmux never started");
    assert!(!Path::new(&e.dir.join("args")).exists());
    // #2467: the panel's open names why after the pane's id
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["panel", "%7"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    let want = format!("cockpit-tui: cannot capture pane %7: {GONE}\n");
    assert_eq!((out.status.code(), said), (Some(1), want), "the panel's open");
}

#[test]
fn an_override_that_cannot_be_read_is_a_warn_note_on_the_busy_view() {
    use cockpit_tui::panel::app::{App, Level, View};
    use cockpit_tui::panel::capture::Capture;
    let e = Env::new("noted", &[("XDG_CONFIG_HOME", Some("$D/cfg".into()))]);
    // a directory where the file should be: it exists, and reading it fails
    let p = e.dir.join("cfg/tmux-cockpit/prompts/explain.txt");
    std::fs::create_dir_all(&p).unwrap();
    let call = Call {
        claude: e.exec("claude", "cat >/dev/null; exec sleep 1000"),
        timeout: Duration::from_secs(77),
        dir: Some(e.dir.join("cache")),
        effort: Effort::Medium,
    };
    let mut a = App::new("%3", Capture::default());
    a.view = View::ExplainAsk { sel: 0 };
    a.key(crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Enter));
    a.launch(&call);
    let n = a.note.clone().expect("a note");
    assert_eq!(n.level, Level::Warn);
    assert_eq!(n.text, unread(&p));
    assert_eq!(a.timeout, Duration::from_secs(77), "the limit comes from the call");
    a.stop();
}

fn git_init(dir: &Path) {
    let ok = std::process::Command::new("git")
        .args(["-c", "init.defaultBranch=main", "init", "-q"])
        .arg(dir)
        .status()
        .unwrap();
    assert!(ok.success());
}

#[test]
fn a_shell_pane_in_a_repo_carries_its_repo_block() {
    let e = Env::new("capture-repo", &tmux_on_path());
    git_init(&e.dir.join("r"));
    fake_tmux(&e, "w\\tbash\\t$D/r\\n");
    let c = capture_within("%8", BUDGET).unwrap();
    assert!(c.repo.get().starts_with("branch: main (no commits yet)"), "{:?}", c.repo);
}

#[test]
fn an_ssh_pane_or_no_path_carries_no_repo_block() {
    let e = Env::new("capture-ssh", &tmux_on_path());
    git_init(&e.dir.join("r"));
    // rows: the window line tmux prints
    for display in ["w\\tssh\\t$D/r\\n", "w\\tmosh-client\\t$D/r\\n", "w\\tbash\\t\\n"] {
        fake_tmux(&e, display);
        let c = capture("%9").unwrap();
        assert!(ran(&e), "{display}: tmux never started");
        assert_eq!(c.repo.get(), "", "{display}");
    }
}

#[test]
fn a_hung_git_is_killed_with_what_it_forked_at_the_budget() {
    let path = format!("$D:{}", std::env::var("PATH").unwrap_or_default());
    let e = Env::new("repo-hung", &[("PATH", Some(path))]);
    // every call hangs: the rev-parse started beside the config read must die too.
    // Each try has its own repo dir, so a late git from a missed try writes its pid
    // to that try's file, never to the next one's (#727).
    e.exec(
        "git",
        "case \"$2\" in \"$D\"/*) ;; *) exit 1 ;; esac; sleep 1000 & echo $! >> \"$2/kids\"; wait",
    );
    let tries = std::cell::Cell::new(0);
    let run = |b| {
        let r = e.dir.join(tries.replace(tries.get() + 1).to_string());
        std::fs::create_dir(&r).unwrap();
        let got = repo_state_within(&r.display().to_string(), "", b);
        (got, std::fs::read_to_string(r.join("kids")).unwrap_or_default())
    };
    // the kill comes at the budget: rev-parse and config must have written their pid by then
    let both = |(got, kids): &(String, String)| got.is_empty() && kids.lines().count() == 2;
    let got = growing(HUNG_BUDGET, run, both);
    // every try's pids, the missed ones too. Each poll reads the files again, and the
    // first poll that finds every listed pid dead ends the check: a pid written after
    // that poll is not checked.
    let kids = || (0..tries.get()).map(|t| std::fs::read_to_string(e.dir.join(format!("{t}/kids"))).unwrap_or_default());
    // gone, or a zombie its new parent has not reaped yet
    let dead = |k: &str| std::fs::read_to_string(format!("/proc/{k}/stat")).map_or(true, |s| s.contains(") Z "));
    assert!(
        until(|| kids().collect::<String>().lines().all(dead)),
        "{:?} lives",
        kids().collect::<Vec<_>>()
    );
    assert!(got.is_ok(), "every budget missed: {got:?}");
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

#[test]
fn a_status_that_times_out_keeps_the_log() {
    let path = format!("$D:{}", std::env::var("PATH").unwrap_or_default());
    let e = Env::new("repo-status-hung", &[("PATH", Some(path))]);
    fake_git(&e, "status", "exec sleep 1000");
    let dir = e.dir.display().to_string();
    let kept = |got: &String| got.contains("status: timed out") && got.contains("abc1234 first");
    let got = growing(HUNG_BUDGET, |b| repo_state_within(&dir, "", b), kept);
    assert!(got.is_ok(), "every budget missed: {got:?}");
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

/// The panel may start with a dotfiles setup's GIT_DIR, or one of its kin, in
/// its environment: the repo block still describes the pane's own repo.
#[test]
fn an_inherited_git_variable_never_moves_the_repo_block() {
    let rows = [
        ("GIT_DIR", "$D/other/.git"),
        ("GIT_WORK_TREE", "$D/other"),
        ("GIT_COMMON_DIR", "$D/other/.git"),
        ("GIT_INDEX_FILE", "$D/other/.git/index"),
    ];
    let moved: Vec<&str> = rows
        .into_iter()
        .filter(|(var, val)| {
            let mut vars: Vec<_> = REDIRECT.iter().map(|v| (*v, None)).collect();
            vars.extend([
                ("GIT_CONFIG_GLOBAL", Some("/dev/null".into())),
                ("GIT_CONFIG_NOSYSTEM", Some("1".into())),
            ]);
            let e = Env::new("repo-redirect", &vars);
            let pane = pane_and_other(&e);
            let block = |p: &str| repo_state_within(p, "", BUDGET);
            let want = block(&pane);
            assert!(want.starts_with(&format!("branch: main\nroot: {pane}\n")), "{want}");
            // SAFETY: `e` holds the lock, and its drop puts every REDIRECT var back.
            unsafe { fake::set_var(&e.held, var, val.replace("$D", &e.dir.display().to_string())) };
            block(&pane) != want
        })
        .map(|(var, _)| var)
        .collect();
    assert_eq!(moved, Vec::<&str>::new(), "these moved the block");
}

/// No git the panel starts inherits a pathspec mode (#522). No call passes a
/// pathspec yet, so the fake git reports the modes it was handed.
#[test]
fn the_repo_blocks_git_inherits_no_pathspec_mode() {
    let path = format!("$D:{}", std::env::var("PATH").unwrap_or_default());
    let mut vars = vec![("PATH", Some(path))];
    vars.extend(PATHSPEC.iter().map(|v| (*v, Some("1".to_string()))));
    let e = Env::new("repo-pathspec", &vars);
    fake_git(&e, "status", "{ echo ran; env | grep _PATHSPECS=; } > \"$D/seen\"");
    repo_state_within(&e.dir.display().to_string(), "", BUDGET);
    let seen = std::fs::read_to_string(e.dir.join("seen")).unwrap_or_default();
    assert_eq!(seen, "ran\n", "status ran once, with no GIT_*_PATHSPECS");
}

#[test]
fn capture_returns_before_git_answers() {
    let e = Env::new("repo-lazy", &tmux_on_path());
    // git waits for a file the test writes only once capture() is back. `until`, not
    // `while !`: a `[` that errors, as on an unquoted $D in a spaced dir, keeps it
    // waiting, so the config read misses BUDGET and the block is "", where a
    // `while` would end at once and the row would pass without a wait.
    fake_git(&e, "config", "until [ -e \"$D/go\" ]; do sleep 0.01; done");
    fake_tmux(&e, "w\\tbash\\t$D\\n");
    let c = capture_within("%4", BUDGET).unwrap();
    std::fs::write(e.dir.join("go"), "").unwrap();
    assert!(c.repo.get().starts_with("branch: main"), "{:?}", c.repo);
}

// --- #429: the repo block goes only where the shell runs here ---

#[test]
fn a_container_or_unknown_command_pane_carries_no_repo_block() {
    let e = Env::new("capture-container", &tmux_on_path());
    git_init(&e.dir.join("r"));
    // rows: pane_current_command, a folder that is only the local client's;
    // toolbox stands for any command not on the list, and "" for none at all
    for cmd in ["docker", "podman", "kubectl", "lxc", "incus", "nerdctl", "toolbox", ""] {
        fake_tmux(&e, &format!("w\\t{cmd}\\t$D/r\\n"));
        let c = capture("%9").unwrap();
        assert!(ran(&e), "{cmd:?}: tmux never started");
        assert_eq!(c.repo.get(), "", "{cmd:?}");
    }
}

#[test]
fn a_local_shell_editor_or_agent_pane_keeps_its_repo_block() {
    let e = Env::new("capture-local", &tmux_on_path());
    git_init(&e.dir.join("r"));
    // rows: pane_current_command; 2.1.246 is a live Claude renamed to its version
    for cmd in ["zsh", "fish", "nvim", "vim", "claude", "codex", "2.1.246", "cursor-agent"] {
        fake_tmux(&e, &format!("w\\t{cmd}\\t$D/r\\n"));
        let c = capture_within("%9", BUDGET).unwrap();
        assert!(c.repo.get().starts_with("branch: main (no commits yet)"), "{cmd}: {:?}", c.repo);
    }
}

#[test]
fn every_ssh_like_command_carries_no_repo_block() {
    let e = Env::new("capture-ssh-like", &tmux_on_path());
    git_init(&e.dir.join("r"));
    for cmd in cockpit_tui::panel::capture::SSH_LIKE {
        fake_tmux(&e, &format!("w\\t{cmd}\\t$D/r\\n"));
        let c = capture("%9").unwrap();
        assert!(ran(&e), "{cmd}: tmux never started");
        assert_eq!(c.repo.get(), "", "{cmd}");
    }
}

/// The word after `--effort` in an argv written one per line.
fn effort_in(argv: &str) -> Option<&str> {
    let mut lines = argv.lines();
    lines.position(|l| l == "--effort")?;
    lines.next()
}

/// COCKPIT_PANEL_EFFORT (`@cockpit_panel_effort`, passed by cockpit-panel) is
/// the call's `--effort`.
#[test]
fn the_panel_effort_is_the_calls_effort() {
    let e = Env::new(
        "effort",
        &[
            ("COCKPIT_PANEL_EFFORT", Some("low".into())),
            ("COCKPIT_CLAUDE", Some("$D/claude".into())),
            ("XDG_CACHE_HOME", Some("$D/cache".into())),
        ],
    );
    e.exec("claude", "printf '%s\\n' \"$@\" > \"$D/argv\"\necho ok");
    let call = Call::from_env();
    assert_eq!(call.effort, Effort::Low);
    let mut req = Request::spawn(&call, "S", "p", "haiku");
    assert!(until(|| req.poll().is_some()));
    let argv = std::fs::read_to_string(e.dir.join("argv")).unwrap();
    assert_eq!(effort_in(&argv), Some("low"), "{argv}");
}

/// Unset, empty or not one of the CLI's words, the effort is `medium`.
#[test]
fn a_missing_or_unknown_panel_effort_is_medium() {
    let rows = [("unset", None), ("empty", Some("")), ("shell", Some("max$(touch x)"))];
    for (row, v) in rows {
        let _e = Env::new("effort-bad", &[("COCKPIT_PANEL_EFFORT", v.map(String::from))]);
        assert_eq!(Call::from_env().effort, Effort::Medium, "{row}");
    }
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

/// #1666: a local Explain's tools and caps follow the panel's effort, which the panel and
/// its call both read from COCKPIT_PANEL_EFFORT. Low is the text call with the plain
/// prompt, medium reads under the explore caps, high and up under larger ones.
#[test]
fn a_local_explains_profile_follows_the_panel_effort() {
    use cockpit_tui::panel::app::{App, View};
    let e = Env::new(
        "effort-explain",
        &[
            ("COCKPIT_PANEL_EFFORT", None),
            ("COCKPIT_PANEL_TIMEOUT", None),
            ("COCKPIT_CLAUDE", Some("$D/claude".into())),
            ("XDG_CACHE_HOME", Some("$D/cache".into())),
        ],
    );
    // argv renamed in whole, so a row never reads a file half written; a reading row's
    // answer is claude's result event (#1881), a text row's its stdout
    let ok = fake::result_event("ok");
    e.exec(
        "claude",
        &format!(
            "cat >/dev/null\nprintf '%s\\n' \"$@\" > \"$D/argv.tmp\"\nmv \"$D/argv.tmp\" \"$D/argv\"\n\
             case \" $* \" in *' stream-json '*) cat <<'EV'\n{ok}\nEV\n;; *) echo ok ;; esac"
        ),
    );
    let repo = e.dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let r = repo.display().to_string();
    let reads = Some("Read,Grep,Glob");
    // rows: the level, its --tools, --add-dir and --max-budget-usd, and its timeout in seconds
    let rows = [
        (Effort::Low, Some(""), None, None, 120),
        (Effort::Medium, reads, Some(r.as_str()), Some("0.15"), 90),
        (Effort::High, reads, Some(r.as_str()), Some("0.5"), 300),
        (Effort::XHigh, reads, Some(r.as_str()), Some("0.5"), 300),
        (Effort::Max, reads, Some(r.as_str()), Some("0.5"), 300),
    ];
    let mut wrong = vec![];
    for (level, tools, dir, budget, secs) in rows {
        // SAFETY: under the lock the Env holds for the whole test.
        unsafe { fake::set_var(&e.held, "COCKPIT_PANEL_EFFORT", level.as_str()) };
        let _ = std::fs::remove_file(e.dir.join("argv"));
        let mut a = App::new("%3", pane("bash", &r));
        a.view = View::ExplainAsk { sel: 0 };
        a.key(crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Enter));
        let plain = a.request_parts().expect("an Explain").0 == prompts::explain();
        let explores = a.explores(&Flow::Explain);
        let call = Call::from_env();
        let out = until(|| {
            a.launch(&call);
            a.req.is_some()
        });
        assert!(out, "{level:?}: the call never went out");
        assert!(until(|| e.dir.join("argv").exists()), "{level:?}: the stand-in never ran");
        let argv = std::fs::read_to_string(e.dir.join("argv")).unwrap();
        a.stop();
        let args: Vec<&str> = argv.lines().collect();
        let at = |flag: &str| args.iter().position(|x| *x == flag).and_then(|i| args.get(i + 1).copied());
        let got = (at("--effort"), at("--tools"), at("--add-dir"), at("--max-budget-usd"));
        let got = (got, a.timeout.as_secs(), explores, plain);
        let low = level == Effort::Low;
        let want = ((Some(level.as_str()), tools, dir, budget), secs, !low, low);
        if got != want {
            wrong.push(format!("{level:?}: got {got:?}, want {want:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// #1666: an ssh pane, whose folder may be another machine's, and a pane tmux gives no
/// folder keep an Explain on the text call at every effort.
#[test]
fn a_remote_or_folderless_explain_reads_nothing_at_any_effort() {
    use cockpit_tui::panel::app::App;
    let e = Env::new("effort-remote", &[("COCKPIT_PANEL_EFFORT", None)]);
    let repo = e.dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let r = repo.display().to_string();
    for level in Effort::ALL {
        // SAFETY: under the lock the Env holds for the whole test.
        unsafe { fake::set_var(&e.held, "COCKPIT_PANEL_EFFORT", level.as_str()) };
        for (cmd, dir) in [("ssh", r.as_str()), ("bash", "")] {
            let a = App::new("%3", pane(cmd, dir));
            let got = (a.profile_for(&Flow::Explain), a.explores(&Flow::Explain));
            assert_eq!(got, (Profile::TEXT, false), "{level:?} {cmd} {dir:?}");
        }
    }
}

/// claude's CLAUDE_CODE_EFFORT_LEVEL beats `--effort`, so the call goes without it.
#[test]
fn claudes_own_effort_variable_never_reaches_the_call() {
    let e = Env::new(
        "effort-env",
        &[
            ("CLAUDE_CODE_EFFORT_LEVEL", Some("max".into())),
            ("COCKPIT_CLAUDE", Some("$D/claude".into())),
            ("XDG_CACHE_HOME", Some("$D/cache".into())),
        ],
    );
    e.exec("claude", "env > \"$D/env\"\necho ok");
    let mut req = Request::spawn(&Call::from_env(), "S", "p", "haiku");
    assert!(until(|| req.poll().is_some()));
    let env = std::fs::read_to_string(e.dir.join("env")).unwrap();
    assert!(!env.lines().any(|l| l.starts_with("CLAUDE_CODE_EFFORT_LEVEL=")), "{env}");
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

/// The hash covers the files the write read, as read: trimmed, and the explore
/// file only for a write that explores.
#[test]
fn a_write_hashes_the_prompt_files_it_loaded() {
    let e = Env::new("hash-loaded", &[("XDG_CONFIG_HOME", Some("$D/cfg".into()))]);
    overrides(&e, &[("write", "mine\n"), ("write.explore", "look\n")]);
    let ex = shipped_examples();
    let (_, _, plain) = prompts::write_noted(&Ctx::default());
    assert_eq!(plain, prompts::files_hash(&["mine", ex]));
    let (_, _, explore) = prompts::write_explore_noted(&Ctx::default());
    assert_eq!(explore, prompts::files_hash(&["mine", ex, "look"]));
}

/// Each read of the kernel's uuid file differs, as a file edited between two
/// reads would: the hash must come from the read the prompt was built from.
#[test]
fn the_hash_is_of_the_read_the_prompt_came_from() {
    let uuid = Path::new("/proc/sys/kernel/random/uuid");
    if !uuid.exists() {
        eprintln!("SKIP the_hash_is_of_the_read_the_prompt_came_from: no {}", uuid.display());
        return;
    }
    let e = Env::new("hash-one-read", &[("XDG_CONFIG_HOME", Some("$D/cfg".into()))]);
    let d = overrides(&e, &[]);
    std::os::unix::fs::symlink(uuid, d.join("write.txt")).unwrap();
    // the uuid has no {{examples}}, so the system prompt is the text read
    let (system, _, h) = prompts::write_noted(&Ctx::default());
    assert_eq!(h, prompts::files_hash(&[&system, shipped_examples()]));
}

/// As above, for the explore text: an exploring write's hash covers the explore
/// read its prompt ends with, not a second one.
#[test]
fn an_exploring_writes_hash_is_of_the_explore_read_it_sent() {
    let uuid = Path::new("/proc/sys/kernel/random/uuid");
    if !uuid.exists() {
        eprintln!(
            "SKIP an_exploring_writes_hash_is_of_the_explore_read_it_sent: no {}",
            uuid.display()
        );
        return;
    }
    let e = Env::new("hash-explore-read", &[("XDG_CONFIG_HOME", Some("$D/cfg".into()))]);
    let d = overrides(&e, &[]);
    std::os::unix::fs::symlink(uuid, d.join("write.explore.txt")).unwrap();
    let (system, _, h) = prompts::write_explore_noted(&Ctx::default());
    // the explore section follows the write prompt's last blank line
    let (_, explore) = system.rsplit_once("\n\n").unwrap();
    let write = prompts::WRITE.trim_end_matches('\n');
    assert_eq!(h, prompts::files_hash(&[write, shipped_examples(), explore]));
}

#[test]
fn a_plain_write_hash_ignores_the_explore_file() {
    let e = Env::new("hash-plain", &[("XDG_CONFIG_HOME", Some("$D/cfg".into()))]);
    let before = prompts::write_noted(&Ctx::default()).2;
    overrides(&e, &[("write.explore", "edited")]);
    assert_eq!(prompts::write_noted(&Ctx::default()).2, before);
}

/// Was the rig's `the_prompt_hash_follows_each_override_explore_included`.
#[test]
fn each_override_file_moves_an_exploring_writes_hash() {
    let e = Env::new("hash-each", &[("XDG_CONFIG_HOME", Some("$D/cfg".into()))]);
    let mut seen = vec![prompts::write_explore_noted(&Ctx::default()).2];
    for name in ["write", "write.examples", "write.explore"] {
        overrides(&e, &[(name, &format!("{name} edited"))]);
        let h = prompts::write_explore_noted(&Ctx::default()).2;
        assert!(!seen.contains(&h), "{name}.txt did not change the hash");
        seen.push(h);
    }
}

/// An `explain.explore.txt` override replaces a local Explain's reading section,
/// as `write.explore.txt` replaces an exploring write's, and moves its hash (#1649).
#[test]
fn an_explain_explore_override_replaces_a_local_explains_reading_section() {
    use cockpit_tui::data::workdir::WorkDir;
    use cockpit_tui::panel::app::{App, View};
    use cockpit_tui::panel::capture::Capture;
    let e = Env::new(
        "explain-explore",
        &[("XDG_CONFIG_HOME", Some("$D/cfg".into())), ("COCKPIT_PANEL_EFFORT", None)],
    );
    let local = || {
        let path = "/home/u/proj".to_string();
        let work = WorkDir {
            dir: path.clone(),
            ..Default::default()
        };
        let cap = Capture {
            cmd: "bash".into(),
            path,
            work,
            ..Default::default()
        };
        let mut a = App::new("%3", cap);
        a.view = View::ExplainAsk { sel: 0 };
        a.key(crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Enter));
        a.request_hashed().expect("an Explain")
    };
    let (_, before) = local();
    overrides(&e, &[("explain.explore", "look\n")]);
    let ((system, ..), after) = local();
    assert_eq!(system, format!("{}\n\nlook", prompts::explain()), "the override is the section");
    assert_ne!(after, before, "the override moves the hash");
}

/// #1359: with no board facts (the fake answers none of the board's reads) no command
/// and no window name makes the pane Claude Code: a claude in any case, the version
/// title and a shell in a window named claude all get the 80 lines any pane gets.
#[test]
fn without_the_boards_facts_no_command_or_name_is_captured_deeper() {
    let mut bad = Vec::new();
    let rows = [
        ("work", "CLAUDE", "-S -80"),
        ("work", "Claude", "-S -80"),
        // the native install's process title, as agentid::claude_cmd reads it
        ("work", "2.1.318", "-S -80"),
        ("work", "claudex", "-S -80"),
        ("claude", "zsh", "-S -80"),
        ("Claude", "claude", "-S -80"),
    ];
    for (name, cmd, want) in rows {
        let e = Env::new("capture-case", &tmux_on_path());
        fake_tmux(&e, &format!("{name}\\t{cmd}\\t/w\\n"));
        capture("%8").unwrap();
        let args = std::fs::read_to_string(e.dir.join("args")).unwrap();
        if !args.trim().ends_with(want) {
            bad.push(format!("{name} · {cmd}: want {want}, got {}", args.trim()));
        }
    }
    assert!(bad.is_empty(), "{} of {} rows wrong:\n{}", bad.len(), rows.len(), bad.join("\n"));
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

#[test]
fn the_call_starts_with_the_three_variables_set_when_absent() {
    let (env, _) = call_env("quiet", &[]);
    for k in QUIET {
        assert!(env.contains(&format!("{k}=1")), "{k}=1 missing:\n{}", env.join("\n"));
    }
}

/// claude reads an empty DISABLE_TELEMETRY or DISABLE_ERROR_REPORTING as unset,
/// the documented way to turn either back on, so an empty value is the user's too.
#[test]
fn a_value_the_user_set_reaches_the_call_unchanged_and_the_rest_are_set() {
    let set = [("DISABLE_TELEMETRY", "0"), ("DISABLE_ERROR_REPORTING", "")];
    let (env, _) = call_env("quiet-user", &set);
    let want = ["DISABLE_TELEMETRY=0", "DISABLE_ERROR_REPORTING=", "DISABLE_AUTOUPDATER=1"];
    for w in want {
        assert!(env.iter().any(|l| l == w), "{w} missing:\n{}", env.join("\n"));
    }
}

/// Only the child gets them: the panel's own process, and so the user's shell
/// and every other process it starts, goes on without them.
#[test]
fn the_panels_own_environment_stays_without_the_three() {
    let (_, own) = call_env("quiet-own", &[]);
    assert_eq!(own, [None, None, None], "the panel's own env after a call, {QUIET:?}");
}

// --- #970: an ask's walk up for a `.git` stops at the user's HOME ---

/// `ask::load` hands `load_in` the HOME of this moment, so neither a `.git` in
/// HOME (dotfiles) nor one above it is a project, and a file in a plain folder
/// under HOME has that folder as its repo. A `.git` is planted in HOME and one
/// in the dir HOME sits in. A walk that looks in HOME finds HOME's first, before
/// the developer's checkout or a `.git` above the temp dir, and the read check
/// refuses that folder for being HOME or holding it. A home set too low has no
/// project at all. Paths are canonical, and HOME's value goes through `load`'s
/// own canonicalizing, so a linked temp dir holds.
#[test]
fn an_asks_walk_up_stops_at_home() {
    let e = Env::new("askhome", &[("HOME", Some("$D/home".into()))]);
    let d = e.dir.canonicalize().unwrap();
    std::fs::create_dir_all(d.join(".git")).unwrap();
    std::fs::create_dir_all(d.join("home/.git")).unwrap();
    std::fs::create_dir_all(d.join("home/notes")).unwrap();
    let f = d.join("home/notes/x.md");
    std::fs::write(&f, "a\nb\n").unwrap();
    let got = cockpit_tui::panel::ask::load(&f, 1, 2).map(|a| a.repo);
    assert_eq!(got, Ok(d.join("home/notes")), "a plain folder under HOME, a .git in and above it");
}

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

/// The write's note reads the same denies (`request::read_denied`): a ref to the
/// credentials under a set config dir is a secret it may not read, as one under
/// `~/.claude` still is.
#[test]
fn a_ref_to_the_set_config_dirs_credentials_is_denied() {
    let _e = Env::new("cfg-ref", &[("CLAUDE_CONFIG_DIR", Some("/c/cfg".into()))]);
    let home = Some(Path::new("/h/u"));
    let rows = [
        ("/c/cfg/.credentials.json", true),
        ("/h/u/.claude/.credentials.json", true),
        ("/c/cfg/settings.json", false),
        ("/c/cfgx/.credentials.json", false),
    ];
    let wrong: Vec<&str> = rows
        .iter()
        .filter(|(p, want)| read_denied(Path::new(p), home) != *want)
        .map(|r| r.0)
        .collect();
    assert_eq!(wrong, [] as [&str; 0]);
}

/// Claude Code's global config holds account ids, MCP servers that can carry tokens
/// and each project's last prompt (#1431). A set CLAUDE_CONFIG_DIR holds it as
/// `.claude.json` (`.claude-custom-oauth.json` under a custom OAuth URL), with a
/// `.claude.json.backup` an older Claude Code kept beside it, its copies in
/// `backups/` and the older `.config.json` that Claude Code 2.1.332 still reads in
/// its place, with its `.config.json.<x>` copies. A read-only call denies each
/// there, and still at its default place:
/// `~/.claude*.json*`, and the other two under `~/.claude`. `~/.claude/.claude*.json*`
/// is the global config of a claude run with CLAUDE_CONFIG_DIR=~/.claude, which the
/// panel's own environment need not share.
#[test]
fn a_set_config_dir_denies_its_global_config_beside_homes() {
    let _e = Env::new("cfg-global", &[("CLAUDE_CONFIG_DIR", Some("/c/cfg".into()))]);
    let want = [
        "Read(~/.claude*.json*)",
        "Read(~/.claude/.claude*.json*)",
        "Read(~/.claude/.config.json*)",
        "Read(~/.claude/backups/**)",
        "Read(//c/cfg/.claude*.json*)",
        "Read(//c/cfg/.config.json*)",
        "Read(//c/cfg/backups/**)",
    ];
    for research in [false, true] {
        let word = deny_word(research);
        let rules: Vec<&str> = word.split(',').collect();
        let missing: Vec<&str> = want.into_iter().filter(|r| !rules.contains(r)).collect();
        assert_eq!(missing, [] as [&str; 0], "research {research}: {word}");
    }
}

/// The write's note reads the same denies: a ref to the global config, by any of its
/// names, is a secret under a set config dir and at its default place. A `*` in a
/// rule never crosses a `/`, as in gitignore, so the files in `~/.claude/` and in
/// the set dir's own `.claude/` stay readable.
#[test]
fn a_ref_to_the_set_config_dirs_global_config_is_denied() {
    let _e = Env::new("cfg-global-ref", &[("CLAUDE_CONFIG_DIR", Some("/c/cfg".into()))]);
    let home = Some(Path::new("/h/u"));
    let rows = [
        ("/c/cfg/.claude.json", true),
        ("/c/cfg/.claude-custom-oauth.json", true),
        ("/c/cfg/.claude.json.backup", true),
        ("/c/cfg/.config.json", true),
        ("/c/cfg/.config.json.backup", true),
        ("/c/cfg/backups/.claude.json.backup.1", true),
        ("/h/u/.claude.json", true),
        ("/h/u/.claude-custom-oauth.json", true),
        ("/h/u/.claude.json.backup", true),
        ("/h/u/.claude/.claude.json", true),
        ("/h/u/.claude/.config.json", true),
        ("/h/u/.claude/.config.json.backup", true),
        ("/h/u/.claude/backups/.claude.json.backup.1", true),
        ("/c/cfgx/.claude.json", false),
        ("/c/cfg/.claude/x.json", false),
        ("/h/u/.claude/x/.claude.json", false),
        ("/h/u/.claude/settings.json", false),
        ("/h/u/.claude/projects/-w/s1.json", false),
        ("/h/u/.config.json", false),
    ];
    let wrong: Vec<&str> = rows
        .iter()
        .filter(|(p, want)| read_denied(Path::new(p), home) != *want)
        .map(|r| r.0)
        .collect();
    assert_eq!(wrong, [] as [&str; 0]);
}

/// An empty CLAUDE_CONFIG_DIR reads as unset, as scripts/lib/claudedir.sh reads it:
/// the deny list names the credentials under `~/.claude` alone, as before #1428, and
/// the transcript dir is under `$HOME/.claude`.
#[test]
fn an_empty_or_unset_config_dir_is_homes() {
    for (tag, v) in [("cfg-empty", Some(String::new())), ("cfg-unset", None)] {
        let e = Env::new(tag, &[("CLAUDE_CONFIG_DIR", v), ("HOME", Some("$D".into()))]);
        for research in [false, true] {
            let want = ["Read(~/.claude/.credentials.json)"];
            assert_eq!(credential_denies(research), want, "{tag}, research {research}");
        }
        let want = e.dir.join(".claude/projects/-w/s1/subagents");
        assert_eq!(subagents::dir_of(&transcript::roots(&[]), "", "s1", "/w"), Some(want), "{tag}");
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

/// A set CLAUDE_CONFIG_DIR that no rule can name exactly refuses a read-only call
/// before claude starts, in a line naming the variable: a relative dir (a rule reads
/// it against the call's cwd), one not UTF-8 (the rules reach claude as text), or one
/// holding a glob character. A call without the rule would leave the credentials
/// readable with nothing said.
#[test]
fn a_config_dir_no_rule_can_name_refuses_a_read_only_call() {
    let cases: [(&str, &[u8], &str); 3] = [
        ("cfg-rel", b"rel/cfg", "is not an absolute path"),
        ("cfg-glob", b"/c/cfg[1]", "holds a glob character"),
        ("cfg-bytes", b"/c/\xffcfg", "is not UTF-8"),
    ];
    for (tag, dir, why) in cases {
        let line = config_dir_refusal(tag, dir);
        assert!(line.starts_with("CLAUDE_CONFIG_DIR ") && line.contains(why), "{tag}: {line}");
    }
}

/// A CLAUDE_CONFIG_DIR with a control character refuses a read-only call, as a read
/// dir with one is refused: one rule holds both (`request::path_text`, #1433). The
/// line shows the character escaped, never raw.
#[test]
fn a_config_dir_with_a_control_character_refuses_a_read_only_call() {
    let cases: [(&str, &[u8]); 2] = [("cfg-newline", b"/c/a\nb"), ("cfg-tab", b"/c/a\tb")];
    for (tag, dir) in cases {
        let line = config_dir_refusal(tag, dir);
        let end = refused_for("holds a control, bidi, line separator or paragraph separator character");
        assert!(line.starts_with("CLAUDE_CONFIG_DIR ") && line.ends_with(&end), "{tag}: {line}");
        assert!(!line.contains(['\n', '\t']), "{tag}: {line:?}");
    }
}

/// A CLAUDE_CONFIG_DIR with a bidi character refuses a read-only call, by the read
/// dir's rule too (#1433).
#[test]
fn a_config_dir_with_a_bidi_character_refuses_a_read_only_call() {
    let line = config_dir_refusal("cfg-bidi", "/c/a\u{202e}b".as_bytes());
    let end = refused_for("holds a control, bidi, line separator or paragraph separator character");
    assert!(line.starts_with("CLAUDE_CONFIG_DIR ") && line.ends_with(&end), "{line}");
}

/// #1850: a CLAUDE_CONFIG_DIR with U+2028 or U+2029 refuses a read-only call, by the read
/// dir's rule too. No rule is made for such a dir, so the call must not start. The line shows
/// the character escaped, never raw.
#[test]
fn a_config_dir_with_a_line_or_paragraph_separator_refuses_a_read_only_call() {
    for (tag, c) in [("cfg-ls", '\u{2028}'), ("cfg-ps", '\u{2029}')] {
        let line = config_dir_refusal(tag, format!("/c/a{c}b").as_bytes());
        let end = refused_for("holds a control, bidi, line separator or paragraph separator character");
        assert!(line.starts_with("CLAUDE_CONFIG_DIR ") && line.ends_with(&end), "{tag}: {line}");
        assert!(!line.contains(c), "{tag}: {line:?}");
    }
}

/// Claude Code 2.1.331 split its deny list at a comma or a space after a `)` inside
/// a rule, so a rule for a dir holding `),` or `) ` denied nothing (measured, #1433).
/// A CLAUDE_CONFIG_DIR holding a `)` refuses a read-only call.
#[test]
fn a_config_dir_with_a_closing_parenthesis_refuses_a_read_only_call() {
    let line = config_dir_refusal("cfg-rparen", b"/c/a)b");
    let end = refused_for("holds a closing parenthesis");
    assert!(line.starts_with("CLAUDE_CONFIG_DIR ") && line.ends_with(&end), "{line}");
}

/// A comma, a `(` and a space in a CLAUDE_CONFIG_DIR each left the rule whole: with
/// it Claude Code 2.1.331 refused the credentials and read a file beside them
/// (measured one at a time, #1433). So a dir holding them, "Application Support"
/// among them, keeps its rules, whole, last in the deny word. Its splitter's one
/// flag turns off at each rule's closing `)`, so the comma before the next rule
/// still splits the word there (read from the 2.1.331 and 2.1.332 binaries, #1431).
#[test]
fn a_config_dir_with_a_comma_paren_or_space_keeps_its_rule() {
    let _e = Env::new("cfg-held", &[("CLAUDE_CONFIG_DIR", Some("/c/a,b(c d".into()))]);
    let rules = ",Read(//c/a,b(c d/.credentials.json),Read(//c/a,b(c d/.claude*.json*),\
                 Read(//c/a,b(c d/.config.json*),Read(//c/a,b(c d/backups/**)";
    for research in [false, true] {
        let word = deny_word(research);
        assert!(word.ends_with(rules), "research {research}: {word}");
    }
}

/// A CLAUDE_CONFIG_DIR that is not UTF-8 still names Claude Code's dir, so the
/// transcript reader looks under it, never under `~/.claude` in its place.
#[test]
fn a_config_dir_not_utf8_names_the_transcript_dir() {
    let e = Env::new("cfg-transcript", &[("CLAUDE_CONFIG_DIR", None), ("HOME", Some("$D".into()))]);
    let dir = OsStr::from_bytes(b"/c/\xffcfg");
    // SAFETY: as above.
    unsafe { fake::set_var(&e.held, "CLAUDE_CONFIG_DIR", dir) };
    let want = Path::new(dir).join("projects/-w/s1/subagents");
    assert_eq!(subagents::dir_of(&transcript::roots(&[]), "", "s1", "/w"), Some(want));
}

/// #1066: this binary reads tmux through the product's plain `tmux`
/// (`AGENT_GLOB` in `data.rs`). Under the runner that finds no server; started by
/// hand from inside a tmux session it would read the caller's, so it is refused.
#[test]
fn the_binary_runs_with_no_tmux_session_of_the_callers() {
    // sibling rows set TMUX_TMPDIR and unset TMUX for the whole process under fake's lock,
    // which the check takes for its read (#1089, #1110)
    fake::checked_tmux();
}

/// #1089: started with no TMUX_TMPDIR, no test of this binary reaches a plain `tmux`:
/// the product's own call refuses it, and a stub first on PATH gets no call.
#[test]
fn started_bare_no_test_reaches_a_plain_tmux() {
    // the lock: this reads PATH, which sibling rows set for the whole process
    let _l = fake::env_lock();
    let calls = fake::unchecked_tmux_calls("started_bare_no_test_reaches_a_plain_tmux");
    assert_eq!(calls, Vec::<String>::new());
}

// --- #1597: with no HOME and a relative XDG variable there is no XDG base folder ---

/// The board keeps no board.state: none is read and none written. This was the board's
/// behaviour before, through its own absolute-path check; now it is store::xdg_dir's.
#[test]
fn with_no_state_folder_the_board_keeps_no_state() {
    let _e = Env::new("nostate", &[("HOME", None), ("XDG_STATE_HOME", Some("rel".into()))]);
    assert_eq!(cockpit_tui::board::state_path(), None);
}

/// The child half of the row below: no config folder, so no override is read.
#[test]
fn no_config_folder_child() {
    if std::env::var_os(fake::HOMELESS).is_some() {
        assert_eq!(prompts::load("write", "shipped"), ("shipped".to_string(), None));
    }
}

/// With no config folder the shipped prompt goes, though a file waits in the cwd where a
/// path made from the unset HOME would find it.
#[test]
fn with_no_config_folder_the_shipped_prompt_goes() {
    let e = Env::new("nocfg", &[]);
    let d = e.dir.join(".config/tmux-cockpit/prompts");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("write.txt"), "planted").unwrap();
    fake::passes_homeless(&e.held, "no_config_folder_child", &e.dir, &[("XDG_CONFIG_HOME", "rel")]);
}

/// The child half of the row below: no cache folder, so the call is refused.
#[test]
fn no_call_folder_child() {
    if std::env::var_os(fake::HOMELESS).is_some() {
        let mut req = Request::spawn(&Call::from_env(), "S", "p", "haiku");
        let mut got = None;
        assert!(until(|| {
            got = req.poll();
            got.is_some()
        }));
        let want = "no folder for the panel's calls: HOME and XDG_CACHE_HOME are unset or relative";
        assert_eq!(got, Some(Err(Fail::Failed(want.into()))));
    }
}

/// With no cache folder a call has no folder to start in or to write its system prompt
/// to, so it is refused, and nothing is written in the cwd.
#[test]
fn with_no_cache_folder_a_call_is_refused_and_writes_nothing() {
    let e = Env::new("nocall", &[("COCKPIT_CLAUDE", Some("$D/claude".into()))]);
    e.exec("claude", "echo ok");
    let cwd = e.dir.join("cwd");
    std::fs::create_dir(&cwd).unwrap();
    fake::passes_homeless(&e.held, "no_call_folder_child", &cwd, &[("XDG_CACHE_HOME", "rel")]);
    assert_eq!(std::fs::read_dir(&cwd).unwrap().count(), 0, "a file was written in the cwd");
}

/// The child half of the row below: no cache folder, so nothing is seen and the mark
/// goes nowhere. Its cwd is the repo.
#[test]
fn no_seen_folder_child() {
    if std::env::var_os(fake::HOMELESS).is_some() {
        let repo = std::env::current_dir().unwrap().display().to_string();
        let mut c = cockpit_tui::panel::changes::Collector::from_env();
        c.git_budget = BUDGET;
        let mut l = cockpit_tui::panel::look::Looks::new(c);
        l.ahead(&repo);
        assert!(until(|| {
            l.poll();
            l.shown().is_some()
        }));
        let head = l.shown().map(|(h, _)| h);
        assert_eq!(head.as_deref(), Some("first look here: the newest commits"));
        assert!(l.drawn().is_none(), "a mark was written");
    }
}

/// With no cache folder an Explain's list is a first look and no mark is written, though
/// one waits in the repo, the cwd, where a path made from the unset HOME would find it.
#[test]
fn with_no_cache_folder_nothing_is_seen_and_no_mark_is_written() {
    use cockpit_tui::panel::changes::{mark_seen, repo_key};
    let e = Env::new("noseen", &[]);
    let repo = e.dir.join("r");
    std::fs::create_dir(&repo).unwrap();
    setup_git(&repo, &["init", "-q", "-b", "main"]);
    setup_git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let store = repo.join(".cache/tmux-cockpit/panel/seen");
    let key = repo_key(repo.to_str().unwrap());
    mark_seen(&store, &key, &"a".repeat(40), 1).unwrap();
    let mark = std::fs::read(store.join(&key)).unwrap();
    fake::passes_homeless(&e.held, "no_seen_folder_child", &repo, &[("XDG_CACHE_HOME", "rel")]);
    assert_eq!(std::fs::read_dir(&store).unwrap().count(), 1, "another file in the seen folder");
    assert_eq!(std::fs::read(store.join(&key)).unwrap(), mark, "the mark was replaced");
}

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

/// #2459: a filter-config read that fails any other way than git config's "no match" exit 1 leaves
/// the filters unknown, so the block starts no git that could run the repo's own filter. A fake git
/// first on PATH kills itself for `config`, a signal and no exit code, and runs the real git for
/// the rest.
#[test]
fn a_repo_block_whose_config_read_fails_runs_no_filter() {
    let e = Env::new("config-killed", &[]);
    let marker = e.dir.join("filter-ran");
    let r = filtered_repo(&e.dir, &marker);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let real = std::env::split_paths(&path)
        .map(|d| d.join("git"))
        .find(|g| g.is_file())
        .expect("git on PATH");
    let bin = e.dir.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let fake = bin.join("git");
    let body = format!(
        "#!/bin/sh\nfor a; do [ \"$a\" = config ] && kill -KILL $$; done\nexec '{}' \"$@\"\n",
        real.display()
    );
    fake::write_exec(&fake, &body);
    let mut p = std::ffi::OsString::from(&bin);
    p.push(":");
    p.push(&path);
    let o = block_in_child(&r, Some(&p), false);
    let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success(), "{:?} {out} {err}", o.status);
    assert!(!marker.exists(), "the repo's clean filter ran: {out} {err}");
    assert!(out.contains("block=[]"), "{out}");
}

/// #2459: under a parent that ignores SIGCHLD, every wait fails with ECHILD (waitpid(2)). The block's
/// filter-config read then says so, as a failure and not a timeout, and the block is left out.
#[test]
fn a_repo_block_whose_config_wait_fails_says_why() {
    let e = Env::new("unwaited", &[]);
    let r = filtered_repo(&e.dir, &e.dir.join("filter-ran"));
    let o = block_in_child(&r, None, true);
    let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success(), "{:?} {out} {err}", o.status);
    assert!(out.contains("block=[]"), "{out}");
    assert!(
        err.contains("cockpit-tui: repo block: git config could not be waited for: "),
        "{err}"
    );
}

/// The child of the two tests above: the block of `REPO_BLOCK_CHILD`, on stdout. Run alone it does
/// nothing.
#[test]
fn repo_block_child() {
    let Some(dir) = std::env::var_os("REPO_BLOCK_CHILD") else {
        return;
    };
    println!("block=[{}]", repo_state_within(&dir.to_string_lossy(), "", BUDGET));
}
