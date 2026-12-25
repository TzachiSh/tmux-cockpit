//! The transcript reader: `file`, `doing` and `tail`. Its output is byte-identical to the jq
//! reader it replaced (#54). Every failure is `None`. `open_ask` reads the open
//! AskUserQuestion whole (#1504).
use crate::ask::model::{self, Ask};
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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
/// `claude agents --json` joined on the pane's process tree;
/// then [`locate`], the lookup the board shares. `cwd` is the pane's pane_current_path.
pub fn file(pane: &str, cwd: &str) -> Option<PathBuf> {
    if pane.is_empty() {
        return None;
    }
    let one = |args: &[&str]| super::tmux(args).unwrap_or_default().trim_end_matches('\n').to_string();
    let opt = one(&["show-option", "-pqv", "-t", pane, "@cockpit_transcript"]);
    let roots = roots(&super::accounts::listed());
    if let Some(p) = roots.iter().find_map(|r| under(r, &opt)) {
        return Some(p);
    }
    let mut sid = one(&["show-option", "-pqv", "-t", pane, "@cockpit_session"]);
    if sid.is_empty() {
        sid = one(&["show-option", "-pqv", "-t", pane, "@cockpit_job_session"]);
    }
    if sid.is_empty() {
        let pp: i64 = one(&["display-message", "-p", "-t", pane, "#{pane_pid}"]).parse().ok()?;
        sid = agents().into_iter().find(|(pid, _)| descends(*pid, pp)).map(|(_, s)| s)?;
    }
    // one look, so no memory of a miss: a session that just started is found
    find(&roots, &opt, &sid, cwd, None)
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
/// `cwd`; the slug maps every byte outside `[A-Za-z0-9-]` to `-`. None for no cwd or no config
/// dir.
pub(crate) fn slug_path(sid: &str, cwd: &str) -> Option<PathBuf> {
    projects_dir().and_then(|d| slug_in(&d, sid, cwd))
}

/// [`slug_path`] under the config dir `cfg`, an account's: where a restore looks for the
/// transcript `claude --resume` will read (#1691).
pub(crate) fn transcript_in(cfg: &Path, sid: &str, cwd: &str) -> Option<PathBuf> {
    slug_in(&projects_of(cfg), sid, cwd)
}

fn slug_in(dir: &Path, sid: &str, cwd: &str) -> Option<PathBuf> {
    // Per byte, not per char: a two-byte glyph in the cwd becomes two dashes.
    let slug: String = cwd
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b == b'-' { b as char } else { '-' })
        .collect();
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
    if sid.is_empty() || !sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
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
    // The shell's glob: sorted, dot directories left out.
    let found = dirs.iter().find_map(|dir| {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok().map(|e| e.file_name()))
            .collect();
        names.retain(|n| !n.as_bytes().starts_with(b"."));
        names.sort();
        names
            .into_iter()
            .map(|n| dir.join(n).join(format!("{sid}.jsonl")))
            .find(|p| p.is_file())
    });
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

