//! `cockpit-tui msg send|read|list|who|to` (#1575, epic #1573): one agent session's message to
//! another, kept in a private store under XDG state, a session's unread messages (#2670), and the
//! sessions that can receive one.
//! docs/reference/states.md, "Messages between sessions".
use crate::data::PaneDir;
use crate::name::{Holder, Named};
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
       cockpit-tui msg who
       cockpit-tui msg to <name>";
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
/// The most links [`chain`] follows, so a loop of links or a long chain cannot hold up a list or
/// a read (#2676). A pane's /clears past it leave their oldest folders out of the walk.
const LINKS_MAX: usize = 16;
/// What [`chain`] reads of a link: a session id, its newline, and one byte more to tell a longer
/// file.
const LINK_READ: u64 = 38;
/// What a command reads from outside, and the line it says on stderr without ending. [`main`]
/// hands it the real ones, a test its own.
trait World {
    fn var(&self, name: &str) -> Option<String>;
    /// Every pane's id, session and work folder off the one pane listing, or why there is none:
    /// tmux failed the call, or cut the listing at each read (#2718).
    fn panes(&self) -> Result<Vec<PaneDir>, String>;
    fn now(&self) -> SystemTime;
    fn random(&self) -> io::Result<[u8; 16]>;
    /// Whether `path` is a file, or why it cannot be looked at: the launcher the fetch lines of a
    /// send and of a list name (#1751, #2670).
    fn is_file(&self, path: &Path) -> io::Result<bool>;
    /// A line on stderr that ends nothing: the walk's on a link past its bound (#2676).
    fn note(&self, line: &str);
}

struct Os;

impl World for Os {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn panes(&self) -> Result<Vec<PaneDir>, String> {
        crate::data::pane_dirs()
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
    To(String),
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
        ["to", to] => Ok(Cmd::To(to.into())),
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
            said.map_err(|e| format!("message {id} is stored, but its four lines could not be printed: {e}"))?;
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
        Cmd::To(to) => {
            let (sid, name) = receiver(&listed_panes(w)?, w.var("TMUX_PANE").as_deref(), &to)?;
            let said = writeln!(out, "{sid}\n{name}").and_then(|()| out.flush());
            said.map_err(|e| format!("cannot print the session: {e}"))?;
        }
    }
    Ok(())
}

/// The sessions that can receive: a [`who_line`] for each of the [`receivers`], all off one list of
/// the panes, in its order. It starts no git.
fn who(w: &dyn World, out: &mut dyn Write) -> Result<(), String> {
    let pane = in_pane(w.var("TMUX").as_deref(), w.var("TMUX_PANE").as_deref())?;
    let panes = listed_panes(w)?;
    if !panes.iter().any(|p| p.id == pane) {
        return Err(format!("pane {pane} is not a pane of this tmux server"));
    }
    let list: String = receivers(&panes).map(|(sid, p)| who_line(&sid, p)).collect();
    let said = out.write_all(list.as_bytes()).and_then(|()| out.flush());
    said.map_err(|e| format!("cannot print the list: {e}"))
}

/// One line of who (#3064): `<name>\t<description>\t<project>\t<folder>\t<session>`. The name or
/// the session is the address. [`crate::pick::clean`] makes a tab in a field a space and drops a newline
/// and any other character [`crate::pick::breaks_line`] names, so no field can start another field or
/// another line. The project is the one the name is unique in, empty when it is not known.
fn who_line(sid: &str, p: &PaneDir) -> String {
    let clean = crate::pick::clean;
    let project = p.project.as_deref().map(crate::panel::project::name).unwrap_or_default();
    let desc = crate::name::described(&p.desc).unwrap_or_default();
    format!(
        "{}\t{desc}\t{project}\t{}\t{sid}\n",
        spoken(p, p.project()).unwrap_or_default(),
        clean(&p.dir)
    )
}

impl crate::name::Holder for PaneDir {
    fn name(&self) -> &str {
        &self.name
    }
    fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }
}

/// The name of `p` where a message says it to a pane of the project `mine`, as `project/Name` when `p` is
/// in another one (#3110), by the check a summary has: a user can set any text by hand, and a folder can
/// have any name. None for a pane with no name and for one that fails.
fn spoken(p: &PaneDir, mine: Option<&str>) -> Option<String> {
    let name = match p.far() {
        Some(far) if p.project() != mine => far,
        _ => p.name.clone(),
    };
    Some(name).filter(|n| !n.is_empty() && n.len() <= SUMMARY_MAX && unfit(n).is_none())
}

