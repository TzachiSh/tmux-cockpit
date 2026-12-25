//! `cockpit-tui msg send|read|list|who` (#1575, epic #1573): one agent session's message to
//! another, kept in a private store under XDG state, a session's unread messages (#2670), and the
//! sessions that can receive one.
//! docs/reference/states.md, "Messages between sessions".
use crate::data::PaneDir;
use crate::data::gitsafe::{BRANCH, OnBranch, Said, branch_said};
use crate::store::{FILE_MAX, create_file, euid, own_dir, own_leaf, present_dir, shown};
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const USAGE: &str = "usage: cockpit-tui msg send --launcher <path> --session <id> <to> <summary-file> <body-file>
       cockpit-tui msg read --session <id> <msg_id>
       cockpit-tui msg list --launcher <path> --session <id>
       cockpit-tui msg who";
/// Why a send with no `--launcher` is refused: it was run as the board itself, so its fetch line
/// would name the board, and the receiver's read would skip scripts/cockpit-msg, which takes the
/// state folder from the tmux server under Claude Code's env scrub (#1751).
const DIRECT: &str = "send runs only through scripts/cockpit-msg, which names itself in the fetch line: run cockpit-msg send";
/// The summary line's bytes, its newline not counted.
const SUMMARY_MAX: usize = 200;
/// What a send reads of the summary file, and list of a stored summary: a line at the most, its
/// newline, and one byte more to tell a longer file. SUMMARY_MAX + 2, written out so it stays a
/// constant.
const SUMMARY_READ: u64 = 202;
/// The calling pane's id and session in one display-message: a pane that is not there
/// answers with no id, or with another one.
const PANE_FMT: &str = "#{pane_id}\u{1f}#{@cockpit_session}";
/// What who prints in place of a branch. A ref name holds no space (git check-ref-format), so
/// no branch reads as one of these.
const DETACHED: &str = "(no branch)";
const NO_REPO: &str = "(no repo)";
const NO_FOLDER: &str = "(no folder)";
/// The most links [`chain`] follows, so a loop of links or a long chain cannot hold up a list or
/// a read (#2676). A pane's /clears past it leave their oldest folders out of the walk.
const LINKS_MAX: usize = 16;
/// What [`chain`] reads of a link: a session id, its newline, and one byte more to tell a longer
/// file.
const LINK_READ: u64 = 38;
/// Who's stderr line when a pane's label field is empty, in [`crate::data::AGENTS_UNREAD`]'s words
/// (#2683).
fn unlabeled_line() -> String {
    format!("cockpit-tui: msg: who leaves a label empty: {}", crate::data::AGENTS_UNREAD)
}

/// What a command reads from outside, and the line it says on stderr without ending. [`main`]
/// hands it the real ones, a test its own.
trait World {
    fn var(&self, name: &str) -> Option<String>;
    fn tmux(&self, args: &[&str]) -> Option<String>;
    /// Every pane's id, session and work folder off the one pane listing, or why there is none:
    /// tmux failed the call, or cut the listing at each read (#2718).
    fn panes(&self) -> Result<Vec<PaneDir>, String>;
    /// git `args` in `dir`, with git's own words when it fails.
    fn git(&self, dir: &str, args: &[&str]) -> Said;
    fn now(&self) -> SystemTime;
    fn random(&self) -> io::Result<[u8; 16]>;
    /// Whether `path` is a file, or why it cannot be looked at: the launcher the fetch lines of a
    /// send and of a list name (#1751, #2670).
    fn is_file(&self, path: &Path) -> io::Result<bool>;
    /// A line on stderr that ends nothing: who's word on the labels it could not read (#2683), and
    /// the walk's on a link past its bound (#2676).
    fn note(&self, line: &str);
}

struct Os;

impl World for Os {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn tmux(&self, args: &[&str]) -> Option<String> {
        crate::data::tmux(args)
    }

    fn panes(&self) -> Result<Vec<PaneDir>, String> {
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

    fn is_file(&self, path: &Path) -> io::Result<bool> {
        std::fs::metadata(path).map(|m| m.is_file())
    }

    fn note(&self, line: &str) {
        crate::out::err_line(line);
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
        launcher: String,
        session: String,
        to: String,
        summary: PathBuf,
        body: PathBuf,
    },
    Read {
        session: String,
        id: String,
    },
    List {
        launcher: String,
        session: String,
    },
    Who,
}

/// `cockpit-tui msg ...`: exit 0 done, 1 refused with one line on stderr, 2 usage.
pub fn main(args: &[String]) -> i32 {
    let done = run(args, &Os, &mut io::stdout().lock());
    let (code, line) = exit_code(done);
    if let Some(l) = line {
        crate::out::err_line(l);
    }
    code
}

/// The exit code, and on `Err` the line that says why, which [`main`] writes through
/// [`crate::out::err_line`].
fn exit_code(done: Result<(), Fail>) -> (i32, Option<String>) {
    match done {
        Ok(()) => (0, None),
        Err(Fail::Usage) => (2, Some(USAGE.to_string())),
        Err(Fail::Refused(why)) => (1, Some(format!("cockpit-tui: msg: {why}"))),
    }
}

fn parse(args: &[String]) -> Result<Cmd, Fail> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a[..] {
        ["send", "--launcher", launcher, "--session", session, to, summary, body] => Ok(Cmd::Send {
            launcher: launcher.into(),
            session: session.into(),
            to: to.into(),
            summary: summary.into(),
            body: body.into(),
        }),
        // #1751: a send that names no launcher is the board run as itself.
        ["send", first, ..] if first != "--launcher" => Err(Fail::Refused(DIRECT.into())),
        ["read", "--session", session, id] => Ok(Cmd::Read {
            session: session.into(),
            id: id.into(),
        }),
        ["list", "--launcher", launcher, "--session", session] => Ok(Cmd::List {
            launcher: launcher.into(),
            session: session.into(),
        }),
        ["who"] => Ok(Cmd::Who),
        _ => Err(Fail::Usage),
    }
}

fn run(args: &[String], w: &dyn World, out: &mut dyn Write) -> Result<(), Fail> {
    match parse(args)? {
        Cmd::Send {
            launcher,
            session,
            to,
            summary,
            body,
        } => {
            let me = caller(w, &session)?;
            let (id, lines) = send(w, &me, &to, &launcher, &summary, &body)?;
            let said = out.write_all(lines.as_bytes()).and_then(|()| out.flush());
            said.map_err(|e| format!("message {id} is stored, but its three lines could not be printed: {e}"))?;
        }
        Cmd::Read { session, id } => {
            let me = caller(w, &session)?;
            read(w, &me, &id, out)?;
        }
        Cmd::List { launcher, session } => {
            let me = caller(w, &session)?;
            list(w, &me, &launcher, out)?;
        }
        Cmd::Who => who(w, out)?,
    }
    Ok(())
}

/// The sessions that can receive: a [`who_line`] for each of the [`receivers`], all off one
/// list of the panes, in its order. The list is written once every line is known, so a refusal
/// before that write prints none of it. A pane whose label is unread, as tmux did not answer the
/// read of the agent list, has an empty label field, and once the list is out one [`unlabeled_line`]
/// line on stderr says why, however many such panes (#2683).
fn who(w: &dyn World, out: &mut dyn Write) -> Result<(), String> {
    let pane = in_pane(w.var("TMUX").as_deref(), w.var("TMUX_PANE").as_deref())?;
    let panes = listed_panes(w)?;
    if !panes.iter().any(|p| p.id == pane) {
        return Err(format!("pane {pane} is not a pane of this tmux server"));
    }
    let (mut list, mut unlabeled) = (String::new(), false);
    for (sid, p) in receivers(&panes) {
        // git -C runs only in a folder: an empty one would read the cwd's repo
        let branch = if crate::data::workdir::holds(&p.dir) {
            branch_of(&p.dir, w.git(&p.dir, &BRANCH))?
        } else {
            NO_FOLDER.to_string()
        };
        // `cockpit-tui label`'s spelling, its dot always `·`
        let label = p.label.as_ref().map(|l| l.spelled("·"));
        unlabeled |= label.is_none();
        list.push_str(&who_line(&sid, &branch, &p.dir, label.as_deref().unwrap_or("")));
    }
    let said = out.write_all(list.as_bytes()).and_then(|()| out.flush());
    said.map_err(|e| format!("cannot print the list: {e}"))?;
    if unlabeled {
        w.note(&unlabeled_line());
    }
    Ok(())
}

/// The branch `dir` is on, as gitsafe's [`branch_said`] reads git's answer to [`BRANCH`]: a
/// detached HEAD is [`DETACHED`], a folder in no repository [`NO_REPO`], and any other failure a
/// refusal with its line.
fn branch_of(dir: &str, said: Said) -> Result<String, String> {
    match branch_said(said) {
        Ok(OnBranch::Named(b)) => Ok(b),
        Ok(OnBranch::Detached) => Ok(DETACHED.into()),
        Ok(OnBranch::NoRepo) => Ok(NO_REPO.into()),
        Err(why) => {
            let clean = crate::pick::clean;
            Err(format!("cannot read the branch of {}: {}", clean(dir), clean(&why)))
        }
    }
}

/// One line of who, `<session>\t<branch>\t<folder>\t<label>`. The session is the address, and the
/// label, how a message names the pane, only helps a reader find it: two panes can share one. The
/// label comes last, so a board older than it prints the same first three fields.
/// [`crate::pick::clean`] makes a tab in a field a space and drops a newline and any other
/// character [`crate::pick::breaks_line`] names, so no field can start another field or another
/// line. The label keeps its first [`crate::data::LABEL_MAX`] characters.
fn who_line(sid: &str, branch: &str, dir: &str, label: &str) -> String {
    let clean = crate::pick::clean;
    let label = one_line(label);
    format!("{}\t{}\t{}\t{label}\n", clean(sid), clean(branch), clean(dir))
}

