//! The transcript reader: `file` and `doing`. Every failure is `None`. `open_ask` reads the open
//! AskUserQuestion (#1504) or the plan that waits for a yes (#3467) whole.
use super::TreeClaude;
use super::words::{Call, End, line, safe};
use crate::ask::model::{self, Ask};
use crate::hook::subs::plain;
use crate::panel::view::unmark;
use serde_json::{Map, Value};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Claude Code's projects directory, [`projects_of`] the board's config dir, [`own_config_dir`];
/// none without one.
pub(crate) fn projects_dir() -> Option<PathBuf> {
    own_config_dir().map(|c| projects_of(&c))
}

/// The board's own config dir, [`super::config_dir_for`] its CLAUDE_CONFIG_DIR and HOME: none
/// with neither, as the hook finds none (#1623).
fn own_config_dir() -> Option<PathBuf> {
    super::config_dir_for(
        std::env::var_os("CLAUDE_CONFIG_DIR").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

/// Where a Claude Code config dir keeps its transcripts, one dir per project.
pub(crate) fn projects_of(cfg: &Path) -> PathBuf {
    cfg.join("projects")
}

/// The projects dirs a transcript is read under: [`projects_dir`] when the board has a config
/// dir, then each of `accounts`', in their order, but for one whose folder is the board's own,
/// so no dir is listed twice (#1601, #1814). A pane on another account writes its transcript
/// under that account's dir, which the board's environment does not name. A fetch reads the
/// accounts once and passes these to each pane's [`locate`].
pub fn roots(accounts: &[(String, PathBuf)]) -> Vec<PathBuf> {
    let own = own_config_dir();
    let real = own.as_ref().and_then(|o| std::fs::canonicalize(o).ok());
    let others = accounts.iter().filter(|(_, d)| real.as_ref() != Some(d));
    own.as_deref()
        .map(projects_of)
        .into_iter()
        .chain(others.map(|(_, d)| projects_of(d)))
        .collect()
}

/// `path` as a regular file inside `root`, symlinks resolved, or None: the one rule for a
/// transcript path. The hook's `session` takes it before it writes @cockpit_transcript (#1624),
/// and the reader takes it again, as it does not trust the option. The cases are in
/// tests/fixtures/transcript-rule.tsv (#1623). `path` is absolute, and neither it nor what it
/// resolves to is [`odd`].
pub(crate) fn under(root: &Path, path: &str) -> Option<PathBuf> {
    if !path.starts_with('/') || odd(path.as_bytes()) {
        return None;
    }
    let p = std::fs::canonicalize(path).ok()?;
    let root = std::fs::canonicalize(root).ok()?;
    (!odd(p.as_os_str().as_bytes()) && p.starts_with(&root) && p != root && p.is_file()).then_some(p)
}

/// A path [`under`] refuses: a `..` component, a `#` (Claude Code writes none, turning one into
/// `-`), a control byte (1 to 31, or 127) or a backslash.
fn odd(p: &[u8]) -> bool {
    p.split(|&b| b == b'/').any(|c| c == b"..") || p.iter().any(|&b| b == b'#' || b == b'\\' || (1..=31).contains(&b) || b == 127)
}

/// The transcript of a pane's session: @cockpit_transcript (the hook's `transcript_path`),
/// else @cockpit_session, else @cockpit_job_session (a viewer's bound job, #448), else
/// `claude agents --json` joined on the process tree of the pane's claude
/// ([`tree_claude`](super::tree_claude)), when the pane runs one;
/// then [`locate`], the lookup the board shares. `cwd` is the pane's pane_current_path.
/// `Err` says why `claude agents` gave no list (#2323), or why it cannot tell which agent is in
/// front (#2969).
pub fn file(pane: &str, cwd: &str) -> Result<Option<PathBuf>, &'static str> {
    if pane.is_empty() {
        return Ok(None);
    }
    let one = |args: &[&str]| super::tmux(args).unwrap_or_default().trim_end_matches('\n').to_string();
    let opt = one(&["show-option", "-pqv", "-t", pane, "@cockpit_transcript"]);
    let roots = roots(&super::accounts::listed());
    if let Some(p) = roots.iter().find_map(|r| under(r, &opt)) {
        return Ok(Some(p));
    }
    let mut sid = one(&["show-option", "-pqv", "-t", pane, "@cockpit_session"]);
    if sid.is_empty() {
        sid = one(&["show-option", "-pqv", "-t", pane, "@cockpit_job_session"]);
    }
    if sid.is_empty() {
        let row = one(&["display-message", "-p", "-t", pane, "#{pane_pid} #{pane_current_command}"]);
        let Some((pid, cmd)) = row.split_once(' ') else {
            return Ok(None);
        };
        let Ok(pp) = pid.parse::<i64>() else {
            return Ok(None);
        };
        let top = match super::tree_claude(pid, &mut None) {
            TreeClaude::One(claude, _) | TreeClaude::Guess(claude) => claude.parse().unwrap_or(pp),
            TreeClaude::CannotTell(why) => return Err(why),
            // a claude whose process has no agent's name, as tmux may read it just before
            TreeClaude::None if super::agentid::claude_cmd(cmd) => pp,
            // another agent's pane is on no list of claude's, so why there is none is no news there
            TreeClaude::None => return Ok(None),
        };
        let ours = |pid: &str| pid.parse().is_ok_and(|p| descends(p, top));
        match super::agents::listed()?.into_iter().find(|(pid, _)| ours(pid)) {
            Some((_, e)) => sid = e.session,
            None => return Ok(None),
        }
    }
    // one look, so no memory of a miss: a session that just started is found
    Ok(find(&roots, &opt, &sid, cwd, None))
}

thread_local! {
    /// [`locate`]'s third step by session id: a found file until it is gone, a miss
    /// for [`GLOB_MISS_TTL`], so the board's refresh does not list every project
    /// dir each tick for a pane whose transcript is nowhere.
    static GLOBBED: std::cell::RefCell<std::collections::HashMap<String, (std::time::Instant, Option<PathBuf>)>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

const GLOB_MISS_TTL: std::time::Duration = std::time::Duration::from_secs(10);

/// Past this many sessions the memory drops what can no longer answer: a miss past
/// its ttl, a find whose file is gone. A board runs for days; sessions come and go.
const GLOBBED_MAX: usize = 256;

/// `<projects>/<cwd's slug>/<sid>.jsonl`, where Claude Code writes a session started in
/// `cwd`; the slug is Claude Code's ([`slug_in`]). None for no cwd or no config dir.
pub(crate) fn slug_path(sid: &str, cwd: &str) -> Option<PathBuf> {
    projects_dir().and_then(|d| slug_in(&d, sid, cwd))
}

/// What `claude --resume <sid>`, started in `cwd` under the config dir `cfg`, finds.
#[derive(Debug, PartialEq)]
pub(crate) enum Resume {
    /// The session's transcript: in `cwd`'s own project folder, or in one other and no more.
    Found(PathBuf),
    /// No project folder of the account holds it.
    Missing,
    /// The folder [`slug_in`] names for `cwd` does not hold it and more than one other does.
    /// Which one claude takes, if any, cannot be told from here.
    Several,
}

/// Whether `claude --resume <sid>` will find session `sid` when started in `cwd` under the
/// config dir `cfg`, an account's, before a restart or a restore runs it (#1691). The order is
/// Claude Code's own (its sessions page, "Resume by session ID or name"): "the current project
/// directory and its git worktrees", then "every other project on this machine", which "resolves
/// the ID only when exactly one other project holds a transcript with messages for it". So a
/// session is found whatever its project folder is called: a name cut and hashed past 200
/// characters (#2903), or one CLAUDE_CODE_PROJECT_DIR_NAME gave (#2907), neither of which can be
/// built from `cwd`. Only `cfg`'s own projects folder is read, never another account's.
///
/// Where this and claude differ. The current project's folder is known here only by
/// [`slug_in`]'s name, so one with a cut name, one the variable named, or a git worktree's
/// counts as another project: with a second copy elsewhere this says [`Resume::Several`], where
/// claude would take the current project's. And a copy is any file of the session's name,
/// messages or none: one copy with no messages is [`Resume::Found`], and claude then reports
/// that it found no conversation.
pub(crate) fn resume_finds(cfg: &Path, sid: &str, cwd: &str) -> Resume {
    let projects = projects_of(cfg);
    if let Some(p) = slug_in(&projects, sid, cwd).filter(|p| p.is_file()) {
        return Resume::Found(p);
    }
    if !plain(sid) {
        return Resume::Missing;
    }
    let mut found = holders(&projects, sid);
    match (found.next(), found.next()) {
        (None, _) => Resume::Missing,
        (Some(p), None) => Resume::Found(p),
        _ => Resume::Several,
    }
}

/// #2902: whether an account's folder `cfg` holds no transcript of session `sid`, in any project.
/// `Err` when a folder there cannot be read, as [`resume_finds`] says [`Resume::Missing`] then too.
pub(crate) fn never_written(cfg: &Path, sid: &str) -> std::io::Result<bool> {
    let gone = |e: &std::io::Error| matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory);
    let dirs = match std::fs::read_dir(projects_of(cfg)) {
        Err(e) if gone(&e) => return Ok(true),
        dirs => dirs?,
    };
    for d in dirs {
        match std::fs::metadata(d?.path().join(format!("{sid}.jsonl"))) {
            Ok(_) => return Ok(false),
            Err(e) if gone(&e) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

/// #2902: whether `a` and `b` are one file by two paths, as when two accounts share a `projects`
/// folder. Two copies are not, whatever they hold: a resume adds to one of them, and the way back
/// would then find the other older.
pub(crate) fn one_file(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let (a, b) = (std::fs::metadata(a)?, std::fs::metadata(b)?);
    Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
}

/// Each `<dir>/*/<sid>.jsonl` that is a file, as the shell's glob lists them: sorted, dot
/// directories left out. A `dir` that cannot be listed gives none.
fn holders(dir: &Path, sid: &str) -> impl Iterator<Item = PathBuf> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.file_name()))
        .collect();
    names.retain(|n| !n.as_bytes().starts_with(b"."));
    names.sort();
    let file = format!("{sid}.jsonl");
    let dir = dir.to_path_buf();
    names.into_iter().map(move |n| dir.join(n).join(&file)).filter(|p| p.is_file())
}

/// The slug is Claude Code's own rule, `cwd.replace(/[^a-zA-Z0-9]/g, "-")` in its JavaScript
/// (the Agent SDK 0.3.358, built for Claude Code 2.1.358). That regex has no `u` flag, so it
/// writes one `-` for each UTF-16 code unit: one for é or a Hebrew or Chinese letter, two for
/// an emoji. A count by bytes looked in a folder Claude Code never makes (#2909).
fn slug_in(dir: &Path, sid: &str, cwd: &str) -> Option<PathBuf> {
    let mut slug = String::with_capacity(cwd.len());
    for c in cwd.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else {
            slug.extend(std::iter::repeat_n('-', c.len_utf16()));
        }
    }
    (!cwd.is_empty()).then(|| dir.join(slug).join(format!("{sid}.jsonl")))
}

