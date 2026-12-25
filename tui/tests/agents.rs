//! `claude agents --json` off the fetch path and its cache file (#492 fix 5).
//! Gates use files and polls, never a clock: the stub waits on a `go` file.
mod fake;

use cockpit_tui::data::agents::lookups;
use cockpit_tui::data::agents::read_file;
use cockpit_tui::data::agents::set_background;
use cockpit_tui::data::{Field, list_panes};
use fake::write_exec;

use std::path::{Path, PathBuf};

/// field 22 of a stat line is `start`
fn stat(start: &str) -> String {
    format!("100 (cl aude) S 1 100 100 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 {start} 0 0\n")
}

struct Rig<'a> {
    dir: PathBuf,
    old: Vec<(&'static str, Option<String>)>,
    /// how long the drop waits for the lookups to end before it gives up
    wait: std::time::Duration,
    /// the shell the give-up execs: [`SH`], or a missing file for a box without one
    sh: PathBuf,
    held: fake::Held<'a>,
}

/// A lookup ends within the product's own 2.5 s deadline, so one still running after
/// this is a thread that hangs, on a box however loaded (#969).
const DROP_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// Each variable back to the value it had, or unset again, under fake's lock.
fn put_back(held: &fake::EnvHeld, old: &[(&'static str, Option<String>)]) {
    for (k, v) in old {
        // SAFETY: fake's environment lock is held, as it was when these were set.
        unsafe {
            match v {
                Some(v) => fake::set_var(held, k, v),
                None => fake::remove_var(held, k),
            }
        }
    }
}

/// Polls until no lookup thread is left. False once `bound` has passed with one still running.
fn lookups_end_within(bound: std::time::Duration) -> bool {
    let end = std::time::Instant::now() + bound;
    while lookups() > 0 {
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    true
}

impl Rig<'_> {
    /// One agent pane, pid 100, no @cockpit_session, in a fake proc root at start `5`.
    /// `claude` runs `claude_body` and logs one line per call to `forks`.
    fn new(tag: &str, claude_body: &str) -> Rig<'static> {
        Rig::with(tag, claude_body, true)
    }

    /// `board` false is a one-shot caller (`--json`, `--rows`): it waits for the lookup.
    fn with(tag: &str, claude_body: &str, board: bool) -> Rig<'static> {
        Rig::build(tag, claude_body, board, fake::Held::Own(fake::env_lock()))
    }

    /// `held` is fake's environment lock, held from here to the rig's drop: [`Rig::with`]
    /// hands the rig its own, a [`Dev`] lends its.
    fn build<'a>(tag: &str, claude_body: &str, board: bool, held: fake::Held<'a>) -> Rig<'a> {
        // every rig comes through here, `new`, `with` and `inside` alike: the runner unset
        // the caller's log, cache and state, which a lookup uses (#1066), and a sibling
        // writes XDG_CACHE_HOME under the lock this is checked under (#1110)
        fake::checked_state_held(held.token());
        let dir = std::env::temp_dir().join(format!("cockpit-agents-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let d = dir.display().to_string();
        let row = fake::board_row_at(&[
            (Field::Id, "%1"),
            (Field::Wher, "w:0"),
            (Field::Name, "win"),
            (Field::Cmd, "claude"),
            (Field::State, "running"),
            (Field::Title, "-"),
            (Field::Msg, "-"),
            (Field::Sess, "-"),
            (Field::Path, "/w"),
            (Field::Pid, "100"),
            (Field::Review, "-"),
            (Field::Queued, "-"),
            (Field::Win, "@1"),
        ]);
        std::fs::write(dir.join("rows"), row + "\n").unwrap();
        fake::stub_tmux(
            &dir.join("bin/tmux"),
            &format!(
                "{}case \"$1\" in list-panes) listed \"$@\" < {d}/rows ;; show-option) printf '|claude|' ;; esac\n",
                fake::LISTED
            ),
        );
        write_exec(&dir.join("bin/ps"), "#!/bin/sh\nexit 1\n");
        write_exec(&dir.join("bin/git"), "#!/bin/sh\nexit 1\n");
        // `exec $HOME/bin/sleep`: argv[0] keeps the rig's dir, so Drop can still verify the stub
        let real = ["/usr/bin/sleep", "/bin/sleep"]
            .into_iter()
            .find(|p| std::path::Path::new(p).exists());
        std::os::unix::fs::symlink(real.unwrap_or("/bin/sleep"), dir.join("bin/sleep")).unwrap();
        write_exec(&dir.join("bin/claude"), &format!("#!/bin/sh\necho 1 >> {d}/forks\n{claude_body}\n"));
        let root = dir.join("proc");
        std::fs::create_dir_all(root.join("self/task")).unwrap();
        std::fs::create_dir_all(root.join("100/task/100")).unwrap();
        std::fs::write(root.join("100/task/100/children"), "").unwrap();
        std::fs::write(root.join("100/comm"), "claude\n").unwrap();
        std::fs::write(root.join("100/stat"), stat("5")).unwrap();
        set_background(board);
        let path = std::env::var("PATH").unwrap_or_default();
        let vars = [
            ("PATH", format!("{d}/bin:{path}")),
            ("COCKPIT_TMUX", format!("{d}/bin/tmux")),
            ("COCKPIT_PROC_DIR", format!("{d}/proc")),
            ("HOME", d),
            ("COCKPIT_READONLY", "1".into()),
        ];
        let mut old: Vec<_> = vars.iter().map(|(k, _)| (*k, std::env::var(k).ok())).collect();
        old.push(("XDG_CACHE_HOME", std::env::var("XDG_CACHE_HOME").ok()));
        // SAFETY: fake's environment lock is held until Drop restores these.
        unsafe {
            fake::remove_var(held.token(), "XDG_CACHE_HOME");
            for (k, v) in &vars {
                fake::set_var(held.token(), k, v);
            }
        }
        let rig = Rig {
            dir,
            old,
            wait: DROP_WAIT,
            sh: PathBuf::from(SH),
            held,
        };
        // once the rig exists, so that a failure here drops it and the variables go back (#972)
        fake::assert_claude_is_the_rigs(&rig.dir);
        rig
    }

    fn cache(&self) -> PathBuf {
        self.dir.join(".cache/tmux-cockpit/agents.json")
    }

    fn sess(&self) -> String {
        list_panes().unwrap().into_iter().next().unwrap().sess
    }

    /// Poll until the file the thread writes last is there.
    fn wait_cache(&self) -> serde_json::Value {
        for _ in 0..2000 {
            if let Ok(s) = std::fs::read_to_string(self.cache()) {
                return serde_json::from_str(&s).unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("no cache file appeared");
    }
}

/// Is `pid` still this rig's stub? Its cmdline holds the stub's own path, which
/// lives under the rig's dir, so a reused pid of anything else never matches.
fn stub_of(pid: i32, dir: &std::path::Path) -> bool {
    let Ok(cmd) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
        return false;
    };
    // "<dir>/": a bare prefix would also match another run's dir whose pid has more digits
    let mut dir = dir.as_os_str().as_encoded_bytes().to_vec();
    dir.push(b'/');
    dir.len() > 1 && cmd.windows(dir.len()).any(|w| w == dir.as_slice())
}

/// The shell the give-up becomes, by full path so that no PATH is searched for it (#988).
const SH: &str = "/bin/sh";

/// The give-up's last line, printed by [`SH`] from the environment the exec handed it,
/// then SIGABRT under the same pid. The exec sets SIGPIPE back to its default, so the
/// trap keeps a closed stderr from ending it by SIGPIPE first. `command` passes over a
/// function of that name imported from the environment, which bash does even as `sh`.
/// `${HOME-}` holds under an exported `SHELLOPTS=nounset`. `exit 134` only if the kill
/// did not end it (#988).
const SAY: &str = concat!(
    r#"trap '' PIPE; command printf 'At the abort PATH began with %s and HOME was %s\n' "#,
    r#""${PATH%%:*}" "${HOME-}" >&2; command kill -s ABRT "$$"; exit 134"#,
);

/// The give-up's last line as this binary writes it when there is no shell to exec.
fn last_line(path: &str, home: &str) -> String {
    let first = path.split(':').next().unwrap_or_default();
    format!("At the abort PATH began with {first} and HOME was {home}\n")
}

/// The fallback's line ahead of the last: which path wrote it, and why (#988).
fn exec_failed(sh: &Path, e: &std::io::Error) -> String {
    format!("No shell from {}: {e}. The line below is this binary's own read.\n", sh.display())
}

/// The drop gave up: says so on the real stderr, past the harness's capture, and ends
/// the run there. The variables stay the rig's and `dir` is left (#969).
fn give_up(dir: &Path, bound: std::time::Duration, sh: &Path) -> ! {
    use std::io::Write;
    use std::os::unix::process::CommandExt;
    let me = std::thread::current();
    let (test, n) = (me.name().unwrap_or("the test that ran last"), lookups());
    let how = if std::thread::panicking() { ", while it was panicking" } else { "" };
    let msg = format!(
        "\nThe agents test rig stopped this test binary. This is the rig's guard for issue \
         #969, not a product crash.\n{n} lookup thread(s) were still running {bound:?} after \
         the rig of {test} began its drop{how}. Putting PATH and HOME back would let that \
         lookup start the real `claude`, so they stay the rig's and the run aborts here.\n\
         What to do: rerun {test} alone, with `cargo test --test agents -- --exact {test}`.\n\
         The rig's folder was left behind: {}\n",
        dir.display(),
    );
    let _ = std::io::stderr().write_all(msg.as_bytes());
    // The last line is printed by the shell this process becomes. No line of this binary
    // runs after the exec, so the line shows PATH and HOME as a late lookup would have
    // found them, whatever was written above it (#988). An exec keeps an ignored action
    // and the signal mask, which abort() would undo for itself: undone here, so that the
    // shell's kill ends the process.
    // SAFETY: sets the default action and unblocks SIGABRT on this thread, no handler.
    unsafe {
        libc::signal(libc::SIGABRT, libc::SIG_DFL);
        let mut abrt: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut abrt);
        libc::sigaddset(&mut abrt, libc::SIGABRT);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &abrt, std::ptr::null_mut());
    }
    let failed = std::process::Command::new(sh).arg0("sh").args(["-c", SAY]).exec();
    // No shell: the line from this binary's own read, which a put-back between this read
    // and the abort would get past, as one anywhere after the read did before #988. The
    // line ahead of it says so, for the reader of a give-up (#988).
    let path = std::env::var("PATH").unwrap_or_default();
    let home = std::env::var("HOME").unwrap_or_default();
    let read = last_line(&path, &home);
    let _ = std::io::stderr().write_all((exec_failed(sh, &failed) + &read).as_bytes());
    std::process::abort();
}