/// `claude agents --json` takes about 0.4 s and could hang: bounded to 2 s when
/// `timeout` exists. Rows are (pid, sessionId), in the list's order.
fn agents() -> Vec<(i64, String)> {
    let run = |argv: &[&str]| {
        Command::new(argv[0])
            .args(&argv[1..])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
    };
    let out = match run(&["timeout", "2", "claude", "agents", "--json"]) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => run(&["claude", "agents", "--json"]),
        r => r,
    };
    let v: Value = out.ok().and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or(Value::Null);
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r["pid"].as_i64()?, r["sessionId"].as_str()?.to_string())))
        .collect()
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
        .filter_map(|l| {
            let v: Value = serde_json::from_str(l).ok()?;
            if v["type"] != "queue-operation" || v["operation"] != "enqueue" {
                return None;
            }
            let c = v["content"].as_str()?.strip_prefix("<task-notification>")?;
            let head = header(c);
            let tag = |t: &str| head.iter().find(|&&(n, _)| n == t).map(|&(_, text)| text.to_string());
            Some((tag("task-id")?, tag("status")?))
        })
        .collect()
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
    crate::pick::clean(line).trim_start().chars().take(160).collect()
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
fn version(s: &str) -> Option<[f64; 3]> {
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
        return pasted(text).then(|| "[pasted text]".to_string());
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

/// Whether `t` holds a paste block anywhere, for the `[pasted text]` fallback.
fn pasted(t: &str) -> bool {
    paste_at(t, 0).is_some()
}

const PASTE: &str = "<pasted_content";
const PASTE_END: &str = "</pasted_content>";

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

/// `t` without its paste blocks, each from its opening tag to its closing one; an
/// unclosed one runs to the end.
fn unpasted(t: &str) -> String {
    let (mut out, mut from) = (String::new(), 0);
    while let Some(i) = paste_at(t, from) {
        out += &t[from..i];
        from = t[i..].find(PASTE_END).map_or(t.len(), |j| i + j + PASTE_END.len());
    }
    out + &t[from..]
}

/// [`typed_text`]'s first line, as the board shows it.
pub(crate) fn typed_prompt(v: &Value) -> Option<String> {
    let line = super::first_line(&typed_text(v)?);
    (!line.is_empty()).then_some(line)
}

/// Which input field says what a tool is doing, in preference order: the
/// concrete argument first, the prose last. Shared with the board (data.rs).
const DETAIL: [&str; 12] = [
    "command",
    "file_path",
    "path",
    "pattern",
    "description",
    "summary",
    "subject",
    "prompt",
    "query",
    "url",
    "skill",
    "task_id",
];

/// The raw detail of a tool_use as (prefix, text): the first DETAIL field holding
/// a non-blank string; else SendMessage's `to` as `"to <to>"`; else an
/// AskUserQuestion's first `header` (#453); else, for an `mcp__*` tool, the first
/// string-valued input field by key order. Other nested objects and arrays never
/// count. None gives the bare tool name.
pub(crate) fn pick<'a>(name: &str, input: &'a Value) -> Option<(&'static str, &'a str)> {
    let ok = |s: &&str| s.chars().any(|c| !c.is_whitespace());
    DETAIL
        .iter()
        .find_map(|k| input[k].as_str().filter(ok).map(|s| ("", s)))
        .or_else(|| input["to"].as_str().filter(ok).map(|s| ("to ", s)))
        .or_else(|| {
            let h = input["questions"][0]["header"].as_str();
            h.filter(|_| name == "AskUserQuestion").filter(ok).map(|s| ("", s))
        })
        .or_else(|| {
            if !name.starts_with("mcp__") {
                return None;
            }
            let mut kv: Vec<_> = input.as_object()?.iter().filter_map(|(k, v)| Some((k, v.as_str()?))).collect();
            kv.sort_by_key(|(k, _)| *k);
            kv.into_iter().map(|(_, s)| s).find(ok).map(|s| ("", s))
        })
}

/// An ask's row text (#453, #1504): "Q1 of N: " when it asks more than one question,
/// then the first non-blank line of the first, made safe to draw. The place leads
/// because the board cuts a long line's end. `None` when there is no such line.
pub(crate) fn question(a: &Ask) -> Option<String> {
    let line = a
        .questions
        .first()?
        .text
        .lines()
        .map(|l| crate::pick::clean(l).trim().to_string())
        .find(|l| !l.is_empty())?;
    Some(match a.questions.len() {
        1 => line,
        n => format!("Q1 of {n}: {line}"),
    })
}