/// #500: the one transcript lookup the board, `workdir` and the info screen share,
/// so they read the same file. In order: `opt` (@cockpit_transcript) when it resolves
/// to a regular file under one of `roots` by the hook's test ([`under`], since an agent
/// can set it); else `<projects>/<cwd's slug>/<sid>.jsonl` in each root; else the
/// first `<projects>/*/<sid>.jsonl`, sorted, dot dirs left out, root by root. A kept find
/// is used while its file is there, so a copy of the session that later appears in an
/// earlier-sorting project dir is not seen until that file goes (a resumed session elsewhere;
/// rare, and the kept file is still the session's). None for a session id that
/// could name a path or a glob. The board polls, so its third step keeps what it found
/// until the file is gone and a miss for [`GLOB_MISS_TTL`].
pub(crate) fn locate(roots: &[PathBuf], opt: &str, sid: &str, cwd: &str) -> Option<PathBuf> {
    find(roots, opt, sid, cwd, Some(std::time::Instant::now()))
}

/// [`locate`]'s steps under the projects dirs `dirs`, in order. With `now`, the third step uses
/// and fills its memory, a miss counting as fresh until `now` is [`GLOB_MISS_TTL`] past it;
/// the clock is a parameter so a test can step it.
fn find(dirs: &[PathBuf], opt: &str, sid: &str, cwd: &str, now: Option<std::time::Instant>) -> Option<PathBuf> {
    if let Some(p) = dirs.iter().find_map(|d| under(d, opt)) {
        return Some(p);
    }
    if !plain(sid) {
        return None;
    }
    if let Some(p) = dirs.iter().find_map(|d| slug_in(d, sid, cwd).filter(|p| p.is_file())) {
        return Some(p);
    }
    let seen = now.and_then(|_| GLOBBED.with(|c| c.borrow().get(sid).cloned()));
    match (seen, now) {
        (Some((_, Some(p))), _) if p.is_file() => return Some(p),
        (Some((at, None)), Some(now)) if now.saturating_duration_since(at) < GLOB_MISS_TTL => return None,
        _ => {}
    }
    let found = dirs.iter().find_map(|dir| holders(dir, sid).next());
    if let Some(now) = now {
        GLOBBED.with(|c| {
            let mut c = c.borrow_mut();
            c.insert(sid.to_string(), (now, found.clone()));
            if c.len() > GLOBBED_MAX {
                c.retain(|_, (at, p)| match p {
                    Some(p) => p.is_file(),
                    None => now.saturating_duration_since(*at) < GLOB_MISS_TTL,
                });
            }
        });
    }
    found
}

