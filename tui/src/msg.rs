//! `cockpit-tui msg send|read|who` (#1575, epic #1573): one agent session's message to another,
//! kept in a private store under XDG state, and the sessions that can receive one.
//! docs/states-and-hooks.md, "Messages between sessions".
use crate::data::PaneDir;
use crate::data::gitsafe::Said;
use crate::store::{FILE_MAX, create_file, xdg_dir};
use serde_json::{Value, json};
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const USAGE: &str = "usage: cockpit-tui msg send --session <id> <to> <summary-file> <body-file>
       cockpit-tui msg read --session <id> <msg_id>
       cockpit-tui msg who";
/// The summary line's bytes, its newline not counted.
const SUMMARY_MAX: usize = 200;
/// What a send reads of the summary file: a line at the most, its newline, and one byte more
/// to tell a longer file. SUMMARY_MAX + 2, written out so it stays a constant.
const SUMMARY_READ: u64 = 202;
/// The calling pane's id and session in one display-message: a pane that is not there
/// answers with no id, or with another one.
const PANE_FMT: &str = "#{pane_id}\u{1f}#{@cockpit_session}";
/// The read of a folder's branch: a detached HEAD exits 1 and says nothing.
const BRANCH: [&str; 4] = ["symbolic-ref", "--quiet", "--short", "HEAD"];
/// What who prints in place of a branch. A ref name holds no space (git check-ref-format), so
/// no branch reads as one of these.
const DETACHED: &str = "(no branch)";
const NO_REPO: &str = "(no repo)";
const NO_FOLDER: &str = "(no folder)";
/// git's words, in C, for a folder in no repository.
const NOT_A_REPO: &str = "fatal: not a git repository";

/// What a command reads from outside. [`main`] hands it the real ones, a test its own.
trait World {
    fn var(&self, name: &str) -> Option<String>;
    fn tmux(&self, args: &[&str]) -> Option<String>;
    /// Every pane's id, session and work folder off one list-panes; `None` when tmux failed.
    fn panes(&self) -> Option<Vec<PaneDir>>;
    /// git `args` in `dir`, with git's own words when it fails.
    fn git(&self, dir: &str, args: &[&str]) -> Said;
    fn now(&self) -> SystemTime;
    fn random(&self) -> io::Result<[u8; 16]>;
    /// This program's own path, which a send's fetch line names (#1583).
    fn exe(&self) -> io::Result<PathBuf>;
    /// Whether `path` is a file, or why it cannot be looked at: the path of a board replaced
    /// while it ran names no file (#1583, #1677).
    fn is_file(&self, path: &Path) -> io::Result<bool>;
}

struct Os;

impl World for Os {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn tmux(&self, args: &[&str]) -> Option<String> {
        crate::data::tmux(args)
    }

    fn panes(&self) -> Option<Vec<PaneDir>> {
        crate::data::pane_dirs()
    }

    fn git(&self, dir: &str, args: &[&str]) -> Said {
        crate::data::gitsafe::git_said(dir, args)
    }

    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn random(&self) -> io::Result<[u8; 16]> {
        let mut b = [0; 16];
        File::open("/dev/urandom")?.read_exact(&mut b)?;
        Ok(b)
    }

    fn exe(&self) -> io::Result<PathBuf> {
        std::env::current_exe()
    }

    fn is_file(&self, path: &Path) -> io::Result<bool> {
        std::fs::metadata(path).map(|m| m.is_file())
    }
}

#[derive(Debug, PartialEq)]
enum Fail {
    Usage,
    Refused(String),
}

impl From<String> for Fail {
    fn from(why: String) -> Fail {
        Fail::Refused(why)
    }
}

#[derive(Debug, PartialEq)]
enum Cmd {
    Send {
        session: String,
        to: String,
        summary: PathBuf,
        body: PathBuf,
    },
    Read {
        session: String,
        id: String,
    },
    Who,
}

/// `cockpit-tui msg ...`: exit 0 done, 1 refused with one line on stderr, 2 usage.
pub fn main(args: &[String]) -> i32 {
    let done = run(args, &Os, &mut io::stdout().lock());
    exit_code(done, &mut io::stderr().lock())
}

/// The exit code, and on `err` the line that says why. A stderr that cannot take the
/// line leaves the code to say it.
fn exit_code(done: Result<(), Fail>, err: &mut dyn Write) -> i32 {
    let (code, line) = match done {
        Ok(()) => return 0,
        Err(Fail::Usage) => (2, USAGE.to_string()),
        Err(Fail::Refused(why)) => (1, format!("cockpit-tui: msg: {why}")),
    };
    let _ = writeln!(err, "{line}");
    code
}

fn parse(args: &[String]) -> Result<Cmd, Fail> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a[..] {
        ["send", "--session", session, to, summary, body] => Ok(Cmd::Send {
            session: session.into(),
            to: to.into(),
            summary: summary.into(),
            body: body.into(),
        }),
        ["read", "--session", session, id] => Ok(Cmd::Read {
            session: session.into(),
            id: id.into(),
        }),
        ["who"] => Ok(Cmd::Who),
        _ => Err(Fail::Usage),
    }
}

fn run(args: &[String], w: &dyn World, out: &mut dyn Write) -> Result<(), Fail> {
    match parse(args)? {
        Cmd::Send {
            session,
            to,
            summary,
            body,
        } => {
            let me = caller(w, &session)?;
            let (id, lines) = send(w, &me, &to, &summary, &body)?;
            let said = out.write_all(lines.as_bytes()).and_then(|()| out.flush());
            said.map_err(|e| format!("message {id} is stored, but its three lines could not be printed: {e}"))?;
        }
        Cmd::Read { session, id } => {
            let me = caller(w, &session)?;
            read(w, &me, &id, out)?;
        }
        Cmd::Who => who(w, out)?,
    }
    Ok(())
}

/// The sessions that can receive: a [`who_line`] for each pane that publishes a session, all
/// off one list of the panes, in its order. The list is written once every line is known, so a
/// refusal before that write prints none of it.
fn who(w: &dyn World, out: &mut dyn Write) -> Result<(), String> {
    let pane = in_pane(w.var("TMUX").as_deref(), w.var("TMUX_PANE").as_deref())?;
    let panes = w.panes();
    let panes = panes.ok_or_else(|| "cannot list the panes of this tmux server: tmux failed".to_string())?;
    if !panes.iter().any(|p| p.id == pane) {
        return Err(format!("pane {pane} is not a pane of this tmux server"));
    }
    let mut list = String::new();
    for p in &panes {
        let Some(sid) = sid_hex(&p.session) else { continue };
        // git -C runs only in a folder: an empty one would read the cwd's repo
        let branch = if crate::data::workdir::holds(&p.dir) {
            branch_of(&p.dir, w.git(&p.dir, &BRANCH))?
        } else {
            NO_FOLDER.to_string()
        };
        list.push_str(&who_line(&sid, &branch, &p.dir));
    }
    let said = out.write_all(list.as_bytes()).and_then(|()| out.flush());
    said.map_err(|e| format!("cannot print the list: {e}"))
}

/// The branch `dir` is on, from git's answer to [`BRANCH`]. The exit code decides, so a trace
/// variable that writes on stderr changes no answer. git-symbolic-ref(1) says of --quiet: "Do not
/// issue an error message if the `<name>` is not a symbolic ref but a detached HEAD; instead exit
/// with non-zero status silently". That status is 1 (builtin/symbolic-ref.c, and
/// gitsafe's git_said test on real git), and git's fatal errors exit 128. So exit 1 is
/// [`DETACHED`], and exit 128 with a line that opens with [`NOT_A_REPO`] is [`NO_REPO`]. Any
/// other failure is a refusal with git's first line, or with its exit code when that line is empty.
fn branch_of(dir: &str, said: Said) -> Result<String, String> {
    let why = match said {
        Ok(out) => return Ok(out.strip_suffix('\n').unwrap_or(&out).to_string()),
        Err((Some(1), _)) => return Ok(DETACHED.into()),
        Err((Some(128), err)) if err.lines().any(|l| l.starts_with(NOT_A_REPO)) => return Ok(NO_REPO.into()),
        Err((Some(code), err)) => {
            let first = err.lines().next().filter(|l| !l.is_empty());
            first.map_or_else(|| format!("git exited {code}"), str::to_string)
        }
        Err((None, why)) => why,
    };
    let clean = crate::pick::clean;
    Err(format!("cannot read the branch of {}: {}", clean(dir), clean(&why)))
}

/// One line of who, `<session>\t<branch>\t<folder>`. [`crate::pick::clean`] makes a tab in a
/// field a space and drops a newline, a control or a bidi character, so no field can start
/// another field or another line.
fn who_line(sid: &str, branch: &str, dir: &str) -> String {
    let clean = crate::pick::clean;
    format!("{}\t{}\t{}\n", clean(sid), clean(branch), clean(dir))
}

/// The calling session (epic #1573, D9): the session the pane `$TMUX_PANE` publishes, which
/// `given` must be.
fn caller(w: &dyn World, given: &str) -> Result<String, String> {
    let pane = in_pane(w.var("TMUX").as_deref(), w.var("TMUX_PANE").as_deref())?;
    let answer = w.tmux(&["display-message", "-p", "-t", &pane, PANE_FMT]);
    let me = session_of(&pane, answer.as_deref())?;
    if given != me {
        return Err(format!("--session is not the session of pane {pane}"));
    }
    Ok(me)
}

/// The pane a run is in: `$TMUX` names its server, `$TMUX_PANE` the pane.
fn in_pane(tmux: Option<&str>, pane: Option<&str>) -> Result<String, String> {
    match (tmux, pane) {
        (Some(t), Some(p)) if !t.is_empty() && crate::panel::is_pane(p) => Ok(p.to_string()),
        _ => Err("not in a tmux pane: TMUX must be set and TMUX_PANE must be %N".into()),
    }
}

/// The session `pane` publishes, from tmux's answer to [`PANE_FMT`]. `None` is a tmux that
/// failed, which is a refusal of its own, never "no session".
fn session_of(pane: &str, answer: Option<&str>) -> Result<String, String> {
    let a = answer.ok_or_else(|| format!("cannot read pane {pane}: tmux failed"))?;
    let a = a.strip_suffix('\n').unwrap_or(a);
    let (id, value) = a.split_once('\u{1f}').unwrap_or((a, ""));
    if id != pane {
        return Err(format!("pane {pane} is not a pane of this tmux server"));
    }
    sid_hex(value).ok_or_else(|| format!("pane {pane} publishes no session in @cockpit_session"))
}

/// A session id as every contract id is written: the one form the hooks save
/// ([`crate::board::is_session_id`], #1589), its dashes dropped. `None` for any other value.
fn sid_hex(id: &str) -> Option<String> {
    crate::board::is_session_id(id).then(|| id.replace('-', ""))
}

/// An id as the contracts write one: 16 to 64 lowercase hex (contracts/README.md).
fn is_id(s: &str) -> bool {
    (16..=64).contains(&s.len()) && crate::panel::changes::is_hex(s)
}

/// Whether a pane of `list`, one `@cockpit_session` a line, publishes `to`.
fn publishes(list: &str, to: &str) -> bool {
    list.split('\n').filter_map(sid_hex).any(|s| s == to)
}

