//! A pane's subagents (#313): what each one is, off `agent-<id>.meta.json`, and when it
//! started and its tokens, off `agent-<id>.jsonl`, both in the session's `subagents/` dir.
//! Claude Code 2.1.317 writes the meta file (`persistAgentMetadata`) when the agent starts
//! and sets `finished: true` when its task leaves `running`, whatever the outcome.
//! Every file is cached on (mtime, len), so a quiet session costs a stat per file.
//! The hooks' own record (#361), `<state>/tmux-cockpit/subs/<session_id>.log`, decides what the
//! files above cannot say: a teammate that is idle, an agent TaskStop ended (#403), or one
//! missing from the in-flight set at the parent's turn end, which the hooks keep apart in
//! `<session_id>.live` (#423).
use crate::hook::subs::{Row, Set, plain};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SubState {
    #[default]
    Running,
    /// `finished: true`, and the newest assistant row is no API error
    Done,
    /// finished, and the newest assistant row is an API error, unless the user stopped it
    Failed,
    /// `stoppedByUser: true`. The user's action wins: a stopped agent whose newest row is
    /// also an API error is Stopped, not Failed. Also a TaskStop the hooks recorded, and an
    /// agent the log had running that a later Stop's in-flight set no longer lists (#403)
    Stopped,
    /// a teammate between turns: its last hook event is a stop or an idle. It is not running,
    /// and nothing says whether it has ended
    Idle,
    /// its last hook event is a start, and its transcript has not been written for
    /// `END_UNKNOWN_AFTER` seconds, and no TaskStop or Stop reconcile says it ended: it was
    /// ended without a hook (a stop from the UI before the next Stop). Never Running, and not
    /// a failure
    EndUnknown,
}

/// Seconds without a transcript write after which an agent that never finished is `EndUnknown`.
/// A live agent writes at every tool call, but nothing bounds a quiet stretch: a permission
/// prompt waiting on the human, a long Bash or MCP call. Such an agent reads EndUnknown while
/// it lives. That is why the state is "end unknown", not "ended".
pub const END_UNKNOWN_AFTER: u64 = 15 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SubKind {
    /// the Agent tool's subagent, the kind a Stop's `background_tasks` counts
    #[default]
    Subagent,
    /// `isFork: true`
    Fork,
    /// `teamName` set: an agent-team teammate, which stays running while its team lives
    Teammate,
}

/// One subagent. Hashed only on what changes its drawing: `id` and `started` never are.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sub {
    /// the agent id, `<id>` in `agent-<id>.meta.json`
    pub id: String,
    pub kind: SubKind,
    /// `agentType`: `Explore`, `general-purpose`, a custom agent's name
    pub ty: String,
    /// `description`, the Agent call's short task line
    pub desc: String,
    pub state: SubState,
    /// unix seconds of the transcript's first row; None before it has one
    pub started: Option<u64>,
    /// unix seconds the agent stopped working: None while it runs, and for a finished one
    /// with no transcript. The newest transcript row's `timestamp`, else the transcript's
    /// mtime. A stopped one takes the later of that and the meta file's mtime (the write
    /// that set `stoppedByUser`), and with no transcript the meta mtime alone. Not hashed,
    /// like `started`.
    pub finished_at: Option<u64>,
    /// unix seconds of the agent's last sign of life: the newest of its newest transcript row
    /// (else the transcript's mtime) and its last hook event. The age of an `EndUnknown` or
    /// `Idle` agent. Not hashed.
    pub active_at: Option<u64>,
    /// #454: a teammate's newest logged `start`, a resume's; the age of a running one.
    /// None for a plain subagent and before any start is logged. Not hashed.
    pub resumed_at: Option<u64>,
    /// the newest usage row's input, output and cache tokens summed: the figure Claude Code
    /// reports as `totalTokens`, the context of its last request, not a sum over turns
    pub tokens: u64,
}

impl Hash for Sub {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (self.kind, &self.ty, &self.desc, self.state, self.tokens / 1000).hash(h);
    }
}

/// A meta file is a few hundred bytes; anything past this is not one.
const META_MAX: u64 = 64 * 1024;
/// The first row holds the start. claude writes `timestamp` after `message`, so the whole
/// row is read: the prompt, rarely past a few KB.
const HEAD_MAX: u64 = 1024 * 1024;
/// The newest usage row is the last assistant row, which is small; a huge tool result after
/// it can push it out of this window, and the last figure read then stands.
const TAIL_MAX: u64 = 256 * 1024;
/// The tail's windows, smallest first: the newest usage row, assistant row and timestamp lie in
/// the last 8 KB of most transcripts, and a window that misses one is read again larger (#2876).
const TAIL_STEPS: [u64; 3] = [8 * 1024, 32 * 1024, TAIL_MAX];
/// Cached dirs past this are dropped whole: a board left open for days meets many sessions.
const DIRS_MAX: usize = 64;
/// The hook log is read from its last 64 KB: a few hundred events, the newest of each agent.
const LOG_MAX: u64 = 64 * 1024;
/// The hook's array bound, [`crate::hook::subs::ARRAY_MAX`], which owns the figure (#1472). The
/// set is a part of that array, at least 26 bytes shorter for each entry it lists, and those
/// bytes hold the `.live` line's epoch, tab and newline. A `.live` file past this is not one.
const LIVE_MAX: u64 = crate::hook::subs::ARRAY_MAX as u64;