/// How much of a transcript [`first_cwd`] reads for its first `cwd`. The folder is in the first
/// records, but one can be large: a pasted image is in the record.
const START_READ: u64 = 8 << 20;

/// #2406: the folder session `sid` of the config dir `cfg` started in, where `claude --resume`
/// finds it: the first non-empty `cwd` its transcript's records hold, in its first
/// [`START_READ`] bytes. The transcript is the one [`locate`]'s third step finds by id under
/// `cfg`'s projects dir, in one read of that dir: a project dir's name is a lossy slug of the
/// folder, so it is not decoded. `Err` says why there is none: no transcript (a projects dir
/// that is not there holds none), a projects dir or a transcript that cannot be read, or no such
/// record.
pub(crate) fn first_cwd(cfg: &Path, sid: &str) -> Result<String, String> {
    use std::io::BufRead;
    let projects = projects_of(cfg);
    // no @cockpit_transcript and no folder to slug, so only the read by id; it takes a dir it
    // cannot list for an empty one, so a miss lists it again to tell them apart
    let Some(path) = find(std::slice::from_ref(&projects), "", sid, "", None) else {
        return Err(match std::fs::read_dir(&projects) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => format!("its projects folder cannot be read: {e}"),
            _ => format!("no transcript under {}", projects.display()),
        });
    };
    let unread = |e: std::io::Error| format!("its transcript cannot be read: {e}");
    let mut read = std::io::BufReader::new(std::fs::File::open(&path).map_err(unread)?.take(START_READ));
    let mut line = Vec::new();
    loop {
        line.clear();
        if read.read_until(b'\n', &mut line).map_err(unread)? == 0 {
            break;
        }
        let Ok(r) = serde_json::from_slice::<Value>(&line) else { continue };
        if let Some(cwd) = r["cwd"].as_str().filter(|c| !c.is_empty()) {
            return Ok(cwd.to_string());
        }
    }
    Err(format!("its transcript names no folder in its first {} MB", START_READ >> 20))
}

/// True when `pid` is `anc` or a descendant of it. Bounded: a ppid chain read
/// across a pid reuse could in principle loop.
fn descends(mut pid: i64, anc: i64) -> bool {
    for _ in 0..1024 {
        if pid <= 1 {
            return false;
        }
        if pid == anc {
            return true;
        }
        match ppid(pid) {
            Some(p) => pid = p,
            None => return false,
        }
    }
    false
}

/// The parent of `pid`, from `/proc/<pid>/stat`; `None` for a pid that is gone.
fn ppid(pid: i64) -> Option<i64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    super::agents::stat_field(&stat, 1)?.parse().ok()
}

/// #1565: how long the transcript must stand unwritten before the poller reads its task
/// notifications. In the measured run Claude Code took the queued notifications into a turn of
/// its own about 3 s after the last stop, and that turn's prompt and Stop clear the pane
/// themselves. 5 s lets that turn come first, and stays under one tick at the poller's default
/// 10 s: a turn that starts writes the transcript, so the poller waits again.
const QUIET: std::time::Duration = std::time::Duration::from_secs(5);

/// #1565: one read of a transcript's task notifications by [`task_notes`]: the file's time and size
/// as it was read, and `tasks`, the (task id, status) of each notification it queued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notes {
    modified: SystemTime,
    len: u64,
    pub tasks: Vec<(String, String)>,
}

/// #1565: the task notifications that the transcript at `opt`, a pane's `@cockpit_transcript`,
/// queued, from its last lines ([`last_lines`]) by [`task_notes_in`]. The path must pass the
/// hook's rule under one of `roots` ([`roots`], [`under`]), as [`file()`]'s first step reads it: the
/// poller's scan reads the roots once for all its panes. None when it does not, when the file
/// cannot be read, and while it was written in the last [`QUIET`]: no other lookup stands in, as a
/// session id or a folder could name another session's file. `last` is the scan before's read of
/// the same option: a file whose time and size are still the ones it read is not read again, and
/// its tasks stand. A file the wait refused is not kept, so it is read once the wait has passed.
pub fn task_notes(roots: &[PathBuf], opt: &str, last: Option<&Notes>) -> Option<Notes> {
    let path = roots.iter().find_map(|r| under(r, opt))?;
    let meta = std::fs::metadata(&path).ok()?;
    let (modified, len) = (meta.modified().ok()?, meta.len());
    if let Some(l) = last.filter(|l| l.modified == modified && l.len == len) {
        return Some(l.clone());
    }
    let age = SystemTime::now().duration_since(modified).unwrap_or_default();
    if age < QUIET {
        return None;
    }
    let tasks = task_notes_in(&last_lines(&path)?);
    Some(Notes { modified, len, tasks })
}

/// The ids of the tasks whose end the transcript at `opt`, a pane's `@cockpit_transcript` under one of `roots`, holds
/// from the unix second `since` on, each with the second of its end: a notification with any status ([`task_notes_in`]). Read back from the file's end,
/// a larger part at a time, up to the first row before `since`.
pub fn ended_tasks(roots: &[PathBuf], opt: &str, since: u64) -> Vec<(String, u64)> {
    let ids = || {
        let mut f = std::fs::File::open(roots.iter().find_map(|r| under(r, opt))?).ok()?;
        let len = f.metadata().ok()?.len();
        let mut cap = 1024 * 1024;
        loop {
            let rows = super::tail(&mut f, len, cap);
            if cap >= len || rows.iter().find_map(|l| row_second(l)).is_some_and(|t| t < since) {
                let notes = rows.iter().filter(|l| l.contains("queue-operation"));
                let ends = notes.filter_map(|l| task_end(&serde_json::from_str(l).ok()?));
                return Some(ends.filter(|(_, at)| *at >= since).collect());
            }
            cap *= 8;
        }
    };
    ids().unwrap_or_default()
}

