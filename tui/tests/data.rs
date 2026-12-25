//! The data layer's caches, classifier and pane reads, driven through PATH
//! shims: no real tmux, no real ps, no clock assertion and no sleep. Every
//! fixture is a literal, so a failure names one behaviour and not the box.
mod fake;

use cockpit_tui::data::gitsafe::{NoFilters, SAFE, no_filters, tree_stat};
use cockpit_tui::data::{
    Field, Pane, State, git_facts, list_fleet, list_panes, preview, screen, split_cursor, subagents::take_unread, view,
};
use fake::write_exec;
use ratatui::style::Color;
use std::fs::{FileTimes, OpenOptions};
use std::path::{Path, PathBuf};

/// `vars` set under fake's lock, whose token this keeps, and put back when it drops.
struct Env<'a> {
    old: Vec<(&'static str, Option<String>)>,
    held: fake::Held<'a>,
}

impl<'a> Env<'a> {
    fn set(held: fake::Held<'a>, vars: &[(&'static str, String)]) -> Self {
        let old = vars.iter().map(|(k, _)| (*k, std::env::var(k).ok())).collect();
        for (k, v) in vars {
            // SAFETY: fake's environment lock is held for the whole lifetime of this guard.
            unsafe { fake::set_var(held.token(), k, v) };
        }
        Env { old, held }
    }
}

impl Drop for Env<'_> {
    fn drop(&mut self) {
        let held = self.held.token();
        for (k, v) in &self.old {
            // SAFETY: as above.
            unsafe {
                match v {
                    Some(v) => fake::set_var(held, k, v),
                    None => fake::remove_var(held, k),
                }
            }
        }
    }
}