type Stamp = (SystemTime, u64);
/// A hook file's stamp and inode.
type FileKey = (Stamp, u64);

#[derive(Clone, Default)]
struct Meta {
    kind: SubKind,
    /// `name`: a teammate's, what a TaskStop of it names
    name: String,
    ty: String,
    desc: String,
    finished: bool,
    stopped: bool,
}

#[derive(Clone, Default)]
struct Rows {
    /// the first row was read whole, so `started` is final
    head: bool,
    started: Option<u64>,
    /// the `timestamp` of the newest tail row that has one
    last: Option<u64>,
    tokens: u64,
    api_error: bool,
}

#[derive(Default)]
struct Cached {
    meta: Option<(Stamp, Meta)>,
    rows: Option<(Stamp, Rows)>,
}

/// One hook event.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Ev {
    Start,
    Stop,
    Idle,
    /// ended: a TaskStop of it, or absent from a later Stop's in-flight set
    Kill,
}

/// One agent's newest event: its epoch and log line, and the epoch and line of its newest start.
#[derive(Clone, Copy)]
struct Rec {
    ev: Ev,
    t: u64,
    line: usize,
    start: Option<(u64, usize)>,
}

/// A teammate's TaskStop: its log line and epoch, the name the model gave, its description.
#[derive(Clone)]
struct TmKill {
    line: usize,
    t: u64,
    name: String,
    desc: String,
}

/// The newest Stop's in-flight set: its epoch, the subagents' ids, the teammates' descriptions
/// (a teammate's id there is a task id no file holds).
#[derive(Clone)]
struct Live {
    t: u64,
    ids: HashSet<String>,
    descs: HashSet<String>,
}

/// The log's tail, folded, and the `.live` file beside it.
#[derive(Clone, Default)]
struct Log {
    ids: HashMap<String, Rec>,
    kills: Vec<TmKill>,
    live: Option<Live>,
}