/// How claude took a message ([`took`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Took {
    /// as the next turn
    Turn,
    /// it works, and the message waits
    Queued,
}

/// `t` cut at its paste blocks: each piece with whether it is a paste's inside. A block runs from an opening tag that
/// begins its line, blanks aside, to the closing tag with the same words in it: Claude Code 2.1.358 repeats the id there.
/// An unclosed one runs to the end.
fn pieces(t: &str) -> Vec<(bool, &str)> {
    let (mut out, mut from, mut at) = (Vec::new(), 0, 0);
    while let Some(i) = paste_at(t, at) {
        let words = i + PASTE.len();
        at = words;
        let Some(end) = t[words..].find('>').map(|j| words + j) else {
            break;
        };
        let tag = &t[words..end];
        if !(tag.is_empty() || tag.starts_with(' ')) || tag.contains('\n') {
            continue;
        }
        let close = format!("</{}{tag}>", &PASTE[1..]);
        let (stop, next) = t[end..]
            .find(&close)
            .map_or((t.len(), t.len()), |j| (end + j, end + j + close.len()));
        out.push((false, &t[from..i]));
        out.push((true, &t[end + 1..stop]));
        (from, at) = (next, next);
    }
    out.push((false, &t[from..]));
    out
}

/// Whether the transcript `path` has `text` as a message of the unix second `since` or later. Measured on 2.1.358: a
/// message to a claude that rests is a row of type `user` with the text as its content, and one to a claude that works is
/// a `queue-operation` `enqueue` with it. They are compared without the blanks: claude makes
/// spaces of a tab, and sets a paste that its box folds between tags on lines of their own ([`pieces`]).
pub fn took(path: &Path, since: u64, text: &str) -> Option<Took> {
    let is = |s: &str| {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .eq(text.chars().filter(|c| !c.is_whitespace()))
    };
    let same = |s: &str| is(s) || is(&pieces(s).iter().map(|p| p.1).collect::<String>());
    let of = |l: &str| {
        let v: Value = serde_json::from_str(l).ok()?;
        let said = |c: &Value| match c {
            Value::String(s) => same(s),
            Value::Array(all) => all.iter().any(|part| part["text"].as_str().is_some_and(same)),
            _ => false,
        };
        match v["type"].as_str()? {
            "user" if said(&v["message"]["content"]) => Some(Took::Turn),
            "queue-operation" if v["operation"] == "enqueue" && said(&v["content"]) => Some(Took::Queued),
            _ => None,
        }
    };
    last_lines(path)?
        .lines()
        .rev()
        .take_while(|l| row_second(l).is_none_or(|t| t >= since))
        .find_map(of)
}

/// The unix second of a transcript row's `timestamp`.
pub(super) fn row_second(row: &str) -> Option<u64> {
    let v: Value = serde_json::from_str(row).ok()?;
    u64::try_from(epoch(v["timestamp"].as_str()?)?).ok()
}

/// What [`last_step`] found in each file, by its time and size: one unchanged since is not read again. A file that a
/// scan does not ask for is forgotten with [`Steps::next`].
#[derive(Default)]
pub struct Steps {
    last: super::HashMap<PathBuf, Step>,
    seen: super::HashMap<PathBuf, Step>,
}

type Step = (SystemTime, u64, Option<u64>);

impl Steps {
    pub(crate) fn of(&mut self, path: &Path) -> Option<u64> {
        let meta = std::fs::metadata(path).ok()?;
        let (modified, len) = (meta.modified().ok()?, meta.len());
        let kept = self.last.get(path).filter(|s| (s.0, s.1) == (modified, len));
        let step = kept.copied().unwrap_or_else(|| (modified, len, last_step(path, len)));
        self.seen.insert(path.to_path_buf(), step);
        step.2
    }

    pub fn next(&mut self) {
        self.last = std::mem::take(&mut self.seen);
    }
}

/// The second of the newest `user` or `assistant` row in the transcript at `path`, `len` bytes long, from its end.
/// Not the file's time: while one command runs, Claude Code adds rows with no time, such as `mode` and `last-prompt`,
/// and a `queue-operation` for a message that waits (2.1.358).
fn last_step(path: &Path, len: u64) -> Option<u64> {
    let step = |l: &String| {
        let v: Value = serde_json::from_str(l).ok()?;
        matches!(v["type"].as_str(), Some("user" | "assistant")).then(|| row_second(l))?
    };
    let mut f = std::fs::File::open(path).ok()?;
    // one row can be a picture of some MB
    [64 * 1024, 1024 * 1024, 16 * 1024 * 1024]
        .into_iter()
        .find_map(|cap| super::tail(&mut f, len, cap).iter().rev().find_map(step))
}

/// [`last_step`] of the transcript at `opt`, a pane's `@cockpit_transcript` under one of `roots`.
pub fn stepped(roots: &[PathBuf], opt: &str, steps: &mut Steps) -> Option<u64> {
    steps.of(&roots.iter().find_map(|r| under(r, opt))?)
}

/// The task id and status of each queued task notification in `tail` (#1565). Claude Code calls
/// its transcript format internal (code.claude.com/docs/en/sessions), and documents no such
/// line. Measured once on 2.1.358 for a background Bash and a Monitor stopped in /tasks, which
/// fire no hook: Claude Code queues the notification for the next turn and writes the queueing to
/// the transcript as one line, a JSON object with `type` `queue-operation`, `operation`
/// `enqueue` and a string `content` that starts with `<task-notification>` and holds
/// `<task-id>ID</task-id>` and `<status>killed</status>`, the id the Stop's `background_tasks` gave
/// the task. Both are read from the notification's [`header`] alone. A line of any other shape, a
/// dequeue or a removal names nothing, and a line without `queue-operation` is not parsed.
fn task_notes_in(tail: &str) -> Vec<(String, String)> {
    tail.lines()
        .filter(|l| l.contains("queue-operation"))
        .filter_map(|l| task_note(&serde_json::from_str(l).ok()?))
        .collect()
}