impl Drop for Rig<'_> {
    fn drop(&mut self) {
        // a red run must not leave a stub looping on a file that never comes
        let _ = std::fs::write(self.dir.join("go"), "");
        // AGENTS.md: never signal a pid nobody verified. The stub may be long gone and
        // its pid reused, so kill it only while its cmdline still names this rig's dir.
        if let Ok(p) = std::fs::read_to_string(self.dir.join("stubpid"))
            && let Ok(p) = p.trim().parse::<i32>()
            && stub_of(p, &self.dir)
        {
            // SAFETY: a plain signal to a pid whose cmdline names this rig's own dir.
            unsafe { libc::kill(p, libc::SIGKILL) };
        }
        // A lookup thread forks `claude` on its own schedule, by the PATH of that moment.
        // Put back first, the PATH would hand one that has not forked yet the developer's
        // own `claude`, under the run's HOME (#969). So the variables stay the rig's until
        // no lookup is left, and for good if one never ends. The wait also covers the
        // cache write, which would make the dir again after it is removed (#608).
        if !lookups_end_within(self.wait) {
            give_up(&self.dir, self.wait, &self.sh);
        }
        put_back(self.held.token(), &self.old);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// The file is data from disk: a session that is no id never reaches a path.
#[test]
fn a_hostile_session_in_the_file_or_the_answer_is_dropped() {
    let r = Rig::new("hostile", r#"printf '[{"pid":100,"sessionId":"../../x"}]'"#);
    let p = r.dir.join("f.json");
    let at = now();
    let ent = |s: &str| format!(r#""100:5":{{"session":"{s}"}}"#);
    for bad in ["../../x", "a b", "", &"a".repeat(65), "x/y"] {
        std::fs::write(&p, format!(r#"{{"v":1,"at":{at},"by_pid":{{{}}},"none":[]}}"#, ent(bad))).unwrap();
        assert!(read_file(&p, &r.dir.join("proc"), at).unwrap().by_pid.is_empty(), "{bad:?}");
    }
    std::fs::write(
        &p,
        format!(r#"{{"v":1,"at":{at},"by_pid":{{{}}},"none":[]}}"#, ent(&"a-1".repeat(21))),
    )
    .unwrap();
    assert_eq!(read_file(&p, &r.dir.join("proc"), at).unwrap().by_pid.len(), 1);
    r.sess();
    r.wait_cache();
    assert_eq!(r.sess(), "", "the answer's hostile id");
}
