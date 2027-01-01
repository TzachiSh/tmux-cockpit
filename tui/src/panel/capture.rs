//! The target pane as the panel sees it, and what a Claude Code session on it
//! is doing, read off its own UI text.
use crate::data::agentid::is_claude;
use crate::data::gitsafe::{BRANCH, FILTER_CONFIG, OnBranch, PATHSPEC, REDIRECT, SAFE, branch_said, filters_read};
use crate::data::tmux;
use crate::data::workdir::WorkDir;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Capture {
    pub name: String,
    pub cmd: String,
    pub path: String,
    /// Raw, not redacted: the envelope redacts it on the way out.
    pub screen: String,
    /// [`repo_state_within`] of `work.dir` (#1352), raw like the screen; "" outside a
    /// repo, and for a pane [`is_local`] refuses.
    pub repo: Repo,
    /// The pane's work folder by the one rule, `crate::data::pane_work` (#1343, #2467): for a pane
    /// that is no agent's, or whose dir is not on disk, its `@cockpit_dir` when that is a folder,
    /// else `path`, as a pane-cwd answer.
    pub work: WorkDir,
    /// The board's facts on the pane's agent, off the read `work` takes (#1353); `None`
    /// where `work` has no rule. Memory only, never a tmux option.
    pub agent: Option<crate::data::AgentFacts>,
    /// How the header and the confirm name the pane (#1407): read at open and kept by a
    /// refresh, as name and cmd are. `None` when tmux did not say.
    pub label: Option<crate::data::Label>,
    /// `@cockpit_panel_history_keep` as the panel's open read it, `None` when tmux cut the read
    /// (#2920).
    pub history_keep: Option<String>,
}

/// What [`capture`] says when tmux cannot answer for the pane. Named with no id (#1407).
pub const GONE: &str = "tmux cannot read the pane: it may be gone";

/// `Err` says why there is no capture: tmux cannot answer for the pane ([`GONE`]), or the pane's
/// folder is not known, as [`crate::data::pane_work`] says (#2467).
pub fn capture(pane: &str) -> Result<Capture, String> {
    capture_within(pane, REPO_BUDGET)
}

/// [`capture`] with the repo block under `budget`: a test checking the block's
/// parts waits longer than the panel would.
pub fn capture_within(pane: &str, budget: Duration) -> Result<Capture, String> {
    let info = tmux(&[
        "display",
        "-p",
        "-t",
        pane,
        concat!(
            "#{window_name}\t#{pane_current_command}\t#{pane_current_path}\u{1f}#{@cockpit_dir}",
            "\u{1f}#{@cockpit_panel_history_keep}\u{1f}"
        ),
    ])
    .ok_or(GONE)?;
    // Only the newline goes: a trim would eat the tab of an empty window name.
    let mut f = info.trim_end_matches(['\n', '\r']).splitn(3, '\t').map(String::from);
    let (name, cmd, last) = (
        f.next().unwrap_or_default(),
        f.next().unwrap_or_default(),
        f.next().unwrap_or_default(),
    );
    // #2467: `@cockpit_dir` after the cwd, for the folder rule of a pane that is no agent's
    let mut l = last.splitn(4, '\u{1f}');
    let (path, at) = (l.next().unwrap_or_default().to_string(), l.next().unwrap_or_default());
    // #2920: a count tmux cut would prune too much, so it counts only with the end mark after it
    let history_keep = match (l.next(), l.next()) {
        (Some(k), Some("")) => Some(k.to_string()),
        _ => None,
    };
    // #2518: one read pass for the rest: the board's facts, is_local and the label each test
    // the agent list, so a list tmux does not answer costs one call, not one at each. The
    // panel's open holds a pass around this one, which joins it; a refresh's is its own.
    let _pass = crate::data::ReadPass::begin();
    // The board's facts come first: the depth asks the shared rule, which needs them (#1359).
    let (work, agent) = crate::data::pane_work(pane, &path, at)?;
    // A session's last answer and plan sit further back than a shell's last command.
    let depth = if is_claude(&cmd, agent.is_some()) { "-200" } else { "-80" };
    let out = tmux(&["capture-pane", "-p", "-J", "-t", pane, "-S", depth]).ok_or(GONE)?;
    let mut lines: Vec<&str> = out.trim_end_matches('\n').split('\n').collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let screen = lines.join("\n");
    // #429: a pane whose folder is not the one tmux reports gets no block. Started
    // below, once the work folder is known (#1352).
    let block_of = if path.is_empty() || !is_local(&cmd) {
        None
    } else {
        Some(screen.clone())
    };
    Ok(Capture {
        name,
        cmd,
        path,
        screen,
        repo: block_of.map_or_else(Repo::default, |s| Repo::start(&work.dir, &s, budget)),
        work,
        agent,
        label: crate::data::label_of(pane).ok(),
        history_keep,
    })
}

/// What `pane` shows now, with its color codes and without its links, at which the color parser loses a line's rest.
pub fn colored(pane: &str) -> Option<String> {
    tmux(&["capture-pane", "-p", "-e", "-t", pane]).map(|s| crate::data::strip_osc(&s))
}