thread_local! {
    /// Both files of a session, each on its own stamp: a `.log` holds its fold, a `.live` a
    /// `Log` with only `live` set.
    static LOGS: RefCell<HashMap<PathBuf, (FileKey, Log)>> = RefCell::default();
    static CACHE: RefCell<HashMap<PathBuf, HashMap<String, Cached>>> = RefCell::default();
    /// The first hook log or `.live` (#1954), `subagents/` folder or meta file (#1984), or meta
    /// file or transcript that is there and of no use (#2026), this thread could not read since
    /// [`take_unread`], or `@cockpit_subs` that is not a count (#2029).
    static UNREAD: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// #2876: subagent meta files and transcripts opened on any thread so far ([`read_meta`],
/// [`read_rows`]): the board's first-rows line says how many its first paint waited on.
static FILES_OPENED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// #2876: [`FILES_OPENED`]'s count.
pub fn files_opened() -> u64 {
    FILES_OPENED.load(std::sync::atomic::Ordering::Relaxed)
}

/// #2876: counts one subagent file opened ([`FILES_OPENED`]).
fn opened() {
    FILES_OPENED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// The first hook log or `.live` (#1954), `subagents/` folder or meta file (#1984), or meta file or
/// transcript that is there and of no use (#2026), this thread could not read since the last call,
/// in [`cannot_read`]'s words, or `@cockpit_subs` that is not a count, in [`not_a_count`]'s (#2029),
/// and none from then on until another: the board's footer note, and `accounts switch`'s refusal
/// (#1984).
pub fn take_unread() -> Option<String> {
    UNREAD.with(|u| u.borrow_mut().take())
}

/// `e`, a file the reader could not read, kept unless one came first ([`take_unread`]): a hook
/// file [`lines_of`] could not read, which is no hook data (#1954), a `subagents/` folder or a
/// meta file, which is no subagent (#1984), a meta file that is no meta, which is no subagent
/// either, or a transcript the stat cannot reach or that is not a regular file, which leaves its
/// subagent no last write (#2026), or a `@cockpit_subs` that is not a count ([`hook_count`],
/// #2029).
fn unread(e: String) {
    UNREAD.with(|u| {
        u.borrow_mut().get_or_insert(e);
    });
}

/// #2029: `raw`, `@cockpit_subs` off `pane`'s FIELDS row, the hook's count of the background
/// subagents in flight at the pane's last Stop. Unset, the empty string, is 0 and keeps nothing. A
/// `u32`, as `str::parse` reads it, is itself. Anything else, such as `x`, ` 2`, `2.0`, `-1` or a
/// number past `u32::MAX`, is 0 and kept ([`unread`]) in [`not_a_count`]'s words, also when the
/// pane's subagent files decide: `accounts switch` refuses the pane, and the board's footer names
/// it.
pub(crate) fn hook_count(pane: &str, raw: &str) -> u32 {
    if raw.is_empty() {
        return 0;
    }
    raw.parse().unwrap_or_else(|_| {
        unread(not_a_count(pane, raw));
        0
    })
}

/// How the reader words a file it could not read, `cannot read <path>: <error>`, as the store
/// words one (#1946, #1954). The hook trace's reader words its files so too
/// ([`crate::hook::trace_main`], #2119).
pub(crate) fn cannot_read(p: &Path, e: std::io::Error) -> String {
    format!("cannot read {}: {e}", crate::store::shown(p))
}

/// [`cannot_read`]'s words for a path that is there and is not a regular file, a FIFO or a folder,
/// which the reader does not open (#1954, #2026).
fn not_a_file(p: &Path) -> String {
    cannot_read(p, std::io::Error::other("not a regular file"))
}

/// How the reader words a `@cockpit_subs` that is not a count (#2029), in [`cannot_read`]'s
/// shape: `cannot read @cockpit_subs of <pane>: "<value>" is not a count`. The value is cleaned by
/// [`crate::pick::clean`], as [`text`] cleans what the board draws, and quoted as `{:?}` quotes
/// it, so a space at either end shows.
fn not_a_count(pane: &str, raw: &str) -> String {
    format!("cannot read @cockpit_subs of {pane}: {:?} is not a count", crate::pick::clean(raw))
}

/// The hooks' log dir, [`crate::hook::subs::DIR`] in [`crate::store::state_root`] (#1588).
/// None with no state folder.
pub fn state_dir(xdg: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    Some(crate::store::state_root(xdg, home)?.join(crate::hook::subs::DIR))
}

/// A description as the hook writes it ([`crate::hook::subs::desc`]), the JSON string's body
/// with its escapes, decoded and cleaned by [`crate::pick::clean`] as `text` cleans the meta's:
/// the reader matches the two.
fn unjson(body: &str) -> Option<String> {
    let s: String = serde_json::from_str(&format!("\"{body}\"")).ok()?;
    Some(crate::pick::clean(&s))
}

/// The log's lines folded, each read by [`Row::parse`]:
/// - `start|stop|idle <agent_id>`: each agent's newest event. A `stop` or `idle` counts only
///   after a `start` of the same agent: Claude Code's internal agents send a stop with no start.
/// - `kill <agent_id>`: a TaskStop of a plain agent. Only a later `start` (a resume) undoes it;
///   the `stop` a teammate's TaskStop also fires does not.
/// - `kill-tm <name> <description>`: a TaskStop of a teammate, mapped by the reader.
///
/// A `bail` row, any line of another shape, and a row with a field that does not decode, are
/// skipped. An id is not checked: only a plain agent id is ever looked up, and the tail bounds
/// the map.
fn fold_log(lines: &[String]) -> Log {
    let mut log = Log::default();
    for (line, l) in lines.iter().enumerate() {
        let Some((t, row)) = Row::parse(l) else { continue };
        match row {
            Row::Start(id) => {
                let start = Some((t, line));
                log.ids.insert(
                    id.to_string(),
                    Rec {
                        ev: Ev::Start,
                        t,
                        line,
                        start,
                    },
                );
            }
            Row::Stop(id) | Row::Idle(id) => {
                let ev = if matches!(row, Row::Stop(_)) { Ev::Stop } else { Ev::Idle };
                if let Some(r) = log.ids.get_mut(id).filter(|r| r.ev != Ev::Kill) {
                    (r.ev, r.t, r.line) = (ev, t, line);
                }
            }
            Row::Kill(id) => {
                let start = log.ids.get(id).and_then(|r| r.start);
                log.ids.insert(
                    id.to_string(),
                    Rec {
                        ev: Ev::Kill,
                        t,
                        line,
                        start,
                    },
                );
            }
            Row::KillTm { name, desc } => {
                let Some(desc) = unjson(desc) else { continue };
                if !name.is_empty() || !desc.is_empty() {
                    log.kills.push(TmKill {
                        line,
                        t,
                        name: name.to_string(),
                        desc,
                    });
                }
            }
            Row::Bail(_) => {}
        }
    }
    log
}

/// A `.live` file: one line, read by [`Set::parse`], the in-flight set at the newest Stop.
/// Anything else, a bad id or a description that does not decode, is no set.
fn fold_live(lines: &[String]) -> Log {
    let live = (|| {
        let [l] = lines else { return None };
        let (t, set) = Set::parse(l)?;
        let ids: HashSet<String> = set.ids.iter().map(|i| i.to_string()).collect();
        let descs = set.descs.iter().map(|d| unjson(d)).collect::<Option<HashSet<String>>>()?;
        ids.iter().all(|i| plain(i)).then_some(Live { t, ids, descs })
    })();
    Log { live, ..Log::default() }
}

/// `<subs>/<sid>.log` and `<subs>/<sid>.live`, each cached on (mtime, len); a session id that
/// is not plain names no file. A missing or malformed `.live` is no set. A `subs` the store
/// refuses ([`crate::store::present_dir`]: a link, another user's folder or one open to others)
/// is read as no hook data, as a missing log is: the hook writes nothing there (#1921).
fn log_of(subs: &Path, sid: Option<&str>) -> Log {
    let Some(sid) = sid.filter(|s| plain(s)) else {
        return Log::default();
    };
    if !matches!(crate::store::present_dir(subs, crate::store::euid()), Ok(true)) {
        return Log::default();
    }
    let mut log = cached(&subs.join(format!("{sid}.log")), LOG_MAX, fold_log);
    log.live = cached(&subs.join(format!("{sid}.live")), LIVE_MAX, fold_live).live;
    log
}

/// `p` folded by `fold` from its last `max` bytes, read by [`lines_of`] and cached on its stamp
/// and inode: the hook renames each `.live` into place, so a set of the same length in the same
/// mtime tick (a coarse clock, WSL's) is a new inode all the same. A missing file is no hook
/// data. One `lines_of` cannot read is no hook data too, kept for the footer ([`unread`]) and
/// not cached, so the next fetch tries it again (#1954).
fn cached(p: &Path, max: u64, fold: fn(&[String]) -> Log) -> Log {
    use std::os::unix::fs::MetadataExt;
    let st = std::fs::metadata(p).ok().filter(|m| m.is_file());
    let Some(st) = st.map(|m| ((m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()), m.ino())) else {
        LOGS.with(|c| c.borrow_mut().remove(p));
        // no regular file: a missing one is no hook data, and lines_of says what else it is
        if let Err(e) = lines_of(p, max) {
            unread(e);
        }
        return Log::default();
    };
    LOGS.with(|c| {
        let mut c = c.borrow_mut();
        if let Some((_, log)) = c.get(p).filter(|(s, _)| *s == st) {
            return log.clone();
        }
        if !c.contains_key(p) && c.len() >= 2 * DIRS_MAX {
            c.clear();
        }
        let log = match lines_of(p, max) {
            Ok(lines) => fold(&lines),
            Err(e) => {
                unread(e);
                return Log::default();
            }
        };
        c.insert(p.to_path_buf(), (st, log.clone()));
        log
    })
}

/// `p`'s (mtime, len) when it is a regular file, and None when it is something else. A stat that
/// fails is the `Err`, for the caller to keep or not (#1984).
fn stamp(p: &Path) -> std::io::Result<Option<Stamp>> {
    let md = std::fs::metadata(p)?;
    Ok(md.is_file().then(|| (md.modified().unwrap_or(SystemTime::UNIX_EPOCH), md.len())))
}

fn open(p: &Path) -> Option<File> {
    try_open(p).ok()
}

/// [`open`] with its error, for a reader that says so: the doctor's (#1946).
fn try_open(p: &Path) -> std::io::Result<File> {
    let f = File::open(p)?;
    Ok(f)
}

/// What the doctor's reconcile row reads in the hooks' `subs/` (#407, #1946). A session is a
/// `<sid>.log`, or a `<sid>.live` with no log. One whose newest `bail` row is newer than its
/// `.live` set's epoch, or that has no set, has stopped agents that can read end-unknown. A bail
/// and a set in the same second tie, and a tie is no bail.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reconcile {
    pub sessions: usize,
    pub bailed: usize,
    /// The word of the newest bail among the bailed sessions.
    pub why: String,
}

/// `subs` read for [`Reconcile`], held first to the store's private-folder rule
/// ([`crate::store::present_dir`]). A refusal is the `Err` in the store's words. A folder it
/// cannot list is the `Err` in [`cannot_read`]'s, and so is a session's log or `.live` in it that
/// is not a regular file, that the stat cannot reach ([`regular`], #2038) or that it cannot read
/// ([`lines_of`]), as the board's footer names it. A missing folder holds no session. Only a plain session id ([`plain`]) names a
/// session, and each file is read as the board reads it: a log's last [`LOG_MAX`] bytes through
/// [`Row::parse`], a `.live` up to [`LIVE_MAX`] through [`fold_live`], where a malformed set
/// is no set.
pub fn reconcile(subs: &Path) -> Result<Reconcile, String> {
    if !crate::store::present_dir(subs, crate::store::euid())? {
        return Ok(Reconcile::default());
    }
    let list = std::fs::read_dir(subs).map_err(|e| cannot_read(subs, e))?;
    let mut names: Vec<String> = list.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect();
    names.sort();
    let (mut r, mut newest) = (Reconcile::default(), 0);
    for n in &names {
        let live = n.strip_suffix(".live").filter(|s| plain(s));
        let Some(sid) = live.or_else(|| n.strip_suffix(".log").filter(|s| plain(s))) else {
            continue;
        };
        // #2038: a session's file that is there and is no regular file, or that the stat cannot
        // reach, is the Err, as lines_of gives it the board. One that went after the listing is none.
        if !regular(&subs.join(n))? {
            continue;
        }
        if live.is_some() {
            r.sessions += usize::from(!subs.join(format!("{sid}.log")).exists());
            continue;
        }
        r.sessions += 1;
        // the log is append-only: the last bail row is the newest
        let lines = lines_of(&subs.join(n), LOG_MAX)?;
        let bail = lines.iter().rev().find_map(|l| match Row::parse(l) {
            Some((t, Row::Bail(why))) => Some((t, why)),
            _ => None,
        });
        let Some((t, why)) = bail else { continue };
        let set = fold_live(&lines_of(&subs.join(format!("{sid}.live")), LIVE_MAX)?).live;
        if t > set.map_or(0, |l| l.t) {
            r.bailed += 1;
            if t >= newest {
                (newest, r.why) = (t, why.to_string());
            }
        }
    }
    Ok(r)
}

/// The doctor's reconcile row as `cockpit-tui subs reconcile` prints it (#1946):
/// `<level>\t<found>\t<folder read>`, the level `ok`, `warn` or `skip`. The folder comes
/// last, so a tab in it stays in it, and it is empty with no state folder. A folder whose path
/// holds a newline cannot be one line: that, a refusal and a read error are the `Err`.
pub fn reconcile_line(subs: Option<&Path>) -> Result<String, String> {
    let Some(subs) = subs else {
        return Ok("skip\tno session logs\t".into());
    };
    let dir = subs.display().to_string();
    if dir.contains('\n') {
        let shown = crate::store::shown(subs);
        return Err(format!("{shown}: the folder's path holds a newline, so the doctor cannot read it"));
    }
    let r = reconcile(subs)?;
    let s = if r.sessions == 1 { "session" } else { "sessions" };
    Ok(match r {
        Reconcile { sessions: 0, .. } => format!("skip\tno session logs\t{dir}"),
        Reconcile { bailed: 0, sessions, .. } => format!("ok\t{sessions} {s} read\t{dir}"),
        Reconcile { bailed, sessions, why } => format!("warn\t{bailed} of {sessions} {s}: {why}\t{dir}"),
    })
}

/// `cockpit-tui subs reconcile`: [`reconcile_line`] for the hooks' `subs/` in the
/// environment's state folder ([`state_dir`]) on stdout, and 0. Its `Err` goes to stderr as it
/// is, the store's line, with 1. Any other call is refused with 2.
pub fn main(args: &[String]) -> i32 {
    if !matches!(args, [a] if a == "reconcile") {
        crate::out::err_line("usage: cockpit-tui subs reconcile");
        return 2;
    }
    let var = |k| std::env::var(k).ok();
    let subs = state_dir(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref());
    match reconcile_line(subs.as_deref()) {
        Ok(l) => {
            crate::out::line(l);
            0
        }
        Err(e) => {
            crate::out::err_line(format_args!("{e}"));
            1
        }
    }
}

/// Whether `p` is there as a regular file, off one stat and without opening it: a missing one is
/// `Ok(false)`. Anything else, a FIFO or a folder, is the `Err`, since opening a FIFO waits for a
/// writer, and so is a stat that fails, in [`cannot_read`]'s words. The rule of a hook log or
/// `.live` for [`lines_of`] and for the doctor's [`reconcile`] (#2038), and of a trace file for
/// `cockpit-tui trace` ([`crate::hook::trace_main`], #2119).
pub(crate) fn regular(p: &Path) -> Result<bool, String> {
    match std::fs::metadata(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(cannot_read(p, e)),
        Ok(m) if !m.is_file() => Err(not_a_file(p)),
        Ok(_) => Ok(true),
    }
}

/// The lines of `p`'s last `max` bytes: the one reader of a hook log or `.live`, the board's
/// ([`cached`]) and the doctor's ([`reconcile`]), so both say the same of one file. Only a
/// regular file is read ([`regular`]): a missing file has none, and anything else is the `Err`
/// without opening it. So is any open or read error, in [`cannot_read`]'s words.
fn lines_of(p: &Path, max: u64) -> Result<Vec<String>, String> {
    if !regular(p)? {
        return Ok(Vec::new());
    }
    let why = |e: std::io::Error| cannot_read(p, e);
    let mut f = try_open(p).map_err(why)?;
    let len = f.metadata().map_err(why)?.len();
    super::read_tail(&mut f, len, max).map_err(why)
}

/// `agent-<id>.meta.json` with a plain id.
fn agent_id(name: &str) -> Option<&str> {
    let id = name.strip_prefix("agent-")?.strip_suffix(".meta.json")?;
    plain(id).then_some(id)
}

/// A string field, cleaned by [`crate::pick::clean`]: a model writes the type and the
/// description, and the board draws them. The name is only matched: a TaskStop's kill-tm
/// row names a teammate by a plain id, which the clean leaves as it is, so a name holding a
/// tab, bidi or separator character is matched by its cleaned form (#1887). Empty when
/// absent or not a string.
fn text(v: &Value) -> String {
    crate::pick::clean(v.as_str().unwrap_or_default())
}

fn read_meta(p: &Path, len: u64) -> Option<Meta> {
    // #2026: a meta file that is there and is no meta, too long or not a JSON object, is kept as
    // one it cannot read is (#1984): its subagent may run
    if len > META_MAX {
        unread(cannot_read(p, std::io::Error::other(format!("over {} KB", META_MAX / 1024))));
        return None;
    }
    let mut s = String::new();
    // #1984: one that is there, as its stat said, and cannot be opened or read is kept, as a hook
    // file is (#1954)
    if let Err(e) = try_open(p)
        .inspect(|_| opened())
        .and_then(|f| f.take(META_MAX).read_to_string(&mut s))
    {
        unread(cannot_read(p, e));
        return None;
    }
    let Some(v) = serde_json::from_str::<Value>(&s).ok().filter(Value::is_object) else {
        unread(cannot_read(p, std::io::Error::other("not a JSON object")));
        return None;
    };
    let kind = if v["isFork"] == true {
        SubKind::Fork
    } else if v["teamName"].as_str().is_some_and(|t| !t.is_empty()) {
        SubKind::Teammate
    } else {
        SubKind::Subagent
    };
    Some(Meta {
        kind,
        name: text(&v["name"]),
        ty: text(&v["agentType"]),
        desc: text(&v["description"]),
        finished: v["finished"] == true,
        stopped: v["stoppedByUser"] == true,
    })
}

/// A row's `timestamp` as unix seconds.
fn row_secs(v: &Value) -> Option<u64> {
    let t = v["timestamp"].as_str().and_then(super::rfc3339)?;
    t.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d| d.as_secs())
}