/// The task id and status of the row `v`, when it is a task notification that was queued ([`task_notes_in`]).
fn task_note(v: &Value) -> Option<(String, String)> {
    if v["type"] != "queue-operation" || v["operation"] != "enqueue" {
        return None;
    }
    let c = v["content"].as_str()?.strip_prefix("<task-notification>")?;
    let head = header(c);
    let tag = |t: &str| head.iter().find(|&&(n, _)| n == t).map(|&(_, text)| text.to_string());
    Some((tag("task-id")?, tag("status")?))
}

/// The id of the task whose end the row `v` tells of ([`task_note`]), and the second it was written.
pub(super) fn task_end(v: &Value) -> Option<(String, u64)> {
    let (id, _) = task_note(v)?;
    Some((id, u64::try_from(epoch(v["timestamp"].as_str()?)?).ok()?))
}

/// The header of a task notification, `c` after its `<task-notification>` (#1565): the
/// `<name>text</name>` elements it starts with, up to a `<summary>` or the first other text. A
/// monitor's event and a summary carry the task's own output, which may hold any tag,
/// `<status>killed</status>` too, so a tag after the header names nothing.
fn header(c: &str) -> Vec<(&str, &str)> {
    let mut rest = c;
    let mut head = Vec::new();
    while let Some((name, after)) = rest.trim_start().strip_prefix('<').and_then(|r| r.split_once('>')) {
        let Some((text, next)) = after.split_once(&format!("</{name}>")).filter(|_| name != "summary") else {
            break;
        };
        head.push((name, text));
        rest = next;
    }
    head
}

/// `tail -n 300`: a final line with no newline still counts as a line.
fn last_lines(path: &Path) -> Option<String> {
    const N: usize = 300;
    if !path.is_file() {
        return None;
    }
    let mut f = std::fs::File::open(path).ok()?;
    // The file's last byte never opens a line, newline or not.
    let (mut pos, mut seen, mut start) = (f.metadata().ok()?.len().saturating_sub(1), 0, 0);
    let mut chunk = vec![0; 64 * 1024];
    'scan: while pos > 0 {
        let n = pos.min(chunk.len() as u64) as usize;
        pos -= n as u64;
        f.seek(SeekFrom::Start(pos)).ok()?;
        f.read_exact(&mut chunk[..n]).ok()?;
        for (i, _) in chunk[..n].iter().enumerate().rev().filter(|(_, b)| **b == b'\n') {
            seen += 1;
            if seen == N {
                start = pos + i as u64 + 1;
                break 'scan;
            }
        }
    }
    let mut buf = vec![];
    f.seek(SeekFrom::Start(start)).ok()?;
    f.read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// jq's `clean`: the first line holding a non-blank char, cleaned by [`crate::pick::clean`],
/// leading blanks trimmed, 160 chars. So bidi characters, U+2028 and U+2029 go too (#453,
/// #1887), which jq's never did: tool details, `said` and `asked` are model- or
/// human-written and reach the info screen.
fn clean(s: &str) -> String {
    let line = s.split('\n').find(|l| l.chars().any(|c| !c.is_whitespace())).unwrap_or("");
    safe(line).chars().take(160).collect()
}

/// C's isspace: unlike `is_ascii_whitespace` it takes the vertical tab.
fn c_space(c: &u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// glibc's strptime `get_number`: leading spaces, at most `n` digits, and it stops
/// early once another digit would pass `to`.
fn number(b: &[u8], i: &mut usize, from: i64, to: i64, n: usize) -> Option<i64> {
    while b.get(*i).is_some_and(c_space) {
        *i += 1;
    }
    let mut val = 0;
    for k in 0..n {
        match b.get(*i) {
            Some(c) if c.is_ascii_digit() && (k == 0 || val * 10 <= to) => {
                val = val * 10 + i64::from(c - b'0');
                *i += 1;
            }
            _ if k == 0 => return None,
            _ => break,
        }
    }
    (from..=to).contains(&val).then_some(val)
}

/// jq's `fromdateiso8601` after `sub("\\.[0-9]+"; "")`: strptime("%Y-%m-%dT%H:%M:%SZ")
/// then timegm, which jq reports as an error when it returns -1. `cockpit-tui trace --otlp` reads
/// a trace line's second with it too ([`crate::hook::trace_main`]).
pub(crate) fn epoch(ts: &str) -> Option<i64> {
    let b = ts.as_bytes();
    let cut = (0..b.len()).find(|&i| b[i] == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit));
    let s: Vec<u8> = match cut {
        Some(i) => {
            let end = i + 1 + b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            [&b[..i], &b[end..]].concat()
        }
        None => b.to_vec(),
    };
    let mut i = 0;
    let lit = |i: &mut usize, c: u8| (s.get(*i) == Some(&c)).then(|| *i += 1);
    let y = number(&s, &mut i, 0, 9999, 4)?;
    lit(&mut i, b'-')?;
    let m = number(&s, &mut i, 1, 12, 2)?;
    lit(&mut i, b'-')?;
    let d = number(&s, &mut i, 1, 31, 2)?;
    lit(&mut i, b'T')?;
    let hh = number(&s, &mut i, 0, 23, 2)?;
    lit(&mut i, b':')?;
    let mm = number(&s, &mut i, 0, 59, 2)?;
    lit(&mut i, b':')?;
    let ss = number(&s, &mut i, 0, 61, 2)?;
    lit(&mut i, b'Z')?;
    if !s.get(i).is_none_or(c_space) {
        return None;
    }
    // Days from civil (Howard Hinnant); day 31 of a short month rolls over like timegm.
    let (y2, m2) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + (153 * m2 + 2) / 5;
    let days = era * 146097 + doe - 719468 + d - 1;
    let t = days * 86400 + hh * 3600 + mm * 60 + ss;
    (t != -1).then_some(t)
}