impl Capture {
    /// `pane` read again (#1352): its screen, path, work folder, the board's agent
    /// facts (#1353) and a new repo block under [`REPO_BUDGET`], so a later model
    /// call sees the pane as it is now. Name and cmd stay: the panel set its flags
    /// from them. `Err` is [`capture`]'s why: the capture is left as it was, and the
    /// caller must not send it as the pane now (#1376). It keeps no global state, so it
    /// may run off the UI thread.
    pub fn refresh(&mut self, pane: &str) -> Result<(), String> {
        let c = capture(pane)?;
        (self.path, self.screen, self.repo, self.work) = (c.path, c.screen, c.repo, c.work);
        self.agent = c.agent;
        Ok(())
    }
}

/// The whole repo block's time: a slow or huge repo costs the panel this much.
pub const REPO_BUDGET: Duration = Duration::from_millis(300);
/// What [`Repo::get`] waits past the budget for the worker's last send.
const REPO_SLACK: Duration = Duration::from_millis(50);
const STATUS_CAP: usize = 15;
const STAT_CAP: usize = 10;
const PATHS_CAP: usize = 10;

/// The repo block, filled by a thread [`capture`] starts, so the first frame
/// and the Explain and Fix calls never wait for git. [`Repo::get`] waits for
/// it, never past the budget and its slack; [`Repo::try_get`] never waits.
#[derive(Clone, Default)]
pub struct Repo(Arc<RepoCell>);

#[derive(Default)]
struct RepoCell {
    /// Held by [`Repo::get`] for its whole wait, so [`Repo::try_get`] finds it busy.
    pending: Mutex<Option<Pending>>,
    done: OnceLock<String>,
    /// The repo's common git folder, resolved: one for the repo's own checkout and all its
    /// worktrees (#2920). Set by the worker once git answers.
    common: Arc<OnceLock<String>>,
    /// The branch that is checked out, unset on a detached HEAD. The worker sets it
    /// first, so a slow `status` does not hold it up.
    branch: Arc<OnceLock<String>>,
}

/// The worker's channel, the time past which its sends are not waited for, and
/// the last block it sent.
struct Pending {
    rx: Receiver<String>,
    end: Instant,
    last: String,
}

impl Pending {
    /// Takes what the worker sent so far: true once it has ended or its time is up.
    fn drain(&mut self) -> bool {
        loop {
            match self.rx.try_recv() {
                Ok(b) => self.last = b,
                Err(TryRecvError::Disconnected) => return true,
                Err(TryRecvError::Empty) => return Instant::now() >= self.end,
            }
        }
    }
}

impl Repo {
    /// A block already known: a test's, or the eval's.
    pub fn ready(s: impl Into<String>) -> Repo {
        let c = RepoCell::default();
        let _ = c.done.set(s.into());
        Repo(Arc::new(c))
    }

    /// [`repo_state_within`] on its own thread.
    pub fn start(dir: &str, screen: &str, budget: Duration) -> Repo {
        let end = Instant::now() + budget;
        let (tx, rx) = channel();
        let (dir, screen) = (dir.to_string(), screen.to_string());
        let (common, branch) = (Arc::new(OnceLock::new()), Arc::new(OnceLock::new()));
        let found = (common.clone(), branch.clone());
        std::thread::spawn(move || repo_work(&dir, &screen, end, &|b| drop(tx.send(b)), &found.0, &found.1));
        let p = Pending {
            rx,
            end: end + REPO_SLACK,
            last: String::new(),
        };
        let c = RepoCell {
            pending: Mutex::new(Some(p)),
            done: OnceLock::new(),
            common,
            branch,
        };
        Repo(Arc::new(c))
    }

    /// The repo's common git folder, when git gave it by now. Never waits.
    pub fn common(&self) -> Option<&str> {
        self.0.common.get().map(String::as_str)
    }

    /// The branch that is checked out, when git gave it by now. Never waits.
    pub fn branch(&self) -> Option<&str> {
        self.0.branch.get().map(String::as_str)
    }

    /// The block, or the last part of it the worker sent before the deadline.
    pub fn get(&self) -> &str {
        if let Some(d) = self.0.done.get() {
            return d;
        }
        let mut held = self.0.pending.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = held.as_mut() {
            while let Ok(b) = p.rx.recv_timeout(p.end.saturating_duration_since(Instant::now())) {
                p.last = b;
            }
        }
        self.settle(held)
    }

    /// The block once the worker has ended or its time is up, "" when nothing was
    /// pending (a default), and `None` while it still runs, or while another
    /// thread waits for it in [`Repo::get`]. Never waits (#1352).
    pub fn try_get(&self) -> Option<&str> {
        if let Some(d) = self.0.done.get() {
            return Some(d);
        }
        let mut held = match self.0.pending.try_lock() {
            Ok(g) => g,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        if !held.as_mut().is_none_or(Pending::drain) {
            return None;
        }
        Some(self.settle(held))
    }

    /// Fills the block from what `held` kept, unless another call filled it first.
    fn settle(&self, mut held: MutexGuard<'_, Option<Pending>>) -> &str {
        let block = held.take().map(|p| p.last).unwrap_or_default();
        let _ = self.0.done.set(block);
        drop(held);
        self.0.done.get().map_or("", String::as_str)
    }
}

impl From<&str> for Repo {
    fn from(s: &str) -> Repo {
        Repo::ready(s)
    }
}

impl From<String> for Repo {
    fn from(s: String) -> Repo {
        Repo::ready(s)
    }
}

impl PartialEq for Repo {
    fn eq(&self, o: &Repo) -> bool {
        self.get() == o.get()
    }
}

impl std::fmt::Debug for Repo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Repo").field(&self.get()).finish()
    }
}