fn tlabel(it: &Value) -> String {
    let n = it["name"].as_str().unwrap_or("");
    let d = pick(n, &it["input"])
        .map(|(p, s)| (p, clean(s)))
        .filter(|(_, d)| !d.is_empty())
        .map(|(p, d)| format!("{p}{d}"));
    clean(&match d {
        Some(d) => format!("{n}: {d}"),
        None => n.to_string(),
    })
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

/// The open AskUserQuestion, read whole (#1504): the newest tool_use, while no
/// tool_result has closed it and no prompt was typed after it, the fold's rule.
/// `None` too when its id is not a string or its input does not parse.
pub fn open_ask(path: &Path) -> Option<Ask> {
    let t = turns(path)?;
    let (i, r, open) = newest_use(&t)?;
    // a prompt typed after the ask means the human moved on from it
    let at = t.iter().position(|x| std::ptr::eq(x, r));
    let typed_after = t.iter().enumerate().any(|(k, x)| Some(k) > at && typed_prompt(x).is_some());
    if i["name"] != "AskUserQuestion" || !open || typed_after {
        return None;
    }
    model::parse(i["id"].as_str()?, &i["input"])
}

/// `doing\t<label>\t<secs>`, `said\t<text>`, `asked\t<prompt>\t<secs>`, each left
/// out when unknown. Only the last tool_use counts, open parallel ones before it do not.
/// Then `ask\t<question>` for [`open_ask`]'s ask (#453).
pub fn doing(path: &Path) -> Option<String> {
    let t = turns(path)?;
    let now = now();
    let said_of = |r: &Value| {
        items(r)
            .filter(|i| kind(i) == "text")
            .filter_map(|i| i["text"].as_str().map(clean))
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
        out += &format!("doing\t{}\t{}\n", tlabel(i), secs(r, now));
    }
    if let Some(s) = said {
        out += &format!("said\t{s}\n");
    }
    if let Some((p, r)) = asked {
        out += &format!("asked\t{p}\t{}\n", secs(r, now));
    }
    if let Some(q) = open_ask(path).as_ref().and_then(question) {
        out += &format!("ask\t{q}\n");
    }
    (!out.is_empty()).then_some(out)
}

/// `USER: ` / `AGENT: ` / `TOOL <label>` lines, oldest first, dropped from the top
/// while the bytes (newlines counted) pass `max`.
pub fn tail(path: &Path, max: i64) -> Option<String> {
    let mut lines: Vec<String> = vec![];
    for r in turns(path)? {
        if kind(&r) == "user" {
            lines.extend(
                typed_text(&r)
                    .map(|c| clean(&c))
                    .filter(|p| !p.is_empty())
                    .map(|p| format!("USER: {p}")),
            );
            continue;
        }
        for i in items(&r) {
            match kind(i) {
                "text" => lines.extend(
                    i["text"]
                        .as_str()
                        .map(clean)
                        .filter(|s| !s.is_empty())
                        .map(|s| format!("AGENT: {s}")),
                ),
                "tool_use" => lines.push(format!("TOOL {}", tlabel(i))),
                _ => {}
            }
        }
    }
    let mut used = 0;
    let keep = lines
        .iter()
        .rev()
        .take_while(|l| {
            used += l.len() as i64 + 1;
            used <= max
        })
        .count();
    (keep > 0).then(|| lines[lines.len() - keep..].iter().map(|l| format!("{l}\n")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One case per line: [tool name, input, expected label]. tests/run.sh feeds the
    /// same file to the jq reader, so the two must agree.
    const CASES: &str = include_str!("../../../tests/fixtures/tool-labels/cases.jsonl");

    #[test]
    fn tlabel_names_what_each_tool_is_doing() {
        let mut n = 0;
        for l in CASES.lines() {
            let c: Value = serde_json::from_str(l).unwrap();
            let it = serde_json::json!({"type": "tool_use", "name": c[0], "input": c[1]});
            assert_eq!(tlabel(&it), c[2].as_str().unwrap(), "{l}");
            n += 1;
        }
        assert_eq!(n, 19);
    }

    /// Removes the tree when dropped, so a failing assert leaves nothing in /tmp.
    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tree() -> (PathBuf, Tmp) {
        let t = std::env::temp_dir().join(format!("tx-under-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(t.join("projects/-p")).unwrap();
        std::fs::write(t.join("projects/-p/a.jsonl"), "{}").unwrap();
        std::fs::write(t.join("out.jsonl"), "{}").unwrap();
        (t.join("projects"), Tmp(t))
    }

    /// #2406: [`first_cwd`] reads no further than [`START_READ`]: a `cwd` record that ends at it
    /// is found, one wholly past it is not. Red when the read is not bounded, or bounded lower.
    #[test]
    fn first_cwd_reads_only_the_first_bytes() {
        let t = std::env::temp_dir().join(format!("tx-start-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&t);
        let _t = Tmp(t.clone());
        let f = t.join("projects/-w/s1.jsonl");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        let cwd = "{\"cwd\":\"/w\"}\n";
        let pad = |n: usize| format!("{{\"pad\":\"{}\"}}\n", "x".repeat(n - 11));
        std::fs::write(&f, pad(START_READ as usize - cwd.len()) + cwd).unwrap();
        assert_eq!(first_cwd(&t, "s1"), Ok("/w".into()), "the record ends at the bound");
        std::fs::write(&f, pad(START_READ as usize) + cwd).unwrap();
        assert_eq!(first_cwd(&t, "s1"), Err("its transcript names no folder in its first 8 MB".into()));
    }

    /// #2406: a projects folder or a transcript that cannot be read says so. Red when the folder
    /// is taken as one that holds no transcript, or the transcript as one that names no folder.
    /// Root reads both anyway.
    #[test]
    fn first_cwd_says_what_cannot_be_read() {
        use std::os::unix::fs::PermissionsExt;
        if crate::store::euid() == 0 {
            return;
        }
        let t = std::env::temp_dir().join(format!("tx-unread-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&t);
        let _t = Tmp(t.clone());
        let f = t.join("projects/-w/s1.jsonl");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, "{\"cwd\":\"/w\"}\n").unwrap();
        let projects = t.join("projects");
        std::fs::set_permissions(&projects, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unlisted = first_cwd(&t, "s1");
        std::fs::set_permissions(&projects, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            unlisted,
            Err("its projects folder cannot be read: Permission denied (os error 13)".into())
        );
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(
            first_cwd(&t, "s1"),
            Err("its transcript cannot be read: Permission denied (os error 13)".into())
        );
    }

    /// tests/fixtures/transcript-rule.tsv: the transcript paths [`under`] takes and refuses.
    /// tests/run.sh runs the same table through the hook's `session`, which calls `under` (#1623,
    /// #1624). `{root}` is the projects dir under a HOME, `{out}` the folder
    /// around that HOME, `\xHH` one byte. Its cfg lines are data.rs's.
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

    /// A relative path is refused even when it names a file in the tree from the board's own
    /// cwd, as the hook resolves none (#1623). cargo runs a unit test in the crate's folder, so
    /// `src/...` is such a path here, which the table above cannot hold.
    #[test]
    fn under_refuses_a_relative_path_inside_the_tree() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let abs = root.join("data/transcript.rs");
        assert!(Path::new("src/data/transcript.rs").is_file(), "not run in the crate's folder");
        assert!(under(&root, abs.to_str().unwrap()).is_some(), "{abs:?} is inside the tree");
        assert_eq!(under(&root, "src/data/transcript.rs"), None);
    }

    /// The hook saves a path one folder or more below the root (`"$root"/*`), so the root
    /// itself, here a file, is refused (#1623).
    #[test]
    fn under_refuses_the_root_itself() {
        let f = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/data/transcript.rs");
        assert_eq!(under(&f, f.to_str().unwrap()), None);
    }

    /// #453: an AskUserQuestion is labelled by its first header; another tool's
    /// `questions` is not a field the label reads.
    #[test]
    fn an_ask_is_labelled_by_its_first_header_and_only_an_ask() {
        let qs = serde_json::json!({"questions": [{"question": "Merge?", "header": "Merge"}]});
        let label = |n: &str| tlabel(&serde_json::json!({"name": n, "input": qs}));
        assert_eq!(
            (label("AskUserQuestion"), label("Other")),
            ("AskUserQuestion: Merge".into(), "Other".into())
        );
    }

    /// #453, #1504: rows are [questions, row text]; `None` where no question is asked
    /// or the first one's text is blank.
    #[test]
    fn question_reads_the_first_question_and_counts_the_rest() {
        let q = |text: &str| serde_json::json!({"question": text, "header": "H", "options": [], "multiSelect": false});
        let rows = [
            (serde_json::json!([q("a?")]), Some("a?")),
            (serde_json::json!([q("a?"), q("b?")]), Some("Q1 of 2: a?")),
            (serde_json::json!([q(" \n\u{2066}b\u{7}?\nc")]), Some("b?")),
            (serde_json::json!([q(" \t\n")]), None),
            (serde_json::json!([]), None),
        ];
        for (qs, want) in rows {
            let a = model::parse("u", &serde_json::json!({"questions": qs})).unwrap();
            assert_eq!(question(&a).as_deref(), want, "{qs}");
        }
    }

    /// #500: `<root>/<project>/<sid>.jsonl`, written; its path.
    fn put(root: &Path, project: &str, sid: &str) -> PathBuf {
        std::fs::create_dir_all(root.join(project)).unwrap();
        let p = root.join(project).join(format!("{sid}.jsonl"));
        std::fs::write(&p, "{}").unwrap();
        std::fs::canonicalize(&p).unwrap()
    }

    /// #500: the option outranks the cwd's slug, which outranks the glob; an option
    /// outside the tree never counts; a session id that is a path finds nothing.
    #[test]
    fn find_takes_the_option_then_the_slug_then_the_glob() {
        let (root, t) = tree();
        let roots = [root.clone()];
        let opt = put(&root, "-x", "s1");
        let slugged = put(&root, "-w", "s1");
        put(&root, "-a", "s1");
        let o = opt.display().to_string();
        assert_eq!(find(&roots, &o, "s1", "/w", None), Some(opt), "the option");
        assert_eq!(find(&roots, "", "s1", "/w", None).as_deref(), Some(slugged.as_path()), "the slug");
        let out = t.0.join("out.jsonl").display().to_string();
        assert_eq!(find(&roots, &out, "s1", "/w", None).as_deref(), Some(slugged.as_path()), "outside");
        let first = std::fs::canonicalize(root.join("-a/s1.jsonl")).unwrap();
        let found = find(&roots, "", "s1", "/elsewhere", None).map(|p| std::fs::canonicalize(p).unwrap());
        assert_eq!(found, Some(first), "the glob, sorted: -a before -w and -x");
        // `../s1` would climb out of a project dir to this file
        std::fs::write(root.join("s1.jsonl"), "{}").unwrap();
        assert_eq!(find(&roots, "", "../s1", "/w", None), None, "a path for an id");
    }

    /// #1601: with a second root, an account's, each step reads the roots in order: an option
    /// under either is taken, a slug in the first wins over one in the second and both over the
    /// glob, the glob reads the second, and a file under neither is still refused.
    #[test]
    fn find_reads_each_root_in_order() {
        let (one, t) = tree();
        let two = t.0.join("two");
        let roots = [one.clone(), two.clone()];
        // the option is a file no later step would find for this session id
        let opt = put(&two, "-x", "s0");
        assert_eq!(find(&roots, &opt.display().to_string(), "s1", "/w", None), Some(opt), "the option");
        // a glob in two would take -a first
        put(&two, "-a", "s1");
        let second = put(&two, "-w", "s1");
        assert_eq!(
            find(&roots, "", "s1", "/w", None).as_deref(),
            Some(second.as_path()),
            "the slug in two"
        );
        let first = put(&one, "-w", "s1");
        assert_eq!(
            find(&roots, "", "s1", "/w", None).as_deref(),
            Some(first.as_path()),
            "one's slug first"
        );
        let glob = put(&two, "-a", "s5");
        let real = |p: Option<PathBuf>| p.map(|p| std::fs::canonicalize(p).unwrap());
        assert_eq!(real(find(&roots, "", "s5", "/w", None)), Some(glob), "the glob in two");
        let out = t.0.join("out.jsonl").display().to_string();
        assert_eq!(find(&roots, &out, "s9", "/w", None), None, "under neither");
    }

    /// #500: the board's memory of the glob: a found file is kept until it is gone,
    /// then the glob runs again; a miss is kept until GLOB_MISS_TTL has passed on the
    /// clock the test steps, never longer.
    #[test]
    fn the_glob_keeps_a_find_until_it_is_gone_and_a_miss_for_its_ttl() {
        let (root, _t) = tree();
        let roots = [root.clone()];
        let t0 = std::time::Instant::now();
        let at = |s: u64| Some(t0 + std::time::Duration::from_secs(s));
        let real = |p: Option<PathBuf>| p.map(|p| std::fs::canonicalize(p).unwrap());
        let a = put(&root, "-a", "s2");
        assert_eq!(real(find(&roots, "", "s2", "/x", at(0))), Some(a.clone()));
        std::fs::remove_file(&a).unwrap();
        let b = put(&root, "-b", "s2");
        assert_eq!(
            real(find(&roots, "", "s2", "/x", at(0))),
            Some(b),
            "a gone find is looked for again"
        );
        assert_eq!(find(&roots, "", "s3", "/x", at(0)), None);
        put(&root, "-a", "s3");
        assert_eq!(find(&roots, "", "s3", "/x", at(9)), None, "the miss is kept inside its ttl");
        assert!(find(&roots, "", "s3", "/x", at(10)).is_some(), "and looked for again after it");
        assert_eq!(find(&roots, "", "s4", "/x", None), None);
        put(&root, "-a", "s4");
        assert!(find(&roots, "", "s4", "/x", None).is_some(), "an uncached look keeps no miss");
    }

    /// #519 review: the memory is bounded: past GLOBBED_MAX sessions, misses past
    /// their ttl are dropped; a find whose file is there is kept.
    #[test]
    fn the_glob_memory_drops_stale_misses_past_its_bound() {
        let (root, _t) = tree();
        let roots = [root.clone()];
        let t0 = std::time::Instant::now();
        put(&root, "-k", "keep");
        assert!(find(&roots, "", "keep", "/x", Some(t0)).is_some());
        (0..GLOBBED_MAX).for_each(|i| assert!(find(&roots, "", &format!("m{i}"), "/x", Some(t0)).is_none()));
        assert!(find(&roots, "", "last", "/x", Some(t0 + GLOB_MISS_TTL)).is_none());
        let (n, keep) = GLOBBED.with(|c| (c.borrow().len(), c.borrow().contains_key("keep")));
        assert_eq!((n, keep), (2, true), "the stale misses went, the live find and the new miss stayed");
    }

    /// #477: one rule for "the human typed a prompt", shared by the board's fold
    /// and the info screen. Rows: [name, row, the prompt it counts as or None].
    #[test]
    fn typed_prompt_is_one_rule_for_the_board_and_info() {
        let user = |c: Value| serde_json::json!({"type": "user", "message": {"content": c}});
        let text = |t: &str| serde_json::json!({"type": "text", "text": t});
        let image = serde_json::json!({"type": "image", "source": {"type": "base64", "data": "AA=="}});
        let meta = serde_json::json!({"type": "user", "isMeta": true, "message": {"content": "Caveat: generated"}});
        let res = serde_json::json!({"type": "tool_result", "tool_use_id": "t1", "content": "ok"});
        // #351: the summary Claude Code writes after /compact, as a user row
        let compact = |on: bool, t: &str| {
            let msg = serde_json::json!({"role": "user", "content": t});
            serde_json::json!({"type": "user", "isCompactSummary": on, "message": msg})
        };
        let rows: [(&str, Value, Option<&str>); 28] = [
            ("a string prompt", user("fix the build\nsecond line".into()), Some("fix the build")),
            (
                "an image prompt",
                user(serde_json::json!([image.clone(), text("what is this?")])),
                Some("what is this?"),
            ),
            ("the interrupt string", user("[Request interrupted by user]".into()), None),
            (
                "the interrupt array",
                user(serde_json::json!([text("[Request interrupted by user for tool use]")])),
                None,
            ),
            (
                "an interrupt beside text",
                user(serde_json::json!([text("[Request interrupted by user]"), text("x")])),
                None,
            ),
            ("a tool_result", user(serde_json::json!([res.clone()])), None),
            (
                "a tool_result beside text",
                user(serde_json::json!([res, text("and a note")])),
                None,
            ),
            ("an isMeta string", meta, None),
            (
                "a task notification",
                user("<task-notification>done</task-notification>".into()),
                None,
            ),
            (
                "a harness text block",
                user(serde_json::json!([text("<command-name>/clear</command-name>")])),
                None,
            ),
            (
                "a paste alone",
                user("<pasted_content>long</pasted_content>".into()),
                Some("[pasted text]"),
            ),
            (
                "a paste, then typed words",
                user("<pasted_content>long\nlines</pasted_content>\n\nplease fix this\nmore".into()),
                Some("please fix this"),
            ),
            (
                "typed words, then a paste on its own line",
                user("look:\n<pasted_content>x</pasted_content>".into()),
                Some("look:"),
            ),
            ("an unclosed paste", user("\n <pasted_content x>".into()), Some("[pasted text]")),
            (
                "a harness row quoting a paste: bash-stdout",
                user("<bash-stdout>grep: a.jsonl: <pasted_content>x</bash-stdout>".into()),
                None,
            ),
            (
                "a harness row quoting a paste: task-notification",
                user("<task-notification>agent said <pasted_content>x</pasted_content></task-notification>".into()),
                None,
            ),
            (
                "a harness block quoting a paste",
                user(serde_json::json!([text("<command-name>/x</command-name> <pasted_content>y")])),
                None,
            ),
            (
                "a harness block quoting a paste, then typed text",
                user(serde_json::json!([
                    text("<bash-stdout>a <pasted_content>y</bash-stdout>"),
                    text("and now?")
                ])),
                Some("and now?"),
            ),
            (
                "a harness row with a line-start paste inside it",
                user(
                    "<task-notification>\n<result>agent said\n<pasted_content>y</pasted_content>\ndone</result>\n</task-notification>"
                        .into(),
                ),
                None,
            ),
            (
                "a harness block with a line-start paste inside it",
                user(serde_json::json!([text(
                    "<bash-stdout>out\n<pasted_content>y</pasted_content>\n</bash-stdout>"
                )])),
                None,
            ),
            (
                "a typed mention of the tag",
                user("why is <pasted_content> in the log? and after".into()),
                Some("why is <pasted_content> in the log? and after"),
            ),
            ("an empty prompt", user(" \n ".into()), None),
            (
                "a message from another session",
                user("Another Claude session sent a message:\n<message>hi</message>".into()),
                None,
            ),
            (
                "the usage limit reset",
                user("Your claude.ai usage limit has reset. Continue the task you were doing.".into()),
                None,
            ),
            (
                "a prompt that quotes the header",
                user("why does Another Claude session sent... show?".into()),
                Some("why does Another Claude session sent... show?"),
            ),
            (
                "an assistant row",
                serde_json::json!({"type": "assistant", "message": {"content": "hi"}}),
                None,
            ),
            (
                "a compact summary",
                compact(true, "This session is being continued from a previous one."),
                None,
            ),
            ("isCompactSummary false", compact(false, "go on"), Some("go on")),
        ];
        for (name, row, want) in rows {
            assert_eq!(typed_prompt(&row).as_deref(), want, "{name}");
        }
    }

    #[test]
    fn a_label_never_ends_in_a_colon() {
        for l in CASES.lines() {
            let c: Value = serde_json::from_str(l).unwrap();
            let it = serde_json::json!({"name": c[0], "input": c[1]});
            assert!(!tlabel(&it).trim_end().ends_with(':'), "{l}");
        }
    }

    /// #1565: a queued task notification names its task and status, in the shape measured on
    /// Claude Code 2.1.358 (hand-made lines), another tag between them too. A dequeue or a removal,
    /// content that is no notification or no string, and a line that is no JSON name nothing, and a
    /// status after the header, a monitor event's text, names none (m2, m3, m4).
    #[test]
    fn a_queued_task_notification_names_its_task_and_status_and_nothing_else_does() {
        let note = |op: &str, id: &str, status: &str| {
            let content = format!(
                "<task-notification>\n<task-id>{id}</task-id>\n<status>{status}</status>\n<summary>s</summary>\n</task-notification>"
            );
            serde_json::json!({"type": "queue-operation", "operation": op, "timestamp": "t", "content": content}).to_string()
        };
        let raw = |content: &str| serde_json::json!({"type": "queue-operation", "operation": "enqueue", "content": content}).to_string();
        let tail = [
            note("enqueue", "b1", "killed"),
            note("enqueue", "b2", "completed"),
            note("dequeue", "b3", "killed"),
            note("remove", "b4", "killed"),
            note("enqueue", "m1", "killed"),
            raw("<task-notification>\n<task-id>b10</task-id>\n<output-file>/o</output-file>\n<status>killed</status>\n</task-notification>"),
            raw("<task-notification>\n<task-id>m2</task-id>\n<summary>Monitor event</summary>\n<status>killed</status>\n</task-notification>"),
            raw("<task-notification>\n<task-id>m3</task-id>\n<event>out <status>killed</status></event>\n</task-notification>"),
            raw("<task-notification>\n<task-id>m4</task-id>\nout <status>killed</status>\n</task-notification>"),
            r#"{"type":"queue-operation","operation":"enqueue","content":"<status>killed</status><task-id>b5</task-id>"}"#.into(),
            r#"{"type":"queue-operation","operation":"enqueue","content":["<task-notification><task-id>b6</task-id><status>killed</status>"]}"#.into(),
            r#"{"type":"user","operation":"enqueue","content":"<task-notification><task-id>b7</task-id><status>killed</status>"}"#.into(),
            "<task-notification><task-id>b8</task-id><status>killed</status>".into(),
            r#"{"type":"queue-operation","operation":"enqueue","content":"<task-notification><task-id>b9</task-id><status>killed"#.into(),
        ]
        .join("\n");
        let want = [("b1", "killed"), ("b2", "completed"), ("m1", "killed"), ("b10", "killed")];
        assert_eq!(task_notes_in(&tail), want.map(|(i, s)| (i.to_string(), s.to_string())));
        assert_eq!(task_notes_in(""), Vec::<(String, String)>::new());
    }

    /// #1565: [`task_notes`] reads a transcript once it stood unwritten for [`QUIET`], and none
    /// while it is fresh, here a minute ahead so no slow run ages it past the wait. A file whose
    /// time and size are the last read's is not read again: that read's tasks stand. Another time
    /// or another size is read, and a write since starts the wait over.
    #[test]
    fn task_notes_wait_for_a_quiet_file_and_skip_an_unchanged_one() {
        let (root, _t) = tree();
        let f = root.join("-p/a.jsonl");
        let line = r#"{"type":"queue-operation","operation":"enqueue","content":"<task-notification><task-id>b1</task-id><status>killed</status></task-notification>"}"#;
        let now = SystemTime::now();
        let min = |n: u64| std::time::Duration::from_secs(60 * n);
        let stamp = |lines: usize, at: SystemTime| {
            std::fs::write(&f, format!("{line}\n").repeat(lines)).unwrap();
            std::fs::File::options().write(true).open(&f).unwrap().set_modified(at).unwrap();
        };
        let (roots, opt) = ([root.clone()], f.to_str().expect("a UTF-8 path"));
        let read = |last: Option<&Notes>| task_notes(&roots, opt, last).map(|n| n.tasks.len());
        stamp(1, now + min(1));
        assert_eq!(task_notes(&roots, opt, None), None, "written within the wait");
        stamp(1, now - min(2));
        let n = task_notes(&roots, opt, None).expect("read past the wait");
        assert_eq!(n.tasks, [("b1".to_string(), "killed".to_string())]);
        let last = Notes { tasks: Vec::new(), ..n };
        let again = task_notes(&roots, opt, Some(&last));
        assert_eq!(again, Some(last.clone()), "unchanged: not read again");
        stamp(1, now - min(3));
        assert_eq!(read(Some(&last)), Some(1), "the same size at another time");
        stamp(2, now - min(2));
        assert_eq!(read(Some(&last)), Some(2), "another size at the same time");
        stamp(2, now + min(1));
        assert_eq!(read(Some(&last)), None, "written again: the wait starts over");
    }
}
