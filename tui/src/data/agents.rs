//! `claude agents --json` off the fetch path (#492 fix 5), and its cache file.
//!
//! The call takes 170-210 ms, so the board's fetch never waits on it: [`resolve`]
//! only reads what an earlier call left, [`flush`] starts the next call on a
//! thread of its own, one at a time. A one-shot caller (`--json`, `--rows`) has
//! nothing to come back to, so without [`Background`] [`resolve`] asks and waits,
//! under the same deadline and kill. The answer lands in memory and in
//! `${XDG_CACHE_HOME:-~/.cache}/tmux-cockpit/agents.json` (docs/how-it-works.md "The
//! agents cache"), which `cockpit-tui workdir` can read through [`cached`].
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A reader ignores a file older than this many seconds.
pub const FILE_TTL_S: u64 = 90;
/// A negative expires after this, and the file is rewritten this often.
const NEG_TTL: Duration = Duration::from_secs(60);
/// #294: under the board's 3 s stale threshold; then the group is killed.
const AGENTS_DEADLINE: Duration = Duration::from_millis(2500);

/// What `claude agents --json` knows of one session. `cwd` is the session's
/// LAUNCH dir, not where it works now (#448).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub session: String,
    pub cwd: String,
    pub kind: String,
}

/// A file that passed every guard. Keys are pids; the start time already matched.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// epoch second of the answer
    pub at: u64,
    pub by_pid: HashMap<String, Entry>,
    pub none: HashSet<String>,
}

/// Pid of the `claude agents` child while it runs, else 0.
static CHILD: AtomicU32 = AtomicU32::new(0);

/// The lookup's child while one runs, once the board holds its pid, which is
/// what `kill_lookup` reads. The tests wait for it before they hang up.
pub fn lookup_pid() -> Option<u32> {
    Some(CHILD.load(Ordering::Relaxed)).filter(|&c| c != 0)
}

/// Held from just before the lookup forks until its child's pid is in `CHILD`, and by
/// [`is_lookup_child`] to read `CHILD`: a walk that meets the child then finds it
/// stored, after waiting one fork and exec at most. `spawn` returns only once the
/// child has exec'd, so without it a walk can meet a running `claude` that `CHILD`
/// does not name yet (#1016).
static SPAWNING: Mutex<()> = Mutex::new(());

/// Where a lookup is, for a test that has to act inside one of its windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// about to fork, holding [`SPAWNING`]; there is no child yet, so the pid is 0
    Forking,
    /// forked, and its pid not yet in `CHILD`
    Spawned,
    /// exited, `CHILD` cleared, and not yet reaped
    Reaping,
}

/// A function run at each [`Stage`] with the child's pid.
pub type StageHook = fn(Stage, u32);

/// A test's hook. None in a board.
static STAGE_HOOK: Mutex<Option<StageHook>> = Mutex::new(None);

/// For a test: a function run at each [`Stage`] of every lookup, or none.
pub fn set_stage_hook(hook: Option<StageHook>) {
    *STAGE_HOOK.lock().unwrap_or_else(|e| e.into_inner()) = hook;
}

fn stage(at: Stage, pid: u32) {
    let hook = *STAGE_HOOK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(h) = hook {
        h(at, pid);
    }
}

/// Lookup threads started and not yet done, the cache write included.
static LOOKUPS: AtomicUsize = AtomicUsize::new(0);

/// How many lookup threads are still running, their cache write included: a
/// test waits for 0 before it removes the dir that write lands in (#608).
pub fn lookups() -> usize {
    LOOKUPS.load(Ordering::SeqCst)
}

/// One lookup thread counted: up when made, down when dropped, whichever way the
/// thread returns, and also when a spawn that panicked drops it unrun (#619).
struct Running;