/// A child started by [`bounded`], its stdout once that closes, and its stderr
/// once that closes when the caller piped it.
pub(crate) struct Git {
    child: Child,
    out: Receiver<Vec<u8>>,
    err: Option<Receiver<Vec<u8>>>,
}

/// Every call's flags past gitsafe's: no colour, whatever the user's or the
/// repo's config says.
const PLAIN: [&str; 6] = ["-c", "color.ui=false", "-c", "color.status=false", "-c", "color.diff=false"];

/// gitsafe's flags, no lock taken under the user's own git, no prompt, no
/// transport; started by [`bounded`]. The repo is the one `dir` is in,
/// whatever [`REDIRECT`] the panel inherited, and a pathspec means what it
/// says, whatever [`PATHSPEC`] mode it inherited (#522).
pub(crate) fn spawn_git(dir: &str, extra: &[String], args: &[&str]) -> Option<Git> {
    let mut c = Command::new("git");
    for v in REDIRECT.iter().chain(&PATHSPEC) {
        c.env_remove(v);
    }
    c.arg("-C")
        .arg(dir)
        .args(SAFE)
        .args(PLAIN)
        .args(extra)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "");
    bounded(c, ErrOut::Null).ok()
}

/// Where [`bounded`] sends a child's stderr. Each caller names one, so none
/// leaves it at Command's default, the caller's own stderr (#2364).
pub(crate) enum ErrOut {
    /// Read on a thread of its own, and handed back by [`ended`].
    Piped,
    /// Thrown away.
    Null,
}

/// `c` started with no stdin, in its own process group so a timeout kills
/// what it forked, its stdout read on a thread of its own, its stderr where
/// `err` says.
pub(crate) fn bounded(c: Command, err: ErrOut) -> std::io::Result<Git> {
    bounded_in(c, Stdio::null(), err)
}