/// `tmux-cockpit` in the state folder, by the one XDG rule ([`xdg_dir`], #1508).
fn state_root(state: Option<&str>, home: Option<&str>) -> Result<PathBuf, String> {
    let base = xdg_dir(state, home, ".local/state");
    base.map(|b| b.join("tmux-cockpit"))
        .ok_or_else(|| "no state folder: neither XDG_STATE_HOME nor HOME is an absolute path".to_string())
}

/// One message from `me` to `to`: its msg_id, and the [`sent_lines`] to print. Every check that
/// needs no folder runs first, so a send refused by one makes none. This program's path is one of
/// them, so a send that could not print its fetch line stores nothing (#1583).
fn send(w: &dyn World, me: &str, to: &str, summary: &Path, body: &Path) -> Result<(String, String), String> {
    let list = w.tmux(&["list-panes", "-a", "-F", "#{@cockpit_session}"]);
    let list = list.ok_or_else(|| "cannot list the panes of this tmux server: tmux failed".to_string())?;
    if !publishes(&list, to) {
        return Err("no pane of this tmux server publishes the session given as <to>".into());
    }
    let line = summary_line(&read_given(summary, "summary", SUMMARY_READ)?)?;
    let body = read_given(body, "body", u64::MAX)?;
    let exe = exe_word(w)?;
    let id = msg_id(w.random().map_err(|e| format!("cannot read 16 random bytes: {e}"))?);
    let since = w
        .now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "the clock reads before 1970".to_string())?;
    let ts = crate::panel::changes::utc(since.as_secs());
    let root = state_root(w.var("XDG_STATE_HOME").as_deref(), w.var("HOME").as_deref())?;
    let txt = format!("{line}\n");
    store(
        &root,
        to,
        &id,
        [txt.as_bytes(), body.as_slice(), envelope(&id, me, to, &ts).as_bytes()],
    )?;
    let lines = sent_lines(&id, &line, &exe, to);
    Ok((id, lines))
}

/// A file the caller names, at most `cap` bytes of it. A link is followed: the file is the
/// caller's own. O_NONBLOCK opens a FIFO at once, and it is refused as no regular file.
fn read_given(path: &Path, what: &str, cap: u64) -> Result<Vec<u8>, String> {
    let at = |e: io::Error| format!("cannot read the {what} file {}: {e}", shown(path));
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(at)?;
    if !f.metadata().map_err(at)?.is_file() {
        return Err(format!("the {what} file {} is not a regular file", shown(path)));
    }
    let mut b = Vec::new();
    f.take(cap).read_to_end(&mut b).map_err(at)?;
    Ok(b)
}

/// The summary: one line of UTF-8, a final newline allowed, not empty, at most
/// [`SUMMARY_MAX`] bytes, and nothing [`unfit`] refuses: no tab, control or bidi character, and
/// no backtick.
fn summary_line(b: &[u8]) -> Result<String, String> {
    let b = b.strip_suffix(b"\n").unwrap_or(b);
    if b.is_empty() {
        return Err("the summary is empty".into());
    }
    if b.len() > SUMMARY_MAX {
        return Err(format!("the summary is over {SUMMARY_MAX} bytes"));
    }
    let s = std::str::from_utf8(b).map_err(|_| "the summary is not UTF-8".to_string())?;
    if let Some(why) = unfit(s) {
        return Err(format!("the summary {why}"));
    }
    Ok(s.to_string())
}

/// Why `s` cannot stand in the notice line a receiver is woken with (#1583), or `None`. A
/// character [`crate::pick::clean`] would change (a tab, a control or a bidi character) makes it no
/// one line of plain text, and so does U+2028 or U+2029, the line and paragraph separators, which
/// clean keeps and text tools split at (#1677). The notice keeps backticks for the command it names.
fn unfit(s: &str) -> Option<&'static str> {
    if crate::pick::clean(s) != s || s.contains(['\u{2028}', '\u{2029}']) {
        Some("is not one line of plain text")
    } else if s.contains('`') {
        Some("holds a backtick")
    } else {
        None
    }
}

/// `s` as one word for a shell, by the rule of `shq` in scripts/lib/fmt.sh (#1189): in single
/// quotes, each `'` and each `\` outside them as `\'` and `\\`. dash, bash and zsh read every byte
/// inside '...' as it is, and fish reads `\'` and `\\` there, so neither is left inside. The binary
/// cannot call a bash function, so this is that rule in Rust (#1583, #1677). The crate's one shell
/// quote: a caller that needs one uses this.
fn sh_quote(s: &str) -> String {
    let mut word = String::from("'");
    for c in s.chars() {
        if c == '\'' || c == '\\' {
            word.push_str("'\\");
            word.push(c);
            word.push('\'');
        } else {
            word.push(c);
        }
    }
    word.push('\'');
    word
}

/// This program's path as one shell word, for the fetch line (#1583). It must be UTF-8, pass
/// [`unfit`] and be a file that can be looked at now. Linux names a binary replaced or removed while
/// it runs `<path> (deleted)`, which names no file, and the refusal names the error (#1677).
fn exe_word(w: &dyn World) -> Result<String, String> {
    let exe = w.exe().map_err(|e| format!("cannot read the path of this program: {e}"))?;
    let path = exe.to_str().ok_or_else(|| "the path of this program is not UTF-8".to_string())?;
    if let Some(why) = unfit(path) {
        return Err(format!("the path of this program {} {why}", shown(&exe)));
    }
    let replaced = "as when cockpit-tui was replaced while this send ran";
    match w.is_file(&exe) {
        Ok(true) => Ok(sh_quote(path)),
        Ok(false) => Err(format!("the path of this program {} is not a file", shown(&exe))),
        Err(e) => Err(format!("cannot stat the path of this program {}: {e}, {replaced}", shown(&exe))),
    }
}

/// What a send prints once the message is stored (#1583): the msg_id, the summary as stored, and
/// the command that prints the body for the receiver, `exe` being this program's path as one shell
/// word ([`exe_word`]).
fn sent_lines(id: &str, summary: &str, exe: &str, to: &str) -> String {
    format!("{id}\n{summary}\n{exe} msg read --session {to} {id}\n")
}

/// 16 random bytes as 32 lowercase hex.
fn msg_id(r: [u8; 16]) -> String {
    r.iter().map(|b| format!("{b:02x}")).collect()
}

/// The envelope, one line of contracts/agent-message.schema.json version 2: ids and refs
/// only. A message starts its own chain, so its correlation_id is its msg_id.
fn envelope(id: &str, from: &str, to: &str, ts: &str) -> String {
    let v = json!({
        "schema_version": 2,
        "msg_id": id,
        "from": from,
        "to": to,
        "subject": format!("msg.{from}.{to}"),
        "timestamp": ts,
        "correlation_id": id,
        "payload": { "body_ref": format!("{id}.md"), "summary_ref": format!("{id}.txt") }
    });
    format!("{v}\n")
}

/// The summary and the body as refs, then the envelope, so an envelope is linked only once its
/// refs are in place. A refusal takes back the files this call linked, and only those, and its
/// line names a file it could not take back.
fn store(root: &Path, to: &str, id: &str, [txt, md, json]: [&[u8]; 3]) -> Result<(), String> {
    let made = DirBuilder::new().recursive(true).mode(0o700).create(root);
    made.map_err(|e| format!("cannot make {}: {e}", shown(root)))?;
    let (refs, msg) = (root.join("refs"), root.join("msg"));
    let inbox = msg.join(to);
    let me = euid();
    for dir in [&refs, &msg, &inbox] {
        own_dir(dir, me)?;
    }
    let files = [
        (&refs, format!("{id}.txt"), txt),
        (&refs, format!("{id}.md"), md),
        (&inbox, format!("{id}.json"), json),
    ];
    let mut linked = Vec::new();
    for (dir, name, bytes) in files {
        let why = match put(dir, &name, bytes) {
            Ok(true) => {
                linked.push(dir.join(name));
                continue;
            }
            Ok(false) => format!("msg_id {id} is already stored"),
            Err(why) => why,
        };
        return Err(take_back(why, &linked));
    }
    Ok(())
}

/// `bytes` as the new file `dir/name`, through `.<name>.<pid>.new` beside it. `Ok(false)` when
/// the name is taken.
fn put(dir: &Path, name: &str, bytes: &[u8]) -> Result<bool, String> {
    let tmp = dir.join(format!(".{name}.{}.new", std::process::id()));
    create_file(dir, &tmp, &dir.join(name), bytes).map_err(|(p, e)| format!("cannot write {}: {e}", shown(&p)))
}

/// `why`, once each of `linked` is removed; a file that stays is named in the line.
fn take_back(why: String, linked: &[PathBuf]) -> String {
    linked.iter().fold(why, |why, p| match std::fs::remove_file(p) {
        Ok(()) => why,
        Err(e) => format!("{why}; {} stays: {e}", shown(p)),
    })
}

/// A path as a refusal line shows it: [`crate::pick::clean`] drops a newline, a control or a
/// bidi character, so the line stays one line.
fn shown(p: &Path) -> String {
    crate::pick::clean(&p.display().to_string())
}

/// The user this runs as, who owns every folder of the store.
fn euid() -> u32 {
    // SAFETY: geteuid takes no argument and cannot fail.
    unsafe { libc::geteuid() }
}

/// A folder of the store, made 0700 when missing, then held to the rule of [`present_dir`].
fn own_dir(dir: &Path, me: u32) -> Result<(), String> {
    match DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
            return Err(format!("cannot make {}: {e}", shown(dir)));
        }
        _ => {}
    }
    if present_dir(dir, me)? {
        Ok(())
    } else {
        Err(format!("cannot make {}: it was removed as it was made", shown(dir)))
    }
}

/// Whether the folder `dir` of the store is there. One that is there must be a folder of user
/// `me`, not a link, with no group or other bits, or it is a refusal. A read checks its
/// folders so and makes none of them.
fn present_dir(dir: &Path, me: u32) -> Result<bool, String> {
    let m = match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        m => m.map_err(|e| format!("cannot read {}: {e}", shown(dir)))?,
    };
    match flaw(m.file_type().is_symlink(), m.is_dir(), m.uid(), m.mode(), me) {
        Some(why) => Err(format!("{} is not a private folder: it {why}", shown(dir))),
        None => Ok(true),
    }
}

/// Why a folder of the store is no private folder of user `me`, or `None`.
fn flaw(link: bool, dir: bool, uid: u32, mode: u32, me: u32) -> Option<String> {
    if link {
        Some("is a symbolic link".into())
    } else if !dir {
        Some("is not a folder".into())
    } else if uid != me {
        Some(format!("belongs to uid {uid}"))
    } else if mode & 0o077 != 0 {
        Some(format!("has mode {:o}", mode & 0o777))
    } else {
        None
    }
}

/// The keys of an agent-message v2 envelope, each one required, and the payload's optional
/// ones. A key outside them is no v2: the schema closes both lists (contracts/README.md).
const KEYS: [&str; 8] = [
    "schema_version",
    "msg_id",
    "from",
    "to",
    "subject",
    "timestamp",
    "correlation_id",
    "payload",
];
const PAYLOAD_KEYS: [&str; 3] = ["intent_id", "body_ref", "summary_ref"];