impl Running {
    fn start() -> Running {
        LOOKUPS.fetch_add(1, Ordering::SeqCst);
        Running
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        LOOKUPS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The last child, and when it ended: a `ps` snapshot taken during the call can
/// be walked after it.
static RECENT: Mutex<Option<(u32, Instant)>> = Mutex::new(None);
const RECENT_FOR: Duration = Duration::from_secs(3);

/// The board runs the lookup on a thread; anything else waits for it.
static BACKGROUND: AtomicBool = AtomicBool::new(false);

/// For a test: the board's mode on or off without the guard.
pub fn set_background(on: bool) {
    BACKGROUND.store(on, Ordering::Relaxed);
}

/// Held by the board for its whole run: it turns the background lookup on, and
/// dropping it kills a lookup still running, as a quit mid-call must.
pub struct Background;

impl Background {
    pub fn start() -> Background {
        set_background(true);
        Background
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        kill_lookup();
    }
}

/// SIGKILL the lookup's process group, if one runs. Also the hangup path's.
pub fn kill_lookup() {
    let c = CHILD.load(Ordering::Relaxed);
    if c != 0 {
        // SAFETY: killpg takes a plain integer and touches no memory.
        unsafe { libc::killpg(c as libc::pid_t, libc::SIGKILL) };
    }
}

/// Whether `pid` is the lookup's own child. The board sits in a pane, so that
/// child is in the pane's process tree: a walk would find a `claude` there and
/// show the board's own pane as an agent for as long as the call runs. While a
/// lookup forks, it waits for [`SPAWNING`].
pub fn is_lookup_child(pid: &str) -> bool {
    let Ok(pid) = pid.parse::<u32>() else { return false };
    let child = {
        let _no_spawn = SPAWNING.lock().unwrap_or_else(|e| e.into_inner());
        CHILD.load(Ordering::Relaxed)
    };
    if pid == child && pid != 0 {
        return true;
    }
    let r = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    r.is_some_and(|(c, t)| c == pid && t.elapsed() < RECENT_FOR)
}

pub fn proc_root() -> PathBuf {
    std::env::var_os("COCKPIT_PROC_DIR").map_or_else(|| "/proc".into(), PathBuf::from)
}

/// `agents.json` in the cache folder of [`crate::store::xdg_dir`]; `None` with no cache
/// folder, where the lookup is kept in memory alone (#1597).
pub fn cache_path() -> Option<PathBuf> {
    let var = |k| std::env::var(k).ok();
    let cache = crate::store::xdg_dir(var("XDG_CACHE_HOME").as_deref(), var("HOME").as_deref(), ".cache")?;
    Some(cache.join("tmux-cockpit/agents.json"))
}

fn epoch() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Not empty, and every byte an ASCII digit: a pid, a tick count, an epoch second.
pub(crate) fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Field 22 of `<root>/<pid>/stat`, in clock ticks since boot.
/// `None` without a proc root or for a pid that is gone.
pub fn start_of(root: &Path, pid: &str) -> Option<String> {
    if !all_digits(pid) {
        return None;
    }
    read_start(root, pid).ok()?
}

/// The one read of `<root>/<pid>/stat` for its start time, field 22: the read's error, or None
/// for a stat whose field 22 is not digits.
fn read_start(root: &Path, pid: &str) -> std::io::Result<Option<String>> {
    let s = std::fs::read_to_string(root.join(pid).join("stat"))?;
    Ok(stat_field(&s, 19).filter(|t| all_digits(t)).map(String::from))
}

/// #2711: the process `mark` names, `pid:start` as [`proc_mark`] writes it, is gone: its stat
/// under `root` is not there (NotFound, or ESRCH from a process that exits during the read), or
/// it reads another start time, as for a pid the kernel handed on. Any other read error, as from
/// a proc mounted with hidepid=1 (another user's stat refused) or out of file descriptors, a stat
/// with no start time, and a mark that is not `pid:start` say nothing of it: false. Two reads
/// are wrong for a claude that still runs: with hidepid=2 another user's pid is not there, so it
/// reads as gone, and a claude in another pid namespace, as in a container, wrote a pid this proc
/// does not name, or names as another process. The caller asks only for a pane that runs no
/// agent (`panestate::gone`), but a container's pane shows its wrapper (docker, bwrap), not an
/// agent, so a live claude in one has its state ended once, until its next hook writes one.
pub fn mark_gone(root: &Path, mark: &str) -> bool {
    let Some((pid, start)) = split_key(mark) else {
        return false;
    };
    match read_start(root, pid) {
        Ok(read) => read.is_some_and(|s| s != start),
        Err(e) => proc_ended(&e),
    }
}

/// #2711, #2838: a read under a process's /proc folder failed because the process is not there:
/// NotFound, or ESRCH from one that exits during the read. The one test [`mark_gone`] and
/// [`crate::data::bg_tree`] use for a process that ended.
pub fn proc_ended(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH)
}

/// #2290: process `pid` under `root` as `@cockpit_claude_pid` and the account mod's loaded mark
/// name it: [`mark_of`] its pid and its start time ([`start_of`]), so a later process the kernel
/// hands the same pid is another. `None` as [`start_of`].
pub fn proc_mark(root: &Path, pid: &str) -> Option<String> {
    Some(mark_of(pid, &start_of(root, pid)?))
}

/// The one shape that names a process, `pid:start`: the cache's keys on disk, which [`split_key`]
/// reads back, and [`proc_mark`]'s mark (#2290).
fn mark_of(pid: &str, start: &str) -> String {
    format!("{pid}:{start}")
}

/// Word `n` of a `/proc/<pid>/stat` line counted from field 3, the first after the comm in
/// field 2, which may hold spaces and parens, so the count starts at the last `)`: 0 the
/// state, 1 the parent pid, 5 the terminal's foreground process group, 19 the start time.
/// The one parse of the line, for [`start_of`], `transcript::ppid`, the layout save's foreground
/// job (#1691) and the walk to a hook's claude (`data::launch_by`, #1750).
pub(crate) fn stat_field(stat: &str, n: usize) -> Option<&str> {
    stat.rsplit_once(')')?.1.split_whitespace().nth(n)
}

/// `pid:start` to its two halves, both non-empty digits. #2673: also the claude of auto mode's
/// spent mark, as it writes it and the board reads it.
pub(crate) fn split_key(k: &str) -> Option<(&str, &str)> {
    let (p, s) = k.split_once(':')?;
    (all_digits(p) && all_digits(s)).then_some((p, s))
}

/// A session id is used in a path, so it is dashes and alphanumerics, bounded.
fn ok_session(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The file's text when it is a regular file under 1 MiB. Not a FIFO or a
/// symlink, and opened non-blocking, so a planted node cannot hang the fetch.
fn read_capped(path: &Path) -> Option<String> {
    use std::os::unix::fs::OpenOptionsExt;
    const CAP: u64 = 1 << 20;
    let m = std::fs::symlink_metadata(path).ok()?;
    if !m.is_file() || m.len() > CAP {
        return None;
    }
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let mut text = String::new();
    Read::take(&mut f, CAP).read_to_string(&mut text).ok()?;
    Some(text)
}

/// The file at `path`, or `None` when it is absent, unparseable, `v` is not 1
/// or `at` is more than [`FILE_TTL_S`] before `now`. A key whose pid's start
/// time in `root` differs, or cannot be read, is dropped: a reused pid never
/// matches.
pub fn read_file(path: &Path, root: &Path, now: u64) -> Option<Snapshot> {
    let text = read_capped(path)?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let at = v["at"].as_u64()?;
    if v["v"].as_u64() != Some(1) || now.saturating_sub(at) > FILE_TTL_S {
        return None;
    }
    let live = |k: &str| {
        split_key(k)
            .filter(|(p, s)| start_of(root, p).as_deref() == Some(*s))
            .map(|(p, _)| p.to_string())
    };
    let mut snap = Snapshot { at, ..Snapshot::default() };
    for (k, e) in v["by_pid"].as_object()? {
        if let (Some(pid), Some(session)) = (live(k), e["session"].as_str().filter(|s| ok_session(s))) {
            let s = |f: &str| e[f].as_str().unwrap_or_default().to_string();
            snap.by_pid.insert(
                pid,
                Entry {
                    session: session.into(),
                    cwd: s("cwd"),
                    kind: s("kind"),
                },
            );
        }
    }
    for k in v["none"].as_array()? {
        snap.none.extend(k.as_str().and_then(live));
    }
    Some(snap)
}

/// The cache entry for `pid`, for a reader that wants the session without
/// asking `claude` (#504). Read only; `None` is "not known", not "no session".
pub fn cached(pid: &str) -> Option<Entry> {
    read_file(&cache_path()?, &proc_root(), epoch())?.by_pid.remove(pid)
}

/// Temp file in the same directory, mode 600, then a rename over `path`.
fn write_file(path: &Path, doc: &Value) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".agents.json.{}.{n}", std::process::id()));
    let res = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(doc.to_string().as_bytes()))
        .and_then(|()| std::fs::rename(&tmp, path));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