/// [`bounded`] with a stdin of its own.
pub(crate) fn bounded_in(mut c: Command, input: Stdio, err: ErrOut) -> std::io::Result<Git> {
    let to = match err {
        ErrOut::Piped => Stdio::piped(),
        ErrOut::Null => Stdio::null(),
    };
    c.stdin(input).stdout(Stdio::piped()).stderr(to).process_group(0);
    // The panel quitting mid-block takes its git calls with it.
    {
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: the closure runs between fork and exec and calls only prctl,
        // getppid and _exit, all async-signal-safe; it allocates nothing.
        unsafe {
            c.pre_exec(move || {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong);
                if libc::getppid() != parent {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
    }
    let mut child = c.spawn()?;
    LIVE.fetch_add(1, Ordering::SeqCst);
    let stdout = child.stdout.take().ok_or_else(|| std::io::Error::other("no stdout pipe"))?;
    let out = drain(stdout);
    let err = child.stderr.take().map(drain);
    Ok(Git { child, out, err })
}

/// What `r` gives until it closes, read on a thread of its own.
fn drain(mut r: impl Read + Send + 'static) -> Receiver<Vec<u8>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = r.read_to_end(&mut b);
        let _ = tx.send(b);
    });
    rx
}

/// The calls that are not dropped yet, and whether the process ends.
static LIVE: AtomicUsize = AtomicUsize::new(0);
static ENDS: AtomicBool = AtomicBool::new(false);

/// Ends every call that [`ended_while`] waits for, each killed with its group, for a process that exits by itself:
/// the kernel then kills the child alone, and what the child had started would stay. It waits 200 ms at most.
pub(crate) fn end_all() {
    ENDS.store(true, Ordering::SeqCst);
    let end = Instant::now() + 4 * SLICE;
    while LIVE.load(Ordering::SeqCst) > 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A call dropped unfinished, on an early return say, is killed with its group.
impl Drop for Git {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            // Not reaped yet, so the pid and its group are still this child's.
            // SAFETY: killpg takes a plain integer and touches no memory.
            unsafe { libc::killpg(self.child.id() as libc::pid_t, libc::SIGKILL) };
            let _ = self.child.wait();
        }
        // last, as [`end_all`] lets the process exit at 0
        LIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How a call ended; a failed one with its exit code, `None` when it never
/// started, a signal ended it or its wait failed (#2459).
pub(crate) enum Ran<T = String> {
    Ok(T),
    Failed(Option<i32>),
    TimedOut,
}

impl Ran {
    pub(crate) fn ok(self) -> Option<String> {
        match self {
            Ran::Ok(s) => Some(s),
            _ => None,
        }
    }
}

/// How a call of [`BRANCH`] ended, by gitsafe's one reading of it. [`Ran`] keeps no stderr, so a
/// failure is its exit code alone.
pub(crate) fn on_branch(r: Ran) -> Ran<OnBranch> {
    let said = match r {
        Ran::Ok(s) => Ok(s),
        Ran::Failed(code) => Err((code, String::new())),
        Ran::TimedOut => return Ran::TimedOut,
    };
    match branch_said(said) {
        Ok(b) => Ran::Ok(b),
        Err((code, _)) => Ran::Failed(code),
    }
}

/// Its stdout if it exited 0 by `end`; killed with its group otherwise
/// ([`ended`]). A wait that failed is a call with no exit code, never a timeout (#2459).
/// Prints nothing.
pub(crate) fn wait(g: Option<Git>, end: Instant) -> Ran {
    text(ran(g.map(|g| ended(g, end))))
}

/// [`wait`]'s reading of how a call ended, `None` being one that never started, its stdout
/// as git wrote it.
fn ran(e: Option<Ended>) -> Ran<Vec<u8>> {
    match e {
        None => Ran::Failed(None),
        Some(Ok((st, b, _))) if st.success() => Ran::Ok(b),
        Some(Ok((st, _, _))) => Ran::Failed(st.code()),
        Some(Err(Unended::Late)) => Ran::TimedOut,
        Some(Err(Unended::WaitFailed(_))) => Ran::Failed(None),
    }
}

/// How a call ended ([`ended`]): its exit status, its stdout and its stderr (empty when not
/// piped), whatever the exit (#1862), or why there is none.
pub(crate) type Ended = Result<(ExitStatus, Vec<u8>, Vec<u8>), Unended>;

/// Why [`ended`] has no exit to give (#2459).
#[derive(Debug)]
pub(crate) enum Unended {
    /// It did not exit by the deadline, or its caller stopped waiting: killed with its group.
    Late,
    /// The wait for its exit failed. waitpid fails with ECHILD for a child the kernel reaped
    /// itself, as it does while SIGCHLD is ignored (waitpid(2), NOTES).
    WaitFailed(std::io::Error),
}

/// The words a caller says a failed wait in ([`Unended::WaitFailed`]): `<what> could not be
/// waited for: <why>`.
pub(crate) fn unwaited(what: &str, e: &std::io::Error) -> String {
    format!("{what} could not be waited for: {e}")
}

/// How `g` ended by `end`: its exit, or [`Unended::Late`] when it did not exit by then,
/// killed with its group, or [`Unended::WaitFailed`]. Prints nothing.
pub(crate) fn ended(g: Git, end: Instant) -> Ended {
    ended_while(g, end, || true)
}

/// How long [`ended_while`] waits before it reads its `go` again.
const SLICE: Duration = Duration::from_millis(50);

/// [`ended`], which also gives up, `None` with `g` killed with its group, once
/// `go` is false (#1817). A flag a signal handler sets cannot wake a
/// recv_timeout, so the wait goes in slices of [`SLICE`] or the time left,
/// whichever is less, and reads `go` after each. The deadline is `end`, set
/// once, never a sum of slices, so the slices move a caller's timing by at
/// most one slice.
pub(crate) fn ended_while(mut g: Git, end: Instant, go: impl Fn() -> bool) -> Ended {
    let go = || go() && !ENDS.load(Ordering::SeqCst);
    let left = || end.saturating_duration_since(Instant::now());
    let recv = |rx: &Receiver<Vec<u8>>| loop {
        match rx.recv_timeout(left().min(SLICE)) {
            Ok(b) => return Some(b),
            Err(RecvTimeoutError::Timeout) if go() && !left().is_zero() => {}
            Err(_) => return None,
        }
    };
    let b = recv(&g.out).ok_or(Unended::Late)?; // Late drops g: the kill
    let e = match &g.err {
        Some(err) => recv(err).ok_or(Unended::Late)?, // Late drops g: the kill
        None => vec![],
    };
    // stdout closed is not exited: wait out what is left of the budget
    loop {
        match g.child.try_wait() {
            Ok(Some(st)) => return Ok((st, b, e)),
            Ok(None) if Instant::now() < end && go() => std::thread::sleep(Duration::from_millis(1)),
            Ok(None) => return Err(Unended::Late), // g dropped: the kill
            Err(e) => return Err(Unended::WaitFailed(e)),
        }
    }
}

/// A call's stdout as text, for the reads that show it.
fn text(r: Ran<Vec<u8>>) -> Ran {
    match r {
        Ran::Ok(b) => Ran::Ok(String::from_utf8_lossy(&b).into()),
        Ran::Failed(code) => Ran::Failed(code),
        Ran::TimedOut => Ran::TimedOut,
    }
}

/// [`finish_raw`] as text.
fn finish(g: Option<Git>, end: Instant, part: &str) -> Ran {
    text(finish_raw(g, end, part))
}

/// [`ran`], and a timeout or a failed wait (#2459) logged with `part`, the panel's stderr
/// being tui.log.
fn finish_raw(g: Option<Git>, end: Instant, part: &str) -> Ran<Vec<u8>> {
    let e = g.map(|g| ended(g, end));
    match &e {
        Some(Err(Unended::Late)) => crate::out::err_line(format_args!("cockpit-tui: repo block: git {part} timed out, left out")),
        Some(Err(Unended::WaitFailed(w))) => {
            let why = unwaited(&format!("git {part}"), w);
            crate::out::err_line(format_args!("cockpit-tui: repo block: {why}, left out"));
        }
        _ => {}
    }
    ran(e)
}

/// The work tree of the repo `dir` is in, under [`spawn_git`]'s flags, or `None`
/// outside a repo, past `budget`, or when it is not `dir`'s own (see [`own_tree`]).
pub fn toplevel(dir: &str, budget: Duration) -> Option<String> {
    let args = ["rev-parse", "--show-toplevel", "--absolute-git-dir"];
    let g = spawn_git(dir, &[], &args);
    let out = finish(g, Instant::now() + budget, "rev-parse --show-toplevel").ok()?;
    let mut lines = out.lines();
    let (top, gitdir) = (lines.next()?, lines.next()?);
    own_tree(Path::new(dir), Path::new(top), Path::new(gitdir)).then(|| top.to_string())
}

/// `top` holds `dir`, and its own `.git` (a folder, or a `gitdir:` file as in a
/// linked worktree or a submodule) is the repo's git dir: a repo's `core.worktree`
/// can name any folder as its tree, a parent repo or one outside, and is not trusted.
fn own_tree(dir: &Path, top: &Path, gitdir: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).ok();
    let (Some(dir), Some(top), Some(gitdir)) = (canon(dir), canon(top), canon(gitdir)) else {
        return false;
    };
    if !dir.starts_with(&top) {
        return false;
    }
    let dot = top.join(".git");
    let own = match std::fs::symlink_metadata(&dot) {
        Ok(m) if m.is_dir() => canon(&dot),
        Ok(m) if m.is_file() => {
            let body = std::fs::read_to_string(&dot).ok();
            let named = body.as_deref().and_then(|b| b.strip_prefix("gitdir:")).map(|p| top.join(p.trim()));
            named.and_then(|p| canon(&p))
        }
        _ => None,
    };
    own == Some(gitdir)
}

/// `lines` indented under `head`, the first `cap` of them and a count of the rest.
fn section(b: &mut String, head: &str, lines: &[&str], cap: usize) {
    b.push_str(head);
    b.push('\n');
    for l in lines.iter().take(cap) {
        b.push_str(&format!("  {l}\n"));
    }
    if lines.len() > cap {
        b.push_str(&format!("  and {} more\n", lines.len() - cap));
    }
}

/// The git state of `dir` for the write call's `<repo>` block: branch, the
/// work tree's root, whether that is the repo's main checkout or a linked
/// worktree, short status, the last five commits, the diff stat against HEAD,
/// and the paths on `screen` under the root that exist, plus the `@/`, `~/` and
/// `./` ones there that do not (#1352). Plain git under `budget` (the panel's is
/// [`REPO_BUDGET`]).
///
/// "" when `dir` is not in a work tree, when the root or the config is not read in time or its
/// read fails (#2459, #2538), when a filter or hook name holds `=` or is not valid UTF-8
/// ([`filters_read`] refuses them all, so no git that could run one is started), and when status
/// fails.
/// A late status shows as `status: timed out`. A log or diff stat that is late
/// or fails (a repo with no commits yet has neither) is left out. A path scan
/// that runs out of time keeps the paths it checked by then, but one stat that
/// hangs past `budget` plus `REPO_SLACK` loses every path: the scan checks the
/// time only between paths, and the block holding them comes too late.
pub fn repo_state_within(dir: &str, screen: &str, budget: Duration) -> String {
    Repo::start(dir, screen, budget).get().to_string()
}

/// The block, sent once git is done and again with the screen's paths: a
/// stat that hangs (NFS, an automount) costs the paths, not the git part.
fn repo_work(dir: &str, screen: &str, end: Instant, send: &dyn Fn(String), common: &OnceLock<String>, on: &OnceLock<String>) {
    if dir.is_empty() {
        return;
    }
    // Shows the root and that `dir` is in a work tree, and its git dirs for the
    // checkout kind (#1352); it runs no filter. No `--path-format`: a git before
    // 2.31 refuses it, and the whole block would go.
    let top = spawn_git(
        dir,
        &[],
        &["rev-parse", "--show-toplevel", "--git-common-dir", "--absolute-git-dir"],
    );
    let config = spawn_git(dir, &[], &FILTER_CONFIG);
    // it runs no filter either, and what comes next may end this early
    let branch = on_branch(finish(spawn_git(dir, &[], &BRANCH), end, "symbolic-ref"));
    if let Ran::Ok(OnBranch::Named(b)) = &branch {
        let _ = on.set(b.clone());
    }
    // A timeout, or any end filters_read does not take as read, leaves the filters and hooks
    // unknown, so no git that could run one starts.
    let (code, cfg) = match finish_raw(config, end, "config") {
        Ran::Ok(b) => (Some(0), b),
        Ran::Failed(code) => (code, vec![]),
        Ran::TimedOut => return,
    };
    let Ok(mut filters) = filters_read(code, &cfg) else {
        return;
    };
    // A diff refreshes the index and writes it back, under the lock, on a
    // stat-dirty file; a kill in mid-write would leave index.lock behind.
    let keep = ["core.quotePath=false", "status.relativePaths=false", "diff.autoRefreshIndex=false"];
    filters.extend(keep.iter().flat_map(|k| ["-c".to_string(), k.to_string()]));
    let sub = "--ignore-submodules=all"; // a submodule's own filters would run
    let status = spawn_git(dir, &filters, &["status", "--short", "--branch", "--untracked-files=normal", sub]);
    let log = spawn_git(dir, &filters, &["log", "-5", "--oneline", "--no-decorate"]);
    let diff = spawn_git(dir, &filters, &["diff", "--stat", "--no-ext-diff", "--no-textconv", sub, "HEAD"]);
    let Some(revs) = finish(top, end, "rev-parse").ok() else {
        return;
    };
    let mut revs = revs.lines();
    let top = revs.next().unwrap_or_default().trim();
    // Same dirs: the repo's own checkout, a submodule's too. Else a linked worktree.
    // Compared resolved: the common dir may come relative to `dir`, where rev-parse
    // ran. No line unless git gave both and both resolve.
    let real = |p: &str| std::fs::canonicalize(Path::new(dir).join(p)).ok();
    let (shared, own) = (revs.next().and_then(real), revs.next().and_then(real));
    if let Some(c) = shared.as_ref().and_then(|c| c.to_str()) {
        let _ = common.set(c.into());
    }
    let checkout = match (shared, own) {
        (Some(c), Some(g)) => format!("checkout: {}\n", if c == g { "main" } else { "linked worktree" }),
        _ => String::new(),
    };
    let (status, log, diff) = (finish(status, end, "status"), finish(log, end, "log"), finish(diff, end, "diff"));
    let log = log.ok().filter(|l| !l.trim().is_empty());
    let sha = log.as_deref().and_then(|l| l.split_whitespace().next());
    let name = match (&branch, sha) {
        (Ran::Ok(OnBranch::Named(b)), _) => b.clone(),
        (Ran::Ok(OnBranch::Detached), Some(sha)) => format!("detached at {sha}"),
        (Ran::Ok(OnBranch::Detached), None) => "detached".into(),
        _ => "unknown".into(),
    };
    let mut b = String::new();
    match status {
        Ran::Ok(status) => {
            let mut lines = status.lines();
            let head = lines.next().and_then(|l| l.strip_prefix("## ")).unwrap_or("");
            let (head, new) = match head.strip_prefix("No commits yet on ") {
                Some(h) => (h, " (no commits yet)"),
                None => (head, ""),
            };
            // status writes the upstream onto the branch's name, which goes to the model on its own
            let upstream = head.strip_prefix(&name).and_then(|h| h.strip_prefix("..."));
            let upstream = upstream.map(|u| format!("upstream: {u}\n")).unwrap_or_default();
            b.push_str(&format!("branch: {name}{new}\n{upstream}root: {top}\n{checkout}"));
            let changed: Vec<&str> = lines.collect();
            if changed.is_empty() {
                b.push_str("status: clean\n");
            } else {
                section(&mut b, "status:", &changed, STATUS_CAP);
            }
        }
        Ran::TimedOut => b.push_str(&format!("branch: {name}\nroot: {top}\n{checkout}status: timed out\n")),
        Ran::Failed(_) => return,
    }
    if let Some(log) = log {
        section(&mut b, "recent commits:", &log.lines().collect::<Vec<_>>(), 5);
    }
    if let Some(diff) = diff.ok().filter(|d| !d.trim().is_empty()) {
        let all: Vec<&str> = diff.lines().collect();
        if let Some((summary, files)) = all.split_last() {
            section(&mut b, "diff --stat:", files, STAT_CAP);
            b.push_str(&format!("  {summary}\n"));
        }
    }
    send(b.trim_end().to_string());
    let paths = screen_paths(screen);
    let home = std::env::var("HOME").unwrap_or_default();
    let root = std::fs::canonicalize(top).ok();
    let mut seen: Vec<String> = Vec::new();
    for t in &paths {
        if Instant::now() >= end {
            break;
        }
        let bare = t.strip_prefix('@').unwrap_or(t);
        let p = match bare.strip_prefix("~/") {
            Some(r) => format!("{home}/{r}"),
            None if bare.starts_with('/') => bare.to_string(),
            None => Path::new(dir).join(bare).display().to_string(),
        };
        // #1352: no answer about a file outside the repo, ~/.ssh say
        if !root.as_deref().is_some_and(|r| under(r, Path::new(&p))) {
            continue;
        }
        if Path::new(&p).exists() {
            seen.push(format!("exists: {t}"));
        } else if ["@/", "~/", "./"].iter().any(|x| t.starts_with(x)) {
            // a bare `dir/name.ext` that is not there is most likely not a path
            seen.push(format!("missing: {t}"));
        }
    }
    if !seen.is_empty() {
        let seen: Vec<&str> = seen.iter().map(String::as_str).collect();
        section(&mut b, "paths on screen:", &seen, PATHS_CAP);
        send(b.trim_end().to_string());
    }
}

/// `p` is in `root` (a resolved path): its nearest folder, file or link that is
/// there, with every link resolved, is `root` or below it. A path through a link
/// out of the repo is outside, a missing file's answer is its folder's. A link
/// that resolves to nothing is outside too: its answer would tell whether its
/// target exists, wherever that is (#1357).
fn under(root: &Path, p: &Path) -> bool {
    p.ancestors()
        .find(|a| std::fs::symlink_metadata(a).is_ok())
        .and_then(|a| std::fs::canonicalize(a).ok())
        .is_some_and(|real| real.starts_with(root))
}

/// `name.ext`, an extension of one to eight letters or digits, not all digits.
fn has_ext(file: &str) -> bool {
    file.rsplit_once('.').is_some_and(|(n, e)| {
        let alnum = e.bytes().all(|c| c.is_ascii_alphanumeric());
        let number = n.bytes().chain(e.bytes()).all(|c| c.is_ascii_digit());
        !n.is_empty() && (1..=8).contains(&e.len()) && alnum && !number
    })
}

/// Tokens on `screen` that look like files: `@/abs`, `~/x`, `./x`, and any
/// `dir/name.ext`; quotes, brackets and a `:line:col` tail stripped. A range
/// (`a..b`), a host (`github.com/x`), a URL and a fraction are not taken. The
/// first [`PATHS_CAP`] distinct ones, in screen order.
///
/// A Claude Code mention, `@"…"`, is one token, spaces and all ([`mention`],
/// #912). Any other path with a space is cut at the space, a plain quoted one
/// too: no rule tells a quoted path from a quoted command or sentence that
/// starts with one. Claude Code reads a bare `@path` only up to the space as
/// well, so the scan lists what the agent read.
pub fn screen_paths(screen: &str) -> Vec<String> {
    let mut got: Vec<String> = Vec::new();
    for t in screen.lines().flat_map(paths_in) {
        if !got.contains(&t) {
            got.push(t);
            if got.len() == PATHS_CAP {
                break;
            }
        }
    }
    got
}

/// How Claude Code writes a mention of a path with a space, and so does the
/// cockpit (`basket::ref_line`): `@"path"`, closed by the next `"` (#912).
const MENTION: &str = "@\"";

/// The paths on `line`, in order: a mention ([`mention`]) whole when it is one
/// path, every other word by [`path_of`], the words of a mention that is not
/// one path included.
fn paths_in(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line.trim_start();
    while !rest.is_empty() {
        if let Some((m, after)) = mention(rest.trim_start_matches(|c| "([{<".contains(c)))
            && let Some(p) = path_of(&m)
        {
            out.push(p.to_string());
            rest = after.trim_start();
            continue;
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        out.extend(path_of(&rest[..end]).map(str::to_string));
        rest = rest[end..].trim_start();
    }
    out
}

/// The mention ([`MENTION`]) at the start of `s` as `@path`, its quotes and a
/// `#La` or `#La-b` range at its end off, and the text after it. `None` with no
/// closing quote on the line.
fn mention(s: &str) -> Option<(String, &str)> {
    let (body, after) = s.strip_prefix(MENTION)?.split_once('"')?;
    let body = match body.rsplit_once("#L") {
        Some((p, r)) if !r.is_empty() && r.bytes().all(|c| c.is_ascii_digit() || c == b'-') => p,
        _ => body,
    };
    Some((format!("@{body}"), after))
}

/// The path a token names, if it has one of [`screen_paths`]' shapes.
fn path_of(w: &str) -> Option<&str> {
    let mut t = w
        .trim_start_matches(|c| "\"'`([{<".contains(c))
        .trim_end_matches(|c| "\"'`)]}>,;.:".contains(c));
    while let Some((l, r)) = t.rsplit_once(':')
        && !r.is_empty()
        && r.bytes().all(|c| c.is_ascii_digit())
    {
        t = l;
    }
    // `:` is not pathy, so a URL never gets past this; a space comes only from a mention
    let pathy = t.chars().all(|c| c.is_alphanumeric() || " ._/-+@~".contains(c)) && !t.contains("..");
    let prefixed = ["@/", "~/", "./"].iter().any(|p| t.len() > p.len() && t.starts_with(p));
    // a first segment with a dot is a host: github.com/foo/bar.git
    let host = t.split_once('/').is_some_and(|(h, _)| h.contains('.') && h != ".");
    let named = !host && t.rsplit_once('/').is_some_and(|(_, f)| has_ext(f));
    (pathy && (prefixed || named)).then_some(t)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    WaitingChoice,
    Working,
    Asking,
    Ready,
}

impl Session {
    /// The `state` attribute the explain prompt documents.
    pub fn as_str(self) -> &'static str {
        match self {
            Session::WaitingChoice => "waiting_choice",
            Session::Working => "working",
            Session::Asking => "asking",
            Session::Ready => "ready",
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Session::WaitingChoice => "is waiting for the user to pick an option in a permission or choice menu",
            Session::Working => "is working on a task right now",
            Session::Asking => "finished its turn with a question to the user",
            Session::Ready => "is idle, waiting for the next prompt",
        }
    }
}

/// From the screen, not `@panestate`: the hooks cannot tell a menu from a
/// question, and Explain's states need that split. `None` unless the pane runs
/// Claude Code by the shared rule: `agent` is whether the board has facts on it (#1359).
/// A failed turn is no state here: it is the board's hook state, `<agent state=error>`,
/// which a tool's error line or an old API error on the screen cannot fake (#1693).
pub fn session_state(screen: &str, cmd: &str, agent: bool) -> Option<Session> {
    if !is_claude(cmd, agent) {
        return None;
    }
    let all: Vec<&str> = screen.split('\n').filter(|l| !l.trim().is_empty()).collect();
    let tail = &all[all.len().saturating_sub(25)..];
    if waiting_choice(tail) {
        return Some(Session::WaitingChoice);
    }
    if working(tail) {
        return Some(Session::Working);
    }
    let said = tail.iter().map(|l| l.trim()).rfind(|l| l.starts_with('●'));
    Some(if said.is_some_and(|l| l.ends_with('?')) {
        Session::Asking
    } else {
        Session::Ready
    })
}

/// `N.` then whitespace or the end of the line.
fn numbered(l: &str, n: char) -> Option<&str> {
    let r = l.trim_start().strip_prefix(n)?.strip_prefix('.')?;
    (r.is_empty() || r.starts_with(char::is_whitespace)).then_some(r)
}

fn waiting_choice(tail: &[&str]) -> bool {
    const ASKS: [&str; 5] = ["proceed", "make this edit", "create", "run", "allow"];
    let asked = tail.iter().any(|l| {
        l.match_indices("Do you want to ")
            .any(|(i, m)| ASKS.iter().any(|a| l[i + m.len()..].starts_with(a)))
    });
    let cursor = tail.iter().any(|l| {
        let t = l.trim_start();
        t.strip_prefix(['❯', '>']).is_some_and(|r| numbered(r, '1').is_some())
    });
    let yes_no = tail.windows(2).any(|w| {
        let yes = numbered(w[0], '1').is_some_and(|r| {
            let t = r.trim_start();
            t.len() < r.len() && t.starts_with("Yes") && super::boundary_at(t, 3)
        });
        yes && numbered(w[1], '2').is_some()
    });
    asked || cursor || yes_no
}

fn working(tail: &[&str]) -> bool {
    tail.iter().any(|l| {
        if l.contains("esc to interrupt") {
            return true;
        }
        // `(12s ·`, the elapsed counter of a running turn.
        let timer = l.match_indices('(').any(|(i, _)| {
            let r = &l[i + 1..];
            let d = r.bytes().take_while(u8::is_ascii_digit).count();
            d > 0 && r[d..].strip_prefix('s').is_some_and(|r| r.trim_start().starts_with('·'))
        });
        // `✻ Thinking…`, the spinner line.
        let t = l.trim_start();
        let spinner = t.strip_prefix(['✻', '✶', '✳', '✢', '✽', '·', '*']).is_some_and(|r| {
            let w = r.trim_start();
            let word: usize = w.chars().take_while(|c| super::is_word(*c)).map(char::len_utf8).sum();
            w.len() < r.len() && word > 0 && w[word..].starts_with('…')
        });
        timer || spinner
    })
}

/// The commands that make a window an ssh session: a remote shell on the far side.
pub const SSH_LIKE: [&str; 6] = ["ssh", "proot", "coder", "mosh", "mosh-client", "autossh"];

/// The commands that run in the folder tmux reports for them: with the board's
/// agent names (a Claude renamed to its version, say), the only ones
/// [`capture`] sends a repo block for (#429). Anything else may be the client
/// of a shell elsewhere: ssh, `docker exec`, `kubectl exec`, `incus exec`, and
/// whatever comes next. Such a pane loses the block rather than carry the wrong
/// machine's. `node` is Claude Code, Codex or Gemini installed from npm.
/// The limit: tmux names the foreground process, so a shell script that runs
/// ssh or `docker exec` as a child reads as its interpreter, `bash`, and local.
// rows by kind: shells, editors, agents. rustfmt would give each its own line.
#[rustfmt::skip]
pub const LOCAL_CMDS: [&str; 30] = [
    "bash", "zsh", "fish", "sh", "dash", "ksh", "mksh", "tcsh", "csh",
    "nu", "xonsh", "elvish", "pwsh",
    "nvim", "vim", "vi", "nano", "emacs", "hx", "kak", "micro",
    "claude", "codex", "gemini", "aider", "opencode", "goose", "crush", "cursor-agent", "node",
];

/// How many of [`LOCAL_CMDS`] come first and are shells: a paste into one may run each line (#2875).
const SHELLS: usize = 13;

/// Whether `cmd` is a shell's name, one of [`LOCAL_CMDS`]' first.
pub fn is_shell(cmd: &str) -> bool {
    LOCAL_CMDS[..SHELLS].contains(&cmd)
}

/// A window whose folder is the one tmux reports: [`LOCAL_CMDS`] or an agent
/// name. An ssh or container window's path is the local client's, not the
/// shell it shows, so it gets no repo block and no read of its folder.
pub fn is_local(cmd: &str) -> bool {
    LOCAL_CMDS.contains(&cmd) || crate::data::agentish(cmd)
}

/// The window kind the write examples are picked by. `claude` by the shared rule, so
/// `agent` is whether the board has facts on the pane (#1359).
pub fn window_kind(cmd: &str, agent: bool) -> &'static str {
    if is_claude(cmd, agent) {
        "claude"
    } else if ["bash", "zsh", "fish", "sh"].contains(&cmd) {
        "shell"
    } else if SSH_LIKE.contains(&cmd) {
        "ssh"
    } else {
        "other"
    }
}