/// PATH, HOME and COCKPIT_* are process-global while cargo runs tests on threads, so
/// every rig holds fake's environment lock for its lifetime and puts the vars back.
pub struct Rig {
    dir: PathBuf,
    env: Env<'static>,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        // the runner unset the caller's log, cache and state, which a lookup uses (#1066);
        // checked under the lock, as a sibling sets COCKPIT_LOG under it (#1089, #1110)
        let lock = fake::env_lock();
        fake::checked_state_held(&lock);
        let dir = std::env::temp_dir().join(format!("cockpit-tui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let d = dir.display().to_string();
        // capture-pane with no fixture is the dead-pane case: exit 1, no stdout. list-panes gives
        // the rows as each listing asks for them (#2718).
        fake::stub_tmux(
            &dir.join("bin/tmux"),
            &format!(
                "{listed}case \"$1\" in\n\
                 list-panes) listed \"$@\" < {d}/rows ;;\n\
                 show-option) case \"$*\" in *@cockpit_warn_5h*) echo 5h >> {d}/warn_reads; [ ! -e {d}/warn_fail_5h ] || exit 1; \
                 cat {d}/warn_5h 2>/dev/null || : ;; \
                 *@cockpit_warn_7d*) echo 7d >> {d}/warn_reads; [ ! -e {d}/warn_fail_7d ] || exit 1; \
                 cat {d}/warn_7d 2>/dev/null || : ;; \
                 *) printf '|claude|codex|aider|cursor|opencode|gemini|crush|' ;; esac ;;\n\
                 capture-pane) [ -f {d}/cap ] || exit 1; cat {d}/cap ;;\n\
                 esac\n",
                listed = fake::LISTED
            ),
        );
        write_exec(&dir.join("bin/ps"), &format!("#!/bin/sh\ncat {d}/ps\n"));
        write_exec(&dir.join("bin/claude"), &format!("#!/bin/sh\necho 1 >> {d}/forks\nprintf '[]'\n"));
        // git fails: loc and diff are another lane's business, and a real repo
        // under $TMPDIR would make these rows depend on the box.
        write_exec(&dir.join("bin/git"), "#!/bin/sh\nexit 1\n");
        std::fs::write(dir.join("rows"), "").unwrap();
        std::fs::write(dir.join("ps"), "").unwrap();
        let env = Env::set(
            fake::Held::Own(lock),
            &[
                ("PATH", format!("{d}/bin:{}", std::env::var("PATH").unwrap_or_default())),
                ("COCKPIT_TMUX", format!("{d}/bin/tmux")),
                // no proc under it: the walk falls back to the fake `ps`, not the box's pids
                ("COCKPIT_PROC_DIR", format!("{d}/proc")),
                ("HOME", d),
                ("COCKPIT_READONLY", "1".into()),
            ],
        );
        fake::assert_claude_is_the_rigs(&dir);
        Rig { dir, env }
    }

    /// The token of fake's lock, which the rig holds for its life.
    fn held(&self) -> &fake::EnvHeld {
        self.env.held.token()
    }

    /// The fake's list-panes rows, each padded to FIELDS' count as tmux prints it (#1374).
    fn rows(&self, rows: &[String]) {
        let padded: Vec<String> = rows.iter().map(String::as_str).map(fake::board_whole).collect();
        self.rows_as_is(&padded);
    }

    /// The rows as given, unpadded: only for a row deliberately short of FIELDS (#1374),
    /// never a second way to write a normal row.
    fn rows_as_is(&self, rows: &[String]) {
        std::fs::write(self.dir.join("rows"), rows.join("\n") + "\n").unwrap();
    }

    /// A fake proc root: `(pid, comm, children)`; the walk reads it, not `ps`.
    fn proc(&self, procs: &[(&str, &str, &str)]) {
        let root = self.dir.join("proc");
        std::fs::create_dir_all(root.join("self/task")).unwrap();
        for (pid, comm, kids) in procs {
            let d = root.join(pid);
            std::fs::create_dir_all(d.join("task").join(pid)).unwrap();
            std::fs::write(d.join("task").join(pid).join("children"), kids).unwrap();
            std::fs::write(d.join("comm"), format!("{comm}\n")).unwrap();
        }
    }

    fn ps(&self, table: &str) {
        std::fs::write(self.dir.join("ps"), table).unwrap();
    }

    /// `$HOME/.claude/projects/<slug>/<sess>.jsonl`; the slug of `/w` is `-w`.
    fn transcript(&self, sess: &str, body: &str) -> PathBuf {
        self.transcript_in("-w", sess, body)
    }

    fn transcript_in(&self, slug: &str, sess: &str, body: &str) -> PathBuf {
        self.transcript_under(".claude", slug, sess, body)
    }

    /// `$HOME/<cfg>/projects/<slug>/<sess>.jsonl`: a transcript of the account whose dir is `cfg`.
    fn transcript_under(&self, cfg: &str, slug: &str, sess: &str, body: &str) -> PathBuf {
        let dir = self.dir.join(format!("{cfg}/projects/{slug}"));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("{sess}.jsonl"));
        std::fs::write(&p, body).unwrap();
        p
    }

    /// #1814: the accounts under the rig's HOME: `.claude`, which is `main`, and each
    /// `.claude-<name>` in `names`. `.claude-9.old` is made too, its name outside the rule, so it
    /// is no account.
    fn accounts(&self, names: &[&str]) {
        for d in [".claude", ".claude-9.old"] {
            std::fs::create_dir_all(self.dir.join(d)).unwrap();
        }
        names.iter().for_each(|n| self.claude_dir(n));
    }

    /// #1814: the account folder `.claude-<name>` under the rig's HOME.
    fn claude_dir(&self, name: &str) {
        std::fs::create_dir_all(self.dir.join(format!(".claude-{name}"))).unwrap();
    }

    /// #1602: `@cockpit_warn_5h` and `@cockpit_warn_7d`, as the fake's show-option prints them. A
    /// file not there is an option not set: the fake prints nothing and exits 0, as tmux does.
    fn lines(&self, five: &str, week: &str) {
        std::fs::write(self.dir.join("warn_5h"), five).unwrap();
        std::fs::write(self.dir.join("warn_7d"), week).unwrap();
    }

    /// #1602: the fake's show-option of either warning line fails, as a tmux that cannot answer.
    fn lines_unreadable(&self) {
        self.line_fails("5h");
        self.line_fails("7d");
    }

    /// #1709: the fake's show-option of the one line `line`, `5h` or `7d`, fails.
    fn line_fails(&self, line: &str) {
        std::fs::write(self.dir.join(format!("warn_fail_{line}")), "").unwrap();
    }

    /// #1709: after [`Rig::line_fails`], the fake's show-option of `line` answers again.
    fn line_answers(&self, line: &str) {
        std::fs::remove_file(self.dir.join(format!("warn_fail_{line}"))).unwrap();
    }

    /// #1602: the warning lines the fake was asked for, `5h` and `7d`, in order.
    fn lines_read(&self) -> String {
        std::fs::read_to_string(self.dir.join("warn_reads")).unwrap_or_default()
    }

    fn capture(&self, body: &str) {
        std::fs::write(self.dir.join("cap"), body).unwrap();
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// One `list-panes -F` row: 13 `\037` fields, `-` where the option is unset.
fn row_at(id: &str, wher: &str, cmd: &str, state: &str, sess: &str, pid: &str, path: &str) -> String {
    fake::fields_row(&[
        (Field::Id, id),
        (Field::Wher, wher),
        (Field::Name, "win"),
        (Field::Cmd, cmd),
        (Field::State, state),
        (Field::Title, "-"),
        (Field::Msg, "-"),
        (Field::Sess, sess),
        (Field::Path, path),
        (Field::Pid, pid),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
    ])
}

fn row(id: &str, cmd: &str, state: &str, sess: &str, pid: &str) -> String {
    row_at(id, "w:0", cmd, state, sess, pid, "/w")
}

fn get<'a>(ps: &'a [Pane], id: &str) -> &'a Pane {
    ps.iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("{id} missing from {:?}", ps.iter().map(|p| &p.id).collect::<Vec<_>>()))
}

fn ids(ps: &[Pane]) -> Vec<&str> {
    ps.iter().map(|p| p.id.as_str()).collect()
}

// ---------------------------------------------- the right pane's view (#284)

/// A visible screen of `h` rows: `body` from the top, blank rows below.
fn scr(body: &[&str], h: usize) -> String {
    let mut rows: Vec<String> = body.iter().map(|s| s.to_string()).collect();
    rows.resize(h, String::new());
    rows.join("\n")
}

/// 40 rows, every one with text, `r0`..`r39`: a full-screen TUI.
fn full() -> String {
    (0..40).map(|k| format!("r{k}")).collect::<Vec<_>>().join("\n")
}

const BASH_ROW: &str = "{\"type\":\"assistant\",\"timestamp\":\"2026-08-27T00:00:01.000Z\",\"message\":{\"stop_reason\":\"tool_use\",\
     \"content\":[{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Bash\",\"input\":{\"command\":\"echo one\"}}]}}\n";