/// Whole seconds since the row's timestamp, never negative; "" when it does not parse.
fn secs(v: &Value, now: i64) -> String {
    v["timestamp"]
        .as_str()
        .and_then(epoch)
        .map(|t| (now - t).max(0).to_string())
        .unwrap_or_default()
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The leading numeric x.y.z of a version; "2.1" is 2.1.0.
pub(crate) fn version(s: &str) -> Option<[f64; 3]> {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let n = digits(s);
    let mut v = [s[..n].parse().ok()?, 0.0, 0.0];
    let mut rest = &s[n..];
    for slot in &mut v[1..] {
        let Some(r) = rest.strip_prefix('.').filter(|r| digits(r) > 0) else {
            break;
        };
        *slot = r[..digits(r)].parse().ok()?;
        rest = &r[digits(r)..];
    }
    Some(v)
}

fn items(v: &Value) -> impl Iterator<Item = &Value> {
    v["message"]["content"].as_array().into_iter().flatten()
}

fn kind(v: &Value) -> &str {
    v["type"].as_str().unwrap_or("")
}

/// Ends the turn without being a prompt: the harness writes it as a user row, as a
/// string or as a text block of the array form.
pub(crate) const INTERRUPT: &str = "[Request interrupted by user";

/// #477: the one rule for "the human typed a prompt", which the board's fold and
/// the info screen both use to tell whether an open question was moved on from,
/// and what was asked. A user row, not isMeta, that is a string or an array with a
/// text block and no tool_result. Not a prompt: the interrupt (string or block), a
/// harness row (a leading `<`: `<task-notification>`, `<command-name>`...), a blank
/// one. A paste is one: its text is what was typed beside the paste blocks, else
/// `[pasted text]`. Returns that text, each caller taking its own first line.
pub(crate) fn typed_text(v: &Value) -> Option<String> {
    let flag = |k: &str| !matches!(v.get(k), None | Some(Value::Null | Value::Bool(false)));
    // #351: the summary Claude Code writes after /compact is a user row, not a prompt
    if kind(v) != "user" || flag("isMeta") || flag("isCompactSummary") {
        return None;
    }
    let c = &v["message"]["content"];
    let text = match c.as_str() {
        Some(s) => s,
        None => {
            let blocks = c.as_array()?;
            if blocks.iter().any(|b| kind(b) == "tool_result" || b.get("tool_use_id").is_some()) {
                return None;
            }
            let texts = || blocks.iter().filter_map(|b| b["text"].as_str());
            if texts().any(|t| t.trim_start().starts_with(INTERRUPT)) {
                return None;
            }
            texts().find(|t| paste_led(t) || !t.trim_start().starts_with('<'))?
        }
    };
    let t = text.trim_start();
    // a harness row that merely quotes a paste is still the harness's (#477 review)
    if t.starts_with(INTERRUPT) || (t.starts_with('<') && !paste_led(t)) || HARNESS_SAYS.iter().any(|h| t.starts_with(h)) {
        return None;
    }
    let typed = unpasted(text);
    if typed.trim().is_empty() {
        // only a paste can leave nothing of a text that is not blank
        return (!text.trim().is_empty()).then(|| "[pasted text]".to_string());
    }
    Some(typed)
}

/// User rows Claude Code writes in plain text, not the human (#454): a message from
/// another session, and the notice that the usage limit reset.
const HARNESS_SAYS: [&str; 2] = [CROSS, "Your claude.ai usage limit has reset"];

/// The row a message from another session opens with.
const CROSS: &str = "Another Claude session sent a message";

/// #1333: a harness string row that starts a model turn, which clears an interrupt: a
/// background task's notification or a message from another session. A local command,
/// shell mode or a caveat starts none, so it leaves the interrupt standing.
pub(crate) fn starts_turn(t: &str) -> bool {
    let t = t.trim_start();
    t.starts_with("<task-notification>") || t.starts_with(CROSS)
}

/// Whether `t` starts with a paste block: the only `<`-led row the human typed.
fn paste_led(t: &str) -> bool {
    t.trim_start().starts_with(PASTE)
}

const PASTE: &str = "<pasted_content";

/// The next paste block's start at or after `from`: an opening tag that begins its
/// line, blanks aside, as Claude Code writes one. A tag typed inside a sentence is
/// the human's text, not a block.
fn paste_at(t: &str, from: usize) -> Option<usize> {
    let mut at = from;
    while let Some(i) = t[at..].find(PASTE).map(|i| at + i) {
        let line_start = t[..i].rfind('\n').map_or(0, |n| n + 1);
        if t[line_start..i].trim().is_empty() {
            return Some(i);
        }
        at = i + PASTE.len();
    }
    None
}

/// `t` without its paste blocks ([`pieces`]).
fn unpasted(t: &str) -> String {
    pieces(t).iter().filter(|p| !p.0).map(|p| p.1).collect()
}

/// [`typed_text`]'s first line, as the board shows it.
pub(crate) fn typed_prompt(v: &Value) -> Option<String> {
    let line = super::first_line(&typed_text(v)?);
    (!line.is_empty()).then_some(line)
}

/// An ask's row text (#453, #1504, #3281): the first line that is not blank of its first question.
/// `None` when there is no such line.
pub(crate) fn question(a: &Ask) -> Option<String> {
    let mut lines = a.questions.first()?.text.lines().map(|l| unmark(&safe(l)));
    lines.find(|l| !l.is_empty())
}

/// jq reads a lone low-surrogate escape as U+FFFD where serde_json refuses the
/// whole line; a lone high one fails in both.
fn lone_low(l: &str) -> String {
    let b = l.as_bytes();
    let esc = |i: usize| {
        let e = b.get(i..i + 6).filter(|e| e.starts_with(b"\\u"))?;
        u32::from_str_radix(std::str::from_utf8(&e[2..]).ok()?, 16).ok()
    };
    let (mut out, mut i, mut last) = (String::with_capacity(l.len()), 0, 0);
    while i < b.len() {
        if b[i] != b'\\' {
            i += 1;
            continue;
        }
        match esc(i) {
            Some(0xD800..=0xDBFF) if matches!(esc(i + 6), Some(0xDC00..=0xDFFF)) => i += 12,
            Some(0xDC00..=0xDFFF) => {
                out += &l[last..i];
                out += "\\ufffd";
                i += 6;
                last = i;
            }
            Some(_) => i += 6,
            None => i += 2,
        }
    }
    out + &l[last..]
}

/// The user and assistant rows of the last 300 lines, or None below the version
/// gate. A row whose message is not an object is skipped (#193), where jq fails.
fn turns(path: &Path) -> Option<Vec<Value>> {
    let all: Vec<Value> = last_lines(path)?
        .split('\n')
        .filter_map(|l| {
            serde_json::from_str::<Value>(l)
                .or_else(|_| serde_json::from_str(&lone_low(l)))
                .ok()
        })
        .filter(Value::is_object)
        .collect();
    let v = all.iter().filter_map(|r| r["version"].as_str().and_then(version)).next_back();
    if v.is_some_and(|v| v < [2.0, 1.0, 246.0]) {
        return None;
    }
    let ok = |r: &Value| matches!(kind(r), "user" | "assistant") && matches!(r.get("message"), None | Some(Value::Null | Value::Object(_)));
    Some(all.into_iter().filter(ok).collect())
}

/// jq's `==`: numbers by value, so an id of 1 is closed by a tool_use_id of 1.0.
fn jq_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| jq_eq(x, y)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| jq_eq(v, w))),
        _ => a == b,
    }
}