/// The project of the pane `id` of `panes`.
fn project_of<'a>(panes: &'a [PaneDir], id: Option<&str>) -> Option<&'a str> {
    panes.iter().find(|p| Some(p.id.as_str()) == id)?.project()
}

/// The session `to` names (#3064): one of the [`receivers`]' ids, which wins over a name of that form, else
/// the session of the one pane that name means to the sender's pane `from` ([`crate::name::holders`]), and how a
/// message names it there ([`spoken`]), its id when it has no such name.
/// `Err` is the line that says why not, with the names that can receive. A name whose claude has
/// ended is refused, as the session a new one there runs can be another. Its id is not: a message to
/// it is listed when the session is resumed ([`start_note`]).
fn receiver(panes: &[PaneDir], from: Option<&str>, to: &str) -> Result<(String, String), String> {
    if receivers(panes).any(|(s, _)| s == to) {
        return Ok((to.into(), to.into()));
    }
    let mine = project_of(panes, from);
    let held = crate::name::holders(panes, mine, to);
    let each = |(s, p): (String, &PaneDir)| p.far().filter(|f| unfit(f).is_none()).map_or(s.clone(), |f| format!("{f} ({s})"));
    let ids = || receivers(panes).filter(|(_, p)| held.iter().any(|h| h.id == p.id)).map(each);
    let why = match held[..] {
        [] => "no pane of this tmux server has the name or publishes the session given as <to>".to_string(),
        [p] => match sid_hex(&p.session) {
            None => format!(
                "the pane with that name, {}, publishes no session. If its Claude is starting, try again in a moment",
                p.id
            ),
            Some(s) if p.ended => format!(
                "no Claude runs now in the pane with that name, {}. If it is restarting, try again in a moment. A message to \
                 its session id, {s}, waits until that session is resumed",
                p.id
            ),
            Some(s) if receivers(panes).filter(|(o, _)| *o == s).count() > 1 => {
                format!("two panes run the session of that name, {s}, so a message could wake the other one")
            }
            Some(s) => {
                let name = spoken(p, mine).unwrap_or_else(|| s.clone());
                return Ok((s, name));
            }
        },
        _ => format!(
            "{} panes have that name: give the project's name with it, or the session id: {}",
            held.len(),
            ids().collect::<Vec<_>>().join(", ")
        ),
    };
    let names: Vec<String> = receivers(panes)
        .filter(|(_, p)| !p.ended)
        .filter_map(|(_, p)| spoken(p, mine))
        .collect();
    Err(match names[..] {
        [] => format!("{why}. No pane that can receive has a name"),
        _ => format!("{why}. The names that can receive: {}", names.join(", ")),
    })
}

/// `s` as a one-line list keeps a field of a pane's label: [`crate::pick::clean`]'s, cut to its first
/// [`crate::data::LABEL_MAX`] characters. A start note prints a sender's name so (#2672).
fn one_line(s: &str) -> String {
    crate::pick::clean(s).chars().take(crate::data::LABEL_MAX).collect()
}