/// Why a file of the store could not be read.
enum Bad {
    Missing,
    Link,
    NotFile,
    Io(io::Error),
}

/// A file of the store, at most `cap` bytes of it. The writer makes no link, so a link is
/// none of its files (O_NOFOLLOW), and O_NONBLOCK opens a FIFO at once, to be refused.
fn read_stored(path: &Path, cap: u64) -> Result<Vec<u8>, Bad> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => Bad::Missing,
            _ if e.raw_os_error() == Some(libc::ELOOP) => Bad::Link,
            _ => Bad::Io(e),
        })?;
    if !f.metadata().map_err(Bad::Io)?.is_file() {
        return Err(Bad::NotFile);
    }
    let mut b = Vec::new();
    f.take(cap).read_to_end(&mut b).map_err(Bad::Io)?;
    Ok(b)
}

/// The body of message `id` to `me` on `out`, every time, then its read marker once it is
/// printed.
fn read(w: &dyn World, me: &str, id: &str, out: &mut dyn Write) -> Result<(), String> {
    if !is_id(id) {
        return Err("the msg_id given is not 16 to 64 lowercase hex".into());
    }
    let root = state_root(w.var("XDG_STATE_HOME").as_deref(), w.var("HOME").as_deref())?;
    let (msg, refs) = (root.join("msg"), root.join("refs"));
    let inbox = msg.join(me);
    let uid = euid();
    for dir in [&msg, &inbox, &refs] {
        if !present_dir(dir, uid)? {
            return Err(format!("no message {id} for session {me}"));
        }
    }
    let text = read_stored(&inbox.join(format!("{id}.json")), FILE_MAX + 1).map_err(|bad| match bad {
        Bad::Missing => format!("no message {id} for session {me}"),
        Bad::Link => format!("message {id} is a symbolic link; envelopes are read only as files"),
        Bad::NotFile => format!("message {id} is not a regular file"),
        Bad::Io(e) => format!("cannot read message {id}: {e}"),
    })?;
    if text.len() as u64 > FILE_MAX {
        return Err(format!("message {id} is over {FILE_MAX} bytes"));
    }
    check_envelope(&text, id, me)?;
    let body = read_stored(&refs.join(format!("{id}.md")), u64::MAX).map_err(|bad| match bad {
        Bad::Missing => format!("message {id} has no body in refs/"),
        Bad::Link => format!("the body of message {id} is a symbolic link; refs are read only as files"),
        Bad::NotFile => format!("the body of message {id} is not a regular file"),
        Bad::Io(e) => format!("cannot read the body of message {id}: {e}"),
    })?;
    let said = out.write_all(&body).and_then(|()| out.flush());
    said.map_err(|e| format!("cannot print the body of message {id}: {e}"))?;
    mark(&inbox.join("read"), id).map_err(|why| format!("cannot mark message {id} read: {why}"))
}

/// `Ok` when `text`, stored as message `id` for `me`, is that message: an agent-message v2
/// with the keys [`KEYS`] and [`PAYLOAD_KEYS`] allow, `id` as its msg_id, `me` as its `to`,
/// and the body send writes for `id`. A key given twice counts once, with its last value, as
/// serde_json reads it. A value of another type is not the one asked for.
fn check_envelope(text: &[u8], id: &str, me: &str) -> Result<(), String> {
    let v: Value = serde_json::from_slice(text).unwrap_or_default();
    let only = |v: &Value, keys: &[&str]| v.as_object().is_some_and(|o| o.keys().all(|k| keys.contains(&k.as_str())));
    let v2 = v["schema_version"].as_u64() == Some(2)
        && v.as_object().is_some_and(|o| o.len() == KEYS.len())
        && only(&v, &KEYS)
        && only(&v["payload"], &PAYLOAD_KEYS);
    if !v2 {
        return Err(format!("message {id} is no agent-message v2"));
    }
    if v["msg_id"].as_str() != Some(id) {
        return Err(format!("message {id} holds an envelope whose msg_id is not {id}"));
    }
    if v["to"].as_str() != Some(me) {
        return Err(format!("message {id} is not addressed to session {me}"));
    }
    if v["payload"]["body_ref"].as_str() != Some(format!("{id}.md").as_str()) {
        return Err(format!("message {id} names no body of its own"));
    }
    Ok(())
}