struct Pos {
    start: Option<String>,
    entry: Entry,
    seen: Instant,
}

struct State {
    /// `None` with no cache folder: nothing read, nothing written.
    path: Option<PathBuf>,
    /// which state a thread belongs to; a thread of an older one drops its answer
    gen_id: u64,
    running: bool,
    /// agent pids the next call should ask about
    pending: HashSet<String>,
    pos: HashMap<String, Pos>,
    neg: HashMap<String, (Option<String>, Instant)>,
    /// when a call last answered, or failed; stale positives wait a NEG_TTL from it
    last_ask: Option<Instant>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static GEN: AtomicU64 = AtomicU64::new(0);

/// An entry is good while the pid's start time is the one stored. Without a
/// start time on either side (no proc root) it is good for [`NEG_TTL`] only.
fn same_proc(stored: &Option<String>, seen: Instant, root: &Path, pid: &str) -> bool {
    match (stored, start_of(root, pid)) {
        (Some(a), Some(b)) => *a == b,
        (Some(_), None) => false,
        (None, _) => seen.elapsed() < NEG_TTL,
    }
}

impl State {
    fn new(path: Option<PathBuf>, root: &Path) -> State {
        let mut s = State {
            gen_id: GEN.fetch_add(1, Ordering::Relaxed),
            path,
            running: false,
            pending: HashSet::new(),
            pos: HashMap::new(),
            neg: HashMap::new(),
            last_ask: None,
        };
        // another board's answer is as good as ours
        if let Some(snap) = s.path.as_deref().and_then(|p| read_file(p, root, epoch())) {
            let now = Instant::now();
            let seen = now.checked_sub(Duration::from_secs(epoch().saturating_sub(snap.at))).unwrap_or(now);
            // a one-shot asks for a pid the file lacks, whatever the file's age
            s.last_ask = BACKGROUND.load(Ordering::Relaxed).then_some(seen);
            for (pid, entry) in snap.by_pid {
                let start = start_of(root, &pid);
                s.pos.insert(pid, Pos { start, entry, seen });
            }
            for pid in snap.none {
                let start = start_of(root, &pid);
                s.neg.insert(pid, (start, seen));
            }
        }
        s
    }