/// The calling session (epic #1573, D9): the session the pane `$TMUX_PANE` publishes, which
/// `given` must be.
fn caller(w: &dyn World, given: &str) -> Result<String, String> {
    let pane = in_pane(w.var("TMUX").as_deref(), w.var("TMUX_PANE").as_deref())?;
    let me = hex_of(&published(&pane)?);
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
/// `cockpit-tui trace` ([`crate::hook::trace_main`], #2119), through
/// [`pane_read`](crate::layout::pane_read), which reads an answer tmux cut again (#2325). A tmux
/// that failed, or cut each read, is a refusal of its own, never "no session".
pub(crate) fn published(pane: &str) -> Result<String, String> {
    let read = crate::layout::pane_read("session read", pane, "#{@cockpit_session}");
    let value = read
        .map_err(|why| format!("cannot read pane {pane}: {why}"))?
        .ok_or_else(|| format!("pane {pane} is not a pane of this tmux server"))?;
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
/// that session's id, in the list's order. who prints each, send takes a `<to>` that names
/// one of them ([`receiver`]), and list a `--session` likewise.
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
    let panes = listed_panes(w)?;
    let pane = w.var("TMUX_PANE");
    let (sid, named) = receiver(&panes, pane.as_deref(), to)?;
    let there = receivers(&panes).find(|(s, _)| *s == sid).map(|(_, p)| p);
    // a bare name that reached another project's pane
    let far = named != sid && there.is_some_and(|p| p.name() != named) && crate::name::same(&named) != crate::name::same(to);
    let to = &sid;
    // as the receiver must write it to answer: its own project can hold the same name
    let theirs = there.and_then(Holder::project);
    let name = panes.iter().find(|p| Some(&p.id) == pane.as_ref()).and_then(|p| spoken(p, theirs));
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
    let lines = sent_lines(&id, &line, &word, to, me, name.as_deref());
    if far {
        w.note(&format!(
            "cockpit-tui: msg: sent to {named}, as no pane of this project has that name"
        ));
    }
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

/// What a send prints once the message is stored (#1583): the msg_id, the summary as stored,
/// the [`fetch`] line, and the sender `me` as the notice says it: its `name`, when it has one, and always
/// its id, as a name can move to another session (#3064).
fn sent_lines(id: &str, summary: &str, launcher: &str, to: &str, me: &str, name: Option<&str>) -> String {
    let from = name.map_or_else(|| me.to_string(), |n| format!("{n} ({me})"));
    format!("{id}\n{summary}\n{}\n{from}\n", fetch(launcher, to, id))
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
/// none of its files.
fn read_stored(path: &Path, cap: u64) -> Result<Vec<u8>, Bad> {
    let (f, m) = crate::store::open_unfollowed(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => Bad::Missing,
        _ if e.raw_os_error() == Some(libc::ELOOP) => Bad::Link,
        _ => Bad::Io(e),
    })?;
    if !m.is_file() {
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
/// `@cockpit_restarted`. `mail` is whether it lists the unread mail, as a resume's and a /clear's
/// does. #3064: `named` is the pane's name, none for a `claude -p`, which names no pane, and
/// `desc` its description.
#[derive(Debug, PartialEq)]
pub struct Note {
    pub me: String,
    pub pane: String,
    pub new_process: bool,
    pub by_cockpit: bool,
    pub mail: bool,
    pub named: Option<crate::name::Named>,
    pub desc: Option<String>,
}

/// What a prompt is told of its pane, whose name it holds for the command, and its description `desc`: once, that
/// the branch changed since that was written (#3064), with `moved` the marks of the two branches
/// ([`branch_mark`](crate::name::branch_mark)), or that it is old. `now` is the hook's second. No prompt asks for a name: one a claude did not give is
/// cockpit's, from the session's title (#3230).
#[derive(Debug, PartialEq)]
pub struct Reminder {
    pub named: crate::name::Named,
    pub desc: String,
    pub moved: Option<(String, String)>,
    pub now: u64,
}

impl Reminder {
    /// The line as the hook prints it for Claude Code, a UserPromptSubmit's `additionalContext`.
    /// `launcher` is as [`start_note`]'s.
    pub(crate) fn line(&self, launcher: Option<&str>) -> Result<Value, String> {
        let cmd = launcher_word(
            &Os,
            launcher.ok_or("COCKPIT_MSG is not set, so the reminder of the description cannot name cockpit-msg")?,
        )?;
        let text = self.named.remind(&cmd, &self.desc, self.moved.is_some());
        Ok(json!({"hookSpecificOutput": {"hookEventName": "UserPromptSubmit", "additionalContext": text}}))
    }

    /// Keeps on `pane` that it was said now, while an agent's description is there, and after a change the one of `was`.
    pub(crate) fn told(&self, pane: &str) -> Result<(), String> {
        use crate::name::{DESC_AT, DESC_BRANCH, DESC_BY};
        let at = self.now.to_string();
        let mut sets = vec![(DESC_AT, Some(at.as_str()))];
        let when = match &self.moved {
            Some((was, now)) => {
                sets.push((DESC_BRANCH, Some(now)));
                format!("#{{==:#{{{DESC_BRANCH}}},{was}}}")
            }
            None => format!("#{{!=:#{{{DESC_BY}}},}}"),
        };
        let set = crate::data::twice_q(pane, &sets).join(" ");
        crate::data::tmux_write_said(&["if-shell", "-F", "-t", pane, &when, &set])
            .map(drop)
            .map_err(|e| format!("the reminder of the description will be said again: {e}"))
    }
}

/// What the start note of a new claude process says of it (#2672).
const RESUMED: &str = concat!(
    "this session was resumed in a new claude process. ",
    "Background shells and sub-agents of the earlier process are not running in this one."
);

/// What the start note says after [`RESUMED`] of a claude `cockpit-tui resume restart` started
/// (#2671). The board's R runs it, and a person, an agent or a script can type it, so the words
/// name no one who asked. Auto mode restarts through `accounts switch`, which sets no mark.
const RESTARTED_BY: &str = "Cockpit restarted it in place.";

/// The most senders a start note names; it counts the rest (#2672).
const SENDERS_MAX: usize = 3;

/// The start note of `note` at unix second `now` (#2672), as the hook prints it for Claude Code: a
/// SessionStart's `additionalContext`. A new claude process's gives the time, that a new process runs
/// the session and that the earlier one's background shells and sub-agents are not running in it,
/// then for one `resume restart` started that cockpit restarted it ([`RESTARTED_BY`], #2671),
/// then the unread mail ([`waiting`]). Any other note is the time and the mail. Last comes the
/// pane's name and how to set one ([`Named::words`](crate::name::Named::words), #3064). A note with
/// none of these is not made. The mail is [`unread_mail`]'s, list's walk and read rule, so the note counts what
/// list shows. `launcher` is COCKPIT_MSG, the cockpit-msg agent-state exports. With none, or on any
/// refusal of the mail's, the second part is the refusal, and the note says the process sentences
/// alone, when it has them, as they need no mail.
pub(crate) fn start_note(note: &Note, now: u64, launcher: Option<&str>) -> (Option<Value>, Result<(), String>) {
    let launcher = launcher.ok_or_else(|| "COCKPIT_MSG is not set, so the session's start note cannot name cockpit-msg".to_string());
    let mail = match &launcher {
        Err(why) => Err(why.clone()),
        Ok(_) if !note.mail => Ok(Default::default()),
        Ok(l) => unread_mail(&Os, &note.me, l).map_err(|why| format!("the session's start note cannot list the mail: {why}")),
    };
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
    let mut listed = mail.map(|(panes, word, rows)| {
        if !rows.is_empty() {
            text.push(' ');
            text.push_str(&waiting(&rows, &panes, &word, &note.me));
            said = true;
        }
    });
    if let Some(named) = &note.named
        && let Ok(cmd) = launcher.and_then(|l| launcher_word(&Os, l))
    {
        let beside = match named {
            Named::Agent(n) => crate::name::beside_words(&note.pane, n, false),
            Named::User(n) => crate::name::beside_words(&note.pane, n, true),
            Named::No | Named::Cockpits => Ok(String::new()),
        };
        if let Some(words) = named.words(&cmd, note.desc.as_deref(), beside.as_deref().unwrap_or_default()) {
            text.push(' ');
            text.push_str(&words);
            said = true;
        }
        if let Err(why) = beside {
            listed = listed.and(Err(format!("the session's start note cannot compare the pane's name: {why}")));
        }
    }
    let line = said.then(|| json!({"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": text}}));
    (line, listed)
}

/// The start note's sentence on `rows`, the unread mail of `me` (#2672): how many wait and from whom,
/// the sender of the most first, then of the oldest, the first [`SENDERS_MAX`] named and the rest
/// counted, and the list that shows them, by its launcher `word`. A sender is named by the label of the
/// first pane of `panes` that publishes it (#2683), and by its session id when none does or its label
/// is unread, as [`one_line`] keeps a field. A label is a field another session can write, as a
/// window's title, so each name goes in double quotes with any backtick or double quote dropped. The
/// project of a sender in another one follows its label (#3110).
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
    let mine = receivers(panes).find(|(s, _)| s == me).and_then(|(_, p)| p.project());
    let name = |f: &str| {
        let pane = receivers(panes).find(|(s, _)| s == f).map(|(_, p)| p);
        let label = pane.and_then(|p| p.label.clone());
        let mut n = one_line(&label.map_or_else(|| f.to_string(), |l| l.spelled("·")));
        if let Some(project) = pane.and_then(|p| p.project()).filter(|p| Some(*p) != mine) {
            n.push_str(&format!(" of {}", one_line(&crate::panel::project::name(project))));
        }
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

    use std::os::unix::fs::{MetadataExt, symlink};

    /// A test's own folder under TMPDIR, removed when it drops.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new(name: &str) -> Tmp {
            let d = std::env::temp_dir().join(format!("cockpit-msg-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Tmp(d)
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

    fn mode(p: &Path) -> u32 {
        std::fs::symlink_metadata(p).unwrap().mode() & 0o777
    }

    fn text(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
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
}