/// The empty marker `dir/id`, made once: one there already is an earlier read's.
fn mark(dir: &Path, id: &str) -> Result<(), String> {
    own_dir(dir, euid())?;
    put(dir, id, b"").map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    /// Pane %1 publishes A, pane %2 publishes B.
    const UA: &str = "3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5d";
    const HA: &str = "3f2a9c0d1e4b4a678c9d0e1f2a3b4c5d";
    const UB: &str = "7a1b2c3d-4e5f-4061-8273-94a5b6c7d8e9";
    const HB: &str = "7a1b2c3d4e5f4061827394a5b6c7d8e9";
    const RAND: [u8; 16] = [
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
    ];
    const ID: &str = "00112233445566778899aabbccddeeff";
    /// The program's path the Fake answers (#1583).
    const EXE: &str = "/opt/cockpit/bin/cockpit-tui";
    /// 2026-11-28T08:07:05Z: 20785 days and 29225 seconds after the epoch.
    const NOW: u64 = 20_785 * 86_400 + 8 * 3600 + 7 * 60 + 5;
    const ENVELOPE: &str = concat!(
        r#"{"schema_version":2,"msg_id":"00112233445566778899aabbccddeeff","#,
        r#""from":"3f2a9c0d1e4b4a678c9d0e1f2a3b4c5d","to":"7a1b2c3d4e5f4061827394a5b6c7d8e9","#,
        r#""subject":"msg.3f2a9c0d1e4b4a678c9d0e1f2a3b4c5d.7a1b2c3d4e5f4061827394a5b6c7d8e9","#,
        r#""timestamp":"2026-11-28T08:07:05Z","correlation_id":"00112233445566778899aabbccddeeff","#,
        r#""payload":{"body_ref":"00112233445566778899aabbccddeeff.md","#,
        r#""summary_ref":"00112233445566778899aabbccddeeff.txt"}}"#,
        "\n"
    );

    /// A test's own folder under TMPDIR, removed when it drops.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new(name: &str) -> Tmp {
            let d = std::env::temp_dir().join(format!("cockpit-msg-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Tmp(d)
        }

        /// The store's root, tmux-cockpit under this test's XDG_STATE_HOME.
        fn root(&self) -> PathBuf {
            self.0.join("state/tmux-cockpit")
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl std::ops::Deref for Tmp {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    struct Fake {
        vars: Vec<(&'static str, String)>,
        /// display-message's answer, and list-panes'
        pane: Option<String>,
        list: Option<String>,
        /// pane_dirs' list, and git's answer for each folder (#1575)
        panes: Option<Vec<PaneDir>>,
        git: Vec<(String, Said)>,
        random: Option<[u8; 16]>,
        now: SystemTime,
        calls: RefCell<Vec<String>>,
        /// current_exe's answer, `None` for an error, and is_file's for that path, `Err` holding
        /// the error's words (#1583, #1677)
        exe: Option<PathBuf>,
        exe_file: Result<bool, &'static str>,
    }

    impl World for Fake {
        fn var(&self, name: &str) -> Option<String> {
            self.vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone())
        }

        fn tmux(&self, args: &[&str]) -> Option<String> {
            self.calls.borrow_mut().push(args.join(" "));
            match args.first() {
                Some(&"display-message") => self.pane.clone(),
                Some(&"list-panes") => self.list.clone(),
                _ => None,
            }
        }

        fn panes(&self) -> Option<Vec<PaneDir>> {
            self.calls.borrow_mut().push("panes".into());
            self.panes.clone()
        }

        fn git(&self, dir: &str, args: &[&str]) -> Said {
            self.calls.borrow_mut().push(format!("git {dir} {}", args.join(" ")));
            let answer = self.git.iter().find(|(d, _)| d == dir);
            answer.map_or_else(|| Err((None, "no answer".into())), |(_, said)| said.clone())
        }

        fn now(&self) -> SystemTime {
            self.now
        }

        fn random(&self) -> io::Result<[u8; 16]> {
            self.random.ok_or_else(|| io::Error::other("no entropy"))
        }

        fn exe(&self) -> io::Result<PathBuf> {
            self.exe.clone().ok_or_else(|| io::Error::other("no /proc"))
        }

        fn is_file(&self, _: &Path) -> io::Result<bool> {
            self.exe_file.map_err(io::Error::other)
        }
    }

    /// A run from pane %1, which publishes A, on a server that lists A and B.
    fn world(t: &Path) -> Fake {
        Fake {
            vars: vec![
                ("TMUX", "/s/default,1,0".into()),
                ("TMUX_PANE", "%1".into()),
                ("XDG_STATE_HOME", t.join("state").display().to_string()),
            ],
            pane: Some(format!("%1\u{1f}{UA}\n")),
            list: Some(format!("{UA}\n{UB}\n\n")),
            panes: None,
            git: Vec::new(),
            random: Some(RAND),
            now: UNIX_EPOCH + Duration::from_secs(NOW),
            calls: RefCell::default(),
            exe: Some(EXE.into()),
            exe_file: Ok(true),
        }
    }

    fn go(w: &dyn World, args: &[&str]) -> (Result<(), Fail>, String) {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let mut out = Vec::new();
        let done = run(&args, w, &mut out);
        (done, String::from_utf8(out).unwrap())
    }

    fn no(why: &str) -> Result<(), Fail> {
        Err(Fail::Refused(why.to_string()))
    }

    /// A send from A to B of the summary and the body given, from files in the test's folder.
    fn send_ab(w: &Fake, t: &Path, summary: &str, body: &str) -> (Result<(), Fail>, String) {
        std::fs::write(t.join("sum"), summary).unwrap();
        std::fs::write(t.join("body"), body).unwrap();
        let (s, b) = (t.join("sum").display().to_string(), t.join("body").display().to_string());
        go(w, &["send", "--session", HA, HB, &s, &b])
    }

    /// The same run from pane %2, which publishes B.
    fn as_b(mut w: Fake) -> Fake {
        w.vars[1].1 = "%2".into();
        w.pane = Some(format!("%2\u{1f}{UB}\n"));
        w
    }

    /// B reads message `id`.
    fn read_b_id(t: &Path, id: &str) -> (Result<(), Fail>, String) {
        go(&as_b(world(t)), &["read", "--session", HB, id])
    }

    fn read_b(t: &Path) -> (Result<(), Fail>, String) {
        read_b_id(t, ID)
    }

    /// A message to B, written by hand: `envelope` as msg/B/ID.json and `body` as refs/ID.md.
    fn stored(t: &Tmp, envelope: &str, body: &str) {
        let (inbox, refs) = (t.root().join("msg").join(HB), t.root().join("refs"));
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::create_dir_all(&refs).unwrap();
        for d in [inbox.parent().unwrap(), inbox.as_path(), refs.as_path()] {
            std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::fs::write(inbox.join(format!("{ID}.json")), envelope).unwrap();
        std::fs::write(refs.join(format!("{ID}.md")), body).unwrap();
    }

    /// Every path under `dir`, relative and sorted, so a test compares the whole store.
    fn tree(dir: &Path) -> Vec<String> {
        fn walk(base: &Path, d: &Path, v: &mut Vec<String>) {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                v.push(e.path().strip_prefix(base).unwrap().display().to_string());
                if e.file_type().unwrap().is_dir() {
                    walk(base, &e.path(), v);
                }
            }
        }
        let mut v = vec![];
        walk(dir, dir, &mut v);
        v.sort();
        v
    }

    fn mode(p: &Path) -> u32 {
        std::fs::symlink_metadata(p).unwrap().mode() & 0o777
    }

    fn text(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    fn os_error(code: i32) -> String {
        io::Error::from_raw_os_error(code).to_string()
    }

    /// A FIFO at `p`: an open without O_NONBLOCK would wait there for a writer.
    fn make_fifo(p: &Path) {
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: mkfifo on a NUL-terminated path this test owns.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    }

    /// A stdout that takes nothing.
    struct Shut;

    impl Write for Shut {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("closed"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("closed"))
        }
    }

    #[test]
    fn parse_takes_send_and_read_each_in_its_one_shape() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let send = Cmd::Send {
            session: "s".into(),
            to: "t".into(),
            summary: "f".into(),
            body: "b".into(),
        };
        assert_eq!(parse(&args(&["send", "--session", "s", "t", "f", "b"])), Ok(send));
        let read = Cmd::Read {
            session: "s".into(),
            id: "i".into(),
        };
        assert_eq!(parse(&args(&["read", "--session", "s", "i"])), Ok(read));
        assert_eq!(parse(&args(&["who"])), Ok(Cmd::Who));
        let bads: [&[&str]; 10] = [
            &[],
            &["send"],
            &["send", "--session", "s", "t", "f"],
            &["send", "--session", "s", "t", "f", "b", "x"],
            &["send", "--sess", "s", "t", "f", "b"],
            &["read", "--session", "s"],
            &["read", "--session", "s", "i", "x"],
            &["read", "--sess", "s", "i"],
            &["read", "s", "i"],
            &["who", "x"],
        ];
        for bad in bads {
            assert_eq!(parse(&args(bad)), Err(Fail::Usage), "{bad:?}");
        }
    }

    #[test]
    fn exit_code_is_0_1_or_2_with_the_line_that_says_why() {
        let mut err = Vec::new();
        assert_eq!(exit_code(Ok(()), &mut err), 0);
        assert!(err.is_empty());
        assert_eq!(exit_code(Err(Fail::Usage), &mut err), 2);
        assert_eq!(
            String::from_utf8(std::mem::take(&mut err)).unwrap(),
            "usage: cockpit-tui msg send --session <id> <to> <summary-file> <body-file>\n       cockpit-tui msg read --session <id> <msg_id>\n       cockpit-tui msg who\n"
        );
        assert_eq!(exit_code(Err(Fail::Refused("why".into())), &mut err), 1);
        assert_eq!(String::from_utf8(err).unwrap(), "cockpit-tui: msg: why\n");
        // a stderr that takes nothing leaves the code
        assert_eq!(exit_code(Err(Fail::Refused("why".into())), &mut Shut), 1);
    }

    #[test]
    fn in_pane_needs_a_tmux_and_a_pane_id() {
        let no = Err("not in a tmux pane: TMUX must be set and TMUX_PANE must be %N".to_string());
        assert_eq!(in_pane(Some("/s,1,0"), Some("%12")), Ok("%12".to_string()));
        assert_eq!(in_pane(None, Some("%12")), no);
        assert_eq!(in_pane(Some(""), Some("%12")), no);
        assert_eq!(in_pane(Some("/s,1,0"), None), no);
        assert_eq!(in_pane(Some("/s,1,0"), Some("12")), no);
        assert_eq!(in_pane(Some("/s,1,0"), Some("%")), no);
    }

    #[test]
    fn sid_hex_drops_the_dashes_of_the_one_form_the_hooks_save() {
        assert_eq!(sid_hex(UA).as_deref(), Some(HA));
        assert_eq!(sid_hex(UB).as_deref(), Some(HB));
        for bad in [
            "",
            "not-a-uuid",
            HA,
            "3F2A9C0D-1E4B-4A67-8C9D-0E1F2A3B4C5D",
            "3f2a9c0d-1e4b-4a67-8c9d-0e1f2a3b4c5D",
            "3F2A9C0D-1E4B-4A67-8C9D",
            "3F2A9C0D-1E4B-4A67-8C9D-0E1F2A3B4C5D-00",
            "3F2A9C0D1-E4B-4A67-8C9D-0E1F2A3B4C5D",
            "3F2A9C0D-1E4B-4A67-8C9D-0E1F2A3B4C5DE",
            "3G2A9C0D-1E4B-4A67-8C9D-0E1F2A3B4C5D",
            " 3F2A9C0D-1E4B-4A67-8C9D-0E1F2A3B4C5",
        ] {
            assert_eq!(sid_hex(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn session_of_reads_the_pane_id_and_its_session() {
        assert_eq!(session_of("%1", Some(format!("%1\u{1f}{UA}\n").as_str())), Ok(HA.to_string()));
        assert_eq!(session_of("%1", Some(format!("%1\u{1f}{UA}").as_str())), Ok(HA.to_string()));
        let tmux = Err("cannot read pane %1: tmux failed".to_string());
        assert_eq!(session_of("%1", None), tmux);
        let gone = Err("pane %1 is not a pane of this tmux server".to_string());
        assert_eq!(session_of("%1", Some("\u{1f}\n")), gone);
        assert_eq!(session_of("%1", Some(format!("%2\u{1f}{UA}\n").as_str())), gone);
        assert_eq!(
            session_of("%1", Some("%1\n")),
            Err("pane %1 publishes no session in @cockpit_session".into())
        );
        let none = Err("pane %1 publishes no session in @cockpit_session".to_string());
        assert_eq!(session_of("%1", Some("%1\u{1f}\n")), none);
        assert_eq!(session_of("%1", Some("%1\u{1f}not-a-uuid\n")), none);
    }

    #[test]
    fn caller_asks_tmux_for_the_pane_once_and_holds_the_given_id_to_it() {
        let t = Tmp::new("caller");
        let w = world(&t);
        assert_eq!(caller(&w, HA), Ok(HA.to_string()));
        assert_eq!(*w.calls.borrow(), ["display-message -p -t %1 #{pane_id}\u{1f}#{@cockpit_session}"]);
        let other = Err("--session is not the session of pane %1".to_string());
        assert_eq!(caller(&w, HB), other);
        assert_eq!(caller(&w, "x\ny"), other, "no id the caller gave is echoed");
        let mut w = world(&t);
        w.vars.remove(0);
        assert_eq!(
            caller(&w, HA),
            Err("not in a tmux pane: TMUX must be set and TMUX_PANE must be %N".into())
        );
        assert!(w.calls.borrow().is_empty(), "no tmux call before the pane is known");
    }

    #[test]
    fn publishes_reads_only_uuids_off_the_list() {
        let list = format!("{UA}\n\nnot-a-uuid\n{HB}\n");
        assert!(publishes(&list, HA));
        assert!(!publishes(&list, HB), "a bare hex id is no UUID");
        assert!(publishes(&format!("{UB}\n"), HB));
        assert!(
            !publishes(&UB.to_uppercase(), HB),
            "an upper-case UUID is not the form the hooks save"
        );
        assert!(!publishes("", HA));
    }

    #[test]
    fn state_root_is_tmux_cockpit_by_the_xdg_rule() {
        assert_eq!(state_root(Some("/x/state"), Some("/home/u")), Ok("/x/state/tmux-cockpit".into()));
        assert_eq!(
            state_root(Some("rel"), Some("/home/u")),
            Ok("/home/u/.local/state/tmux-cockpit".into())
        );
        let none = Err("no state folder: neither XDG_STATE_HOME nor HOME is an absolute path".to_string());
        assert_eq!(state_root(None, Some("home")), none);
        assert_eq!(state_root(None, None), none);
    }

    #[test]
    fn summary_line_is_one_line_of_plain_utf8_up_to_200_bytes() {
        assert_eq!(SUMMARY_READ, SUMMARY_MAX as u64 + 2);
        let y200 = "y".repeat(200);
        assert_eq!(summary_line(b"hello\n"), Ok("hello".into()));
        assert_eq!(summary_line(b"hello"), Ok("hello".into()));
        assert_eq!(summary_line("caf\u{e9} \u{2014} ok".as_bytes()), Ok("caf\u{e9} \u{2014} ok".into()));
        assert_eq!(summary_line(format!("{y200}\n").as_bytes()), Ok(y200.clone()));
        assert_eq!(summary_line(y200.as_bytes()), Ok(y200.clone()));
        let empty = Err("the summary is empty".to_string());
        assert_eq!(summary_line(b""), empty);
        assert_eq!(summary_line(b"\n"), empty);
        let over = Err("the summary is over 200 bytes".to_string());
        assert_eq!(summary_line("y".repeat(201).as_bytes()), over);
        assert_eq!(summary_line(format!("{y200}\nx").as_bytes()), over);
        assert_eq!(summary_line(b"\xff\n"), Err("the summary is not UTF-8".into()));
        let plain = Err("the summary is not one line of plain text".to_string());
        for bad in [
            "a\n\n",
            "a\nb",
            "a\tb",
            "a\0b",
            "a\x1b[31mb",
            "a\rb",
            "a\u{7f}b",
            "a\u{85}b",
            "a\u{202e}b",
            "a\u{2028}b",
            "a\u{2029}b",
        ] {
            assert_eq!(summary_line(bad.as_bytes()), plain, "{bad:?}");
        }
        let tick = Err("the summary holds a backtick".to_string());
        assert_eq!(summary_line(b"run `ls` now\n"), tick);
    }

    #[test]
    fn unfit_names_what_cannot_stand_in_the_notice_line() {
        assert_eq!(unfit("a plain line, with 'quotes', \"more\" and $x"), None);
        let plain = Some("is not one line of plain text");
        for bad in ["a\tb", "a\nb", "a\x1bb", "a\u{202e}b", "a\u{2028}b", "a\u{2029}b"] {
            assert_eq!(unfit(bad), plain, "{bad:?}");
        }
        assert_eq!(unfit("run `ls`"), Some("holds a backtick"));
    }

    #[test]
    fn sh_quote_is_one_single_quoted_word_with_each_quote_reopened() {
        assert_eq!(sh_quote("/a/b"), "'/a/b'");
        assert_eq!(sh_quote("/a b/c"), "'/a b/c'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        assert_eq!(sh_quote("''"), r"''\'''\'''");
        assert_eq!(sh_quote(""), "''");
        // shq's rule (scripts/lib/fmt.sh): a backslash goes outside the quotes too (#1677)
        assert_eq!(sh_quote(r"a\b"), r"'a'\\'b'");
        assert_eq!(sh_quote(r"\'"), r"''\\''\'''");
        assert_eq!(sh_quote(r#"$x \ "y" ;"#), r#"'$x '\\' "y" ;'"#);
    }

    /// Each word reads back as its input in a POSIX sh (#1677). The child gets no environment but
    /// LC_ALL=C and runs `printf %s <word>`, whose bytes must be the input's. Each failure names
    /// its input.
    #[test]
    fn sh_quote_reads_back_the_same_in_sh() {
        let inputs: [(&str, &str); 22] = [
            ("a space", "/a b/c"),
            ("a quote", "it's"),
            ("two quotes", "''"),
            ("a newline", "a\nb"),
            ("backticks", "a`b`"),
            ("a variable", "$HOME"),
            ("a command", "$(echo x)"),
            ("a leading dash", "-n"),
            ("a star", "*"),
            ("a glob class", "?[b]"),
            ("a control byte", "a\u{1}b"),
            ("a bidi control", "a\u{202e}b"),
            ("a line separator", "a\u{2028}b"),
            ("a backslash", r"a\b"),
            ("a backslash and a quote", r"\'"),
            ("a bang", "!x"),
            ("a tilde", "~/x"),
            ("separators", ";|&"),
            ("double quotes", "\"x\""),
            ("a tab", "a\tb"),
            ("a non-ASCII letter", "caf\u{e9}"),
            ("the empty word", ""),
        ];
        for (name, input) in inputs {
            let out = Command::new("/bin/sh")
                .arg("-c")
                .arg(format!("printf %s {}", sh_quote(input)))
                .env_clear()
                .env("LC_ALL", "C")
                .stdin(Stdio::null())
                .output()
                .unwrap();
            assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(String::from_utf8_lossy(&out.stdout), input, "{name}");
        }
    }

    #[test]
    fn exe_word_is_the_quoted_path_of_a_file_that_is_there() {
        let mut w = world(Path::new("/nowhere"));
        assert_eq!(exe_word(&w), Ok(format!("'{EXE}'")));
        w.exe = Some("/opt/it's here/cockpit-tui".into());
        assert_eq!(exe_word(&w), Ok(r"'/opt/it'\''s here/cockpit-tui'".into()));
        w.exe = None;
        assert_eq!(exe_word(&w), Err("cannot read the path of this program: no /proc".into()));
        w.exe = Some(PathBuf::from(OsStr::from_bytes(b"/opt/\xff/cockpit-tui")));
        assert_eq!(exe_word(&w), Err("the path of this program is not UTF-8".into()));
        w.exe = Some("/opt/a\nb/cockpit-tui".into());
        let lines = "the path of this program /opt/ab/cockpit-tui is not one line of plain text";
        assert_eq!(exe_word(&w), Err(lines.into()));
        w.exe = Some("/opt/a`b/cockpit-tui".into());
        assert_eq!(
            exe_word(&w),
            Err("the path of this program /opt/a`b/cockpit-tui holds a backtick".into())
        );
        w.exe = Some(EXE.into());
        w.exe_file = Ok(false);
        assert_eq!(exe_word(&w), Err(format!("the path of this program {EXE} is not a file")));
        w.exe = Some(format!("{EXE} (deleted)").into());
        w.exe_file = Err("gone");
        let replaced = "gone, as when cockpit-tui was replaced while this send ran";
        assert_eq!(
            exe_word(&w),
            Err(format!("cannot stat the path of this program {EXE} (deleted): {replaced}"))
        );
    }

    #[test]
    fn sent_lines_are_the_msg_id_the_summary_and_the_fetch_command() {
        let want = format!("{ID}\nhello from A\n'/x y/c' msg read --session {HB} {ID}\n");
        assert_eq!(sent_lines(ID, "hello from A", "'/x y/c'", HB), want);
    }

    /// A send whose fetch line could not name this program refuses before it makes any folder.
    #[test]
    fn a_send_that_cannot_name_its_program_stores_nothing() {
        let t = Tmp::new("noexe");
        let gone = format!("cannot stat the path of this program {EXE} (deleted): gone, as when ");
        let cases: [(Option<PathBuf>, Result<bool, &'static str>, String); 4] = [
            (None, Ok(true), "cannot read the path of this program: no /proc".into()),
            (
                Some(PathBuf::from(OsStr::from_bytes(b"/x/\xff"))),
                Ok(true),
                "the path of this program is not UTF-8".into(),
            ),
            (
                Some("/x/a`b".into()),
                Ok(true),
                "the path of this program /x/a`b holds a backtick".into(),
            ),
            (
                Some(format!("{EXE} (deleted)").into()),
                Err("gone"),
                gone + "cockpit-tui was replaced while this send ran",
            ),
        ];
        for (exe, exe_file, why) in cases {
            let mut w = world(&t);
            (w.exe, w.exe_file) = (exe, exe_file);
            assert_eq!(send_ab(&w, &t, "hi\n", "b\n"), (no(&why), String::new()));
        }
        // The path is read before the random bytes (#1677): with neither, the path refuses.
        let mut w = world(&t);
        (w.exe, w.random) = (None, None);
        let first = no("cannot read the path of this program: no /proc");
        assert_eq!(send_ab(&w, &t, "hi\n", "b\n"), (first, String::new()));
        assert!(!t.join("state").exists());
    }

    /// The real World's two reads for the fetch line need no tmux, so they run on Os itself (#1583).
    #[test]
    fn os_names_a_file_of_its_own_and_tells_a_file_from_a_folder_and_a_gap() {
        let t = Tmp::new("os");
        let f = t.join("f");
        std::fs::write(&f, "x").unwrap();
        assert_eq!(Os.is_file(&f).ok(), Some(true));
        assert_eq!(Os.is_file(&t).ok(), Some(false));
        let gap = Os.is_file(&t.join("gone")).map_err(|e| e.kind());
        assert_eq!(gap, Err(io::ErrorKind::NotFound), "a gap is an error, not a false");
        let exe = Os.exe().unwrap();
        assert!(exe.is_absolute() && Os.is_file(&exe).ok() == Some(true), "{}", exe.display());
    }

    #[test]
    fn msg_id_is_the_16_bytes_as_32_lowercase_hex() {
        assert_eq!(msg_id(RAND), ID);
        assert_eq!(msg_id([0x0f; 16]), "0f".repeat(16));
    }

    #[test]
    fn envelope_holds_the_keys_the_schema_requires_and_no_other() {
        let schema: Value = serde_json::from_str(include_str!("../../contracts/agent-message.schema.json")).unwrap();
        assert_eq!(schema["properties"]["schema_version"]["const"], 2);
        let v: Value = serde_json::from_str(ENVELOPE).unwrap();
        let keys = |o: &Value| o.as_object().unwrap().keys().cloned().collect::<std::collections::BTreeSet<_>>();
        let required: std::collections::BTreeSet<String> = schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k.as_str().unwrap().to_string())
            .collect();
        assert_eq!(keys(&v), required);
        let payload = keys(&schema["properties"]["payload"]["properties"]);
        assert!(keys(&v["payload"]).is_subset(&payload));
        // the keys read takes are the schema's too
        let set = |k: &[&str]| k.iter().map(|k| k.to_string()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!((set(&KEYS), set(&PAYLOAD_KEYS)), (required, payload));
    }

    #[test]
    fn read_given_reads_a_regular_file_up_to_its_cap() {
        let t = Tmp::new("given");
        std::fs::write(t.join("f"), "0123456789").unwrap();
        assert_eq!(read_given(&t.join("f"), "body", 4), Ok(b"0123".to_vec()));
        assert_eq!(read_given(&t.join("f"), "body", u64::MAX), Ok(b"0123456789".to_vec()));
        let missing = format!(
            "cannot read the summary file {}: {}",
            t.join("no").display(),
            os_error(libc::ENOENT)
        );
        assert_eq!(read_given(&t.join("no"), "summary", 9), Err(missing.clone()));
        assert_eq!(read_given(&t.join("n\no"), "summary", 9), Err(missing), "a newline is dropped");
        let dir = Err(format!("the body file {} is not a regular file", t.display()));
        assert_eq!(read_given(&t, "body", 9), dir);
        let fifo = t.join("fifo");
        make_fifo(&fifo);
        let fifo_no = Err(format!("the body file {} is not a regular file", fifo.display()));
        assert_eq!(read_given(&fifo, "body", 9), fifo_no, "opened at once, and refused");
    }

    #[test]
    fn flaw_names_why_a_folder_is_not_private() {
        assert_eq!(flaw(false, true, 7, 0o40700, 7), None);
        assert_eq!(flaw(true, false, 7, 0o120777, 7).as_deref(), Some("is a symbolic link"));
        assert_eq!(flaw(false, false, 7, 0o100600, 7).as_deref(), Some("is not a folder"));
        assert_eq!(flaw(false, true, 8, 0o40700, 7).as_deref(), Some("belongs to uid 8"));
        assert_eq!(flaw(false, true, 7, 0o40755, 7).as_deref(), Some("has mode 755"));
        assert_eq!(flaw(false, true, 7, 0o40701, 7).as_deref(), Some("has mode 701"));
        assert_eq!(flaw(false, true, 7, 0o40710, 7).as_deref(), Some("has mode 710"));
        assert_eq!(flaw(false, true, 7, 0o40500, 7), None);
    }

    #[test]
    fn own_dir_refuses_a_link_a_file_and_a_folder_others_can_enter() {
        let t = Tmp::new("ownno");
        let (link, f, wide) = (t.join("link"), t.join("f"), t.join("wide"));
        let me = std::fs::metadata(&*t).unwrap().uid();
        own_dir(&t.join("real"), me).unwrap();
        let real = Err(format!(
            "{} is not a private folder: it belongs to uid {me}",
            t.join("real").display()
        ));
        assert_eq!(own_dir(&t.join("real"), me + 1), real);
        symlink(t.join("real"), &link).unwrap();
        assert_eq!(
            own_dir(&link, me),
            Err(format!("{} is not a private folder: it is a symbolic link", link.display()))
        );
        std::fs::write(&f, "").unwrap();
        assert_eq!(
            own_dir(&f, me),
            Err(format!("{} is not a private folder: it is not a folder", f.display()))
        );
        std::fs::create_dir(&wide).unwrap();
        std::fs::set_permissions(&wide, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            own_dir(&wide, me),
            Err(format!("{} is not a private folder: it has mode 755", wide.display()))
        );
        let under = f.join("x");
        assert_eq!(
            own_dir(&under, me),
            Err(format!("cannot make {}: {}", under.display(), os_error(libc::ENOTDIR)))
        );
    }

    #[test]
    fn create_file_links_a_new_0600_file_and_never_replaces_one() {
        let t = Tmp::new("create");
        let (tmp, path) = (t.join(".a.new"), t.join("a"));
        assert_eq!(create_file(&t, &tmp, &path, b"one").map_err(|e| e.1.to_string()), Ok(true));
        assert_eq!((text(&path), mode(&path), tmp.exists()), ("one".into(), 0o600, false));
        assert_eq!(create_file(&t, &tmp, &path, b"two").map_err(|e| e.1.to_string()), Ok(false));
        assert_eq!((text(&path), tmp.exists()), ("one".into(), false));
        let dangling = t.join("b");
        symlink(t.join("nowhere"), &dangling).unwrap();
        assert_eq!(create_file(&t, &tmp, &dangling, b"x").map_err(|e| e.1.to_string()), Ok(false));
        assert!(std::fs::symlink_metadata(&dangling).unwrap().file_type().is_symlink());
        assert!(!t.join("nowhere").exists() && !tmp.exists());
        // a killed writer's leftover temp file is no obstacle
        std::fs::write(&tmp, "old").unwrap();
        assert_eq!(create_file(&t, &tmp, &t.join("c"), b"new").map_err(|e| e.1.to_string()), Ok(true));
        assert_eq!(text(&t.join("c")), "new");
    }

    #[test]
    fn create_file_names_the_path_it_failed_at() {
        let t = Tmp::new("createno");
        // a failed link names the folder: no new file is left at the path
        let (tmp, dir) = (t.join(".a.new"), t.join("none"));
        let e = create_file(&dir, &tmp, &dir.join("a"), b"x").unwrap_err();
        assert_eq!((e.0, e.1.raw_os_error()), (dir, Some(libc::ENOENT)));
        assert!(!tmp.exists());
        let tmp = t.join("none/.a.new");
        let e = create_file(&t, &tmp, &t.join("a"), b"x").unwrap_err();
        assert_eq!((e.0, e.1.raw_os_error()), (tmp, Some(libc::ENOENT)));
        // a leftover that cannot be removed is a refusal, not a create over it
        let tmp = t.join(".d.new");
        std::fs::create_dir_all(tmp.join("x")).unwrap();
        let e = create_file(&t, &tmp, &t.join("d"), b"x").unwrap_err();
        assert_eq!(e.0, tmp);
        assert_ne!(e.1.kind(), io::ErrorKind::AlreadyExists, "{}", e.1);
    }

    #[test]
    fn create_file_takes_back_a_new_file_whose_folder_it_cannot_sync() {
        // SAFETY: a plain syscall.
        if unsafe { libc::geteuid() } == 0 {
            return; // root opens a mode 0300 folder
        }
        // 0300: link(2) and unlink work in the folder, and opening it to sync it fails
        let t = Tmp::new("nosync");
        let d = t.join("d");
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("theirs"), "kept").unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o300)).unwrap();
        let (tmp, path) = (d.join(".a.new"), d.join("a"));
        let new = create_file(&d, &tmp, &path, b"x").map_err(|(p, e)| (p, e.kind()));
        let taken = create_file(&d, &d.join(".t.new"), &d.join("theirs"), b"x").map_err(|e| e.1.to_string());
        let left = (path.exists(), tmp.exists(), d.join(".t.new").exists());
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(new, Err((d.clone(), io::ErrorKind::PermissionDenied)));
        assert_eq!(taken, Ok(false), "a name already there is neither synced nor taken back");
        assert_eq!(left, (false, false, false));
        assert_eq!(text(&d.join("theirs")), "kept");
    }

    #[test]
    fn send_stores_the_refs_and_the_envelope_and_prints_three_lines() {
        let t = Tmp::new("send");
        let w = world(&t);
        let lines = format!("{ID}\nhello from A\n'{EXE}' msg read --session {HB} {ID}\n");
        assert_eq!(send_ab(&w, &t, "hello from A\n", "line one\n\tline two\n"), (Ok(()), lines));
        let r = t.root();
        let want = [
            "msg".to_string(),
            format!("msg/{HB}"),
            format!("msg/{HB}/{ID}.json"),
            "refs".into(),
            format!("refs/{ID}.md"),
            format!("refs/{ID}.txt"),
        ];
        assert_eq!(tree(&r), want);
        assert_eq!(text(&r.join(format!("refs/{ID}.txt"))), "hello from A\n");
        assert_eq!(text(&r.join(format!("refs/{ID}.md"))), "line one\n\tline two\n");
        assert_eq!(text(&r.join(format!("msg/{HB}/{ID}.json"))), ENVELOPE);
        for f in [format!("refs/{ID}.txt"), format!("refs/{ID}.md"), format!("msg/{HB}/{ID}.json")] {
            assert_eq!(mode(&r.join(&f)), 0o600, "{f}");
        }
        for d in ["refs".to_string(), "msg".into(), format!("msg/{HB}")] {
            assert_eq!(mode(&r.join(&d)), 0o700, "{d}");
        }
        let calls = [
            "display-message -p -t %1 #{pane_id}\u{1f}#{@cockpit_session}",
            "list-panes -a -F #{@cockpit_session}",
        ];
        assert_eq!(*w.calls.borrow(), calls);
    }

    #[test]
    fn a_root_another_tool_made_0755_keeps_its_mode_and_the_store_stays_private() {
        let t = Tmp::new("root755");
        std::fs::create_dir_all(t.root()).unwrap();
        std::fs::set_permissions(t.root(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "b\n").0, Ok(()));
        assert_eq!(
            (mode(&t.root()), mode(&t.root().join("refs")), mode(&t.root().join("msg"))),
            (0o755, 0o700, 0o700)
        );
    }

    #[test]
    fn a_new_root_is_made_0700_with_its_missing_parents() {
        let t = Tmp::new("rootnew");
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "b\n").0, Ok(()));
        assert_eq!((mode(&t.join("state")), mode(&t.root())), (0o700, 0o700));
    }

    #[test]
    fn a_store_folder_others_can_enter_is_a_refusal() {
        let t = Tmp::new("refs755");
        let refs = t.root().join("refs");
        std::fs::create_dir_all(&refs).unwrap();
        std::fs::set_permissions(&refs, std::fs::Permissions::from_mode(0o755)).unwrap();
        let why = format!("{} is not a private folder: it has mode 755", refs.display());
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "b\n"), (no(&why), String::new()));
        assert_eq!(tree(&t.root()), ["refs"]);
        let root = t.join("file");
        std::fs::write(&root, "").unwrap();
        let mut w = world(&t);
        w.vars[2].1 = root.display().to_string();
        let why = format!("cannot make {}: {}", root.join("tmux-cockpit").display(), os_error(libc::ENOTDIR));
        assert_eq!(send_ab(&w, &t, "hi\n", "b\n").0, no(&why));
    }

    #[test]
    fn send_refuses_before_it_makes_any_folder() {
        let t = Tmp::new("sendno");
        let w = world(&t);
        assert_eq!(send_ab(&w, &t, "\n", "b\n").0, no("the summary is empty"));
        let mut w = world(&t);
        w.list = None;
        assert_eq!(
            send_ab(&w, &t, "hi\n", "b\n").0,
            no("cannot list the panes of this tmux server: tmux failed")
        );
        let mut w = world(&t);
        w.list = Some(format!("{UA}\n"));
        let unknown = no("no pane of this tmux server publishes the session given as <to>");
        assert_eq!(send_ab(&w, &t, "hi\n", "b\n").0, unknown);
        let (s, b) = (t.join("sum").display().to_string(), t.join("body").display().to_string());
        assert_eq!(go(&w, &["send", "--session", HA, "x\ny", &s, &b]).0, unknown, "<to> is not echoed");
        let over = no("the summary is over 200 bytes");
        assert_eq!(send_ab(&world(&t), &t, &"y".repeat(201), "b\n").0, over, "the read takes 202 bytes");
        let one_more = format!("{}\nx", "y".repeat(200));
        assert_eq!(send_ab(&world(&t), &t, &one_more, "b\n").0, over, "the 202nd byte decides it");
        std::fs::write(t.join("sum"), "hi\n").unwrap();
        let nobody = t.join("nobody").display().to_string();
        let gone = format!("cannot read the body file {nobody}: {}", os_error(libc::ENOENT));
        assert_eq!(go(&world(&t), &["send", "--session", HA, HB, &s, &nobody]).0, no(&gone));
        let td = t.display().to_string();
        let folder = no(&format!("the summary file {td} is not a regular file"));
        assert_eq!(go(&world(&t), &["send", "--session", HA, HB, &td, &b]).0, folder);
        let mut w = world(&t);
        w.random = None;
        assert_eq!(send_ab(&w, &t, "hi\n", "b\n").0, no("cannot read 16 random bytes: no entropy"));
        let mut w = world(&t);
        w.now = UNIX_EPOCH - Duration::from_secs(1);
        assert_eq!(send_ab(&w, &t, "hi\n", "b\n").0, no("the clock reads before 1970"));
        let mut w = world(&t);
        w.vars[2].1 = "relative".into();
        let none = "no state folder: neither XDG_STATE_HOME nor HOME is an absolute path";
        assert_eq!(send_ab(&w, &t, "hi\n", "b\n").0, no(none));
        let mut w = world(&t);
        w.pane = None;
        assert_eq!(send_ab(&w, &t, "hi\n", "b\n").0, no("cannot read pane %1: tmux failed"));
        assert!(!t.join("state").exists());
    }

    #[test]
    fn a_taken_msg_id_is_refused_and_only_this_sends_files_are_taken_back() {
        let t = Tmp::new("taken");
        let r = t.root();
        std::fs::create_dir_all(r.join("refs")).unwrap();
        std::fs::set_permissions(r.join("refs"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(r.join(format!("refs/{ID}.md")), "theirs").unwrap();
        let taken = format!("msg_id {ID} is already stored");
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "b\n"), (no(&taken), String::new()));
        assert_eq!(
            tree(&r),
            ["msg".to_string(), format!("msg/{HB}"), "refs".into(), format!("refs/{ID}.md")]
        );
        assert_eq!(text(&r.join(format!("refs/{ID}.md"))), "theirs");
    }

    #[test]
    fn the_refs_are_linked_before_the_envelope_and_a_failed_write_takes_back_the_ones_linked() {
        // each blocked step says so in its own words, so the refusal shows which step came first
        let t = Tmp::new("order");
        let r = t.root();
        let temp = |name: &str| r.join("refs").join(format!(".{ID}.{name}.{}.new", std::process::id()));
        for name in ["txt", "md"] {
            std::fs::create_dir_all(temp(name).join("x")).unwrap();
        }
        std::fs::create_dir_all(r.join(format!("msg/{HB}"))).unwrap();
        std::fs::write(r.join(format!("msg/{HB}/{ID}.json")), "theirs").unwrap();
        for d in ["refs".to_string(), "msg".into(), format!("msg/{HB}")] {
            std::fs::set_permissions(r.join(d), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let unlink = if cfg!(target_os = "linux") { libc::EISDIR } else { libc::EPERM };
        let blocked = |name: &str| no(&format!("cannot write {}: {}", temp(name).display(), os_error(unlink)));
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "b\n").0, blocked("txt"));
        std::fs::remove_dir_all(temp("txt")).unwrap();
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "b\n").0, blocked("md"));
        assert!(
            !r.join(format!("refs/{ID}.txt")).exists(),
            "the summary this send linked is taken back"
        );
        std::fs::remove_dir_all(temp("md")).unwrap();
        assert_eq!(
            send_ab(&world(&t), &t, "hi\n", "b\n").0,
            no(&format!("msg_id {ID} is already stored"))
        );
        assert_eq!(tree(&r.join("refs")), Vec::<String>::new());
        assert_eq!(text(&r.join(format!("msg/{HB}/{ID}.json"))), "theirs");
    }

    #[test]
    fn take_back_names_a_file_it_cannot_remove() {
        let t = Tmp::new("takeback");
        let (mine, gone) = (t.join("mine"), t.join("gone"));
        std::fs::write(&mine, "").unwrap();
        let why = take_back("why".into(), &[mine.clone(), gone.clone()]);
        assert_eq!(why, format!("why; {} stays: {}", gone.display(), os_error(libc::ENOENT)));
        assert!(!mine.exists());
        assert_eq!(take_back("why".into(), &[]), "why");
    }

    #[test]
    fn three_lines_that_cannot_be_printed_leave_the_message_stored() {
        let t = Tmp::new("noprint");
        std::fs::write(t.join("sum"), "hi\n").unwrap();
        std::fs::write(t.join("body"), "b\n").unwrap();
        let (s, b) = (t.join("sum").display().to_string(), t.join("body").display().to_string());
        let args: Vec<String> = ["send", "--session", HA, HB, &s, &b].iter().map(|a| a.to_string()).collect();
        let why = format!("message {ID} is stored, but its three lines could not be printed: closed");
        assert_eq!(run(&args, &world(&t), &mut Shut), no(&why));
        assert!(t.root().join(format!("msg/{HB}/{ID}.json")).is_file());
    }

    #[test]
    fn is_id_is_16_to_64_lowercase_hex() {
        assert!(is_id(&"a".repeat(16)) && is_id(&"0".repeat(64)) && is_id("0123456789abcdef"));
        for bad in ["a".repeat(15), "a".repeat(65), "0123456789abcdeF".into(), "0123456789abcdeg".into()] {
            assert!(!is_id(&bad), "{bad}");
        }
    }

    #[test]
    fn check_envelope_takes_only_a_v2_envelope_of_this_id_to_this_session() {
        let check = |e: &str, me: &str| check_envelope(e.as_bytes(), ID, me);
        let with = |from: &str, to: &str| ENVELOPE.replacen(from, to, 1);
        assert_eq!(check(ENVELOPE, HB), Ok(()));
        let v2 = Err(format!("message {ID} is no agent-message v2"));
        let version = r#""schema_version":2"#;
        let payload = format!(r#""payload":{{"body_ref":"{ID}.md","summary_ref":"{ID}.txt"}}"#);
        let nos = [
            "{".to_string(),
            "[]".into(),
            String::new(),
            "null".into(),
            with(version, r#""schema_version":1"#),
            with(version, r#""schema_version":20"#),
            with(version, r#""schema_version":"2""#),
            with(version, r#""schema_version":2.5"#),
            // the keys are the schema's eight: one missing, one more, one renamed
            with(&format!(r#""from":"{HA}","#), ""),
            with(version, &format!(r#"{version},"x":1"#)),
            with(r#""subject""#, r#""subjekt""#),
            // the payload is an object of its own three keys at most
            with(r#""payload":{"#, r#""payload":{"x":1,"#),
            with(&payload, r#""payload":[]"#),
        ];
        for bad in nos {
            assert_eq!(check(&bad, HB), v2, "{bad}");
        }
        let other = "ffeeddccbbaa99887766554433221100";
        let id = format!(r#""msg_id":"{ID}""#);
        let not_id = Err(format!("message {ID} holds an envelope whose msg_id is not {ID}"));
        for bad in [format!(r#""msg_id":"{other}""#), r#""msg_id":7"#.into()] {
            assert_eq!(check(&with(&id, &bad), HB), not_id, "{bad}");
        }
        let to = format!(r#""to":"{HB}""#);
        let not_b = Err(format!("message {ID} is not addressed to session {HB}"));
        assert_eq!(check(ENVELOPE, HA), Err(format!("message {ID} is not addressed to session {HA}")));
        for bad in [r#""to":7"#.to_string(), r#""to":null"#.into(), format!(r#""to":["{HB}"]"#)] {
            assert_eq!(check(&with(&to, &bad), HB), not_b, "{bad}");
        }
        // a key given twice counts once, with its last value, as serde_json reads it
        assert_eq!(check(&with(&to, &format!(r#""to":"{HA}",{to}"#)), HB), Ok(()));
        assert_eq!(check(&with(&to, &format!(r#"{to},"to":"{HA}""#)), HB), not_b);
        // the body is the one send writes for this msg_id: another message's is a valid ref too
        let body = format!(r#""body_ref":"{ID}.md""#);
        let not_own = Err(format!("message {ID} names no body of its own"));
        let refs = [
            format!(r#""body_ref":"{other}.md""#),
            format!(r#""body_ref":"{ID}.txt""#),
            format!(r#""body_ref":"../{ID}.md""#),
            r#""body_ref":7"#.into(),
        ];
        for bad in refs {
            assert_eq!(check(&with(&body, &bad), HB), not_own, "{bad}");
        }
        assert_eq!(check(&with(&format!("{body},"), ""), HB), not_own, "no body_ref");
    }

    #[test]
    fn read_prints_the_body_every_time_and_leaves_one_marker() {
        let t = Tmp::new("read");
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "line one\n\tline two\n").0, Ok(()));
        let read = t.root().join(format!("msg/{HB}/read"));
        let body = (Ok(()), "line one\n\tline two\n".to_string());
        assert_eq!(read_b(&t), body);
        assert_eq!(
            (text(&read.join(ID)), mode(&read.join(ID)), mode(&read)),
            (String::new(), 0o600, 0o700)
        );
        assert_eq!(read_b(&t), body, "a second read prints it again");
        assert_eq!(tree(&read), [ID]);
        let none = no(&format!("no message {ID} for session {HA}"));
        assert_eq!(go(&world(&t), &["read", "--session", HA, ID]), (none, String::new()));
    }

    #[test]
    fn a_newer_message_read_first_leaves_an_older_one_unread() {
        let t = Tmp::new("readtwo");
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "old\n").0, Ok(()));
        let mut w = world(&t);
        w.random = Some([0xab; 16]);
        assert_eq!(send_ab(&w, &t, "hi\n", "new\n").0, Ok(()));
        let new = "ab".repeat(16);
        let read = t.root().join(format!("msg/{HB}/read"));
        assert_eq!(read_b_id(&t, &new), (Ok(()), "new\n".into()));
        assert_eq!(tree(&read), [new.clone()]);
        assert_eq!(read_b(&t), (Ok(()), "old\n".into()));
        assert_eq!(tree(&read), [ID.to_string(), new]);
    }

    #[test]
    fn read_refuses_an_id_that_is_no_msg_id_without_echoing_it() {
        let t = Tmp::new("readid");
        for bad in ["../0123456789abcdef", "0123456789ABCDEF", "x\n0123456789abcdef"] {
            let not = no("the msg_id given is not 16 to 64 lowercase hex");
            assert_eq!(read_b_id(&t, bad), (not, String::new()), "{bad:?}");
        }
        assert!(!t.join("state").exists());
    }

    #[test]
    fn read_refuses_an_envelope_that_is_no_file_of_the_store() {
        let t = Tmp::new("readenv");
        let env = t.root().join(format!("msg/{HB}/{ID}.json"));
        assert_eq!(read_b(&t), (no(&format!("no message {ID} for session {HB}")), String::new()));
        stored(&t, ENVELOPE, "b\n");
        // the inbox is there and holds no envelope of this msg_id (#1655)
        let other = "ab".repeat(16);
        let none = no(&format!("no message {other} for session {HB}"));
        assert_eq!(read_b_id(&t, &other), (none, String::new()));
        std::fs::rename(&env, t.join("elsewhere")).unwrap();
        symlink(t.join("elsewhere"), &env).unwrap();
        let link = format!("message {ID} is a symbolic link; envelopes are read only as files");
        assert_eq!(read_b(&t), (no(&link), String::new()));
        std::fs::remove_file(&env).unwrap();
        std::fs::create_dir(&env).unwrap();
        assert_eq!(read_b(&t).0, no(&format!("message {ID} is not a regular file")));
        std::fs::remove_dir(&env).unwrap();
        make_fifo(&env);
        let fifo = no(&format!("message {ID} is not a regular file"));
        assert_eq!(read_b(&t), (fifo, String::new()), "a FIFO is opened at once, and refused");
        std::fs::remove_file(&env).unwrap();
        stored(&t, ENVELOPE, "b\n");
        std::fs::set_permissions(&env, std::fs::Permissions::from_mode(0o000)).unwrap();
        // SAFETY: a plain syscall.
        if unsafe { libc::geteuid() } == 0 {
            return; // root opens a mode 000 file
        }
        assert_eq!(read_b(&t).0, no(&format!("cannot read message {ID}: {}", os_error(libc::EACCES))));
    }

    #[test]
    fn read_takes_an_envelope_of_up_to_64_kib() {
        let t = Tmp::new("readmax");
        let max = usize::try_from(FILE_MAX).unwrap();
        // spaces before the last brace, so a read one byte short of the file is no JSON
        let open = ENVELOPE.trim_end().strip_suffix('}').unwrap();
        let padded = |n: usize| format!("{open}{}}}", " ".repeat(n - open.len() - 1));
        stored(&t, &padded(max), "b\n");
        assert_eq!(read_b(&t), (Ok(()), "b\n".into()));
        std::fs::remove_dir_all(t.root()).unwrap();
        stored(&t, &padded(max + 1), "b\n");
        assert_eq!(read_b(&t), (no(&format!("message {ID} is over 65536 bytes")), String::new()));
    }

    #[test]
    fn read_refuses_a_body_that_is_no_file_of_the_store() {
        let t = Tmp::new("readref");
        let body = t.root().join(format!("refs/{ID}.md"));
        stored(&t, ENVELOPE, "b\n");
        std::fs::remove_file(&body).unwrap();
        assert_eq!(read_b(&t), (no(&format!("message {ID} has no body in refs/")), String::new()));
        std::fs::write(t.join("elsewhere"), "theirs").unwrap();
        symlink(t.join("elsewhere"), &body).unwrap();
        let link = format!("the body of message {ID} is a symbolic link; refs are read only as files");
        assert_eq!(read_b(&t), (no(&link), String::new()));
        std::fs::remove_file(&body).unwrap();
        std::fs::create_dir(&body).unwrap();
        assert_eq!(read_b(&t).0, no(&format!("the body of message {ID} is not a regular file")));
        std::fs::remove_dir(&body).unwrap();
        make_fifo(&body);
        let fifo = no(&format!("the body of message {ID} is not a regular file"));
        assert_eq!(read_b(&t), (fifo, String::new()), "a FIFO is opened at once, and refused");
        assert!(
            !t.root().join(format!("msg/{HB}/read")).exists(),
            "no marker for a body not printed"
        );
        std::fs::remove_file(&body).unwrap();
        std::fs::write(&body, "b\n").unwrap();
        std::fs::set_permissions(&body, std::fs::Permissions::from_mode(0o000)).unwrap();
        // SAFETY: a plain syscall.
        if unsafe { libc::geteuid() } == 0 {
            return; // root opens a mode 000 file
        }
        let why = format!("cannot read the body of message {ID}: {}", os_error(libc::EACCES));
        assert_eq!(read_b(&t).0, no(&why));
    }

    #[test]
    fn read_holds_msg_its_inbox_and_refs_to_the_folder_rule_and_makes_none() {
        let t = Tmp::new("readdirs");
        let (r, away) = (t.root(), t.join("away"));
        for d in ["msg".to_string(), format!("msg/{HB}"), "refs".into()] {
            stored(&t, ENVELOPE, "b\n");
            let dir = r.join(&d);
            let not = |why: &str| (no(&format!("{} is not a private folder: it {why}", dir.display())), String::new());
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o750)).unwrap();
            assert_eq!(read_b(&t), not("has mode 750"), "{d}");
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::rename(&dir, &away).unwrap();
            symlink(&away, &dir).unwrap();
            assert_eq!(read_b(&t), not("is a symbolic link"), "{d}");
            std::fs::remove_file(&dir).unwrap();
            std::fs::write(&dir, "").unwrap();
            assert_eq!(read_b(&t), not("is not a folder"), "{d}");
            std::fs::remove_file(&dir).unwrap();
            let none = no(&format!("no message {ID} for session {HB}"));
            assert_eq!(read_b(&t), (none, String::new()), "{d} missing");
            assert!(std::fs::symlink_metadata(&dir).is_err(), "{d}: a read makes no folder");
            std::fs::remove_dir_all(&r).unwrap();
            std::fs::remove_dir_all(&away).unwrap();
        }
    }

    #[test]
    fn read_says_when_it_cannot_look_at_a_folder_of_the_store() {
        // SAFETY: a plain syscall.
        if unsafe { libc::geteuid() } == 0 {
            return; // root looks into a mode 0600 folder
        }
        let t = Tmp::new("readlook");
        stored(&t, ENVELOPE, "b\n");
        // the root keeps the mode it has, and 0600 lets no one look up msg/ in it
        std::fs::set_permissions(t.root(), std::fs::Permissions::from_mode(0o600)).unwrap();
        let got = read_b(&t);
        std::fs::set_permissions(t.root(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let why = format!("cannot read {}: {}", t.root().join("msg").display(), os_error(libc::EACCES));
        assert_eq!(got, (no(&why), String::new()));
    }

    #[test]
    fn read_marks_a_message_only_once_its_body_is_printed() {
        let t = Tmp::new("readout");
        stored(&t, ENVELOPE, "b\n");
        let args: Vec<String> = ["read", "--session", HB, ID].iter().map(|a| a.to_string()).collect();
        let why = format!("cannot print the body of message {ID}: closed");
        assert_eq!(run(&args, &as_b(world(&t)), &mut Shut), no(&why));
        let read = t.root().join(format!("msg/{HB}/read"));
        assert!(!read.exists(), "no marker for a body not printed");
        std::fs::write(&read, "").unwrap();
        let why = format!(
            "cannot mark message {ID} read: {} is not a private folder: it is not a folder",
            read.display()
        );
        assert_eq!(read_b(&t), (no(&why), "b\n".into()));
        std::fs::remove_file(&read).unwrap();
        std::fs::create_dir(&read).unwrap();
        std::fs::set_permissions(&read, std::fs::Permissions::from_mode(0o700)).unwrap();
        let tmp = read.join(format!(".{ID}.{}.new", std::process::id()));
        std::fs::create_dir_all(tmp.join("x")).unwrap();
        let unlink = if cfg!(target_os = "linux") { libc::EISDIR } else { libc::EPERM };
        let why = format!(
            "cannot mark message {ID} read: cannot write {}: {}",
            tmp.display(),
            os_error(unlink)
        );
        assert_eq!(read_b(&t), (no(&why), "b\n".into()));
        assert!(!read.join(ID).exists());
    }

    /// A pane of pane_dirs' list that publishes `session` and works in `dir`.
    fn listed(id: &str, session: &str, dir: &str) -> PaneDir {
        PaneDir {
            id: id.into(),
            agent: false,
            dir: dir.into(),
            session: session.into(),
        }
    }

    fn folder(t: &Tmp, name: &str) -> String {
        std::fs::create_dir_all(t.join(name)).unwrap();
        t.join(name).display().to_string()
    }

    /// A who from pane %1: %1 publishes A in a/, on main; %2 B in b/, on a detached HEAD; %3
    /// and %4 no session; %5 A again, in c/, in no repository.
    fn who_world(t: &Tmp) -> Fake {
        let mut w = world(t);
        let (a, b, c) = (folder(t, "a"), folder(t, "b"), folder(t, "c"));
        w.panes = Some(vec![
            listed("%1", UA, &a),
            listed("%2", UB, &b),
            listed("%3", "", &a),
            listed("%4", &UA.to_uppercase(), &a),
            listed("%5", UA, &c),
        ]);
        let not_repo = "fatal: not a git repository (or any of the parent directories): .git\n";
        w.git = vec![
            (a, Ok("main\n".into())),
            (b, Err((Some(1), String::new()))),
            (c, Err((Some(128), not_repo.into()))),
        ];
        w
    }

    #[test]
    fn who_lists_each_pane_that_publishes_a_session_with_its_branch_and_folder() {
        let t = Tmp::new("who");
        let w = who_world(&t);
        let (a, b, c) = (folder(&t, "a"), folder(&t, "b"), folder(&t, "c"));
        let list = format!("{HA}\tmain\t{a}\n{HB}\t(no branch)\t{b}\n{HA}\t(no repo)\t{c}\n");
        assert_eq!(go(&w, &["who"]), (Ok(()), list));
        let git = |d: &str| format!("git {d} symbolic-ref --quiet --short HEAD");
        assert_eq!(*w.calls.borrow(), ["panes".to_string(), git(&a), git(&b), git(&c)]);
    }

    #[test]
    fn who_prints_no_folder_for_a_folder_that_is_none_and_runs_no_git_there() {
        let t = Tmp::new("whonodir");
        std::fs::write(t.join("file"), "").unwrap();
        let mut w = world(&t);
        // "src" is a folder of the test's cwd, the package root, but no absolute path
        let gone = t.join("gone (deleted)").display().to_string();
        let dirs = [String::new(), "src".into(), gone, t.join("file").display().to_string()];
        let ids = ["%1", "%2", "%3", "%4"];
        w.panes = Some(ids.iter().zip(&dirs).map(|(id, d)| listed(id, UA, d)).collect());
        let list: String = dirs.iter().map(|d| format!("{HA}\t(no folder)\t{d}\n")).collect();
        assert_eq!(go(&w, &["who"]), (Ok(()), list));
        assert_eq!(*w.calls.borrow(), ["panes"]);
    }

    #[test]
    fn who_prints_nothing_when_no_pane_publishes_a_session() {
        let t = Tmp::new("whonone");
        let mut w = world(&t);
        w.panes = Some(vec![listed("%1", "", &folder(&t, "a"))]);
        assert_eq!(go(&w, &["who"]), (Ok(()), String::new()));
    }

    #[test]
    fn who_refuses_a_pane_not_in_the_list_and_a_tmux_that_failed() {
        let t = Tmp::new("whono");
        let mut w = who_world(&t);
        w.vars.remove(0);
        let no_pane = no("not in a tmux pane: TMUX must be set and TMUX_PANE must be %N");
        assert_eq!(go(&w, &["who"]), (no_pane, String::new()));
        assert!(w.calls.borrow().is_empty(), "no tmux call before the pane is known");
        let mut w = who_world(&t);
        w.vars[1].1 = "%9".into();
        let not_listed = no("pane %9 is not a pane of this tmux server");
        assert_eq!(go(&w, &["who"]), (not_listed, String::new()));
        assert_eq!(*w.calls.borrow(), ["panes"], "no git before the pane is in the list");
        let mut w = who_world(&t);
        w.panes = Some(Vec::new());
        let empty = no("pane %1 is not a pane of this tmux server");
        assert_eq!(go(&w, &["who"]), (empty, String::new()), "an empty list is not one of no sessions");
        w.panes = None;
        let failed = no("cannot list the panes of this tmux server: tmux failed");
        assert_eq!(go(&w, &["who"]), (failed, String::new()));
    }

    #[test]
    fn who_prints_no_line_when_a_branch_cannot_be_read() {
        let t = Tmp::new("whogit");
        let mut w = who_world(&t);
        let dubious = "fatal: detected dubious ownership in repository at '/r'\nTo add an exception\n";
        w.git[1].1 = Err((Some(128), dubious.into()));
        let b = folder(&t, "b");
        let why = format!("cannot read the branch of {b}: fatal: detected dubious ownership in repository at '/r'");
        assert_eq!(go(&w, &["who"]), (no(&why), String::new()), "nor the line before it");
    }

    #[test]
    fn who_says_when_it_cannot_print_the_list() {
        let t = Tmp::new("whoout");
        let args = ["who".to_string()];
        assert_eq!(run(&args, &who_world(&t), &mut Shut), no("cannot print the list: closed"));
    }

    #[test]
    fn branch_of_reads_the_answer_to_symbolic_ref() {
        let of = |said: Said| branch_of("/r", said);
        assert_eq!(of(Ok("main\n".into())), Ok("main".into()));
        assert_eq!(of(Ok("feat/x".into())), Ok("feat/x".into()));
        assert_eq!(of(Err((Some(1), String::new()))), Ok("(no branch)".into()));
        // a trace variable writes on stderr, and the exit code still decides
        let trace = "12:00:00.000000 git.c:463               trace: built-in: git symbolic-ref\n";
        assert_eq!(of(Err((Some(1), trace.into()))), Ok("(no branch)".into()));
        let not_repo = "fatal: not a git repository (or any of the parent directories): .git\n";
        assert_eq!(of(Err((Some(128), not_repo.into()))), Ok("(no repo)".into()));
        let mount = "fatal: not a git repository (or any parent up to mount point /mnt)\nStopping at \
                     filesystem boundary (GIT_DISCOVERY_ACROSS_FILESYSTEM not set).\n";
        assert_eq!(of(Err((Some(128), mount.into()))), Ok("(no repo)".into()));
        let traced = format!("{trace}{not_repo}");
        assert_eq!(of(Err((Some(128), traced))), Ok("(no repo)".into()));
        let refused = |why: &str| Err(format!("cannot read the branch of /r: {why}"));
        let first = not_repo.trim_end();
        assert_eq!(of(Err((Some(2), not_repo.into()))), refused(first), "no fatal error");
        let other: Said = Err((Some(128), "warning: w\nfatal: detected dubious ownership\n".into()));
        assert_eq!(of(other), refused("warning: w"), "other words: git's first line");
        let inside: Said = Err((Some(128), " fatal: not a git repository\n".into()));
        assert_eq!(of(inside), refused(" fatal: not a git repository"), "the words open a line");
        // an empty first line names the exit code, and said names a signal
        assert_eq!(of(Err((Some(128), String::new()))), refused("git exited 128"));
        assert_eq!(of(Err((Some(128), "\nfatal: x\n".into()))), refused("git exited 128"));
        let killed = "git was killed by signal 9";
        assert_eq!(of(Err((None, killed.into()))), refused(killed));
        let spawn = "No such file or directory (os error 2)";
        assert_eq!(of(Err((None, spawn.into()))), refused(spawn));
        // the folder and git's line are cleaned, so the refusal stays one line
        let bad = Err((Some(128), "fatal: \u{1b}[31m\u{202e}bad\nmore".into()));
        assert_eq!(branch_of("/a\nb", bad), Err("cannot read the branch of /ab: fatal: [31mbad".into()));
    }

    #[test]
    fn who_line_is_three_fields_on_tabs_each_cleaned() {
        assert_eq!(who_line(HA, "main", "/w"), format!("{HA}\tmain\t/w\n"));
        assert_eq!(who_line("s\tx", "b\u{1b}[1m\u{202e}r", "/a\tb\nc"), "s x\tb[1mr\t/a bc\n");
    }
}