    fn is_neg(&self, root: &Path, pid: &str) -> bool {
        self.neg
            .get(pid)
            .is_some_and(|(s, t)| t.elapsed() < NEG_TTL && same_proc(s, *t, root, pid))
    }

    /// Drop what no longer holds, then the document to write. Entries with no
    /// start time cannot be keyed, so they stay in memory only.
    fn doc(&mut self, root: &Path) -> Value {
        self.pos.retain(|k, p| same_proc(&p.start, p.seen, root, k));
        self.neg.retain(|k, (s, t)| t.elapsed() < NEG_TTL && same_proc(s, *t, root, k));
        let by_pid: serde_json::Map<String, Value> = self
            .pos
            .iter()
            .filter_map(|(k, p)| {
                let e = &p.entry;
                Some((
                    mark_of(k, p.start.as_ref()?),
                    json!({"session": e.session, "cwd": e.cwd, "kind": e.kind}),
                ))
            })
            .collect();
        let none: Vec<String> = self.neg.iter().filter_map(|(k, (s, _))| Some(mark_of(k, s.as_ref()?))).collect();
        json!({"v": 1, "at": epoch(), "by_pid": by_pid, "none": none})
    }
}

fn with_state<R>(root: &Path, f: impl FnOnce(&mut State) -> R) -> R {
    let path = cache_path();
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_none_or(|s| s.path != path) {
        *g = Some(State::new(path, root));
    }
    f(g.as_mut().expect("set above"))
}

/// What one pane's lineage needs from the cache.
enum Look {
    Found(String),
    /// the agent pids no positive or fresh negative covers
    Unknown(Vec<String>),
}

impl State {
    /// A positive is served while its pid is the same process, however old; one
    /// older than [`NEG_TTL`] also puts its pid on `pending`, so a session id that
    /// changed under the pid is picked up within a minute, as master did.
    fn look(&mut self, root: &Path, lineage: &[(String, String)]) -> Look {
        let hit = lineage
            .iter()
            .find_map(|(p, _)| Some((p, self.pos.get(p).filter(|x| same_proc(&x.start, x.seen, root, p))?)));
        if let Some((p, x)) = hit {
            let stale = x.seen.elapsed() >= NEG_TTL && self.last_ask.is_none_or(|t| t.elapsed() >= NEG_TTL);
            let sess = x.entry.session.clone();
            if stale && BACKGROUND.load(Ordering::Relaxed) {
                self.pending.insert(p.clone());
            }
            return Look::Found(sess);
        }
        let agent = |(_, c): &&(String, String)| super::agentish(c);
        let mut ids: Vec<&String> = lineage.iter().filter(agent).map(|(p, _)| p).collect();
        if ids.is_empty() {
            ids.extend(lineage.first().map(|(p, _)| p));
        }
        Look::Unknown(ids.into_iter().filter(|p| !self.is_neg(root, p)).cloned().collect())
    }
}

/// The session the last answer gave for one of `lineage`'s pids, or empty. On the
/// board it never waits: a pid the cache does not know goes on the list [`flush`]
/// asks about. Elsewhere it asks now, once a minute at most, and waits.
/// `lineage` is `(pid, comm)`; the agent pids are the ones whose comm is an
/// agent's, else the first (the pane's own).
pub fn resolve(lineage: &[(String, String)]) -> String {
    let root = proc_root();
    let ask_now = with_state(&root, |s| match s.look(&root, lineage) {
        Look::Found(sess) => Err(sess),
        Look::Unknown(ids) if ids.is_empty() => Err(String::new()),
        Look::Unknown(ids) if BACKGROUND.load(Ordering::Relaxed) => {
            s.pending.extend(ids);
            Err(String::new())
        }
        Look::Unknown(ids) if s.last_ask.is_some_and(|t| t.elapsed() < NEG_TTL) => {
            // this run asked already; the answer did not name them
            let now = Instant::now();
            for p in ids {
                s.neg.insert(p.clone(), (start_of(&root, &p), now));
            }
            Err(String::new())
        }
        Look::Unknown(ids) => Ok((s.gen_id, s.path.clone(), ids.into_iter().collect::<HashSet<_>>())),
    });
    match ask_now {
        Err(sess) => sess,
        Ok((gen_id, path, asked)) => {
            ask(gen_id, path.as_deref(), asked);
            with_state(&root, |s| match s.look(&root, lineage) {
                Look::Found(sess) => sess,
                Look::Unknown(_) => String::new(),
            })
        }
    }
}

/// End of a board fetch: start the call for what [`resolve`] left unknown or
/// stale, unless one is in flight.
pub fn flush() {
    let root = proc_root();
    let spawn = with_state(&root, |s| {
        let ids: HashSet<String> = s.pending.iter().filter(|p| !s.is_neg(&root, p)).cloned().collect();
        if ids.is_empty() || s.running {
            return None;
        }
        s.running = true;
        s.pending.clear();
        Some((s.gen_id, s.path.clone(), ids))
    });
    if let Some((gen_id, path, asked)) = spawn {
        // counted before the spawn, so no wait can see 0 while it starts; the
        // guard rides in the closure, so a spawn that fails drops it uncounted
        let running = Running::start();
        std::thread::spawn(move || {
            let _running = running;
            ask(gen_id, path.as_deref(), asked)
        });
    }
}

/// `(pid, entry)` rows of the `--json` array; a row with no pid or session is skipped.
fn parse(out: &[u8]) -> Option<Vec<(String, Entry)>> {
    let v: Value = serde_json::from_slice(out).unwrap_or(Value::Null);
    let s = |r: &Value, f: &str| r[f].as_str().unwrap_or_default().to_string();
    v.as_array().map(|a| {
        a.iter()
            .filter_map(|r| {
                let e = Entry {
                    session: r["sessionId"].as_str().filter(|s| ok_session(s))?.into(),
                    cwd: s(r, "cwd"),
                    kind: s(r, "kind"),
                };
                Some((r["pid"].as_i64()?.to_string(), e))
            })
            .collect()
    })
}

fn ask(gen_id: u64, path: Option<&Path>, asked: HashSet<String>) {
    let t0 = Instant::now();
    // the board reads any output, whatever claude's exit
    let out = claude_agents(false, AGENTS_DEADLINE).ok().and_then(|a| a.out);
    let root = proc_root();
    let answered = out.as_deref().and_then(parse).is_some();
    let doc = {
        let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(s) = g.as_mut().filter(|s| s.gen_id == gen_id) else {
            return;
        };
        s.running = false;
        s.last_ask = Some(Instant::now());
        super::log(&format!(
            "agents lookup ok={} asked={} ms={}",
            out.is_some(),
            asked.len(),
            t0.elapsed().as_millis()
        ));
        // Pids added while the call ran may predate its answer; the next fetch
        // adds a pane's pid again if the answer still leaves it unknown.
        s.pending.clear();
        let now = Instant::now();
        let rows = out.as_deref().and_then(parse);
        // a spawn failure, a deadline or no JSON array leaves what is known; the asked pids rest for NEG_TTL
        if let Some(rows) = rows {
            s.pos = rows
                .iter()
                .map(|(p, e)| {
                    (
                        p.clone(),
                        Pos {
                            start: start_of(&root, p),
                            entry: e.clone(),
                            seen: now,
                        },
                    )
                })
                .collect();
        }
        for p in asked.into_iter().filter(|p| !s.pos.contains_key(p)) {
            let start = start_of(&root, &p);
            s.neg.insert(p, (start, now));
        }
        s.doc(&root)
    };
    // `at` is the time of an answer: a failed call writes nothing
    if answered && let Some(path) = path {
        let _ = write_file(path, &doc);
    }
}

/// What one `claude agents` call gave: its stdout, `None` when it had not closed by the
/// deadline, and `ok` when claude exited 0 before the deadline. The board reads the output
/// either way, and the poller's read takes it only when `ok` (tui/src/poll.rs, #2255).
pub(crate) struct Answer {
    pub(crate) out: Option<Vec<u8>>,
    pub(crate) ok: bool,
}

/// `claude agents --json`, with `--all` when `all`: the board's lookup and the poller's
/// read (#2255) share this one runner. Err on a spawn failure, `NotFound` when no claude is on
/// PATH.
pub(crate) fn claude_agents(all: bool, deadline: Duration) -> std::io::Result<Answer> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    let mut cmd = Command::new("claude");
    cmd.args(["agents", "--json"]);
    if all {
        cmd.arg("--all");
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // its own group, so the kill takes anything it forked that holds stdout
        .process_group(0);
    // From the fork to the store in CHILD a hang-up finds no child to kill (#607).
    // A board that dies there takes the child along. The check after the prctl is
    // for a board already gone by the time the child runs it. No test can reach
    // that check on purpose.
    {
        let me = std::process::id();
        // SAFETY: prctl, getppid and _exit are async-signal-safe.
        unsafe {
            cmd.pre_exec(move || {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                if libc::getppid() as u32 != me {
                    libc::_exit(0);
                }
                Ok(())
            });
        }
    }
    let mut child = {
        let _spawning = SPAWNING.lock().unwrap_or_else(|e| e.into_inner());
        stage(Stage::Forking, 0);
        let child = cmd.spawn()?;
        stage(Stage::Spawned, child.id());
        CHILD.store(child.id(), Ordering::Relaxed);
        child
    };
    Ok(lookup_output(&mut child, deadline))
}

/// Whether the child has exited, seen without reaping it: its pid stays ours.
fn exited(child: &std::process::Child) -> bool {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
    // SAFETY: waitid writes only into `info`.
    let r = unsafe { libc::waitid(libc::P_PID, child.id() as libc::id_t, &mut info, flags) };
    // Under WNOHANG a child with nothing to report leaves si_signo 0, and SIGCHLD
    // once it has exited. Linux zeroes si_signo itself under WNOHANG, as POSIX.1-2008
    // TC1 asks of waitid, and `info` is zeroed above all the same (#619).
    r != 0 || info.si_signo != 0
}

/// The end of a lookup: wait for the exit without reaping, clear `CHILD` while
/// the pid is still ours, and only then reap. A `kill_lookup` that read `CHILD`
/// just before mostly hits an unreaped child. Practically never a reused pid,
/// not never: its load and its killpg are two steps on the main thread, and a
/// preemption between them that outlasts this reap and a pid reuse would still
/// hit a stranger (#607, #619). push.rs's waiter has the same bound. `in_time`: the child
/// exited before the deadline, so its exit status is its own and not the kill's.
fn finish(child: &mut std::process::Child, out: Option<Vec<u8>>, in_time: bool) -> Answer {
    let (pid, flags) = (child.id() as libc::id_t, libc::WEXITED | libc::WNOWAIT);
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: waitid writes only into `info`.
    while unsafe { libc::waitid(libc::P_PID, pid, &mut info, flags) } != 0 {
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            break;
        }
    }
    *RECENT.lock().unwrap_or_else(|e| e.into_inner()) = Some((child.id(), Instant::now()));
    CHILD.store(0, Ordering::Relaxed);
    stage(Stage::Reaping, child.id());
    // reaped on every path, a killed child too: one left unreaped stays a zombie in /proc
    let status = child.wait();
    Answer {
        out,
        ok: in_time && status.is_ok_and(|s| s.success()),
    }
}

fn lookup_output(child: &mut std::process::Child, deadline: Duration) -> Answer {
    let Some(mut stdout) = child.stdout.take() else {
        // SAFETY: killpg takes a plain integer and touches no memory; not reaped yet.
        unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
        return finish(child, None, false);
    };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = stdout.read_to_end(&mut b);
        let _ = tx.send(b);
    });
    let end = Instant::now() + deadline;
    let out = rx.recv_timeout(deadline).ok();
    // stdout closed is not exited: wait out what is left of the deadline
    while out.is_some() && Instant::now() < end {
        if exited(child) {
            return finish(child, out, true);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // Not reaped yet, so the pid and its group are still this child's.
    // SAFETY: killpg takes a plain integer and touches no memory.
    unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
    finish(child, out, false)
}