/// A real repo under $TMPDIR, with fake's environment lock held so no Rig's git shim is
/// on PATH, and the box's own git config kept out.
struct Repo {
    dir: PathBuf,
    env: Env<'static>,
}

impl Repo {
    fn new(tag: &str) -> Repo {
        let lock = fake::env_lock();
        let vars = [("GIT_CONFIG_GLOBAL", "/dev/null".into()), ("GIT_CONFIG_NOSYSTEM", "1".into())];
        let env = Env::set(fake::Held::Own(lock), &vars);
        let dir = std::env::temp_dir().join(format!("cockpit-tui-git-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo { dir, env };
        r.git(&["init", "-q", "-b", "main", "."]);
        r.write("f", "a\n");
        r.git(&["add", "-A"]);
        r.git(&["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "init"]);
        r
    }

    /// git with TERM at its default and unblocked: the planted process filter is
    /// ended by a TERM from git, and with TERM ignored its `cat` and this git wait
    /// on each other for good (#1075). [`KEEPS_TERM`] set skips the reset.
    fn git(&self, args: &[&str]) -> std::process::Output {
        let mut c = std::process::Command::new("git");
        if std::env::var_os(KEEPS_TERM).is_none() {
            fake::at_default(&mut c, &[libc::SIGTERM]);
        }
        c.arg("-C").arg(&self.dir).args(args).output().unwrap()
    }

    fn write(&self, name: &str, body: &str) {
        std::fs::write(self.dir.join(name), body).unwrap();
    }

    fn path(&self) -> String {
        self.dir.display().to_string()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The agent owns its repo's config, and the board runs git in it: a planted
/// fsmonitor hook or filter driver must never run.
#[test]
fn planted_git_config_never_runs() {
    let r = Repo::new("plant");
    let marker = r.dir.join("../cockpit-tui-pwned-".to_string() + &std::process::id().to_string());
    let m = marker.display().to_string();
    let plant = |name: &str| {
        let p = r.dir.join(".git").join(name);
        write_exec(&p, &format!("#!/bin/sh\necho {name} >> '{m}'\ncat \"${{1:--}}\"\n"));
        p.display().to_string()
    };
    r.write("t", "a\n");
    r.write("g", "a\n");
    r.git(&["add", "t", "g"]);
    r.git(&["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "t"]);
    r.git(&["config", "core.fsmonitor", &plant("fsmonitor")]);
    r.git(&["config", "filter.evil.clean", &plant("filter")]);
    r.git(&["config", "filter.evil.required", "true"]);
    r.git(&["config", "filter.proc.process", &plant("process")]);
    r.git(&["config", "diff.evil.textconv", &plant("textconv")]);
    r.git(&["config", "diff.external", &plant("external")]);
    r.write(".gitattributes", "f filter=evil\nt filter=proc\ng diff=evil\n");
    r.write("f", "a\nb\n");
    r.write("g", "b\n");
    // a tracked file touched but not changed: only a re-hash can tell, and it runs t's filter
    let touch = |secs: u64| {
        let t = std::time::SystemTime::now() + std::time::Duration::from_secs(secs);
        std::fs::File::options()
            .write(true)
            .open(r.dir.join("t"))
            .unwrap()
            .set_modified(t)
            .unwrap();
    };
    touch(100);

    // the control: plain git runs every plant, so each one is live
    r.git(&["ls-files", "-m"]);
    r.git(&["diff", "--numstat", "HEAD"]);
    // g alone: a patch of f would die in its required filter before reaching g
    r.git(&["diff", "HEAD", "--", "g"]);
    r.git(&["diff", "--no-ext-diff", "HEAD", "--", "g"]);
    let ran = std::fs::read_to_string(&marker).unwrap_or_default();
    for p in ["fsmonitor", "filter", "process", "textconv", "external"] {
        assert!(ran.contains(p), "the {p} plant never fired: {ran:?}");
    }
    std::fs::remove_file(&marker).unwrap();
    touch(200); // the control's diff may have refreshed the real index

    let (_, pm, _) = git_facts(&r.path());
    // #454: tracked lines only; the untracked file is `?1 new`
    assert_eq!(diffstat(&[&r.path()]).0, "2\t1\t1\t+2 -1  ?1 new\n");
    assert!(
        !marker.exists(),
        "a fetch ran planted config: {:?}",
        std::fs::read_to_string(&marker)
    );
    // f gains a line, g changes one, and the untracked .gitattributes is the one new
    // file, its lines no longer counted (#454)
    assert_eq!(pm, "+2 -1  ?1 new", "the hardened diff still measures the tree");
}

/// Set by [`forced_child`] alone, for the child of
/// [`a_forced_hang_of_the_planted_filter_is_ended_once_it_forms`], so that its git keeps
/// the ignored TERM it was handed and hangs, and for #1206's row, whose child runs no
/// git. A reader must not copy it into a row that means to pass (#1075).
const KEEPS_TERM: &str = "COCKPIT_TEST_GIT_KEEPS_TERM";

/// How long a handed run of the planted row may take: it passes in under a second,
/// so this bounds a hang and measures nothing (#1075).
const HANG_BOUND: std::time::Duration = std::time::Duration::from_secs(30);

/// How long the forced row waits for its hang to form. The planted row reaches its
/// first filtered git after a dozen plain ones, well under a second on an idle box, so
/// 10 s holds at four times slower and more. Only a red waits it out (#1075).
const FORM_BOUND: std::time::Duration = std::time::Duration::from_secs(10);

/// Whether `f` holds within `bound`, polled.
fn until(bound: std::time::Duration, mut f: impl FnMut() -> bool) -> bool {
    let t0 = std::time::Instant::now();
    while !f() {
        if t0.elapsed() >= bound {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    true
}

/// Whether `pid` is a process of this user's, read from /proc.
fn ours(pid: i32) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: getuid cannot fail and touches no memory.
    let me = unsafe { libc::getuid() };
    std::fs::metadata(format!("/proc/{pid}")).is_ok_and(|m| m.uid() == me)
}

/// Whether `pid` is ours, its comm `git`, and an argument of its cmdline `dir` whole.
fn a_git_in(pid: i32, dir: &str) -> bool {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
    let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let named = cmd.split(|&b| b == 0).any(|a| a == dir.as_bytes());
    ours(pid) && comm.trim_end() == "git" && named
}

/// Pids with `pred`, read from /proc.
fn pids_where(pred: impl Fn(i32) -> bool) -> Vec<i32> {
    let all = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    let pids = all.filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok());
    pids.filter(|&p| pred(p)).collect()
}

/// Ends a handed child's hung git in `dir`, and with it the filter it waits on,
/// which then sees its stdin close. Each pid is read again as that git right
/// before the kill, and is left alone if the read fails or no longer matches.
fn end_hung_gits(dir: &str) {
    for pid in pids_where(|p| a_git_in(p, dir)) {
        if a_git_in(pid, dir) {
            // SAFETY: a pid read just now as our own git working in this row's folder.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

/// How many processes of ours have a cwd under `dir`, once none is left or after a
/// poll of [`HANG_BOUND`]. `dir` must have its links resolved, as the kernel gives a
/// cwd. A zombie has no cwd and is not counted.
fn left_under(dir: &Path) -> usize {
    let under = |p: i32| ours(p) && std::fs::read_link(format!("/proc/{p}/cwd")).is_ok_and(|c| c.starts_with(dir));
    until(HANG_BOUND, || pids_where(under).is_empty());
    pids_where(under).len()
}

/// Whether the hang has formed in `dir`: a cat of ours working there with TERM
/// ignored, and a git of ours naming `dir` waiting on its child (#1075). `dir` is
/// resolved, so a cwd, which the kernel gives resolved, and git's cmdline, which
/// holds the TMPDIR the row handed down, both carry this one form.
fn hang_formed(dir: &str) -> bool {
    let read = |p: i32, f: &str| std::fs::read_to_string(format!("/proc/{p}/{f}")).unwrap_or_default();
    let term = 1u64 << (libc::SIGTERM - 1);
    let ignores_term = |p: i32| {
        let st = read(p, "status");
        let bits = st.lines().find_map(|l| l.strip_prefix("SigIgn:"));
        bits.and_then(|b| u64::from_str_radix(b.trim(), 16).ok())
            .is_some_and(|b| b & term != 0)
    };
    let in_dir = |p: i32| std::fs::read_link(format!("/proc/{p}/cwd")).is_ok_and(|c| c == Path::new(dir));
    let cat = |p: i32| ours(p) && read(p, "comm").trim_end() == "cat" && in_dir(p) && ignores_term(p);
    let waiting = |p: i32| a_git_in(p, dir) && read(p, "wchan") == "do_wait";
    !pids_where(cat).is_empty() && !pids_where(waiting).is_empty()
}

/// [`planted_git_config_never_runs`] in this binary handed an ignored and blocked
/// TERM, with a TMPDIR of its own: the run, and how many of the processes it
/// started are left once any hung git is ended.
fn planted_row_handed() -> (Result<u32, String>, usize) {
    let name = format!("cockpit-tui-handed-git-held-{}", std::process::id());
    let tmp = fake::Scratch::fresh(std::env::temp_dir().join(name));
    // resolved once and used for all: the child's TMPDIR, so git's cmdline, and each cwd
    let canon = std::fs::canonicalize(&*tmp).unwrap();
    let env = [("TMPDIR", canon.to_str().unwrap())];
    let row = ["planted_git_config_never_runs"];
    let run = fake::handed(&row, &[libc::SIGTERM], &env, HANG_BOUND);
    for e in std::fs::read_dir(&canon).unwrap().flatten() {
        if e.file_name().to_string_lossy().starts_with("cockpit-tui-git-plant-") {
            end_hung_gits(e.path().to_str().unwrap());
        }
    }
    (run, left_under(&canon))
}

/// `row` of this binary in a child started with TERM ignored and [`KEEPS_TERM`] set, so
/// its git skips the reset, with `tmp` for its TMPDIR, `env` set for it alone, and no
/// stdio: the forced row's child. Spawned under fake's lock, held for the spawn alone,
/// so it takes no write a sibling holds under it, as a data rig's PATH with its failing
/// `git` first (#1206).
fn forced_child(row: &str, tmp: &Path, env: &[(&str, &str)]) -> std::process::Child {
    use std::os::unix::process::CommandExt;
    let mut c = std::process::Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", row])
        .env("TMPDIR", tmp)
        .env(KEEPS_TERM, "1")
        .envs(env.iter().copied());
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
    let ignore = || {
        // SAFETY: signal is async-signal-safe, and nothing here allocates.
        unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
        Ok(())
    };
    // SAFETY: `ignore` makes one async-signal-safe call and allocates nothing.
    fake::spawn(unsafe { c.pre_exec(ignore) }.stderr(std::process::Stdio::null())).unwrap()
}

/// The child half of the row below, [`fake::sees_no_canary`] by this name in this binary.
const SEES_NO_CANARY: &str = "a_child_sees_no_canary";

fn stat(r: &Repo) -> Option<(u64, u64, u64, String)> {
    tree_stat(&r.path(), &r.dir.join(".git").display().to_string()).ok()
}

fn diffstat(args: &[&str]) -> (String, i32) {
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .arg("diffstat")
        .args(args)
        .output()
        .unwrap();
    (String::from_utf8_lossy(&o.stdout).into_owned(), o.status.code().unwrap_or(-1))
}

/// #2544: the list-panes count lines in `log`, each without its time stamp.
fn list_counts(log: &Path) -> Vec<String> {
    let said = std::fs::read_to_string(log).unwrap_or_default();
    said.lines()
        .filter(|l| l.contains(" list-panes: skipped "))
        .map(|l| l.split_once(' ').map_or(l, |(_, t)| t).to_string())
        .collect()
}

/// #2718: the Rig's tmux cuts each row of its first `n` listings, as tmux's format time limit does
/// ([`fake::LISTED`]), for as long as the guard lives.
fn cut_listings<'a>(r: &'a Rig, n: &str) -> Env<'a> {
    let cutn = r.dir.join("cutn").display().to_string();
    Env::set(fake::Held::Lent(r.held()), &[("STUB_CUTS", n.to_string()), ("STUB_CUTN", cutn)])
}

// --- ended agents (#301) -----------------------------------------------------

// --- the prompt time past the 256 KB tail (#337) -----------------------------

fn prompt(text: &str) -> String {
    format!("{{\"type\":\"user\",\"timestamp\":\"2026-08-27T00:00:00.000Z\",\"message\":{{\"content\":\"{text}\"}}}}\n")
}

/// Tool rows after a prompt: `kb` KB of them, each one a `tool_use`, so the
/// tail never comes up empty and the 2 MB retry stays asleep, as mid-turn.
fn turn_output(kb: usize) -> String {
    let row = format!(
        "{{\"type\":\"assistant\",\"timestamp\":\"2026-08-27T00:01:00.000Z\",\"message\":{{\"stop_reason\":\"tool_use\",\
         \"content\":[{{\"type\":\"tool_use\",\"id\":\"p\",\"name\":\"Bash\",\"input\":{{\"command\":\"{}\"}}}}]}}}}\n",
        "x".repeat(900)
    );
    row.repeat(kb * 1024 / row.len() + 1)
}

fn append(p: &Path, body: &str) {
    use std::io::Write;
    OpenOptions::new().append(true).open(p).unwrap().write_all(body.as_bytes()).unwrap();
}

fn asked_of(r: &Rig, id: &str) -> (String, Option<u64>) {
    r.rows(&[row(id, "claude", "running", &format!("s{}", &id[1..]), &format!("10{}", &id[1..]))]);
    let ps = list_panes().unwrap();
    let p = get(&ps, id);
    (p.asked.clone(), p.asked_since)
}

/// "YYYY-MM-DDTHH:MM:SS.000Z" for `secs` from now (negative: the past).
fn stamp(secs: i64) -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + secs;
    let (days, rem) = (t.div_euclid(86400), t.rem_euclid(86400));
    // civil-from-days (Hinnant), the inverse of the reader's own
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn prompt_stamped(text: &str, secs: i64) -> String {
    format!(
        "{{\"type\":\"user\",\"timestamp\":\"{}\",\"message\":{{\"content\":\"{text}\"}}}}\n",
        stamp(secs)
    )
}

/// #452: a user row carrying `cwd`, main-thread or sidechain.
fn cwd_row(cwd: &str, side: bool) -> String {
    let v = serde_json::json!({"type": "user", "timestamp": "2026-08-27T00:00:00.000Z", "cwd": cwd,
        "isSidechain": side, "message": {"content": [{"type": "tool_result", "tool_use_id": "x"}]}});
    format!("{v}\n")
}

/// #452: pane %1 at `/w`, its `@cockpit_dir` `opt`, transcript s1 `body`; its `dir`.
fn dir_of(r: &Rig, opt: &str, body: &str) -> String {
    r.transcript("s1", body);
    r.rows(&[set_fields(&row("%1", "claude", "running", "s1", "100"), &[(Field::Dir.i(), opt)])]);
    get(&list_panes().unwrap(), "%1").dir.clone()
}

impl Rig {
    /// A directory under the rig, created, as a string.
    fn sub(&self, name: &str) -> String {
        let d = self.dir.join(name);
        std::fs::create_dir_all(&d).unwrap();
        d.display().to_string()
    }
}

/// #453: an assistant row asking `questions` through AskUserQuestion, as id `id`.
fn ask_row(id: &str, questions: serde_json::Value) -> String {
    let v = serde_json::json!({"type": "assistant", "timestamp": "2026-08-27T00:00:01.000Z",
        "message": {"stop_reason": "tool_use", "content": [{"type": "tool_use", "id": id,
        "name": "AskUserQuestion", "input": {"questions": questions}}]}});
    format!("{v}\n")
}

fn answer_row(id: &str) -> String {
    let v = serde_json::json!({"type": "user", "timestamp": "2026-08-27T00:00:09.000Z",
        "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": "A"}]}});
    format!("{v}\n")
}

/// A pane the Notification hook marked: state `state`, the hook's generic text.
fn hooked(id: &str, state: &str, sess: &str) -> String {
    fake::fields_row(&[
        (Field::Id, id),
        (Field::Wher, "w:0"),
        (Field::Name, "win"),
        (Field::Cmd, "claude"),
        (Field::State, state),
        (Field::Title, "-"),
        (Field::Msg, "Claude needs your permission"),
        (Field::Sess, sess),
        (Field::Path, "/w"),
        (Field::Pid, "100"),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
    ])
}

fn q(question: &str, header: &str) -> serde_json::Value {
    serde_json::json!({"question": question, "header": header, "options": [], "multiSelect": false})
}

fn typed_row(text: &str) -> String {
    format!(
        "{}\n",
        serde_json::json!({"type": "user", "timestamp": "2026-08-27T00:00:05.000Z", "message": {"content": text}})
    )
}

fn interrupt_row() -> String {
    let c = serde_json::json!([{"type": "text", "text": "[Request interrupted by user for tool use]"}]);
    format!(
        "{}\n",
        serde_json::json!({"type": "user", "timestamp": "2026-08-27T00:00:04.000Z", "message": {"content": c}})
    )
}

fn bash_row(cmd: &str) -> String {
    let v = serde_json::json!({"type": "assistant", "timestamp": "2026-08-27T00:00:06.000Z",
        "message": {"stop_reason": "tool_use", "content": [{"type": "tool_use", "id": "b1", "name": "Bash",
        "input": {"command": cmd}}]}});
    format!("{v}\n")
}

/// #1330 A3: a turn Esc stopped mid-tool. Claude Code writes the interrupt marker and
/// fires no hook (#1332), so `@panestate` still says running.
fn stopped_turn() -> String {
    typed_row("go") + &bash_row("sleep 30") + &interrupt_row()
}

/// #448: a viewer pane bound to job `alpha`: `sess` is @cockpit_session (Field::Sess),
/// `job_sess` the job's session the poller recorded, @cockpit_job_session (Field::JobSess).
fn bound_row(state: &str, sess: &str, job_sess: &str) -> String {
    let base = row("%1", "claude", state, sess, "100");
    set_fields(&base, &[(Field::Job.i(), "alpha"), (Field::JobSess.i(), job_sess)])
}

/// #448: a bound viewer's job transcript, under the job's own project dir, says it
/// works in `wt` and runs `make`; the pane itself has no session. Pane %1.
fn bound_viewer(r: &Rig, wt: &str) -> Pane {
    r.transcript_in("-job", "sjob", &(cwd_row(wt, false) + &bash_row("make")));
    r.rows(&[bound_row("running", "-", "sjob")]);
    get(&list_panes().unwrap(), "%1").clone()
}

/// Writes one line to a file named by raw bytes and stages it.
fn stage_one(r: &Repo, name: &[u8]) {
    use std::os::unix::ffi::OsStrExt;
    std::fs::write(r.dir.join(std::ffi::OsStr::from_bytes(name)), "x\n").unwrap();
    r.git(&["add", "-A"]);
}

// ------------------------------------------- model and context on the card (#1330 A2)

/// A main-thread model call: `model`, its usage (input, cache_read, cache_creation,
/// output) and an end_turn text row.
fn usage_row(model: &str, u: [u64; 4]) -> String {
    let v = serde_json::json!({"type": "assistant", "timestamp": "2026-08-27T00:00:07.000Z",
        "message": {"model": model, "stop_reason": "end_turn", "content": [{"type": "text", "text": "ok"}],
        "usage": {"input_tokens": u[0], "cache_read_input_tokens": u[1],
            "cache_creation_input_tokens": u[2], "output_tokens": u[3]}}});
    format!("{v}\n")
}

/// The tile of `%1` read off `body` through the fetch, drawn alone on a 60x8 board:
/// its bottom border row.
fn card_foot(tag: &str, body: &str) -> String {
    card_foot_at(tag, body, "", 60)
}

/// [`card_foot`] on a board `w` columns wide, the pane's `@panestate_rl` (Field::Allowance,
/// #1600) `rl`.
fn card_foot_at(tag: &str, body: &str, rl: &str, w: u16) -> String {
    let r = Rig::new(tag);
    r.transcript("s1", body);
    foot_of(&r, set_fields(&hooked("%1", "done", "s1"), &[(Field::Allowance.i(), rl)]), w)
}

/// `row` with its fields `at` set, padded with empty ones up to the highest (#1600, #1601).
fn set_fields(row: &str, at: &[(usize, &str)]) -> String {
    let mut f: Vec<&str> = row.split('\u{1f}').collect();
    for &(i, v) in at {
        if f.len() <= i {
            f.resize(i + 1, "");
        }
        f[i] = v;
    }
    f.join("\u{1f}")
}

/// The tile of `%1`, the rig's one row `row`, read through the fetch and drawn alone on a
/// board `w` columns wide.
fn drawn(r: &Rig, row: String, w: u16) -> ratatui::Terminal<ratatui::backend::TestBackend> {
    use cockpit_tui::board::{self, View};
    use cockpit_tui::theme::Theme;
    r.rows(&[row]);
    let ps = list_panes().unwrap();
    let one = [get(&ps, "%1").clone()];
    let th = Theme::fixed();
    let pvs = [Some(String::new())];
    let v = View {
        panes: &one,
        pvs: &pvs,
        th: &th,
        sel: 0,
        top: 0,
        active: "",
        note: None,
        help: None,
        stale: None,
        lost: false,
        never: false,
        cause: None,
        list: None,
        confirm: None,
        poll_err: "",
    };
    let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 8)).unwrap();
    t.draw(|f| board::render(f, f.area(), &v)).unwrap();
    t
}

/// [`drawn`]'s bottom border row.
fn foot_of(r: &Rig, row: String, w: u16) -> String {
    let t = drawn(r, row, w);
    let screen = t.backend().to_string();
    let rows: Vec<&str> = screen.lines().map(|l| l.trim_matches('"')).collect();
    rows.iter()
        .rev()
        .find(|l| l.starts_with(['└', '┗']))
        .unwrap_or_else(|| panic!("no bottom border:\n{screen}"))
        .to_string()
}

/// #1602: [`drawn`]'s bottom border row, cell by cell: each cell's symbol and foreground.
fn foot_cells(r: &Rig, row: String, w: u16) -> Vec<(String, Color)> {
    let t = drawn(r, row, w);
    let b = t.backend().buffer();
    let y = (0..b.area.height)
        .rev()
        .find(|&y| matches!(b[(0, y)].symbol(), "└" | "┗"))
        .unwrap_or_else(|| panic!("no bottom border:\n{}", t.backend()));
    (0..b.area.width).map(|x| (b[(x, y)].symbol().to_string(), b[(x, y)].fg)).collect()
}

// ---------------------------------------------------- the allowance on the card (#1600)

const HOUR: i64 = 3600;
const DAY: i64 = 86400;

fn epoch_now() -> i64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    i64::try_from(t.as_secs()).unwrap()
}

/// `@panestate_rl` as scripts/agent-context writes it, read `age` seconds ago: each
/// window's used share and its reset, in seconds from now; `None` is a window the payload
/// lacked.
fn rl(age: i64, five: Option<(u8, i64)>, week: Option<(u8, i64)>) -> String {
    let now = epoch_now();
    let w = |x: Option<(u8, i64)>| x.map_or("-_-".to_string(), |(u, r)| format!("{u}_{}", now + r));
    format!("{}_{}_{}", now - age, w(five), w(week))
}

/// The usage every allowance card draws with: `opus · 84k`.
fn opus_84k() -> String {
    usage_row("claude-opus-4-5", [10, 84_000, 0, 0])
}

/// 2h10m and 30 s of slack, so the countdown reads 2h10m however long the fetch takes.
const R5: i64 = 2 * HOUR + 10 * 60 + 30;

// ------------------------------------------------ warning lines and the weekly pace (#1602)
//
// The board reads @cockpit_warn_5h and @cockpit_warn_7d at the first reading it parses. Each
// thread keeps each of them once its read answered (#1709), so a test that sets them holds one rig
// and fetches on its own thread.

/// The weekly window's length, in seconds.
const WEEK: i64 = 7 * DAY;
/// Half the week gone: 3d12h left.
const HALF: i64 = WEEK / 2;
/// A weekly reset 2 hours past, too fresh for the pace mark: 6d22h left.
const FRESH: i64 = WEEK - 2 * HOUR;

/// The text of a row of cells.
fn text_of(cells: &[(String, Color)]) -> String {
    cells.iter().map(|(s, _)| s.as_str()).collect()
}

/// The colours of the cells that spell `needle` in `cells`, where it first shows.
fn fg_of(cells: &[(String, Color)], needle: &str) -> Vec<Color> {
    let n = needle.chars().count();
    let at = cells
        .windows(n)
        .position(|w| w.iter().map(|(s, _)| s.as_str()).collect::<String>() == needle);
    let at = at.unwrap_or_else(|| panic!("{needle:?} is not on {:?}", text_of(cells)));
    cells[at..at + n].iter().map(|(_, c)| *c).collect()
}

/// The bottom border of a card whose transcript gives `opus · 84k` and whose reading is `rl`,
/// cell by cell, with `@cockpit_warn_5h` and `@cockpit_warn_7d` `lines` (`None`: unset).
fn warn_foot(tag: &str, rl: &str, lines: Option<(&str, &str)>) -> Vec<(String, Color)> {
    let r = Rig::new(tag);
    if let Some((five, week)) = lines {
        r.lines(five, week);
    }
    r.transcript("s1", &opus_84k());
    foot_cells(&r, set_fields(&hooked("%1", "done", "s1"), &[(Field::Allowance.i(), rl)]), 60)
}

/// #1709: the fetch's colours of two windows at their default lines, the 5-hour one at 10% left
/// and the weekly one at 3%.
fn at_the_lines(r: &Rig) -> [Vec<Color>; 2] {
    let rl = rl(30, Some((90, R5)), Some((97, FRESH)));
    let cells = foot_cells(r, set_fields(&hooked("%1", "done", "s1"), &[(Field::Allowance.i(), &rl)]), 60);
    [fg_of(&cells, "5h 10% 2h10m"), fg_of(&cells, "7d 3% 6d")]
}

// ------------------------------------------------ the account a pane runs under (#1601)
//
// The accounts are the config folders under HOME (#1814): `.claude` is `main`, each
// `.claude-<name>` is `<name>`. A tile names one only when there are two or more to tell apart.

/// #2039: a session id as the hooks save one in `@cockpit_session`, a lowercase UUID.
const SID: &str = "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";

/// The card of a pane whose transcript gives `opus · 84k`, with the accounts `main` and those in
/// `names`, and its FIELDS `at` set, `$HOME` in a value being the rig's: its bottom border row.
/// The pane holds [`SID`] unless `at` sets Field::Sess, and the transcript is its session's.
fn acct_foot(tag: &str, names: &[&str], at: &[(usize, &str)]) -> String {
    let r = Rig::new(tag);
    r.accounts(names);
    let home = r.dir.display().to_string();
    let at: Vec<(usize, String)> = at.iter().map(|(i, v)| (*i, v.replace("$HOME", &home))).collect();
    let at: Vec<(usize, &str)> = at.iter().map(|(i, v)| (*i, v.as_str())).collect();
    let row = set_fields(&hooked("%1", "done", SID), &at);
    r.transcript(row.split('\u{1f}').nth(Field::Sess.i()).unwrap(), &opus_84k());
    foot_of(&r, row, 60)
}

/// No account name on a card: the model and the context come first.
fn unnamed(foot: &str) -> bool {
    foot.contains(" opus · 84k ") && !foot.contains(" · opus")
}

/// #1601: the doing line of a pane whose transcript sits under `folder` in the rig's HOME, with the
/// accounts `main` and `2`, the board's own dir being `~/.claude`. `with_path`: the hook passed its
/// path (Field::Transcript); else it refused it, as under the env scrub, and only the session id is
/// there.
fn second_account_doing(tag: &str, folder: &str, with_path: bool) -> String {
    let r = Rig::new(tag);
    r.accounts(&["2"]);
    let t = r.transcript_under(folder, "-w", "s1", BASH_ROW).display().to_string();
    let cfg = r.dir.join(folder).display().to_string();
    let at = [
        (Field::Transcript.i(), if with_path { t.as_str() } else { "" }),
        (Field::Cfg.i(), cfg.as_str()),
    ];
    r.rows(&[set_fields(&hooked("%1", "running", "s1"), &at)]);
    get(&list_panes().unwrap(), "%1").doing.clone()
}

// ------------------------------------------------ a pane's own name before its title (#1409)

/// A running claude's FIELDS row to Field::AgentName: its `@cockpit_title` `title`, which is its
/// name too, Field::AgentName, as the plugin's format gives it (#2116).
fn titled_row(id: &str, wher: &str, pid: &str, title: &str) -> String {
    fake::fields_row(&[
        (Field::Id, id),
        (Field::Wher, wher),
        (Field::Name, "win"),
        (Field::Cmd, "claude"),
        (Field::State, "running"),
        (Field::Title, title),
        (Field::Msg, "-"),
        (Field::Sess, "-"),
        (Field::Path, "/w"),
        (Field::Pid, pid),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
        (Field::AgentName, title),
    ])
}

/// [`titled_row`] and its `@cockpit_role`, Field::Role, `role`.
fn named_row(id: &str, wher: &str, pid: &str, title: &str, role: &str) -> String {
    set_fields(&titled_row(id, wher, pid, title), &[(Field::Role.i(), role)])
}

/// `ps` drawn `w` by `h`: the tiles, or the list with `sel` selected and its pane. Each row
/// as text, unquoted.
fn drawn_board(ps: &[Pane], sel: Option<&str>, w: u16, h: u16) -> Vec<String> {
    use cockpit_tui::board::{self, Nav, Sel, View};
    use cockpit_tui::theme::Theme;
    let nav = sel.map(|id| {
        let mut n = Nav::new(Sel::Pane(id.into()), Default::default());
        n.settle(ps, h.into());
        n
    });
    let th = Theme::fixed();
    let pvs: Vec<Option<String>> = ps.iter().map(|_| Some(String::new())).collect();
    let v = View {
        panes: ps,
        pvs: &pvs,
        th: &th,
        sel: 0,
        top: 0,
        active: "",
        note: None,
        help: None,
        stale: None,
        lost: false,
        never: false,
        cause: None,
        list: nav.as_ref(),
        confirm: None,
        poll_err: "",
    };
    let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    t.draw(|f| board::render(f, f.area(), &v)).unwrap();
    t.backend().to_string().lines().map(|l| l.trim_matches('"').to_string()).collect()
}

/// The first row that opens a frame: a tile's title, or the list's and its pane's.
fn frame_top(rows: &[String]) -> &str {
    rows.iter()
        .find(|l| l.starts_with(['┌', '┏']))
        .unwrap_or_else(|| panic!("no frame:\n{}", rows.join("\n")))
}

/// A place and a title holding a tab, a control and a bidi character, as a session name and a
/// fake's title can. ratatui draws none of the three, so a tab left in reads as no space.
const DIRTY_PLACE: &str = "a\tb:0\u{202e}";
const DIRTY_TITLE: &str = "fix\t\u{7}the\u{202e} tests";

// ------------------------------------------------ a hook count that is not a count (#2029)

/// #2029: `v` as the `@cockpit_subs` (Field::Subs) of a done claude's row `%1`, read by the fetch:
/// the pane's count, and what the fetch kept for the board's footer and the switch
/// ([`take_unread`]).
fn hook_count_read(r: &Rig, v: &str) -> (u32, Option<String>) {
    r.rows(&[set_fields(&row("%1", "claude", "done", "s1", "100"), &[(Field::Subs.i(), v)])]);
    (get(&list_panes().unwrap(), "%1").subs_n, take_unread())
}