/// The newest main-thread row's `cwd` in the last 300 lines (#452): where the
/// session works now, which a `cd` into a worktree moves and the pane's cwd does
/// not. A sidechain's never counts. The board's reader keeps the same rule.
pub fn cwd(path: &Path) -> Option<String> {
    last_lines(path)?
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|r| r["isSidechain"].as_bool() != Some(true) && r["agentId"].is_null())
        .find_map(|r| r["cwd"].as_str().filter(|c| !c.is_empty()).map(String::from))
}

/// The newest tool_use of the rows, its row, and whether no tool_result has closed it
/// yet. Only the newest counts, open parallel ones before it do not.
fn newest_use(t: &[Value]) -> Option<(&Value, &Value, bool)> {
    let (i, r) = t
        .iter()
        .filter(|r| kind(r) == "assistant")
        .flat_map(|r| items(r).filter(|i| kind(i) == "tool_use").map(move |i| (i, r)))
        .last()?;
    let id = i.get("id").unwrap_or(&Value::Null);
    let open = !t
        .iter()
        .filter(|r| kind(r) == "user")
        .flat_map(items)
        .filter(|b| kind(b) == "tool_result")
        .any(|b| jq_eq(b.get("tool_use_id").unwrap_or(&Value::Null), id));
    Some((i, r, open))
}

/// What the transcript says of the ask a hook was called for ([`ask_state`]).
#[derive(Debug, PartialEq)]
pub enum AskState {
    /// No such call in it yet.
    NotYet,
    /// No tool_result closed it.
    Open { use_id: String },
    /// Its tool_result came, `at` its row's time.
    Closed { at: Option<SystemTime> },
}

/// The newest ask ([`model::read`]) whose input is `input`, the whole match a PermissionRequest
/// allows, as its payload has no `tool_use_id` (#1507).
pub fn ask_state(path: &Path, input: &Value) -> AskState {
    let t = turns(path).unwrap_or_default();
    let blocks = |of: &'static str| t.iter().filter(move |r| kind(r) == of).flat_map(|r| items(r).map(move |i| (i, r)));
    let Some(id) = blocks("assistant")
        .filter(|(i, _)| kind(i) == "tool_use" && i["input"] == *input && read(i).is_some())
        .filter_map(|(i, _)| i["id"].as_str())
        .last()
    else {
        return AskState::NotYet;
    };
    match blocks("user").find(|(i, _)| kind(i) == "tool_result" && i["tool_use_id"] == id) {
        Some((_, r)) => AskState::Closed {
            at: r["timestamp"].as_str().and_then(super::rfc3339),
        },
        None => AskState::Open { use_id: id.to_string() },
    }
}

/// The answers that Claude Code took for the AskUserQuestion `use_id`, each question's text to its answer, wherever they
/// were given. `None` while it has none, and for one that was dismissed. For a plan `yes`, or `no` with the reason.
pub fn answers(path: &Path, use_id: &str) -> Option<Map<String, Value>> {
    let t = turns(path)?;
    let results = t.iter().filter(|r| kind(r) == "user").flat_map(|r| items(r).map(move |i| (i, r)));
    let (i, r) = results
        .filter(|(i, _)| kind(i) == "tool_result" && i["tool_use_id"] == use_id)
        .last()?;
    let mut calls = t.iter().filter(|r| kind(r) == "assistant").flat_map(items);
    if !calls.any(|c| c["id"] == use_id && c["name"] == model::PLAN) {
        return r["toolUseResult"]["answers"].as_object().cloned();
    }
    let said = match i["is_error"] == true {
        true => ("no", i["content"].as_str().unwrap_or("")),
        false => ("yes", ""),
    };
    Some(Map::from_iter([(said.0.into(), said.1.into())]))
}

/// The ask that the tool_use `i` makes.
fn read(i: &Value) -> Option<Ask> {
    model::read(i["name"].as_str()?, i["id"].as_str()?, &i["input"])
}

/// The open ask, read whole (#1504): the newest tool_use, while no
/// tool_result has closed it and no prompt was typed after it, the fold's rule.
/// `None` too when its id is not a string or its input does not parse.
pub fn open_ask(path: &Path) -> Option<Ask> {
    let t = turns(path)?;
    let (i, r, open) = newest_use(&t)?;
    // a prompt typed after the ask means the human moved on from it
    let at = t.iter().position(|x| std::ptr::eq(x, r));
    let typed_after = t.iter().enumerate().any(|(k, x)| Some(k) > at && typed_prompt(x).is_some());
    if !open || typed_after {
        return None;
    }
    read(i)
}