fn n(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

/// The start off the first row (kept from `old` once read whole: it never moves), and
/// the newest usage row, assistant row and timestamp off the tail ([`newest`]).
fn read_rows(p: &Path, len: u64, old: Option<&Rows>) -> Rows {
    let mut r = old.cloned().unwrap_or_default();
    let Some(mut f) = open(p) else { return r };
    opened();
    if !r.head {
        let mut first = vec![];
        let mut head = BufReader::new((&mut f).take(HEAD_MAX));
        let _ = head.read_until(b'\n', &mut first);
        // Final only once whole: a row still being written is read again next time.
        r.head = first.ends_with(b"\n");
        r.started = serde_json::from_slice::<Value>(&first).ok().as_ref().and_then(row_secs);
    }
    let (usage, assistant, last) = newest(&mut f, len);
    // Not `last.or(r.last)`: a window with no timestamped row falls back to the mtime, and a
    // warm cache must say what a fresh read says.
    r.last = last;
    if let Some(t) = usage {
        r.tokens = t;
    }
    if let Some(e) = assistant {
        r.api_error = e;
    }
    r
}

/// The newest usage row's tokens, the newest assistant row's API error flag and the newest
/// row timestamp, in the first window of [`TAIL_STEPS`] that holds all three, else in the
/// last. A window's whole rows are the newest rows of any larger one, its cut first row
/// dropped as [`super::tail`] drops it, so a window that holds all three says what
/// `TAIL_MAX` says (#2876).
fn newest(f: &mut File, len: u64) -> (Option<u64>, Option<bool>, Option<u64>) {
    let mut found = (None, None, None);
    for cap in TAIL_STEPS {
        found = (None, None, None);
        for l in super::tail(f, len, cap).iter().rev() {
            let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
            let (usage, assistant, last) = &mut found;
            if last.is_none() {
                *last = row_secs(&v);
            }
            if usage.is_none() && v["message"]["usage"].is_object() {
                let u = &v["message"]["usage"];
                *usage = Some(
                    [
                        "input_tokens",
                        "output_tokens",
                        "cache_creation_input_tokens",
                        "cache_read_input_tokens",
                    ]
                    .iter()
                    .map(|k| n(&u[k]))
                    .sum(),
                );
            }
            if assistant.is_none() && v["type"] == "assistant" {
                *assistant = Some(v["isApiErrorMessage"] == true);
            }
            if let (Some(_), Some(_), Some(_)) = found {
                return found;
            }
        }
        // this window held the whole file
        if cap >= len {
            break;
        }
    }
    found
}

/// The session's `subagents/` dir: `<sid>/` beside the transcript the board reads
/// (`transcript::locate` under `roots`), else beside where the cwd's transcript would be. None
/// for a session id that could name another path.
pub fn dir_of(roots: &[PathBuf], transcript: &str, sess: &str, cwd: &str) -> Option<PathBuf> {
    let t = super::transcript::locate(roots, transcript, sess, cwd)
        .or_else(|| plain(sess).then(|| super::transcript::slug_path(sess, cwd)).flatten())?;
    Some(t.with_extension("").join("subagents"))
}

/// The newest step ([`Steps`](super::transcript::Steps)) of the subagents of the session at `opt`, a pane's
/// `@cockpit_transcript` under one of `roots`. None for a session with no subagent.
pub fn stepped(roots: &[PathBuf], opt: &str, steps: &mut super::transcript::Steps) -> Option<u64> {
    let t = roots.iter().find_map(|r| super::transcript::under(r, opt))?;
    let files = std::fs::read_dir(t.with_extension("").join("subagents")).ok()?.flatten();
    let wrote = |p: &Path| {
        Some(
            p.metadata()
                .ok()?
                .modified()
                .ok()?
                .duration_since(SystemTime::UNIX_EPOCH)
                .ok()?
                .as_secs(),
        )
    };
    let jsonl = files.map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jsonl"));
    // no row is newer than its file, so a file older than the newest row so far is not read
    jsonl.fold(
        None,
        |newest, p| {
            if wrote(&p) <= newest { newest } else { newest.max(steps.of(&p)) }
        },
    )
}

/// What the hook files say of one agent: its newest event and that event's epoch, after a
/// teammate's TaskStop, a `finished` meta newer than the start and the `.live` set are weighed.
/// None when they say nothing, and the meta decides. `meta_at` is the meta file's mtime,
/// `wrote` the agent's newest transcript row.
fn event_of(
    id: &str,
    m: &Meta,
    meta_at: Option<u64>,
    wrote: Option<u64>,
    log: &Log,
    names: &HashSet<String>,
    descs: &HashMap<String, usize>,
) -> Option<(Ev, u64)> {
    let rec = log.ids.get(id).copied();
    let mate = m.kind == SubKind::Teammate;
    // A teammate's TaskStop names it, or failing that (the model gave the task id) its
    // description when no other teammate has it; it counts after the teammate's newest
    // start, and not at all with no start in the tail.
    let killed = log.kills.iter().rfind(|k| {
        mate && rec.and_then(|r| r.start).is_some_and(|(_, s)| k.line > s)
            && if names.contains(&k.name) {
                k.name == m.name
            } else {
                !k.desc.is_empty() && k.desc == m.desc && descs.get(&m.desc) == Some(&1)
            }
    });
    if let Some(k) = killed {
        return Some((Ev::Kill, k.t));
    }
    // The hook log says what the meta file cannot. Without a record the meta decides, and
    // so does a `finished` written at or after the last `start`: a StopFailure sends no
    // SubagentStop, while a resume writes its `start` after the old `finished`.
    let r = rec.filter(|r| r.ev != Ev::Start || !(m.finished && meta_at.is_some_and(|w| w >= r.t)))?;
    // The `.live` set ends an agent the log has running (a start or a resume is its newest
    // event) that started in an earlier second, wrote nothing after it, and is not in it. It
    // cannot tell killed from finished; a finished meta decided above. Not an idle teammate:
    // no payload yet shows whether `background_tasks` lists one (#403). Not a teammate whose
    // meta file holds no description either: the set cannot name it. Claude Code 2.1.332
    // writes none for an empty or whitespace-only Agent description, and the set then lists a
    // text cut from the prompt (#1474).
    let gone = log.live.as_ref().is_some_and(|l| {
        r.start.is_some_and(|(t, _)| t < l.t)
            && wrote.is_none_or(|w| w <= l.t)
            && !l.ids.contains(id)
            && !(mate && (m.desc.is_empty() || l.descs.contains(&m.desc)))
    });
    Some(if r.ev == Ev::Start && gone { (Ev::Kill, r.t) } else { (r.ev, r.t) })
}

/// The state from the meta, the transcript, the hook files' event, and whether the agent has
/// been quiet for `END_UNKNOWN_AFTER`. A user stop wins, then the event, then the meta.
fn state_of(m: &Meta, r: &Rows, ev: Option<Ev>, quiet: bool) -> SubState {
    match ev {
        _ if m.stopped => SubState::Stopped,
        Some(Ev::Kill) => SubState::Stopped,
        Some(Ev::Start) if quiet => SubState::EndUnknown,
        Some(Ev::Start) => SubState::Running,
        Some(Ev::Idle) => SubState::Idle,
        Some(Ev::Stop) if m.kind == SubKind::Teammate => SubState::Idle,
        Some(Ev::Stop) if r.api_error => SubState::Failed,
        Some(Ev::Stop) => SubState::Done,
        None if m.finished && r.api_error => SubState::Failed,
        None if m.finished => SubState::Done,
        // never `finished`, and no sign of life for a quarter hour: a teammate ended by
        // TaskStop or a shutdown, or one the log has no record of
        None if quiet => SubState::EndUnknown,
        None => SubState::Running,
    }
}

/// The subagents in `dir` at unix second `now`, oldest first (unstarted last), then by id,
/// with the hooks' log from the environment's state dir. A missing dir is an empty list and
/// opens no file.
pub fn read(dir: &Path, now: u64) -> Vec<Sub> {
    let subs = state_dir(
        std::env::var("XDG_STATE_HOME").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
    );
    read_in(dir, now, &subs.unwrap_or_else(|| PathBuf::from("/nonexistent-cockpit-state")))
}

/// `read` with the hooks' log dir (`.../tmux-cockpit/subs`) given. The session id is `dir`'s
/// parent's name (`<sid>/subagents`).
pub fn read_in(dir: &Path, now: u64, subs: &Path) -> Vec<Sub> {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) => {
            // #1984: a folder that is there and cannot be listed is kept, as a hook file is
            // (#1954). One that is not there is a session with no subagent files.
            if e.kind() != std::io::ErrorKind::NotFound {
                unread(cannot_read(dir, e));
            }
            CACHE.with(|c| c.borrow_mut().remove(dir));
            return vec![];
        }
    };
    let mut ids: Vec<String> = rd
        .flatten()
        .filter_map(|e| agent_id(&e.file_name().to_string_lossy()).map(str::to_string))
        .collect();
    ids.sort();
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if !c.contains_key(dir) && c.len() >= DIRS_MAX {
            c.clear();
        }
        let old = c.remove(dir).unwrap_or_default();
        let mut old = old;
        let log = log_of(subs, dir.parent().and_then(Path::file_name).and_then(|n| n.to_str()));
        let mut kept: HashMap<String, Cached> = HashMap::new();
        let mut out = vec![];
        // The metas first: a teammate's TaskStop maps by description only when its name is no
        // teammate's here, and that takes every name.
        let mut metas = vec![];
        for id in ids {
            let mut e = old.remove(&id).unwrap_or_default();
            let mp = dir.join(format!("agent-{id}.meta.json"));
            let ms = match stamp(&mp) {
                Ok(Some(ms)) => ms,
                // #2026: a FIFO or a folder at its path is no meta, kept as a hook file that is not
                // a regular file is (#1954), and not opened
                Ok(None) => {
                    unread(not_a_file(&mp));
                    continue;
                }
                Err(err) => {
                    // #1984: one the listing names and the stat cannot reach, in a folder
                    // that lists its files and lets none be looked up, is kept as one it
                    // cannot open is. One that is not there went after the listing, or is a
                    // link to nothing.
                    if err.kind() != std::io::ErrorKind::NotFound {
                        unread(cannot_read(&mp, err));
                    }
                    continue;
                }
            };
            if e.meta.as_ref().is_none_or(|(s, _)| *s != ms) {
                e.meta = read_meta(&mp, ms.1).map(|m| (ms, m));
            }
            metas.push((id, e));
        }
        let names: HashSet<String> = metas
            .iter()
            .filter_map(|(_, e)| e.meta.as_ref().map(|(_, m)| m))
            .filter(|m| m.kind == SubKind::Teammate && !m.name.is_empty())
            .map(|m| m.name.clone())
            .collect();
        // A description maps a TaskStop only when it is one teammate's: two alike stay unknown.
        let mut descs: HashMap<String, usize> = HashMap::new();
        for m in metas.iter().filter_map(|(_, e)| e.meta.as_ref().map(|(_, m)| m)) {
            if m.kind == SubKind::Teammate {
                *descs.entry(m.desc.clone()).or_default() += 1;
            }
        }
        for (id, mut e) in metas {
            let Some((ms, m)) = e.meta.clone() else {
                kept.insert(id, e);
                continue;
            };
            let rp = dir.join(format!("agent-{id}.jsonl"));
            match stamp(&rp) {
                // a shorter file was replaced, not appended to: its start is read again
                Ok(Some(rs)) if e.rows.as_ref().is_none_or(|(s, _)| *s != rs) => {
                    let keep = e.rows.as_ref().filter(|(s, _)| s.1 <= rs.1).map(|(_, r)| r);
                    e.rows = Some((rs, read_rows(&rp, rs.1, keep)));
                }
                Ok(Some(_)) => {}
                // #2026: a transcript that is there and is a FIFO or a folder, or that the stat cannot
                // reach, is kept as such a meta file is: with no last write, a subagent that runs
                // could read as end-unknown. One that is not there has written nothing yet.
                Ok(None) => {
                    unread(not_a_file(&rp));
                    e.rows = None;
                }
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                    unread(cannot_read(&rp, err));
                    e.rows = None;
                }
                Err(_) => e.rows = None,
            }
            let r = e.rows.as_ref().map(|(_, r)| r.clone()).unwrap_or_default();
            let secs = |t: SystemTime| t.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d| d.as_secs());
            // the newest row says when it last wrote; the mtime only when no tail row has a time
            let wrote = r.last.or_else(|| secs(e.rows.as_ref()?.0.0));
            let meta_at = secs(ms.0);
            let ev = event_of(&id, &m, meta_at, wrote, &log, &names, &descs);
            // the newest event heard, the one a finished meta overrode too
            let active_at = wrote.max(ev.map(|(_, t)| t).or(log.ids.get(&id).map(|r| r.t)));
            let quiet = active_at.or(meta_at).is_some_and(|a| now.saturating_sub(a) >= END_UNKNOWN_AFTER);
            let state = state_of(&m, &r, ev.map(|(ev, _)| ev), quiet);
            // A user stop is the write that set `stoppedByUser`, the meta file's mtime, which a
            // stop during a long tool call puts after the newest row.
            let finished_at = matches!(state, SubState::Done | SubState::Failed | SubState::Stopped)
                .then(|| if state == SubState::Stopped { wrote.max(meta_at) } else { wrote })
                .flatten();
            out.push(Sub {
                id: id.clone(),
                kind: m.kind,
                ty: m.ty,
                desc: m.desc,
                state,
                started: r.started,
                finished_at,
                active_at,
                // a teammate is woken again with a new `start`; a plain subagent never is
                resumed_at: (m.kind == SubKind::Teammate)
                    .then(|| log.ids.get(&id).and_then(|r| r.start).map(|(t, _)| t))
                    .flatten(),
                tokens: r.tokens,
            });
            kept.insert(id, e);
        }
        c.insert(dir.to_path_buf(), kept);
        out.sort_by_key(|s| (s.started.is_none(), s.started, s.id.clone()));
        out
    })
}