/// `s` as a one-line list keeps a field of a pane's label: [`crate::pick::clean`]'s, cut to its first
/// [`crate::data::LABEL_MAX`] characters. who prints a label so (#2683), and a start note a sender's
/// name (#2672).
fn one_line(s: &str) -> String {
    crate::pick::clean(s).chars().take(crate::data::LABEL_MAX).collect()
}

/// The calling session (epic #1573, D9): the session the pane `$TMUX_PANE` publishes, which
/// `given` must be.
fn caller(w: &dyn World, given: &str) -> Result<String, String> {
    let pane = in_pane(w.var("TMUX").as_deref(), w.var("TMUX_PANE").as_deref())?;
    let me = hex_of(&published(&pane, |a| w.tmux(a))?);
    if given != me {
        return Err(format!("--session is not the session of pane {pane}"));
    }
    Ok(me)
}

/// The pane a run is in: `$TMUX` names its server, `$TMUX_PANE` the pane. A hook's dispatched
/// verb, a sub verb or `session`, asks it too ([`crate::hook`], #2119, #2112).
pub(crate) fn in_pane(tmux: Option<&str>, pane: Option<&str>) -> Result<String, String> {
    match (tmux, pane) {
        (Some(t), Some(p)) if !t.is_empty() && crate::board::is_pane_id(p) => Ok(p.to_string()),
        _ => Err("not in a tmux pane: TMUX must be set and TMUX_PANE must be %N".into()),
    }
}

/// The session id `pane` holds in `@cockpit_session`, as the hooks save it: the UUID
/// [`crate::board::is_session_id`] takes. It is the read of a pane's session for [`caller`] and for
/// `cockpit-tui trace` ([`crate::hook::trace_main`], #2119), one display-message of [`PANE_FMT`]
/// through `tmux`. `tmux` answers `None` when tmux failed, which is a refusal of its own, never "no
/// session".
pub(crate) fn published(pane: &str, tmux: impl FnOnce(&[&str]) -> Option<String>) -> Result<String, String> {
    let answer = tmux(&["display-message", "-p", "-t", pane, PANE_FMT]);
    let a = answer.ok_or_else(|| format!("cannot read pane {pane}: tmux failed"))?;
    let value = crate::data::pane_answer(pane, &a).ok_or_else(|| format!("pane {pane} is not a pane of this tmux server"))?;
    let found = crate::board::is_session_id(&value).then_some(value);
    found.ok_or_else(|| format!("pane {pane} publishes no session in @cockpit_session"))
}

/// A session id as every contract id is written: the one form the hooks save
/// ([`crate::board::is_session_id`], #1589), its dashes dropped. `None` for any other value.
pub(crate) fn sid_hex(id: &str) -> Option<String> {
    crate::board::is_session_id(id).then(|| hex_of(id))
}

/// A session id with its dashes dropped. The caller has already checked `id` with
/// [`crate::board::is_session_id`].
pub(crate) fn hex_of(id: &str) -> String {
    id.replace('-', "")
}

/// An id as the contracts write one: 16 to 64 lowercase hex (contracts/README.md).
fn is_id(s: &str) -> bool {
    (16..=64).contains(&s.len()) && crate::panel::changes::is_hex(s)
}

/// The panes of [`World::panes`], the list who prints and send and list check, or the refusal
/// with why there is none: tmux's words for a failed call, or that it cut the listing at each
/// read (#2718).
fn listed_panes(w: &dyn World) -> Result<Vec<PaneDir>, String> {
    w.panes().map_err(|why| format!("cannot list the panes of this tmux server: {why}"))
}

/// The sessions that can receive (#1668): each pane of `panes` that publishes a session, with
/// that session's id, in the list's order. who prints each, send takes a `<to>` only when it is
/// one of them, and list a `--session` likewise.
fn receivers(panes: &[PaneDir]) -> impl Iterator<Item = (String, &PaneDir)> {
    panes.iter().filter_map(|p| sid_hex(&p.session).map(|s| (s, p)))
}

/// `tmux-cockpit` in the state folder, by [`crate::store::state_root`], the one XDG rule (#1508),
/// or why there is none. `cockpit-tui accounts` reads its accounts' readings there (#1603).
pub(crate) fn state_root(state: Option<&str>, home: Option<&str>) -> Result<PathBuf, String> {
    crate::store::state_root(state, home).ok_or_else(|| "no state folder: neither XDG_STATE_HOME nor HOME is an absolute path".to_string())
}