/// `doing\t<label>\t<secs>`, `said\t<text>`, `asked\t<prompt>\t<secs>`, each left
/// out when unknown. Only the last tool_use counts, open parallel ones before it do not.
/// Then `ask\t<question>\t<choice>\t<choice>` for [`open_ask`]'s ask (#453).
pub fn doing(path: &Path) -> Option<String> {
    let t = turns(path)?;
    let now = now();
    let said_of = |r: &Value| {
        items(r)
            .filter(|i| kind(i) == "text")
            .filter_map(|i| i["text"].as_str().map(super::words::spoken))
            .filter(|s| !s.is_empty())
            .last()
    };
    let said = t.iter().filter(|r| kind(r) == "assistant").filter_map(said_of).next_back();
    let asked = t
        .iter()
        .filter_map(|r| typed_text(r).map(|c| (clean(&c), r)))
        .rfind(|(p, _)| !p.is_empty());
    let mut out = String::new();
    if let Some((i, r, true)) = newest_use(&t) {
        let c = Call::read(i["name"].as_str().unwrap_or(""), &i["input"]);
        out += &format!("doing\t{}\t{}\n", line(c.kind, &c.text(End::Plain)), secs(r, now));
    }
    if let Some(s) = said {
        out += &format!("said\t{s}\n");
    }
    if let Some((p, r)) = asked {
        out += &format!("asked\t{p}\t{}\n", secs(r, now));
    }
    if let Some(q) = open_ask(path).filter(|a| !a.plan).as_ref().and_then(super::words::Asked::of) {
        out += &format!("ask\t{}\t{}\n", q.text, q.choices.join("\t"));
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Esc has no list of what runs, so the transcript says which tasks of the turn are over.
    /// Every kind of task is over by the one rule ([`Behind::over`](crate::behind::Behind::over)): for the hook after Esc, and for
    /// a board that opens when the notice is far back in the file.
    #[test]
    fn the_tasks_that_ended_since_a_turn_began_are_read_back() {
        let dir = std::env::temp_dir().join(format!("cockpit-ended-{}", std::process::id()));
        let t = dir.join("projects/-p/s.jsonl");
        std::fs::create_dir_all(t.parent().unwrap()).unwrap();
        let note = |id: &str, status: &str, m: u32| {
            let c = format!("<task-notification>\\n<task-id>{id}</task-id>\\n<status>{status}</status>");
            format!(
                "{{\"type\":\"queue-operation\",\"operation\":\"enqueue\",\"timestamp\":\"2026-12-31T08:{m:02}:00.000Z\",\"content\":\"{c}\"}}\n"
            )
        };
        // more than one part of the file, so the second row is found on the second read
        let filler = format!("{{\"type\":\"mode\",\"x\":\"{}\"}}\n", "x".repeat(2 * 1024 * 1024));
        std::fs::write(
            &t,
            note("a", "completed", 1) + &filler + &note("b", "completed", 10) + &filler + &note("c", "failed", 11),
        )
        .unwrap();
        // from 08:05:00 on
        let ids = |since| ended_tasks(std::slice::from_ref(&dir), t.to_str().unwrap(), since);
        let since = 1_798_704_300;
        assert_eq!(ids(since), [("b".to_string(), since + 300), ("c".to_string(), since + 360)]);

        // `again` and `mate` ended before, and got more work since. A quick command's end can stand before the result of its call:
        // `fast` does so far back in the file, and `near` in the part that the board reads
        let quick = |id: &str, m: u32| {
            let call = format!(
                "{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"tool_use\",\"id\":\"t{id}\",\"name\":\"Bash\",\"input\":{{\"command\":\"x\"}}}}]}}}}\n"
            );
            let result = format!(
                "{{\"type\":\"user\",\"message\":{{\"content\":[{{\"type\":\"tool_result\",\"tool_use_id\":\"t{id}\"}}]}},\"toolUseResult\":{{\"backgroundTaskId\":\"{id}\"}}}}\n"
            );
            call + &note(id, "failed", m) + &result
        };
        let said = "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"On it\"}]}}\n";
        let ends = ["sh", "mon", "flow", "sub"].map(|id| note(id, "completed", 10)).concat();
        let rows = note("again", "completed", 1)
            + &filler
            + &ends
            + &quick("fast", 10)
            + &filler
            + &quick("near", 10)
            + &note("mate", "completed", 1)
            + said;
        std::fs::write(&t, &rows).unwrap();
        let path = t.to_str().unwrap();
        let all = [
            "shell 0 sh",
            "monitor 1 mon",
            "workflow 2 flow",
            "agent 3 sub",
            "agent 4 again",
            "teammate 4 mate",
            "shell 301 fast",
            "shell 301 near",
        ];
        let all = all.map(|e| e.split_once(' ').unwrap()).map(|(kind, e)| {
            let (after, id) = e.split_once(' ').unwrap();
            format!("{kind} {} {id} Works", since + after.parse::<u64>().unwrap())
        });
        let left = || {
            super::super::read_facts(path);
            let mut all = crate::behind::parse(&all.join("|"));
            super::super::fold::commands(path, "%1", &mut all, since + 600);
            super::super::tasks::start();
            all.into_iter().map(|b| b.id).collect::<Vec<_>>()
        };
        let until = |want: &[&str]| {
            (0..500).any(|_| {
                left() == want || {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    false
                }
            })
        };
        assert!(until(&["again", "mate"]), "{:?}", left());
        std::fs::write(&t, rows + &note("again", "completed", 12) + &note("mate", "completed", 12)).unwrap();
        assert!(until(&[]), "{:?}", left());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Removes the tree when dropped, so a failing assert leaves nothing in /tmp.
    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// tests/fixtures/transcript-rule.tsv: the transcript paths [`under`] takes and refuses.
    /// `{root}` is the projects dir under a HOME, `{out}` the folder
    /// around that HOME, `\xHH` one byte.
    const RULE: &str = include_str!("../../../tests/fixtures/transcript-rule.tsv");

    #[test]
    fn under_takes_the_hooks_path_cases() {
        let t = std::env::temp_dir().join(format!("tx-rule-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&t);
        let _t = Tmp(t.clone());
        let root = t.join("h/.claude/projects");
        std::fs::create_dir_all(&root).unwrap();
        let at = |f: &str| -> Vec<u8> {
            if f == "(empty)" {
                return Vec::new();
            }
            let f = f
                .replace("{root}", &root.display().to_string())
                .replace("{out}", &t.display().to_string());
            let (s, mut b, mut i) = (f.as_bytes(), Vec::new(), 0);
            while i < s.len() {
                let hex = s.get(i..i + 4).filter(|h| h.starts_with(b"\\x"));
                match hex.and_then(|h| u8::from_str_radix(std::str::from_utf8(&h[2..]).ok()?, 16).ok()) {
                    Some(byte) => {
                        b.push(byte);
                        i += 4;
                    }
                    None => {
                        b.push(s[i]);
                        i += 1;
                    }
                }
            }
            b
        };
        let path = |f: &str| PathBuf::from(std::ffi::OsStr::from_bytes(&at(f)));
        let made = |f: &str| {
            let p = path(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            p
        };
        let (mut wrong, mut n) = (Vec::new(), 0);
        for l in RULE.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let f: Vec<&'static str> = l.split('\t').collect();
            match f[0] {
                "file" => std::fs::write(made(f[1]), "{}").unwrap(),
                "dir" => std::fs::create_dir_all(path(f[1])).unwrap(),
                "link" => std::os::unix::fs::symlink(path(f[2]), made(f[1])).unwrap(),
                "ok" | "refused" => {
                    n += 1;
                    let p = String::from_utf8(at(f[1])).unwrap();
                    if under(&root, &p).is_some() != (f[0] == "ok") {
                        wrong.push(l);
                    }
                }
                "cfg" => {}
                k => panic!("a line of kind {k:?} in the table: {l:?}"),
            }
        }
        assert!(n >= 14, "only {n} path cases in the table");
        assert!(wrong.is_empty(), "the board takes these otherwise than the hook: {wrong:#?}");
    }
}