/// One message from `me` to `to`: its msg_id, and the [`sent_lines`] to print. Every check that
/// needs no folder runs first, so a send refused by one makes none. The launcher's path is one of
/// them, so a send that could not print its fetch line stores nothing (#1583, #1751).
fn send(w: &dyn World, me: &str, to: &str, launcher: &str, summary: &Path, body: &Path) -> Result<(String, String), String> {
    if !receivers(&listed_panes(w)?).any(|(s, _)| s == to) {
        return Err("no pane of this tmux server publishes the session given as <to>".into());
    }
    let line = summary_line(&read_given(summary, "summary", SUMMARY_READ)?)?;
    let body = read_given(body, "body", u64::MAX)?;
    let word = launcher_word(w, launcher)?;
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
    let lines = sent_lines(&id, &line, &word, to);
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
/// [`SUMMARY_MAX`] bytes, and nothing [`unfit`] refuses: no tab, no control, bidi, line separator
/// or paragraph separator character, and no backtick.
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
/// character [`crate::pick::clean`] would change makes it no one line of plain text: a tab, or a
/// control, bidi, line separator or paragraph separator character. Text tools split at the
/// separators (#1677). The notice keeps backticks for the command it names.
fn unfit(s: &str) -> Option<&'static str> {
    if crate::pick::clean(s) != s {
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
pub(crate) fn sh_quote(s: &str) -> String {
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

/// The launcher's path as one shell word, for the fetch line (#1583, #1751): scripts/cockpit-msg
/// hands its own resolved path in `--launcher`, so the receiver's read passes through it and takes
/// the state folder by its rule. It must be absolute, since the receiver runs it from its own
/// folder, pass [`unfit`] and be a file that can be looked at now.
fn launcher_word(w: &dyn World, launcher: &str) -> Result<String, String> {
    let path = Path::new(launcher);
    if !path.is_absolute() {
        return Err(format!("the launcher {} is not an absolute path", shown(path)));
    }
    if let Some(why) = unfit(launcher) {
        return Err(format!("the launcher {} {why}", shown(path)));
    }
    match w.is_file(path) {
        Ok(true) => Ok(sh_quote(launcher)),
        Ok(false) => Err(format!("the launcher {} is not a file", shown(path))),
        Err(e) => Err(format!("cannot stat the launcher {}: {e}", shown(path))),
    }
}

/// What a send prints once the message is stored (#1583): the msg_id, the summary as stored, and
/// the [`fetch`] line.
fn sent_lines(id: &str, summary: &str, launcher: &str, to: &str) -> String {
    format!("{id}\n{summary}\n{}\n", fetch(launcher, to, id))
}

/// The command that prints the body of message `id` for its receiver `to`, the launcher's read,
/// `launcher` being its path as one shell word ([`launcher_word`], #1751). A send prints it, and
/// list names it for each message (#2670).
fn fetch(launcher: &str, to: &str, id: &str) -> String {
    format!("{launcher} read --session {to} {id}")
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
    let (refs, msg) = (root.join("refs"), root.join("msg"));
    let inbox = msg.join(to);
    let me = euid();
    for dir in [&refs, &msg, &inbox] {
        own_leaf(dir, me)?;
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
/// printed, in the folder that holds it ([`holder`]).
fn read(w: &dyn World, me: &str, id: &str, out: &mut dyn Write) -> Result<(), String> {
    if !is_id(id) {
        return Err("the msg_id given is not 16 to 64 lowercase hex".into());
    }
    let root = state_root(w.var("XDG_STATE_HOME").as_deref(), w.var("HOME").as_deref())?;
    let (msg, refs) = (root.join("msg"), root.join("refs"));
    let uid = euid();
    for dir in [&msg, &refs] {
        if !present_dir(dir, uid)? {
            return Err(format!("no message {id} for session {me}"));
        }
    }
    let held = holder(w, &msg, me, id)?;
    let inbox = msg.join(&held);
    envelope_in(&inbox, id, &held)?;
    let body = stored_ref(&refs, id, "body", "md", u64::MAX)?;
    let said = out.write_all(&body).and_then(|()| out.flush());
    said.map_err(|e| format!("cannot print the body of message {id}: {e}"))?;
    mark(&inbox.join("read"), id).map_err(|why| format!("cannot mark message {id} read: {why}"))
}

/// The session whose folder in `msg` holds message `id` to `me` (#2676): `me`'s own, else the
/// first older one of [`chain`] that holds it. Only a whole pane list tells which older folders
/// are still `me`'s, so with none the message must be in `me`'s own, and the refusal says why no
/// other folder was read.
fn holder(w: &dyn World, msg: &Path, me: &str, id: &str) -> Result<String, String> {
    let holds = |s: &str| -> Result<bool, String> {
        let inbox = msg.join(s);
        if !present_dir(&inbox, euid())? {
            return Ok(false);
        }
        match std::fs::symlink_metadata(inbox.join(format!("{id}.json"))) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(format!("cannot read message {id}: {e}")),
        }
    };
    if holds(me)? {
        return Ok(me.to_string());
    }
    let unlisted = |why: String| {
        format!("no message {id} in the folder of session {me}, and the folders of its sessions before a /clear went unread: {why}")
    };
    let live: Vec<String> = receivers(&listed_panes(w).map_err(unlisted)?).map(|(s, _)| s).collect();
    for held in chain(w, msg, me, &live)?.into_iter().skip(1) {
        if holds(&held)? {
            return Ok(held);
        }
    }
    Err(format!("no message {id} for session {me}"))
}

/// The folders in `msg` whose mail is `me`'s, by their session ids, `me`'s own first (#2676).
/// Each /clear in a pane links its new session's folder to the old one's, `<new>.prev` holding
/// the old id and a newline (the hook's session plugin), the id in the one form [`sid_hex`]
/// takes. The walk ends at a folder with no link, at an id it has seen, at one a pane of `live`
/// publishes, whose folder is that session's own again (a `claude --resume`), or after
/// [`LINKS_MAX`] links, where a link one further gets a note on stderr ([`World::note`]) that names
/// it, as its mail is left out. A link that cannot be read, or holds anything else, is a refusal that names it.
fn chain(w: &dyn World, msg: &Path, me: &str, live: &[String]) -> Result<Vec<String>, String> {
    let mut ids = vec![me.to_string()];
    while ids.len() <= LINKS_MAX {
        let link = msg.join(format!("{}.prev", ids[ids.len() - 1]));
        let text = match read_stored(&link, LINK_READ) {
            Ok(text) => text,
            Err(Bad::Missing) => break,
            Err(Bad::Link) => {
                return Err(format!(
                    "{} is a symbolic link; a link to an older session is read only as a file",
                    shown(&link)
                ));
            }
            Err(Bad::NotFile) => return Err(format!("{} is not a regular file", shown(&link))),
            Err(Bad::Io(e)) => return Err(format!("cannot read {}: {e}", shown(&link))),
        };
        let old = std::str::from_utf8(&text).ok().and_then(|t| t.strip_suffix('\n')).and_then(sid_hex);
        let old = old.ok_or_else(|| format!("{} holds no session id", shown(&link)))?;
        if ids.contains(&old) || live.contains(&old) {
            break;
        }
        ids.push(old);
    }
    let past = msg.join(format!("{}.prev", ids[ids.len() - 1]));
    if ids.len() > LINKS_MAX && std::fs::symlink_metadata(&past).is_ok() {
        w.note(&format!(
            "cockpit-tui: msg: {LINKS_MAX} links to older sessions were followed, and {} names one more, whose mail is left out",
            shown(&past)
        ));
    }
    Ok(ids)
}

/// The envelope of message `id` in `me`'s `inbox`, a regular file of at most [`FILE_MAX`] bytes
/// that passes [`check_envelope`]: what read and list take of it.
fn envelope_in(inbox: &Path, id: &str, me: &str) -> Result<Vec<u8>, String> {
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
    Ok(text)
}

/// The `what` of message `id` in `refs`, the file `<id>.<ext>`, at most `cap` bytes of it: the
/// body read prints, or the summary list prints.
fn stored_ref(refs: &Path, id: &str, what: &str, ext: &str, cap: u64) -> Result<Vec<u8>, String> {
    read_stored(&refs.join(format!("{id}.{ext}")), cap).map_err(|bad| match bad {
        Bad::Missing => format!("message {id} has no {what} in refs/"),
        Bad::Link => format!("the {what} of message {id} is a symbolic link; refs are read only as files"),
        Bad::NotFile => format!("the {what} of message {id} is not a regular file"),
        Bad::Io(e) => format!("cannot read the {what} of message {id}: {e}"),
    })
}

/// One unread message of [`unread_mail`]: its timestamp and msg_id, which the rows sort by, its
/// sender as its envelope names it, and its [`list_line`].
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Row {
    ts: String,
    id: String,
    from: String,
    line: String,
}

/// The messages to `me` that no read has marked, oldest first by the envelope's timestamp, then by
/// msg_id, with the pane list it took and `launcher`'s word ([`launcher_word`]), which each fetch line
/// names: what list prints (#2670) and the start note counts ([`start_note`], #2672). `me` must be a
/// session a pane of the list publishes, as send's `<to>` must: a pane the list leaves out, a cockpit
/// popup, passes [`caller`] and is refused here. A name in the inbox that is no `<msg_id>.json` is no
/// envelope, as put's temp files and read/ are not, and is left out. Each envelope is held as read
/// holds it ([`envelope_in`]), and its summary to [`summary_line`]: one that fails is a refusal that
/// names it, never a skip. The older folders [`chain`] links to `me`'s are read with it, each held to
/// its own session (#2676). It marks nothing and makes no folder: with no inbox there are none.
fn unread_mail(w: &dyn World, me: &str, launcher: &str) -> Result<(Vec<PaneDir>, String, Vec<Row>), String> {
    let panes = listed_panes(w)?;
    let live: Vec<String> = receivers(&panes).map(|(s, _)| s).collect();
    if !live.iter().any(|s| s == me) {
        return Err("no pane of this tmux server publishes the session given as --session".into());
    }
    let word = launcher_word(w, launcher)?;
    let root = state_root(w.var("XDG_STATE_HOME").as_deref(), w.var("HOME").as_deref())?;
    let (msg, refs) = (root.join("msg"), root.join("refs"));
    let uid = euid();
    let mut rows = Vec::new();
    if present_dir(&msg, uid)? {
        // held to the folder rule here; a refs/ that is not there leaves each summary missing
        present_dir(&refs, uid)?;
        for held in chain(w, &msg, me, &live)? {
            unread(&msg.join(&held), &refs, &held, me, &word, &mut rows)?;
        }
        rows.sort();
    }
    Ok((panes, word, rows))
}

/// The messages to `me` that no read has marked ([`unread_mail`]), one line each (#2670):
/// `<msg_id>\t<from>\t<summary>\t<fetch line>`. It is written once every line is known, so a refusal
/// prints none of it.
fn list(w: &dyn World, me: &str, launcher: &str, out: &mut dyn Write) -> Result<(), String> {
    let (_, _, rows) = unread_mail(w, me, launcher)?;
    let lines: String = rows.into_iter().map(|r| r.line).collect();
    let said = out.write_all(lines.as_bytes()).and_then(|()| out.flush());
    said.map_err(|e| format!("cannot print the list: {e}"))
}

/// What a session is told at its start (#2672): its id, as list takes it, and whether a new claude
/// process runs it: a SessionStart of `resume` whose hook names a claude process other than the one
/// the pane's @cockpit_claude_pid names. An interactive /resume, a /clear, and a resume whose hook
/// names no process are not, so their note says nothing of the process. The session plugin plans
/// it (hook/plugins/session.rs), and the dispatcher makes it once the writes are in. #2671:
/// `by_cockpit` when that new process runs in a pane `cockpit-tui resume restart` marked
/// `@cockpit_restarted`, which only a person's request does.
#[derive(Debug, PartialEq)]
pub struct Note {
    pub me: String,
    pub new_process: bool,
    pub by_cockpit: bool,
}

/// What the start note of a new claude process says of it (#2672).
const RESUMED: &str = concat!(
    "this session was resumed in a new claude process. ",
    "Background shells and sub-agents of the earlier process are not running in this one."
);

/// What the start note says after [`RESUMED`] of a claude `cockpit-tui resume restart` started
/// (#2671): R on the board, or the command run by hand. Auto mode restarts through
/// `accounts switch`, which sets no mark, so the words stay true.
const RESTARTED_BY: &str = "Cockpit restarted it in place, at a person's request.";

/// The most senders a start note names; it counts the rest (#2672).
const SENDERS_MAX: usize = 3;

/// The start note of `note` at unix second `now` (#2672), as the hook prints it for Claude Code: a
/// SessionStart's `additionalContext`. A new claude process's gives the time, that a new process runs
/// the session and that the earlier one's background shells and sub-agents are not running in it,
/// then for one `resume restart` started that cockpit restarted it ([`RESTARTED_BY`], #2671),
/// then the unread mail ([`waiting`]). Any other note is the time and the mail, and there is none with
/// nothing unread. The mail is [`unread_mail`]'s, list's walk and read rule, so the note counts what
/// list shows. `launcher` is COCKPIT_MSG, the cockpit-msg agent-state exports. With none, or on any
/// refusal of the mail's, the second part is the refusal, and the note says the process sentences
/// alone, when it has them, as they need no mail.
pub(crate) fn start_note(note: &Note, now: u64, launcher: Option<&str>) -> (Option<Value>, Result<(), String>) {
    let mail = launcher
        .ok_or_else(|| "COCKPIT_MSG is not set, so the session's start note cannot name cockpit-msg".to_string())
        .and_then(|l| unread_mail(&Os, &note.me, l).map_err(|why| format!("the session's start note cannot list the mail: {why}")));
    let mut text = format!("Cockpit, {}:", crate::panel::changes::utc(now));
    let mut said = false;
    if note.new_process {
        text.push(' ');
        text.push_str(RESUMED);
        said = true;
    }
    if note.by_cockpit {
        text.push(' ');
        text.push_str(RESTARTED_BY);
    }
    let listed = mail.map(|(panes, word, rows)| {
        if !rows.is_empty() {
            text.push(' ');
            text.push_str(&waiting(&rows, &panes, &word, &note.me));
            said = true;
        }
    });
    let line = said.then(|| json!({"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": text}}));
    (line, listed)
}

/// The start note's sentence on `rows`, the unread mail of `me` (#2672): how many wait and from whom,
/// the sender of the most first, then of the oldest, the first [`SENDERS_MAX`] named and the rest
/// counted, and the list that shows them, by its launcher `word`. A sender is named by the label of the
/// first pane of `panes` that publishes it (#2683), and by its session id when none does or its label
/// is unread, as [`one_line`] keeps a field. A label is a field another session can write, as a
/// window's title, so each name goes in double quotes with any backtick or double quote dropped.
fn waiting(rows: &[Row], panes: &[PaneDir], word: &str, me: &str) -> String {
    let mut from: Vec<(&str, usize)> = Vec::new();
    for r in rows {
        match from.iter_mut().find(|e| e.0 == r.from) {
            Some(e) => e.1 += 1,
            None => from.push((r.from.as_str(), 1)),
        }
    }
    // a stable sort: the oldest first among senders of as many
    from.sort_by_key(|e| std::cmp::Reverse(e.1));
    let name = |f: &str| {
        let label = receivers(panes).find(|(s, _)| s == f).and_then(|(_, p)| p.label.clone());
        let n = one_line(&label.map_or_else(|| f.to_string(), |l| l.spelled("·")));
        format!("\"{}\"", n.replace(['`', '"'], ""))
    };
    let named: Vec<String> = from
        .iter()
        .take(SENDERS_MAX)
        .map(|&(f, n)| format!("{n} from {}", name(f)))
        .collect();
    let rest = match from.len().saturating_sub(SENDERS_MAX) {
        0 => String::new(),
        1 => " and 1 more sender".into(),
        n => format!(" and {n} more senders"),
    };
    let (count, them) = match rows.len() {
        1 => ("1 unread message waits".to_string(), "it"),
        n => (format!("{n} unread messages wait"), "them"),
    };
    format!("{count}: {}{rest}; `{word} list --session {me}` lists {them}.", named.join(", "))
}

/// The [`list_line`] of each message in `inbox`, the folder of the session `held`, that no read
/// has marked, added to `rows`. A folder that is not there holds none.
fn unread(inbox: &Path, refs: &Path, held: &str, me: &str, launcher: &str, rows: &mut Vec<Row>) -> Result<(), String> {
    let uid = euid();
    if !present_dir(inbox, uid)? {
        return Ok(());
    }
    let marks = inbox.join("read");
    let marked = present_dir(&marks, uid)?;
    let cannot = |e: io::Error| format!("cannot read {}: {e}", shown(inbox));
    for entry in std::fs::read_dir(inbox).map_err(cannot)? {
        let name = entry.map_err(cannot)?.file_name();
        let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".json")).filter(|n| is_id(n)) else {
            continue;
        };
        let seen = marked && marks.join(id).try_exists().map_err(cannot)?;
        if !seen {
            rows.push(list_line(inbox, refs, id, held, me, launcher)?);
        }
    }
    Ok(())
}

/// Message `id`'s [`Row`]: its line of [`list`], after its timestamp, its msg_id and its sender. Its
/// envelope is held to `held`, the session whose folder keeps it, and its fetch line is `me`'s.
/// The sender is cleaned as who cleans a field ([`who_line`]); the msg_id, the summary and the
/// fetch line passed their checks.
fn list_line(inbox: &Path, refs: &Path, id: &str, held: &str, me: &str, launcher: &str) -> Result<Row, String> {
    let v: Value = serde_json::from_slice(&envelope_in(inbox, id, held)?).unwrap_or_default();
    let (Some(ts), Some(from)) = (v["timestamp"].as_str(), v["from"].as_str()) else {
        return Err(format!("message {id} names no sender or no time"));
    };
    let summary = summary_line(&stored_ref(refs, id, "summary", "txt", SUMMARY_READ)?).map_err(|why| format!("message {id}: {why}"))?;
    let line = format!("{id}\t{}\t{summary}\t{}\n", crate::pick::clean(from), fetch(launcher, me, id));
    Ok(Row {
        ts: ts.to_string(),
        id: id.to_string(),
        from: from.to_string(),
        line,
    })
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
    use crate::data::Label;
    use std::cell::RefCell;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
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
    /// The launcher's path the sends name (#1751).
    const LAUNCHER: &str = "/opt/cockpit/scripts/cockpit-msg";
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
        /// display-message's answer
        pane: Option<String>,
        /// pane_dirs' list, and git's answer for each folder (#1575)
        panes: Result<Vec<PaneDir>, String>,
        git: Vec<(String, Said)>,
        random: Option<[u8; 16]>,
        now: SystemTime,
        calls: RefCell<Vec<String>>,
        /// is_file's answer for the launcher, `Err` holding the error's words (#1583, #1751)
        launcher_file: Result<bool, &'static str>,
        /// each note, in order (#2683)
        notes: RefCell<Vec<String>>,
    }

    impl World for Fake {
        fn var(&self, name: &str) -> Option<String> {
            self.vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone())
        }

        fn tmux(&self, args: &[&str]) -> Option<String> {
            self.calls.borrow_mut().push(args.join(" "));
            match args.first() {
                Some(&"display-message") => self.pane.clone(),
                _ => None,
            }
        }

        fn panes(&self) -> Result<Vec<PaneDir>, String> {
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

        fn is_file(&self, _: &Path) -> io::Result<bool> {
            self.launcher_file.map_err(io::Error::other)
        }

        fn note(&self, line: &str) {
            self.notes.borrow_mut().push(line.into());
        }
    }

    /// A run from pane %1, which publishes A, on a server whose list holds %1 publishing A and %2
    /// publishing B.
    fn world(t: &Path) -> Fake {
        Fake {
            vars: vec![
                ("TMUX", "/s/default,1,0".into()),
                ("TMUX_PANE", "%1".into()),
                ("XDG_STATE_HOME", t.join("state").display().to_string()),
            ],
            pane: Some(format!("%1\u{1f}{UA}\n")),
            panes: Ok(vec![listed("%1", UA, ""), listed("%2", UB, "")]),
            git: Vec::new(),
            random: Some(RAND),
            now: UNIX_EPOCH + Duration::from_secs(NOW),
            calls: RefCell::default(),
            launcher_file: Ok(true),
            notes: RefCell::default(),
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
        go(w, &["send", "--launcher", LAUNCHER, "--session", HA, HB, &s, &b])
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
            launcher: "/l".into(),
            session: "s".into(),
            to: "t".into(),
            summary: "f".into(),
            body: "b".into(),
        };
        let sent = args(&["send", "--launcher", "/l", "--session", "s", "t", "f", "b"]);
        assert_eq!(parse(&sent), Ok(send));
        let read = Cmd::Read {
            session: "s".into(),
            id: "i".into(),
        };
        assert_eq!(parse(&args(&["read", "--session", "s", "i"])), Ok(read));
        assert_eq!(parse(&args(&["who"])), Ok(Cmd::Who));
        // #1751: a send with no --launcher first is the board run as itself, whatever follows.
        let directs: [&[&str]; 4] = [
            &["send", "--session", "s", "t", "f", "b"],
            &["send", "--session", "s", "t", "f"],
            &["send", "--sess", "s", "t", "f", "b"],
            &["send", "s"],
        ];
        for direct in directs {
            assert_eq!(parse(&args(direct)), Err(Fail::Refused(DIRECT.into())), "{direct:?}");
        }
        let bads: [&[&str]; 11] = [
            &[],
            &["send"],
            &["send", "--launcher"],
            &["send", "--launcher", "/l", "--session", "s", "t", "f"],
            &["send", "--launcher", "/l", "--session", "s", "t", "f", "b", "x"],
            &["send", "--launcher", "/l", "--sess", "s", "t", "f", "b"],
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
        assert_eq!(exit_code(Ok(())), (0, None));
        let usage = "usage: cockpit-tui msg send --launcher <path> --session <id> <to> <summary-file> <body-file>\n       cockpit-tui msg read --session <id> <msg_id>\n       cockpit-tui msg list --launcher <path> --session <id>\n       cockpit-tui msg who";
        assert_eq!(exit_code(Err(Fail::Usage)), (2, Some(usage.to_string())));
        let refused = exit_code(Err(Fail::Refused("why".into())));
        assert_eq!(refused, (1, Some("cockpit-tui: msg: why".to_string())));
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
    fn published_reads_the_pane_id_and_its_session() {
        let read = |answer: Option<&str>| published("%1", |_| answer.map(str::to_string));
        assert_eq!(read(Some(format!("%1\u{1f}{UA}\n").as_str())), Ok(UA.to_string()));
        assert_eq!(read(Some(format!("%1\u{1f}{UA}").as_str())), Ok(UA.to_string()));
        let tmux = Err("cannot read pane %1: tmux failed".to_string());
        assert_eq!(read(None), tmux);
        let gone = Err("pane %1 is not a pane of this tmux server".to_string());
        assert_eq!(read(Some("\u{1f}\n")), gone);
        assert_eq!(read(Some(format!("%2\u{1f}{UA}\n").as_str())), gone);
        assert_eq!(read(Some("%1\n")), Err("pane %1 publishes no session in @cockpit_session".into()));
        let none = Err("pane %1 publishes no session in @cockpit_session".to_string());
        assert_eq!(read(Some("%1\u{1f}\n")), none);
        assert_eq!(read(Some("%1\u{1f}not-a-uuid\n")), none);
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
    fn receivers_reads_only_uuids_off_the_list() {
        let upper = UB.to_uppercase();
        let ids = [
            ("%1", UA),
            ("%2", ""),
            ("%3", "not-a-uuid"),
            ("%4", HB),
            ("%5", upper.as_str()),
            ("%6", UB),
            ("%7", UA),
        ];
        let panes: Vec<PaneDir> = ids.iter().map(|(id, s)| listed(id, s, "")).collect();
        let got: Vec<(String, &str)> = receivers(&panes).map(|(s, p)| (s, p.id.as_str())).collect();
        let want = [(HA.to_string(), "%1"), (HB.to_string(), "%6"), (HA.to_string(), "%7")];
        assert_eq!(got, want, "no empty session, bare hex id or upper-case UUID, and the list's order");
        assert_eq!(receivers(&[]).count(), 0);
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
    fn launcher_word_is_the_quoted_absolute_path_of_a_file_that_is_there() {
        let mut w = world(Path::new("/nowhere"));
        assert_eq!(launcher_word(&w, LAUNCHER), Ok(format!("'{LAUNCHER}'")));
        let quoted = launcher_word(&w, "/opt/it's here/cockpit-msg");
        assert_eq!(quoted, Ok(r"'/opt/it'\''s here/cockpit-msg'".into()));
        let relative = "the launcher scripts/cockpit-msg is not an absolute path";
        assert_eq!(launcher_word(&w, "scripts/cockpit-msg"), Err(relative.into()));
        let lines = "the launcher /opt/ab/cockpit-msg is not one line of plain text";
        assert_eq!(launcher_word(&w, "/opt/a\nb/cockpit-msg"), Err(lines.into()));
        let tick = "the launcher /opt/a`b/cockpit-msg holds a backtick";
        assert_eq!(launcher_word(&w, "/opt/a`b/cockpit-msg"), Err(tick.into()));
        w.launcher_file = Ok(false);
        assert_eq!(launcher_word(&w, LAUNCHER), Err(format!("the launcher {LAUNCHER} is not a file")));
        w.launcher_file = Err("gone");
        assert_eq!(
            launcher_word(&w, LAUNCHER),
            Err(format!("cannot stat the launcher {LAUNCHER}: gone"))
        );
    }

    #[test]
    fn sent_lines_are_the_msg_id_the_summary_and_the_fetch_command() {
        let want = format!("{ID}\nhello from A\n'/x y/c' read --session {HB} {ID}\n");
        assert_eq!(sent_lines(ID, "hello from A", "'/x y/c'", HB), want);
    }

    /// A send whose fetch line could not name its launcher refuses before it makes any folder.
    #[test]
    fn a_send_whose_launcher_cannot_be_named_stores_nothing() {
        let t = Tmp::new("nolauncher");
        std::fs::write(t.join("sum"), "hi\n").unwrap();
        std::fs::write(t.join("body"), "b\n").unwrap();
        let (s, b) = (t.join("sum").display().to_string(), t.join("body").display().to_string());
        let relative = "the launcher cockpit-msg is not an absolute path".to_string();
        let tick = "the launcher /x/a`b holds a backtick".to_string();
        let cases: [(&str, Result<bool, &'static str>, String); 3] = [
            ("cockpit-msg", Ok(true), relative),
            ("/x/a`b", Ok(true), tick),
            (LAUNCHER, Err("gone"), format!("cannot stat the launcher {LAUNCHER}: gone")),
        ];
        for (launcher, file, why) in cases {
            let mut w = world(&t);
            w.launcher_file = file;
            let sent = go(&w, &["send", "--launcher", launcher, "--session", HA, HB, &s, &b]);
            assert_eq!(sent, (no(&why), String::new()));
        }
        // The launcher is checked before the random bytes (#1677): with neither, it refuses.
        let mut w = world(&t);
        (w.launcher_file, w.random) = (Err("gone"), None);
        let first = no(&format!("cannot stat the launcher {LAUNCHER}: gone"));
        assert_eq!(send_ab(&w, &t, "hi\n", "b\n"), (first, String::new()));
        assert!(!t.join("state").exists());
    }

    /// A send with no `--launcher` is the board run as itself (#1751): it is refused before it
    /// asks tmux anything or makes any folder, and its line names scripts/cockpit-msg.
    #[test]
    fn a_send_run_as_the_board_itself_is_refused_and_names_cockpit_msg() {
        let t = Tmp::new("direct");
        std::fs::write(t.join("sum"), "hi\n").unwrap();
        std::fs::write(t.join("body"), "b\n").unwrap();
        let (s, b) = (t.join("sum").display().to_string(), t.join("body").display().to_string());
        let w = world(&t);
        assert_eq!(go(&w, &["send", "--session", HA, HB, &s, &b]), (no(DIRECT), String::new()));
        assert!(DIRECT.contains("scripts/cockpit-msg"), "{DIRECT}");
        assert!(w.calls.borrow().is_empty(), "{:?}", w.calls.borrow());
        assert!(!t.join("state").exists());
    }

    /// The real World's read for the fetch line needs no tmux, so it runs on Os itself (#1583).
    #[test]
    fn os_tells_a_file_from_a_folder_and_a_gap() {
        let t = Tmp::new("os");
        let f = t.join("f");
        std::fs::write(&f, "x").unwrap();
        assert_eq!(Os.is_file(&f).ok(), Some(true));
        assert_eq!(Os.is_file(&t).ok(), Some(false));
        let gap = Os.is_file(&t.join("gone")).map_err(|e| e.kind());
        assert_eq!(gap, Err(io::ErrorKind::NotFound), "a gap is an error, not a false");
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
        if euid() == 0 {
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
        let lines = format!("{ID}\nhello from A\n'{LAUNCHER}' read --session {HB} {ID}\n");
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
        let calls = ["display-message -p -t %1 #{pane_id}\u{1f}#{@cockpit_session}", "panes"];
        assert_eq!(*w.calls.borrow(), calls);
    }

    #[test]
    fn send_refuses_a_session_no_pane_of_the_list_publishes() {
        let t = Tmp::new("sendlist");
        let mut w = world(&t);
        w.panes = Ok(vec![listed("%1", UA, "")]);
        let unknown = no("no pane of this tmux server publishes the session given as <to>");
        assert_eq!(send_ab(&w, &t, "hi\n", "b\n"), (unknown, String::new()));
        let calls = ["display-message -p -t %1 #{pane_id}\u{1f}#{@cockpit_session}", "panes"];
        assert_eq!(
            *w.calls.borrow(),
            calls,
            "the receivers come off who's list, not a list-panes of send's own"
        );
        assert!(!t.root().exists(), "a refused send makes no folder");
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
        let why = format!("{} is not a private folder: it has mode 755: chmod 700 it", refs.display());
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
        w.panes = Err("zz no list".into());
        assert_eq!(
            send_ab(&w, &t, "hi\n", "b\n").0,
            no("cannot list the panes of this tmux server: zz no list")
        );
        let mut w = world(&t);
        w.panes = Ok(vec![listed("%1", UA, "")]);
        let unknown = no("no pane of this tmux server publishes the session given as <to>");
        assert_eq!(send_ab(&w, &t, "hi\n", "b\n").0, unknown);
        let (s, b) = (t.join("sum").display().to_string(), t.join("body").display().to_string());
        let odd = ["send", "--launcher", LAUNCHER, "--session", HA, "x\ny", &s, &b];
        assert_eq!(go(&w, &odd).0, unknown, "<to> is not echoed");
        let over = no("the summary is over 200 bytes");
        assert_eq!(send_ab(&world(&t), &t, &"y".repeat(201), "b\n").0, over, "the read takes 202 bytes");
        let one_more = format!("{}\nx", "y".repeat(200));
        assert_eq!(send_ab(&world(&t), &t, &one_more, "b\n").0, over, "the 202nd byte decides it");
        std::fs::write(t.join("sum"), "hi\n").unwrap();
        let nobody = t.join("nobody").display().to_string();
        let gone = format!("cannot read the body file {nobody}: {}", os_error(libc::ENOENT));
        assert_eq!(
            go(&world(&t), &["send", "--launcher", LAUNCHER, "--session", HA, HB, &s, &nobody]).0,
            no(&gone)
        );
        let td = t.display().to_string();
        let folder = no(&format!("the summary file {td} is not a regular file"));
        assert_eq!(
            go(&world(&t), &["send", "--launcher", LAUNCHER, "--session", HA, HB, &td, &b]).0,
            folder
        );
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
        let unlink = libc::EISDIR;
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
        let args = ["send", "--launcher", LAUNCHER, "--session", HA, HB, &s, &b];
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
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
        if euid() == 0 {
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
        if euid() == 0 {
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
            assert_eq!(read_b(&t), not("has mode 750: chmod 700 it"), "{d}");
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::rename(&dir, &away).unwrap();
            symlink(&away, &dir).unwrap();
            assert_eq!(read_b(&t), not("is a symbolic link: remove it or pick another path"), "{d}");
            std::fs::remove_file(&dir).unwrap();
            std::fs::write(&dir, "").unwrap();
            assert_eq!(read_b(&t), not("is not a folder: remove it or pick another path"), "{d}");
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
        if euid() == 0 {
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
            "cannot mark message {ID} read: {} is not a private folder: it is not a folder: remove it or pick another path",
            read.display()
        );
        assert_eq!(read_b(&t), (no(&why), "b\n".into()));
        std::fs::remove_file(&read).unwrap();
        std::fs::create_dir(&read).unwrap();
        std::fs::set_permissions(&read, std::fs::Permissions::from_mode(0o700)).unwrap();
        let tmp = read.join(format!(".{ID}.{}.new", std::process::id()));
        std::fs::create_dir_all(tmp.join("x")).unwrap();
        let unlink = libc::EISDIR;
        let why = format!(
            "cannot mark message {ID} read: cannot write {}: {}",
            tmp.display(),
            os_error(unlink)
        );
        assert_eq!(read_b(&t), (no(&why), "b\n".into()));
        assert!(!read.join(ID).exists());
    }

    /// B lists its unread messages.
    fn list_b(t: &Path) -> (Result<(), Fail>, String) {
        go(&as_b(world(t)), &["list", "--launcher", LAUNCHER, "--session", HB])
    }

    /// A message from A to B with the summary given, the random bytes `r` and the clock `secs`
    /// past NOW.
    fn sent_at(t: &Path, secs: u64, r: [u8; 16], summary: &str) {
        let mut w = world(t);
        (w.random, w.now) = (Some(r), UNIX_EPOCH + Duration::from_secs(NOW + secs));
        assert_eq!(send_ab(&w, t, summary, "b\n").0, Ok(()));
    }

    /// The line list prints for message `id` from A to B.
    fn line_b(id: &str, summary: &str) -> String {
        format!("{id}\t{HA}\t{summary}\t'{LAUNCHER}' read --session {HB} {id}\n")
    }

    #[test]
    fn list_is_taken_in_its_one_shape() {
        let t = Tmp::new("listshape");
        assert_eq!(list_b(&t), (Ok(()), String::new()));
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let bads: [&[&str]; 7] = [
            &["list"],
            &["list", "--session", HB],
            &["list", "--launcher", LAUNCHER],
            &["list", "--launcher", LAUNCHER, "--session"],
            &["list", "--launcher", LAUNCHER, "--session", HB, "x"],
            &["list", "--session", HB, "--launcher", LAUNCHER],
            &["list", "--launcher", LAUNCHER, "--sess", HB],
        ];
        for bad in bads {
            assert_eq!(parse(&args(bad)), Err(Fail::Usage), "{bad:?}");
        }
    }

    #[test]
    fn list_prints_each_unread_message_oldest_first_with_its_fetch_line() {
        let t = Tmp::new("listorder");
        let (old, new) = ("ab".repeat(16), "cd".repeat(16));
        sent_at(&t, 0, [0xab; 16], "first\n");
        sent_at(&t, 1, [0xcd; 16], "third\n");
        sent_at(&t, 1, RAND, "second\n");
        let all = [line_b(&old, "first"), line_b(ID, "second"), line_b(&new, "third")].concat();
        assert_eq!(list_b(&t), (Ok(()), all), "by time, then by msg_id");
        assert_eq!(read_b(&t), (Ok(()), "b\n".into()));
        let left = [line_b(&old, "first"), line_b(&new, "third")].concat();
        assert_eq!(list_b(&t), (Ok(()), left), "a message read is left out");
    }

    #[test]
    fn list_of_an_empty_or_absent_inbox_prints_nothing_and_makes_no_folder() {
        let t = Tmp::new("listnone");
        assert_eq!(list_b(&t), (Ok(()), String::new()));
        assert!(!t.join("state").exists(), "no store, and none is made");
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "b\n").0, Ok(()));
        let before = tree(&t.root());
        let a = go(&world(&t), &["list", "--launcher", LAUNCHER, "--session", HA]);
        assert_eq!(a, (Ok(()), String::new()));
        assert_eq!(tree(&t.root()), before, "A has no inbox, and none is made");
        std::fs::remove_file(t.root().join(format!("msg/{HB}/{ID}.json"))).unwrap();
        assert_eq!(list_b(&t), (Ok(()), String::new()), "an empty inbox");
    }

    #[test]
    fn list_leaves_out_names_that_are_no_envelope() {
        let t = Tmp::new("listnames");
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "b\n").0, Ok(()));
        let inbox = t.root().join(format!("msg/{HB}"));
        std::fs::write(inbox.join(format!(".{ID}.json.1.new")), "half").unwrap();
        std::fs::write(inbox.join(format!("{ID}.json.bak")), "{}").unwrap();
        std::fs::write(inbox.join("0123.json"), "{}").unwrap();
        std::fs::create_dir(inbox.join("read")).unwrap();
        std::fs::set_permissions(inbox.join("read"), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(list_b(&t), (Ok(()), line_b(ID, "hi")));
    }

    #[test]
    fn list_refuses_a_message_that_fails_its_checks_and_prints_none() {
        let t = Tmp::new("listbad");
        sent_at(&t, 0, [0xab; 16], "fine\n");
        let summary = t.root().join(format!("refs/{ID}.txt"));
        let to_a = ENVELOPE.replacen(&format!(r#""to":"{HB}""#), &format!(r#""to":"{HA}""#), 1);
        stored(&t, &to_a, "b\n");
        std::fs::write(&summary, "hi\n").unwrap();
        let not_b = no(&format!("message {ID} is not addressed to session {HB}"));
        assert_eq!(list_b(&t), (not_b, String::new()));
        let no_time = || no(&format!("message {ID} names no sender or no time"));
        let ts = r#""timestamp":"2026-11-28T08:07:05Z""#;
        stored(&t, &ENVELOPE.replacen(ts, r#""timestamp":7"#, 1), "b\n");
        assert_eq!(list_b(&t), (no_time(), String::new()));
        stored(&t, &ENVELOPE.replacen(&format!(r#""from":"{HA}""#), r#""from":null"#, 1), "b\n");
        assert_eq!(list_b(&t), (no_time(), String::new()));
        stored(&t, ENVELOPE, "b\n");
        std::fs::write(&summary, "run `ls`\n").unwrap();
        let tick = no(&format!("message {ID}: the summary holds a backtick"));
        assert_eq!(list_b(&t), (tick, String::new()));
        std::fs::remove_file(&summary).unwrap();
        let gone = no(&format!("message {ID} has no summary in refs/"));
        assert_eq!(list_b(&t), (gone, String::new()));
    }

    #[test]
    fn list_holds_session_to_the_pane() {
        let t = Tmp::new("listcaller");
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "b\n").0, Ok(()));
        let w = world(&t);
        let other = no("--session is not the session of pane %1");
        assert_eq!(go(&w, &["list", "--launcher", LAUNCHER, "--session", HB]), (other, String::new()));
        assert_eq!(*w.calls.borrow(), ["display-message -p -t %1 #{pane_id}\u{1f}#{@cockpit_session}"]);
    }

    /// caller() reads the pane alone, so a pane the list leaves out passes it: a cockpit popup
    /// (#1248), or a pane whose session changed between the two reads.
    #[test]
    fn list_refuses_a_session_no_pane_of_the_list_publishes() {
        let t = Tmp::new("listgone");
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "b\n").0, Ok(()));
        let mut w = as_b(world(&t));
        w.panes = Ok(vec![listed("%1", UA, "")]);
        let gone = no("no pane of this tmux server publishes the session given as --session");
        assert_eq!(go(&w, &["list", "--launcher", LAUNCHER, "--session", HB]), (gone, String::new()));
        let calls = ["display-message -p -t %2 #{pane_id}\u{1f}#{@cockpit_session}", "panes"];
        assert_eq!(*w.calls.borrow(), calls);
    }

    #[test]
    fn list_marks_nothing() {
        let t = Tmp::new("listmarks");
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "b\n").0, Ok(()));
        let before = tree(&t.root());
        assert_eq!(list_b(&t), (Ok(()), line_b(ID, "hi")));
        assert_eq!(list_b(&t), (Ok(()), line_b(ID, "hi")), "a second list shows it again");
        assert_eq!(tree(&t.root()), before);
    }

    #[test]
    fn list_holds_the_store_folders_and_read_marks_to_the_folder_rule() {
        let t = Tmp::new("listdirs");
        let r = t.root();
        for d in ["msg".to_string(), format!("msg/{HB}"), "refs".into(), format!("msg/{HB}/read")] {
            assert_eq!(send_ab(&world(&t), &t, "hi\n", "b\n").0, Ok(()));
            std::fs::create_dir(r.join(format!("msg/{HB}/read"))).unwrap();
            std::fs::set_permissions(r.join(format!("msg/{HB}/read")), std::fs::Permissions::from_mode(0o700)).unwrap();
            let dir = r.join(&d);
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o750)).unwrap();
            let why = format!("{} is not a private folder: it has mode 750: chmod 700 it", dir.display());
            assert_eq!(list_b(&t), (no(&why), String::new()), "{d}");
            std::fs::remove_dir_all(&r).unwrap();
        }
    }

    #[test]
    fn list_says_when_it_cannot_print_the_list() {
        let t = Tmp::new("listout");
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "b\n").0, Ok(()));
        let args = ["list", "--launcher", LAUNCHER, "--session", HB];
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        assert_eq!(run(&args, &as_b(world(&t)), &mut Shut), no("cannot print the list: closed"));
    }

    /// list cleans the sender as who cleans a field: a tab shows as a space, and a newline is
    /// dropped, so the line keeps its four fields.
    #[test]
    fn list_shows_a_sender_with_a_tab_or_a_newline_cleaned() {
        let t = Tmp::new("listfrom");
        let from = ENVELOPE.replacen(&format!(r#""from":"{HA}""#), r#""from":"x\ty\nz""#, 1);
        stored(&t, &from, "b\n");
        std::fs::write(t.root().join(format!("refs/{ID}.txt")), "hi\n").unwrap();
        let line = format!("{ID}\tx yz\thi\t'{LAUNCHER}' read --session {HB} {ID}\n");
        assert_eq!(list_b(&t), (Ok(()), line));
    }

    /// A list whose fetch lines could not name their launcher refuses, as a send does, and prints
    /// nothing.
    #[test]
    fn a_list_whose_launcher_cannot_be_named_refuses_and_prints_nothing() {
        let t = Tmp::new("listlauncher");
        assert_eq!(send_ab(&world(&t), &t, "hi\n", "b\n").0, Ok(()));
        let relative = "the launcher cockpit-msg is not an absolute path".to_string();
        let cases: [(&str, Result<bool, &'static str>, String); 2] = [
            ("cockpit-msg", Ok(true), relative),
            (LAUNCHER, Err("gone"), format!("cannot stat the launcher {LAUNCHER}: gone")),
        ];
        for (launcher, file, why) in cases {
            let mut w = as_b(world(&t));
            w.launcher_file = file;
            let listed = go(&w, &["list", "--launcher", launcher, "--session", HB]);
            assert_eq!(listed, (no(&why), String::new()), "{launcher}");
        }
    }

    /// #2676: the sessions a /clear made of B's pane, D and then E.
    const UD: &str = "9b8c7d6e-5f40-4132-a4b5-c6d7e8f90a1b";
    const HD: &str = "9b8c7d6e5f404132a4b5c6d7e8f90a1b";
    const UE: &str = "c1d2e3f4-a5b6-4c7d-8e9f-0a1b2c3d4e5f";
    const HE: &str = "c1d2e3f4a5b64c7d8e9f0a1b2c3d4e5f";

    /// A message from A to the session `to`, by its hex, as [`sent_at`] sends one to B, from a
    /// list that holds B in %3 and D in %2 too.
    fn sent_to(t: &Path, to: &str, secs: u64, r: [u8; 16], summary: &str) {
        let mut w = world(t);
        w.panes = Ok(vec![listed("%1", UA, ""), listed("%2", UD, ""), listed("%3", UB, "")]);
        (w.random, w.now) = (Some(r), UNIX_EPOCH + Duration::from_secs(NOW + secs));
        std::fs::write(t.join("sum"), summary).unwrap();
        std::fs::write(t.join("body"), "b\n").unwrap();
        let (s, b) = (t.join("sum").display().to_string(), t.join("body").display().to_string());
        assert_eq!(go(&w, &["send", "--launcher", LAUNCHER, "--session", HA, to, &s, &b]).0, Ok(()));
    }

    /// A run from pane %2 after a /clear made its session `sid`: the list holds %1 publishing A and
    /// %2 publishing `sid`.
    fn cleared(t: &Path, sid: &str) -> Fake {
        let mut w = world(t);
        w.vars[1].1 = "%2".into();
        w.pane = Some(format!("%2\u{1f}{sid}\n"));
        w.panes = Ok(vec![listed("%1", UA, ""), listed("%2", sid, "")]);
        w
    }

    /// The link a /clear leaves: msg/<new>.prev holding `text`, in a private msg/.
    fn linked(t: &Tmp, new: &str, text: &str) {
        let msg = t.root().join("msg");
        std::fs::create_dir_all(&msg).unwrap();
        std::fs::set_permissions(&msg, std::fs::Permissions::from_mode(0o700)).unwrap();
        let link = msg.join(format!("{new}.prev"));
        let _ = std::fs::remove_file(&link);
        std::fs::write(link, text).unwrap();
    }

    fn list_as(w: &Fake, me: &str) -> (Result<(), Fail>, String) {
        go(w, &["list", "--launcher", LAUNCHER, "--session", me])
    }

    fn read_as(w: &Fake, me: &str, id: &str) -> (Result<(), Fail>, String) {
        go(w, &["read", "--session", me, id])
    }

    /// The line list prints to the session `me` for message `id` from A.
    fn line_to(me: &str, id: &str, summary: &str) -> String {
        format!("{id}\t{HA}\t{summary}\t'{LAUNCHER}' read --session {me} {id}\n")
    }

    /// #2676: after B's /clear, its pane's new session D lists B's unread messages with its own,
    /// oldest first, each with D's fetch line, and reads one of B's. The read mark goes in B's
    /// folder, which holds the message, and a list after it leaves the message out.
    #[test]
    fn a_clear_s_new_session_lists_and_reads_the_old_sessions_unread_mail() {
        let t = Tmp::new("clearlist");
        let (old, new) = ("ab".repeat(16), "cd".repeat(16));
        sent_to(&t, HB, 0, [0xab; 16], "to b\n");
        sent_to(&t, HB, 1, RAND, "read by b\n");
        assert_eq!(read_b(&t), (Ok(()), "b\n".into()));
        linked(&t, HD, &format!("{UB}\n"));
        sent_to(&t, HD, 2, [0xcd; 16], "to d\n");
        let w = cleared(&t, UD);
        let both = [line_to(HD, &old, "to b"), line_to(HD, &new, "to d")].concat();
        assert_eq!(list_as(&w, HD), (Ok(()), both));
        assert_eq!(read_as(&w, HD, &old), (Ok(()), "b\n".into()));
        assert!(t.root().join(format!("msg/{HB}/read/{old}")).exists(), "marked where it is held");
        assert!(!t.root().join(format!("msg/{HD}/read/{old}")).exists());
        assert_eq!(list_as(&w, HD), (Ok(()), line_to(HD, &new, "to d")));
    }

    /// #2676: a send that took B off the list before the /clear and stored after it lands in B's
    /// folder. D still lists and reads it, as each list and read follows the link.
    #[test]
    fn a_send_stored_in_the_old_folder_after_the_clear_is_still_listed() {
        let t = Tmp::new("clearlate");
        linked(&t, HD, &format!("{UB}\n"));
        assert_eq!(list_as(&cleared(&t, UD), HD), (Ok(()), String::new()));
        sent_to(&t, HB, 0, RAND, "late\n");
        assert_eq!(list_as(&cleared(&t, UD), HD), (Ok(()), line_to(HD, ID, "late")));
        assert_eq!(read_as(&cleared(&t, UD), HD, ID), (Ok(()), "b\n".into()));
    }

    /// #2676: B resumed in pane %3 publishes B again, so B's folder is B's: D neither lists nor
    /// reads its messages, and B in %3 lists them.
    #[test]
    fn a_resumed_old_session_owns_its_folder_and_the_new_one_stops_listing_it() {
        let t = Tmp::new("clearresume");
        sent_to(&t, HB, 0, RAND, "to b\n");
        linked(&t, HD, &format!("{UB}\n"));
        let mut w = cleared(&t, UD);
        w.panes = Ok(vec![listed("%1", UA, ""), listed("%2", UD, ""), listed("%3", UB, "")]);
        assert_eq!(list_as(&w, HD), (Ok(()), String::new()));
        let none = no(&format!("no message {ID} for session {HD}"));
        assert_eq!(read_as(&w, HD, ID), (none, String::new()));
        w.vars[1].1 = "%3".into();
        w.pane = Some(format!("%3\u{1f}{UB}\n"));
        assert_eq!(list_as(&w, HB), (Ok(()), line_b(ID, "to b")));
    }

    /// #2676: two /clears, B to D to E: E lists the unread mail of both, oldest first, and a read
    /// of B's marks it in B's folder.
    #[test]
    fn two_clears_chain_each_old_sessions_mail_to_the_newest() {
        let t = Tmp::new("cleartwice");
        let (b, d) = ("ab".repeat(16), "cd".repeat(16));
        sent_to(&t, HD, 0, [0xcd; 16], "to d\n");
        sent_to(&t, HB, 1, [0xab; 16], "to b\n");
        linked(&t, HD, &format!("{UB}\n"));
        linked(&t, HE, &format!("{UD}\n"));
        let w = cleared(&t, UE);
        let both = [line_to(HE, &d, "to d"), line_to(HE, &b, "to b")].concat();
        assert_eq!(list_as(&w, HE), (Ok(()), both));
        assert_eq!(read_as(&w, HE, &b), (Ok(()), "b\n".into()));
        assert!(t.root().join(format!("msg/{HB}/read/{b}")).exists());
    }

    /// #2676: a link's text names a folder, so it must be one session id, as the hooks save one
    /// ([`sid_hex`]), and a newline. Anything else is a refusal that names the link, and nothing
    /// is printed.
    #[test]
    fn a_link_that_holds_no_session_id_is_refused_and_named() {
        let t = Tmp::new("clearbadlink");
        sent_to(&t, HB, 0, RAND, "to b\n");
        let link = t.root().join(format!("msg/{HD}.prev"));
        let why = || no(&format!("{} holds no session id", link.display()));
        let bads = [
            UB.to_string(),
            format!("{HB}\n"),
            format!("{UB}\n{UA}\n"),
            "../x\n".into(),
            format!("{}\n", UB.to_uppercase()),
            String::new(),
        ];
        for text in bads {
            linked(&t, HD, &text);
            assert_eq!(list_as(&cleared(&t, UD), HD), (why(), String::new()), "{text:?}");
            assert_eq!(read_as(&cleared(&t, UD), HD, ID), (why(), String::new()), "{text:?}");
        }
    }

    /// The envelope of message `id` to the session `to`, by its hex, written by hand with its
    /// summary and body.
    fn stored_to(t: &Tmp, to: &str, id: &str) {
        let (inbox, refs) = (t.root().join("msg").join(to), t.root().join("refs"));
        for d in [&inbox, &refs] {
            std::fs::create_dir_all(d).unwrap();
        }
        for d in [inbox.parent().unwrap(), inbox.as_path(), refs.as_path()] {
            std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let env = ENVELOPE.replace(ID, id).replace(HB, to);
        std::fs::write(inbox.join(format!("{id}.json")), env).unwrap();
        std::fs::write(refs.join(format!("{id}.txt")), "hi\n").unwrap();
        std::fs::write(refs.join(format!("{id}.md")), "b\n").unwrap();
    }

    /// #2676: the walk follows 16 links at the most, and stops at an id it has seen, so a loop or
    /// a long chain cannot hold list up. Each message is listed once. The loop, B to E and back,
    /// holds no session a pane publishes.
    #[test]
    fn the_walk_stops_at_an_id_seen_before_and_after_16_links() {
        let t = Tmp::new("clearloop");
        stored_to(&t, HB, ID);
        linked(&t, HD, &format!("{UB}\n"));
        linked(&t, HB, &format!("{UE}\n"));
        linked(&t, HE, &format!("{UB}\n"));
        assert_eq!(list_as(&cleared(&t, UD), HD), (Ok(()), line_to(HD, ID, "hi")), "a loop");
        let t = Tmp::new("clearlong");
        let old = |i: u32| format!("{i:08x}-0000-4000-8000-{i:012x}");
        let mut new = UD.to_string();
        for i in 1..=17 {
            linked(&t, &hex_of(&new), &format!("{}\n", old(i)));
            new = old(i);
        }
        let (at16, at17) = ("16".repeat(16), "17".repeat(16));
        stored_to(&t, &hex_of(&old(16)), &at16);
        stored_to(&t, &hex_of(&old(17)), &at17);
        assert_eq!(list_as(&cleared(&t, UD), HD), (Ok(()), line_to(HD, &at16, "hi")), "16 links");
    }

    /// #2676: past 16 links the walk notes, once, the link it did not follow, as that session's
    /// mail is left out. At 16 links with no 17th, and on a loop, it notes nothing.
    #[test]
    fn a_walk_past_16_links_notes_the_link_it_left() {
        let t = Tmp::new("clearnote");
        let old = |i: u32| format!("{i:08x}-0000-4000-8000-{i:012x}");
        let mut new = UD.to_string();
        for i in 1..=17 {
            linked(&t, &hex_of(&new), &format!("{}\n", old(i)));
            new = old(i);
        }
        let w = cleared(&t, UD);
        assert_eq!(list_as(&w, HD), (Ok(()), String::new()));
        let past = t.root().join(format!("msg/{}.prev", hex_of(&old(16))));
        let line = format!(
            "cockpit-tui: msg: 16 links to older sessions were followed, and {} names one more, whose mail is left out",
            past.display()
        );
        assert_eq!(*w.notes.borrow(), [line]);
        std::fs::remove_file(&past).unwrap();
        let w = cleared(&t, UD);
        assert_eq!(list_as(&w, HD), (Ok(()), String::new()));
        assert!(w.notes.borrow().is_empty(), "16 links and no 17th: {:?}", w.notes.borrow());
        let t = Tmp::new("clearnoteloop");
        linked(&t, HD, &format!("{UB}\n"));
        linked(&t, HB, &format!("{UE}\n"));
        linked(&t, HE, &format!("{UB}\n"));
        let w = cleared(&t, UD);
        assert_eq!(list_as(&w, HD), (Ok(()), String::new()));
        assert!(w.notes.borrow().is_empty(), "a loop ends the walk first: {:?}", w.notes.borrow());
    }

    /// #2676: no link ends the chain, but a link that cannot be read is a refusal that names it.
    #[test]
    fn a_link_that_cannot_be_read_is_refused_and_named() {
        let t = Tmp::new("clearlinkio");
        sent_to(&t, HB, 0, RAND, "to b\n");
        linked(&t, HD, &format!("{UB}\n"));
        let link = t.root().join(format!("msg/{HD}.prev"));
        std::fs::remove_file(&link).unwrap();
        std::fs::write(t.join("held"), format!("{UB}\n")).unwrap();
        symlink(t.join("held"), &link).unwrap();
        let why = no(&format!(
            "{} is a symbolic link; a link to an older session is read only as a file",
            link.display()
        ));
        assert_eq!(list_as(&cleared(&t, UD), HD), (why, String::new()));
        std::fs::remove_file(&link).unwrap();
        std::fs::create_dir(&link).unwrap();
        let why = no(&format!("{} is not a regular file", link.display()));
        assert_eq!(list_as(&cleared(&t, UD), HD), (why, String::new()));
    }

    /// #2676: a read whose message is not in its own folder needs the whole pane list to know
    /// which older folders are still its own. With none it says so and reads its own folder
    /// alone, so it never shows another session's mail. A list with none refuses, as before.
    #[test]
    fn a_read_with_no_pane_list_reads_its_own_folder_alone_and_says_so() {
        let t = Tmp::new("clearnolist");
        let own = "cd".repeat(16);
        sent_to(&t, HB, 0, RAND, "to b\n");
        linked(&t, HD, &format!("{UB}\n"));
        sent_to(&t, HD, 1, [0xcd; 16], "to d\n");
        let mut w = cleared(&t, UD);
        w.panes = Err("tmux failed".into());
        assert_eq!(read_as(&w, HD, &own), (Ok(()), "b\n".into()));
        let why = format!(
            "no message {ID} in the folder of session {HD}, and the folders of its sessions before a /clear went unread: cannot list the panes of this tmux server: tmux failed"
        );
        assert_eq!(read_as(&w, HD, ID), (no(&why), String::new()));
        let why = no("cannot list the panes of this tmux server: tmux failed");
        assert_eq!(list_as(&w, HD), (why, String::new()));
    }

    /// #2676: a message in an older folder is held to that folder's session: one addressed to D
    /// but kept in B's folder is refused.
    #[test]
    fn a_message_in_an_old_folder_must_be_addressed_to_that_folders_session() {
        let t = Tmp::new("clearto");
        stored_to(&t, HB, ID);
        let env = t.root().join(format!("msg/{HB}/{ID}.json"));
        let to_d = text(&env).replacen(&format!(r#""to":"{HB}""#), &format!(r#""to":"{HD}""#), 1);
        std::fs::write(&env, to_d).unwrap();
        linked(&t, HD, &format!("{UB}\n"));
        let why = || no(&format!("message {ID} is not addressed to session {HB}"));
        assert_eq!(list_as(&cleared(&t, UD), HD), (why(), String::new()));
        assert_eq!(read_as(&cleared(&t, UD), HD, ID), (why(), String::new()));
    }

    /// A pane of pane_dirs' list that publishes `session` and works in `dir`, labeled
    /// `t:<n> · claude` for `%<n>`.
    fn listed(id: &str, session: &str, dir: &str) -> PaneDir {
        let label = Label {
            wher: format!("t:{}", &id[1..]),
            role: String::new(),
            title: "claude".into(),
        };
        PaneDir {
            id: id.into(),
            agent: false,
            dir: dir.into(),
            session: session.into(),
            label: Some(label),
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
        w.panes = Ok(vec![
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
        let list = format!("{HA}\tmain\t{a}\tt:1 · claude\n{HB}\t(no branch)\t{b}\tt:2 · claude\n{HA}\t(no repo)\t{c}\tt:5 · claude\n");
        assert_eq!(go(&w, &["who"]), (Ok(()), list));
        let git = |d: &str| format!("git {d} symbolic-ref --quiet --short HEAD");
        assert_eq!(*w.calls.borrow(), ["panes".to_string(), git(&a), git(&b), git(&c)]);
        assert!(w.notes.borrow().is_empty(), "every label was read");
    }

    /// #2683: two panes with one label are two lines that differ only in the session, the address.
    #[test]
    fn who_names_each_pane_and_two_panes_with_one_label_differ_only_in_the_session() {
        let t = Tmp::new("wholabel");
        let mut w = world(&t);
        let a = folder(&t, "a");
        let mut b = listed("%2", UB, &a);
        b.label = listed("%1", UA, &a).label;
        w.panes = Ok(vec![listed("%1", UA, &a), b]);
        w.git = vec![(a.clone(), Ok("main\n".into()))];
        let list = format!("{HA}\tmain\t{a}\tt:1 · claude\n{HB}\tmain\t{a}\tt:1 · claude\n");
        assert_eq!(go(&w, &["who"]), (Ok(()), list));
    }

    /// #2683: a pane whose label is unread has an empty label field, and who says why once, after
    /// the list, however many panes have none.
    #[test]
    fn who_leaves_an_unread_label_empty_and_says_why_once() {
        let t = Tmp::new("whounread");
        let mut w = world(&t);
        let a = folder(&t, "a");
        let unread = |id: &str, s: &str| PaneDir {
            label: None,
            ..listed(id, s, &a)
        };
        w.panes = Ok(vec![unread("%1", UA), listed("%3", UA, &a), unread("%2", UB)]);
        w.git = vec![(a.clone(), Ok("main\n".into()))];
        let list = format!("{HA}\tmain\t{a}\t\n{HA}\tmain\t{a}\tt:3 · claude\n{HB}\tmain\t{a}\t\n");
        assert_eq!(go(&w, &["who"]), (Ok(()), list));
        assert_eq!(*w.notes.borrow(), [unlabeled_line()]);
        assert_eq!(
            unlabeled_line(),
            "cockpit-tui: msg: who leaves a label empty: tmux did not answer the read of the agent list, @cockpit_agents_glob"
        );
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
        w.panes = Ok(ids.iter().zip(&dirs).map(|(id, d)| listed(id, UA, d)).collect());
        let list: String = ids
            .iter()
            .zip(&dirs)
            .map(|(id, d)| format!("{HA}\t(no folder)\t{d}\tt:{} · claude\n", &id[1..]))
            .collect();
        assert_eq!(go(&w, &["who"]), (Ok(()), list));
        assert_eq!(*w.calls.borrow(), ["panes"]);
    }

    #[test]
    fn who_prints_nothing_when_no_pane_publishes_a_session() {
        let t = Tmp::new("whonone");
        let mut w = world(&t);
        w.panes = Ok(vec![listed("%1", "", &folder(&t, "a"))]);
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
        w.panes = Ok(Vec::new());
        let empty = no("pane %1 is not a pane of this tmux server");
        assert_eq!(go(&w, &["who"]), (empty, String::new()), "an empty list is not one of no sessions");
        w.panes = Err("zz no list".into());
        let failed = no("cannot list the panes of this tmux server: zz no list");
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

    /// #2683: the session, the branch, the folder and the label, last, each cleaned so none can
    /// start another field or line.
    #[test]
    fn who_line_is_four_fields_on_tabs_each_cleaned() {
        assert_eq!(
            who_line(HA, "main", "/w", "t:1 · claude"),
            format!("{HA}\tmain\t/w\tt:1 · claude\n")
        );
        let odd = who_line("s\tx", "b\u{1b}[1m\u{202e}r", "/a\tb\nc", "l\ta\nb\u{1b}[1m\u{202e}l");
        assert_eq!(odd, "s x\tb[1mr\t/a bc\tl ab[1ml\n");
    }

    /// #2683: a label longer than LABEL_MAX characters keeps its first LABEL_MAX, counted in
    /// characters, not bytes.
    #[test]
    fn who_line_keeps_the_first_label_max_characters_of_a_label() {
        let long = "é".repeat(crate::data::LABEL_MAX + 5);
        let cut = "é".repeat(crate::data::LABEL_MAX);
        assert_eq!(who_line(HA, "main", "/w", &long), format!("{HA}\tmain\t/w\t{cut}\n"));
        assert_eq!(crate::data::LABEL_MAX, 60);
    }
}
