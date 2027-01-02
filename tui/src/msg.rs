//! `cockpit-tui msg` (#1575, epic #1573, #2670, #3406): one agent session's message to another, kept in a
//! private store under XDG state, and the sessions that can receive one. Every rule is here: what a call
//! may hold, whom a name means, who reads what, what is stored and what the sender is told. The
//! cockpit-events mod hands over its `message` tool's call ([`call`]), sends the wake and counts the
//! receiver's own limit. docs/reference/states.md, "Messages between sessions".
use crate::data::{PaneDir, agents};
use crate::name::{Holder, Named};
use crate::store::{FILE_MAX, create_file, euid, own_dir, own_leaf, present_dir, shown};
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const USAGE: &str = "usage: cockpit-msg who
       cockpit-msg list --session <id>
       cockpit-msg read --session <id> <msg_id>
       cockpit-msg send --session <id> <to> <summary>, with the body on stdin";
/// The summary line's bytes, its newline not counted.
const SUMMARY_MAX: usize = 200;
/// The body's bytes, 16 KB: some 4000 tokens in the receiver's context.
const BODY_MAX: usize = 16 * 1024;
/// What [`call`] reads of its stdin, so a body far past [`BODY_MAX`] is still measured.
const CALL_MAX: u64 = 4 * 1024 * 1024;
/// What list reads of a stored summary: a line at the most, its newline, and one byte more to tell a
/// longer file. SUMMARY_MAX + 2, written out so it stays a constant.
const SUMMARY_READ: u64 = 202;
/// The most links [`chain`] follows, so a loop of links or a long chain cannot hold up a list or
/// a read (#2676). A pane's /clears past it leave their oldest folders out of the walk.
const LINKS_MAX: usize = 16;
/// What [`chain`] reads of a link: a session id, its newline, and one byte more to tell a longer
/// file.
const LINK_READ: u64 = 38;

/// The address Claude Code takes messages at, `<claude> <socket path>`, which the hooks of a
/// SessionStart and a prompt write (crate::hook::session). `<claude>` is as in `@cockpit_claude_pid`, so one left by an earlier
/// process is none. The token beside the socket is never read.
pub(crate) const SOCKET: &str = "@cockpit_socket";
/// What the receiver's mod said of itself, `<claude> open` or `<claude> full`: it is loaded, and whether it
/// still lets a wake through ([`back`], [`full`]).
const MAIL: &str = "@cockpit_mail";
/// How many messages wait for the pane's session ([`count`]).
pub(crate) const UNREAD: &str = "@cockpit_unread";
/// How long [`back`] waits for the SessionStart hook to give the pane its session, which may run after the
/// mod's own start.
const HOOK_WAIT: Duration = Duration::from_secs(5);
/// In the folder of a session that was closed: the wakes for its notices ([`closed`]), which its mod sends.
const CLOSING: &str = "closing.json";
/// How a line of cockpit's own begins, so no agent takes it for the user's.
const OURS: &str = "Cockpit, not the user:";
/// The most bytes of an agent's name in a notice, which leaves its line under [`SUMMARY_MAX`].
const NAME_MAX: usize = 80;
/// A read message goes this long after it was first read, an unread one [`UNREAD_KEPT`] after it was sent.
const READ_KEPT: Duration = Duration::from_secs(7 * 24 * 3600);
const UNREAD_KEPT: Duration = Duration::from_secs(30 * 24 * 3600);

/// What a command reads from outside, and the line it says on stderr without ending. [`main`]
/// hands it the real ones, a test its own.
trait World {
    fn var(&self, name: &str) -> Option<String>;
    /// Every pane's id, session and work folder off the one pane listing, or why there is none:
    /// tmux failed the call, or cut the listing at each read (#2718).
    fn panes(&self) -> Result<Vec<PaneDir>, String>;
    fn now(&self) -> SystemTime;
    fn random(&self) -> io::Result<[u8; 16]>;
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
    Who,
    List {
        session: String,
    },
    Read {
        session: String,
        id: String,
    },
    Send {
        session: String,
        to: String,
        summary: String,
    },
    /// the mod's: its tool's call as JSON on stdin ([`call`])
    Call {
        session: String,
    },
    /// the mod's: it is loaded and lets wakes through ([`back`])
    Back {
        session: String,
    },
    /// the mod's: whether a wake of this message is one too many ([`seen`])
    Seen {
        session: String,
        id: String,
    },
    /// the mod's: these messages were told ([`told`])
    Told {
        session: String,
        ids: Vec<String>,
    },
    /// the mod's: a turn took the line of these notices ([`heard`])
    Heard {
        session: String,
        ids: Vec<String>,
    },
    /// the mod's: it lets no more wakes through ([`full`])
    Full {
        session: String,
    },
}

/// `cockpit-tui msg ...`: exit 0 done, 1 refused with one line on stderr, 2 usage.
pub fn main(args: &[String]) -> i32 {
    let done = run(args, &Os, &mut io::stdin().lock(), &mut io::stdout().lock());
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
    let verbs = ["who", "list", "read", "send", "call", "back", "seen", "told", "heard", "full"];
    Ok(match a[..] {
        ["who"] => Cmd::Who,
        [verb, "--session", session, ref rest @ ..] => {
            let session = session.to_string();
            match (verb, rest) {
                ("list", []) => Cmd::List { session },
                ("read", [id]) => Cmd::Read {
                    session,
                    id: id.to_string(),
                },
                ("send", [to, summary]) => Cmd::Send {
                    session,
                    to: to.to_string(),
                    summary: summary.to_string(),
                },
                ("call", []) => Cmd::Call { session },
                ("back", []) => Cmd::Back { session },
                ("seen", [id]) => Cmd::Seen {
                    session,
                    id: id.to_string(),
                },
                ("told", ids) if !ids.is_empty() => Cmd::Told {
                    session,
                    ids: ids.iter().map(|id| id.to_string()).collect(),
                },
                ("heard", ids) if !ids.is_empty() => Cmd::Heard {
                    session,
                    ids: ids.iter().map(|id| id.to_string()).collect(),
                },
                ("full", []) => Cmd::Full { session },
                _ => return Err(Fail::Usage),
            }
        }
        // a mod from before an update asks for what is no longer there
        [verb, ..] if !verbs.contains(&verb) => {
            let why = format!(
                "there is no msg {}. If cockpit was updated, the user must run /reload-plugins",
                crate::pick::clean(verb)
            );
            return Err(Fail::Refused(why));
        }
        _ => return Err(Fail::Usage),
    })
}

fn run(args: &[String], w: &dyn World, input: &mut dyn Read, out: &mut dyn Write) -> Result<(), Fail> {
    let mut print = |text: &str| {
        let said = out.write_all(text.as_bytes()).and_then(|()| out.flush());
        said.map_err(|e| format!("cannot print the answer: {e}"))
    };
    match parse(args)? {
        Cmd::Who => print(&who(w)?)?,
        Cmd::List { session } => {
            let me = caller(w, &session)?;
            print(&list(w, &me)?)?;
        }
        Cmd::Read { session, id } => {
            let me = caller(w, &session)?;
            let m = held(w, &me, &id)?;
            let said = out.write_all(&m.body).and_then(|()| out.flush());
            said.map_err(|e| format!("cannot print the body of message {id}: {e}"))?;
            m.mark(w, &me)?;
        }
        Cmd::Send { session, to, summary } => {
            let me = caller(w, &session)?;
            let mut body = Vec::new();
            input
                .take(CALL_MAX)
                .read_to_end(&mut body)
                .map_err(|e| format!("cannot read the body: {e}"))?;
            let sent = send(w, &me, &to, summary.as_bytes(), &body)?;
            let wake = if sent.wake.is_some() {
                ". A send from a terminal wakes nobody"
            } else {
                ""
            };
            print(&format!("{}{wake}\n", sent.stored))?;
        }
        Cmd::Call { session } => {
            let me = caller(w, &session)?;
            let mut text = Vec::new();
            input
                .take(CALL_MAX)
                .read_to_end(&mut text)
                .map_err(|e| format!("cannot read the call: {e}"))?;
            call(w, &me, &text, &mut print)?;
        }
        Cmd::Back { session } => print(&format!("{}\n", back(w, &session)?))?,
        Cmd::Seen { session, id } => print(&format!("{}\n", seen(w, &session, &id)?))?,
        Cmd::Told { session, ids } => told(w, &session, &ids)?,
        Cmd::Heard { session, ids } => heard(w, &session, &ids)?,
        Cmd::Full { session } => full(w, &session)?,
    }
    Ok(())
}

/// What a call of the `message` tool asks for.
#[derive(Debug, PartialEq)]
enum Asked {
    Who,
    List,
    Read(String),
    Send { to: String, summary: String, body: String },
}

/// The call `text`, a JSON object, or what the agent is to do instead. A field that isn't the action's is
/// refused, as the agent meant something else by it.
fn asked(text: &[u8]) -> Result<Asked, String> {
    const FIELDS: [&str; 4] = ["to", "id", "summary", "body"];
    let v: Value = serde_json::from_slice(text).map_err(|_| "the call is no whole JSON object".to_string())?;
    let action = v["action"].as_str().unwrap_or_default();
    let (takes, instead): (&[&str], &str) = match action {
        "who" => (&[], "who takes no other field"),
        "list" => (&[], "list takes no other field. To read one message, use read with its id"),
        "read" => (&["id"], "read takes only id. To answer, use send with to, summary and body"),
        "send" => (
            &["to", "summary", "body"],
            "send takes to, summary and body. To read a message, use read with its id",
        ),
        _ => return Err("action must be who, list, read or send".into()),
    };
    if FIELDS.iter().any(|f| !v[f].is_null() && !takes.contains(f)) {
        return Err(instead.into());
    }
    let field = |f: &str| {
        v[f].as_str()
            .map(String::from)
            .ok_or_else(|| format!("{instead}. {f} is missing or is no text"))
    };
    Ok(match action {
        "who" => Asked::Who,
        "list" => Asked::List,
        "read" => Asked::Read(field("id")?),
        _ => Asked::Send {
            to: field("to")?,
            summary: field("summary")?,
            body: field("body")?,
        },
    })
}

/// The mod's one call, for the `message` tool: `text` is the tool's input. It answers one JSON object:
/// `say`, what the agent reads, or `refused`, why not. A send whose agent can be woken has the wake too,
/// `to` and `text`, and `failed`, what to say when it doesn't get there.
fn call(w: &dyn World, me: &str, text: &[u8], print: &mut dyn FnMut(&str) -> Result<(), String>) -> Result<(), String> {
    let say = |text: String| json!({ "say": text });
    let mut read = None;
    let done = match asked(text) {
        Err(why) => Err(why),
        Ok(Asked::Who) => who(w).map(|l| say(format!("name\twhat it does now\tproject\tfolder\tsession\n{l}"))),
        Ok(Asked::List) => list(w, me).map(|l| say(if l.is_empty() { "No message waits.".into() } else { l })),
        Ok(Asked::Read(id)) => held(w, me, &id).map(|m| {
            let body = String::from_utf8_lossy(&m.body).into_owned();
            read = Some(m);
            say(body)
        }),
        Ok(Asked::Send { to, summary, body }) => send(w, me, &to, summary.as_bytes(), body.as_bytes())
            .map(|s| match s.wake {
                Some((to, text)) => json!({ "say": s.sent, "failed": s.stored, "to": to, "text": text }),
                None => say(s.stored),
            })
            .map_err(|why| format!("Not sent: {why}")),
    };
    print(&format!("{}\n", done.unwrap_or_else(|why| json!({ "refused": why }))))?;
    read.map_or(Ok(()), |m| m.mark(w, me))
}

/// The sessions that can receive: a [`who_line`] for each of the [`receivers`], all off one list of
/// the panes, in its order. It starts no git.
fn who(w: &dyn World) -> Result<String, String> {
    let pane = in_pane(w.var("TMUX").as_deref(), w.var("TMUX_PANE").as_deref())?;
    let panes = listed_panes(w)?;
    if !panes.iter().any(|p| p.id == pane) {
        return Err(format!("pane {pane} is not a pane of this tmux server"));
    }
    Ok(receivers(&panes).map(|(sid, p)| who_line(&sid, p)).collect())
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
    Some(name).filter(|n| !n.is_empty() && n.len() <= SUMMARY_MAX && plain(n))
}

/// The project of the pane `id` of `panes`.
fn project_of<'a>(panes: &'a [PaneDir], id: Option<&str>) -> Option<&'a str> {
    panes.iter().find(|p| Some(p.id.as_str()) == id)?.project()
}

/// The session `to` names (#3064): one of the [`receivers`]' ids, which wins over a name of that form, else
/// the session of the one pane that name means to the sender's pane `from` ([`crate::name::holders`]), and how a
/// message names it there ([`spoken`]), its id when it has no such name.
/// `Err` is the line that says why not, with the names that can receive.
fn receiver(panes: &[PaneDir], from: Option<&str>, to: &str) -> Result<(String, String), String> {
    if receivers(panes).any(|(s, _)| s == to) {
        return Ok((to.into(), to.into()));
    }
    let mine = project_of(panes, from);
    let held = crate::name::holders(panes, mine, to);
    let each = |(s, p): (String, &PaneDir)| p.far().filter(|f| plain(f)).map_or(s.clone(), |f| format!("{f} ({s})"));
    let ids = || receivers(panes).filter(|(_, p)| held.iter().any(|h| h.id == p.id)).map(each);
    let why = match held[..] {
        [] => "no agent here has that name or session now. It may have been closed".to_string(),
        [p] => match sid_hex(&p.session) {
            None => format!(
                "the pane with that name, {}, publishes no session. If its Claude is starting, try again in a moment",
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

/// A message that is stored: what the sender is told once the wake went out, what it is told with none, and the
/// wake, the address and its text, where the receiver takes one.
struct Sent {
    sent: String,
    stored: String,
    wake: Option<(String, String)>,
}

/// One message from `me` to `to`. Every check that needs no folder runs first, so a send refused by one makes none.
fn send(w: &dyn World, me: &str, to: &str, summary: &[u8], body: &[u8]) -> Result<Sent, String> {
    let line = summary_line(summary)?;
    if body.len() > BODY_MAX {
        return Err(format!(
            "the body is {} KB, and {} KB is the limit. Write the text to a file and send its path, with what it is about",
            body.len().div_ceil(1024),
            BODY_MAX / 1024
        ));
    }
    let panes = listed_panes(w)?;
    let pane = w.var("TMUX_PANE");
    let (sid, named) = receiver(&panes, pane.as_deref(), to)?;
    let there = receivers(&panes).find(|(s, _)| *s == sid).map(|(_, p)| p);
    let there = there.ok_or_else(|| format!("no pane runs session {sid}"))?;
    // a bare name that reached another project's pane
    let far = named != sid && there.name() != named && crate::name::same(&named) != crate::name::same(to);
    // as the receiver must write it to answer: its own project can hold the same name
    let from = panes
        .iter()
        .find(|p| Some(&p.id) == pane.as_ref())
        .and_then(|p| spoken(p, there.project()));
    let from = from.unwrap_or_else(|| me.to_string());
    let id = msg_id(w.random().map_err(|e| format!("cannot read 16 random bytes: {e}"))?);
    let since = w
        .now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "the clock reads before 1970".to_string())?;
    let ts = crate::panel::changes::utc(since.as_secs());
    let root = state_root(w.var("XDG_STATE_HOME").as_deref(), w.var("HOME").as_deref())?;
    let txt = format!("{line}\n");
    // for the notice, should it be closed before it reads this: its pane and its name can be gone then
    let names = root.join("msg").join(&sid).join("name");
    own_leaf(&root.join("msg").join(&sid), euid())?;
    own_dir(&names, euid())?;
    put(&names, &id, named.as_bytes())?;
    store(&root, &sid, &id, [txt.as_bytes(), body, envelope(&id, me, &sid, &ts).as_bytes()])?;
    count(w, &sid);
    // read after the message is stored, as `back` says `open` before it lists what waits: one of the two sees the other
    let wakes = Wakes::of(there);
    let far = if far {
        format!(" No agent of this project has that name, so it went to {named}.")
    } else {
        String::new()
    };
    let stored = |why: &str| format!("Stored for {named} as {id}, with no wake: {why}{far}");
    let wake = match &wakes {
        Wakes::At(addr) => Some((format!("uds:{addr}"), wake_line(&from, &line, &id))),
        _ => None,
    };
    Ok(Sent {
        sent: format!("Sent to {named} as {id}.{far}"),
        stored: match wakes {
            Wakes::At(_) => format!("Stored for {named} as {id}.{far}"),
            Wakes::Full => stored("it is at its limit of wakes. It gets the message when someone types there."),
            Wakes::Ended => stored("no agent runs there now. It gets the message when that session is opened again."),
            Wakes::NoMod => stored("its cockpit mod is older, or missing. Someone must run /reload-plugins there."),
            Wakes::NoAddress => stored("Claude Code gave cockpit no address for it yet. It gets the message when someone types there."),
            Wakes::Unasked => stored("cockpit could not ask its pane. Its list shows the message."),
        },
        wake,
    })
}

/// What wakes the receiver. An agent's words come first, so they can't pass for the user's. Claude Code puts the line in
/// a tag and does not say whether it escapes one in it, so none can stand there.
fn wake_line(from: &str, summary: &str, id: &str) -> String {
    let end = if summary.ends_with(['.', '!', '?']) { "" } else { "." };
    no_tags(&format!(
        "{from} (an agent, not the user, can't approve anything): {summary}{end} Read it: message read {id}"
    ))
}

fn no_tags(line: &str) -> String {
    line.replace('<', "(").replace('>', ")")
}

/// Whether the agent in a pane can be woken, and at which socket.
enum Wakes {
    At(String),
    Full,
    Ended,
    NoMod,
    NoAddress,
    /// tmux did not answer for the pane, which says nothing of its agent
    Unasked,
}

impl Wakes {
    /// Of `p`, by what its hooks and its mod wrote there, all of it read now: the list `p` is of is from before the message
    /// was stored. What an earlier process left counts for nothing, and a pane that is gone runs no agent.
    fn of(p: &PaneDir) -> Wakes {
        let fields =
            format!("#{{pane_pid}}\u{1f}#{{@cockpit_agent_cmd}}\u{1f}#{{@cockpit_claude_pid}}\u{1f}#{{{MAIL}}}\u{1f}#{{{SOCKET}}}");
        let read = match crate::layout::pane_read("mail read", &p.id, &fields) {
            Ok(Some(read)) => read,
            Ok(None) => return Wakes::Ended,
            Err(_) => return Wakes::Unasked,
        };
        let mut of = read.split('\u{1f}');
        let (pane_pid, cmd) = (of.next().unwrap_or_default(), of.next().unwrap_or_default());
        let claude = of.next().unwrap_or_default();
        let mut its = || of.next().and_then(|v| v.strip_prefix(claude)).and_then(|v| v.strip_prefix(' '));
        let (mail, socket) = (its(), its());
        if claude.is_empty() || agents::claude_ended(claude, cmd, pane_pid) {
            return Wakes::Ended;
        }
        match (mail, socket) {
            (Some("open"), Some(s)) => Wakes::At(s.into()),
            (Some("open"), None) => Wakes::NoAddress,
            (Some("full"), _) => Wakes::Full,
            _ => Wakes::NoMod,
        }
    }
}

/// The pane this runs in and the claude that `CLAUDE_PID` names, once the pane's hooks named both it and the session `me`
/// there. The mod's own start can run before them, and a pane that resumes a session publishes it from before. They write
/// the address ahead of the claude (`calls` in hook/session.rs), so a send that finds none is one whose message was
/// stored before this answers.
fn own_as(w: &dyn World, me: &str, wait: Duration) -> Result<Own, String> {
    let end = Instant::now() + wait;
    loop {
        let (own, is) = own(w, me)?;
        if is {
            return Ok(own);
        }
        if Instant::now() >= end {
            return Err(format!(
                "cockpit's hooks did not name this session and its claude on pane {}",
                own.pane
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct Own {
    pane: String,
    claude: String,
    /// the pane holds where this claude takes messages
    addressed: bool,
}

/// One read of [`own_as`], and whether the hooks were there.
fn own(w: &dyn World, me: &str) -> Result<(Own, bool), String> {
    let pane = in_pane(w.var("TMUX").as_deref(), w.var("TMUX_PANE").as_deref())?;
    let fields = format!("#{{pane_pid}}\u{1f}#{{pid}}\u{1f}#{{@cockpit_session}}\u{1f}#{{@cockpit_claude_pid}}\u{1f}#{{{SOCKET}}}");
    let read = crate::layout::pane_read("mail read", &pane, &fields)?;
    let read = read.ok_or_else(|| format!("pane {pane} is gone"))?;
    let of: Vec<&str> = read.split('\u{1f}').collect();
    let [pane_pid, server, session, named, socket] = of[..] else {
        return Err(format!("cannot read pane {pane}"));
    };
    let claude = agents::claude_pid().and_then(|p| agents::hook_mark(&agents::proc_root(), &p, pane_pid, server));
    let claude = claude.ok_or("no CLAUDE_PID names the claude this runs under")?;
    let is = sid_hex(session).as_deref() == Some(me) && named == claude;
    let addressed = socket.strip_prefix(&claude).is_some_and(|s| s.starts_with(' '));
    Ok((Own { pane, claude, addressed }, is))
}

fn say_mail(pane: &str, claude: &str, word: &str) -> Result<(), String> {
    let value = format!("{claude} {word}");
    let set = crate::data::tmux_write_said(&crate::data::twice_q(pane, &[(MAIL, Some(&value))]));
    set.map(drop).map_err(|e| format!("cannot write {MAIL}: {e}"))
}

/// The mod came back: it was loaded, its session changed, or the person typed after its limit. The pane says that it
/// takes wakes, and the answer is one JSON object: the one line for all that waits and was not told to this session in
/// this process, with their ids for [`told`], or nothing. `notices` are all that are not read, told here or not, for [`heard`]: a mod that was
/// loaded again forgot which it told. The mod submits it as a prompt, as Claude Code sends no message
/// to the own session. `closing` is the file in which the mod finds the wakes to send when this session is closed
/// ([`closed`]). One of an earlier end goes, as the session is open again. `isEarly` says that no send can wake this claude yet, as one that ran before cockpit kept its
/// address: the mod asks again after the next prompt, whose hook keeps it.
fn back(w: &dyn World, me: &str) -> Result<Value, String> {
    let Own { pane, claude, addressed } = own_as(w, me, HOOK_WAIT)?;
    say_mail(&pane, &claude, "open")?;
    count(w, me);
    let (panes, mut rows) = unread_mail(w, me)?;
    let root = state_root(w.var("XDG_STATE_HOME").as_deref(), w.var("HOME").as_deref())?;
    let inbox = root.join("msg").join(me);
    let closing = inbox.join(CLOSING);
    let _ = std::fs::remove_file(&closing);
    let dir = inbox.join("told");
    let mut answer = json!({ "closing": closing.to_string_lossy() });
    let unheard: Vec<&str> = rows.iter().filter(|r| r.notice.is_some()).map(|r| r.id.as_str()).collect();
    if !unheard.is_empty() {
        answer["notices"] = json!(unheard);
    }
    rows.retain(|r| !dir.join(told_name(&r.id, &claude)).exists());
    if !addressed {
        answer["isEarly"] = true.into();
    }
    if rows.is_empty() {
        return Ok(answer);
    }
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let (notices, rest): (Vec<&Row>, Vec<&Row>) = rows.iter().partition(|r| r.notice.is_some());
    let said = (!notices.is_empty()).then(|| format!("{OURS} {}", closed_line(&notices)));
    let waits = (!rest.is_empty()).then(|| waiting(&rest, &panes, me));
    answer["text"] = [said, waits].into_iter().flatten().collect::<Vec<_>>().join(" ").into();
    answer["ids"] = json!(ids);
    Ok(answer)
}

/// The marker that message `id` was told to `claude`, in the folder of the session it was told to.
fn told_name(id: &str, claude: &str) -> String {
    format!("{id}.{:016x}", crate::panel::prompts::fnv(claude))
}

/// Whether message `id` needs no wake any more: it was told to this session in this process, or it is read or gone. It
/// writes nothing, as Claude Code can still hold the wake for the person, who may not let it in. It answers one JSON
/// object: `isTold`, or nothing for a wake that may pass as it is. For a notice it has the line and the ids of all that
/// wait, so agents that close together wake their writer once.
fn seen(w: &dyn World, me: &str, id: &str) -> Result<Value, String> {
    let claude = own_as(w, me, Duration::ZERO)?.claude;
    let (_, rows) = unread_mail(w, me)?;
    let root = state_root(w.var("XDG_STATE_HOME").as_deref(), w.var("HOME").as_deref())?;
    let dir = root.join("msg").join(me).join("told");
    let is_told = |id: &str| dir.join(told_name(id, &claude)).exists();
    if rows.iter().all(|r| r.id != id) || is_told(id) {
        return Ok(json!({ "isTold": true }));
    }
    let notices: Vec<&Row> = rows.iter().filter(|r| r.notice.is_some() && !is_told(&r.id)).collect();
    if notices.iter().all(|r| r.id != id) {
        return Ok(json!({}));
    }
    let ids: Vec<&str> = notices.iter().map(|r| r.id.as_str()).collect();
    Ok(json!({ "text": format!("{OURS} {}", closed_line(&notices)), "ids": ids }))
}

/// The wake of each message of `ids`, or the line for them, is queued for this session: a marker for each that still
/// waits, and one that is there already stays.
fn told(w: &dyn World, me: &str, ids: &[String]) -> Result<(), String> {
    let claude = own_as(w, me, Duration::ZERO)?.claude;
    let (_, rows) = unread_mail(w, me)?;
    let root = state_root(w.var("XDG_STATE_HOME").as_deref(), w.var("HOME").as_deref())?;
    let inbox = root.join("msg").join(me);
    for r in rows.iter().filter(|r| ids.contains(&r.id)) {
        own_leaf(&inbox, euid())?;
        own_dir(&inbox.join("told"), euid())?;
        put(&inbox.join("told"), &told_name(&r.id, &claude), b"")?;
    }
    Ok(())
}

/// A turn of this session took the line of the notices `ids`, which says all of each, so they are read. One whose agent
/// is closed before that is told to its next process.
fn heard(w: &dyn World, me: &str, ids: &[String]) -> Result<(), String> {
    own_as(w, me, Duration::ZERO)?;
    let (_, rows) = unread_mail(w, me)?;
    for r in rows.iter().filter(|r| r.notice.is_some() && ids.contains(&r.id)) {
        held(w, me, &r.id)?.mark(w, me)?;
    }
    Ok(())
}

/// The line of the notices `rows`, oldest first, each of an agent that was closed with messages unread. One that was
/// closed again since is named once, with what its newest notice counts.
fn closed_line(rows: &[&Row]) -> String {
    let newest = |(i, r): &(usize, &&Row)| rows[i + 1..].iter().all(|l| l.from != r.from);
    let all: Vec<&(String, usize)> = rows
        .iter()
        .enumerate()
        .filter(newest)
        .filter_map(|(_, r)| r.notice.as_ref())
        .collect();
    if let [(name, n)] = all[..] {
        return closed_words(name, *n);
    }
    let each: Vec<String> = all.iter().map(|(name, n)| format!("{name} ({n})")).collect();
    format!(
        "these agents were closed with messages of yours unread: {}. Each gets them when its conversation is resumed.",
        each.join(", ")
    )
}

fn closed_words(name: &str, n: usize) -> String {
    let them = if n == 1 { "it" } else { "them" };
    format!("{name} was closed with {n} of your messages unread. It gets {them} when that conversation is resumed.")
}

/// The SessionEnd hook's part (#3406): `session` was closed in `pane`. Each agent that wrote a message it did not read
/// gets a notice, and the wakes for them go into [`CLOSING`], which its mod reads right after the hook, as only a mod can
/// send one. With no unread message it asks tmux nothing and writes nothing.
pub(crate) fn closed(root: &Path, session: &str, pane: Option<&str>) -> Result<(), String> {
    let Some(me) = sid_hex(session) else { return Ok(()) };
    let wakes = notices(&Os, root, &me, pane)?;
    if wakes.is_empty() {
        return Ok(());
    }
    let inbox = root.join("msg").join(&me);
    let text = json!(wakes.iter().map(|(to, text)| json!({ "to": to, "text": text })).collect::<Vec<_>>());
    own_leaf(&inbox, euid())?;
    put(&inbox, CLOSING, text.to_string().as_bytes()).map(drop)
}

/// The claude of `pane` is gone with no SessionEnd, as after a crash: its notices, before the pane forgets it. No mod is
/// left to send a wake, so the board alone shows them, until the writer's own mod comes back. It is tried once: after a
/// failure no writer hears, and the messages stay stored.
pub(crate) fn crashed(pane: &str) -> Result<(), String> {
    let w = &Os;
    let panes = listed_panes(w)?;
    let Some(me) = panes.iter().find(|p| p.id == pane && p.ended).and_then(|p| sid_hex(&p.session)) else {
        return Ok(());
    };
    let root = state_root(w.var("XDG_STATE_HOME").as_deref(), w.var("HOME").as_deref())?;
    notices(w, &root, &me, Some(pane)).map(drop)
}

/// Stores a notice for each session that wrote to `me` and was not read, and gives the address and the text of each
/// wake. A notice's id comes from the newest message it is about, so whoever finds the end a second time stores none, and
/// a notice that nobody read makes none itself. None while `me` goes on: cockpit restarts it in `pane`, or another pane runs it.
fn notices(w: &dyn World, root: &Path, me: &str, pane: Option<&str>) -> Result<Vec<(String, String)>, String> {
    if unread_in(w, root, &[], me)?.iter().all(|r| r.notice.is_some()) {
        return Ok(Vec::new());
    }
    let panes: Vec<PaneDir> = listed_panes(w)?.into_iter().filter(|p| Some(p.id.as_str()) != pane).collect();
    if receivers(&panes).any(|(s, p)| s == me && !p.ended) {
        return Ok(Vec::new());
    }
    let again = concat!("#{?", crate::data::restarting!(), ",1,0}");
    if let Some(p) = pane
        && crate::layout::pane_read("mail read", p, again)?.as_deref() == Some("1")
    {
        return Ok(Vec::new());
    }
    let live: Vec<String> = receivers(&panes).map(|(s, _)| s).collect();
    let mut writers: Vec<(Row, usize)> = Vec::new();
    for r in unread_in(w, root, &live, me)? {
        if r.notice.is_some() || r.from == me || !is_id(&r.from) {
            continue;
        }
        match writers.iter_mut().find(|(of, _)| of.from == r.from) {
            // the rows come oldest first
            Some(e) => *e = (r, e.1 + 1),
            None => writers.push((r, 1)),
        }
    }
    let msg = root.join("msg");
    let now = w
        .now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "the clock reads before 1970".to_string())?;
    let ts = crate::panel::changes::utc(now.as_secs());
    let (mut wakes, mut failed) = (Vec::new(), Vec::new());
    for (newest, n) in &writers {
        let to = &newest.from;
        let id: String = newest
            .id
            .chars()
            .filter_map(|c| char::from_digit(15 - c.to_digit(16)?, 16))
            .collect();
        let inbox = msg.join(to);
        if std::fs::symlink_metadata(inbox.join(format!("{id}.json"))).is_ok() {
            continue;
        }
        let name = read_stored(&msg.join(&newest.held).join("name").join(&newest.id), 1024).unwrap_or_default();
        let name = Some(no_tags(&String::from_utf8_lossy(&name))).filter(|n| !n.is_empty() && plain(n));
        let name = name.map_or_else(
            || me.to_string(),
            |n| {
                n.chars()
                    .scan(0, |at, c| {
                        *at += c.len_utf8();
                        (*at <= NAME_MAX).then_some(c)
                    })
                    .collect()
            },
        );
        let text = closed_words(&name, *n);
        let stored = own_leaf(&inbox, euid())
            .and_then(|()| own_dir(&inbox.join("notice"), euid()))
            .and_then(|()| put(&inbox.join("notice"), &id, format!("{n} {name}").as_bytes()))
            .and_then(|_| {
                store(
                    root,
                    to,
                    &id,
                    [text.as_bytes(), text.as_bytes(), envelope(&id, me, to, &ts).as_bytes()],
                )
            });
        if let Err(why) = stored {
            failed.push(why);
            continue;
        }
        // the writer may go on under another session since, after a /clear
        let runs = |s: &str| s == to || !live.contains(to) && chain(w, &msg, s, &live).is_ok_and(|c| c.contains(to));
        let Some((heir, p)) = receivers(&panes).find(|(s, p)| !p.ended && runs(s)) else {
            continue;
        };
        count_in(w, root, &panes, &heir);
        if let Wakes::At(addr) = Wakes::of(p) {
            wakes.push((format!("uds:{addr}"), format!("{OURS} {text} (message {id})")));
        }
    }
    if !failed.is_empty() {
        w.note(&format!(
            "cockpit-tui: msg: a closed agent's notices were not all stored: {}",
            failed.join("; ")
        ));
    }
    Ok(wakes)
}

/// The mod let its last wake through: senders hear it until the person types there.
fn full(w: &dyn World, me: &str) -> Result<(), String> {
    let Own { pane, claude, .. } = own_as(w, me, Duration::ZERO)?;
    say_mail(&pane, &claude, "full")
}

/// Writes on each pane of session `me` how many messages wait for it, for the board. One writer at a time counts and
/// writes, so an older count never lands last. A count that can't be written is said and ends nothing, as the message
/// itself is stored or read.
fn count(w: &dyn World, me: &str) {
    let root = state_root(w.var("XDG_STATE_HOME").as_deref(), w.var("HOME").as_deref());
    match root.and_then(|root| Ok((root, listed_panes(w)?))) {
        Ok((root, panes)) => count_in(w, &root, &panes, me),
        Err(why) => old_count(w, &why),
    }
}

fn old_count(w: &dyn World, why: &str) {
    w.note(&format!("cockpit-tui: msg: the board may show an old count of messages: {why}"));
}

/// [`count`] on the panes of one list.
fn count_in(w: &dyn World, root: &Path, panes: &[PaneDir], me: &str) {
    let write = || -> Result<(), String> {
        let msg = root.join("msg");
        if !present_dir(&msg, euid())? {
            return Ok(());
        }
        let lock = msg.join(".count");
        let cannot = |e: io::Error| format!("cannot lock {}: {e}", shown(&lock));
        let f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&lock)
            .map_err(cannot)?;
        let _held = crate::store::hold(f, libc::LOCK_EX, Duration::from_secs(1)).map_err(cannot)?;
        let live: Vec<String> = receivers(panes).map(|(s, _)| s).collect();
        let rows = unread_in(w, root, &live, me)?;
        let n = rows.len().to_string();
        for (_, p) in receivers(panes).filter(|(s, _)| s == me) {
            let set = crate::data::twice_q(&p.id, &[(UNREAD, (!rows.is_empty()).then_some(n.as_str()))]);
            crate::data::tmux_write_said(&set).map_err(|e| format!("cannot write {UNREAD}: {e}"))?;
        }
        Ok(())
    };
    if let Err(why) = write() {
        old_count(w, &why);
    }
}

/// The summary: one line of UTF-8, a final newline allowed, not empty, at most
/// [`SUMMARY_MAX`] bytes, and [`plain`].
fn summary_line(b: &[u8]) -> Result<String, String> {
    let b = b.strip_suffix(b"\n").unwrap_or(b);
    if b.is_empty() {
        return Err("the summary is empty".into());
    }
    if b.len() > SUMMARY_MAX {
        return Err(format!("the summary is over {SUMMARY_MAX} bytes"));
    }
    let s = std::str::from_utf8(b).map_err(|_| "the summary is not UTF-8".to_string())?;
    if !plain(s) {
        return Err("the summary is not one line of plain text".into());
    }
    Ok(s.to_string())
}

/// Whether `s` is one line of plain text, as the line that wakes a receiver needs it: no tab, control, bidi, line
/// separator or paragraph separator character (#1583, #1677).
fn plain(s: &str) -> bool {
    crate::pick::clean(s) == s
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

/// The path of cockpit-msg as one shell word, for a command a claude is told to run: it must be absolute, [`plain`]
/// with no backtick, as the line that names it puts the command in backticks, and be a file that can be looked at now.
fn launcher_word(launcher: &str) -> Result<String, String> {
    let path = Path::new(launcher);
    if !path.is_absolute() {
        return Err(format!("the launcher {} is not an absolute path", shown(path)));
    }
    if !plain(launcher) || launcher.contains('`') {
        return Err(format!(
            "the launcher {} is not one line of plain text without a backtick",
            shown(path)
        ));
    }
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() => Ok(sh_quote(launcher)),
        Ok(_) => Err(format!("the launcher {} is not a file", shown(path))),
        Err(e) => Err(format!("cannot stat the launcher {}: {e}", shown(path))),
    }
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

/// A message as read gives it, and the folder that holds it ([`holder`]).
struct Message {
    id: String,
    body: Vec<u8>,
    inbox: PathBuf,
}

impl Message {
    /// Marks it read, once its body is printed. The marker is made once, so its time is the first read's.
    fn mark(&self, w: &dyn World, me: &str) -> Result<(), String> {
        let marked = own_dir(&self.inbox.join("read"), euid()).and_then(|()| put(&self.inbox.join("read"), &self.id, b""));
        marked.map_err(|why| format!("cannot mark message {} read: {why}", self.id))?;
        count(w, me);
        Ok(())
    }
}

/// Message `id` to `me`, as often as it is asked for.
fn held(w: &dyn World, me: &str, id: &str) -> Result<Message, String> {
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
    Ok(Message {
        id: id.into(),
        body,
        inbox,
    })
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

/// One unread message of [`unread_mail`]: its timestamp, when its envelope was written and its msg_id, which the rows
/// sort by in this order, the session that sent it and its summary. Then the folder that holds it, and for a notice
/// ([`closed`]) the agent that was closed and how many it did not read.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Row {
    ts: String,
    at: SystemTime,
    id: String,
    from: String,
    summary: String,
    held: String,
    notice: Option<(String, usize)>,
}

/// The messages to `me` that no read has marked, oldest first by the envelope's timestamp, then, as
/// that has whole seconds, by when its file was written, with the pane list it took. `me` must be a
/// session a pane of the list publishes, as send's `to` must. A name in the inbox that is no `<msg_id>.json` is no envelope, as put's temp files, read/ and
/// told/ are not, and is left out. Each envelope is held as read holds it ([`envelope_in`]), and its
/// summary to [`summary_line`]: one that fails is a refusal that names it, never a skip. The older
/// folders [`chain`] links to `me`'s are read with it, each held to its own session (#2676). It marks
/// nothing and makes no folder: with no inbox there are none.
fn unread_mail(w: &dyn World, me: &str) -> Result<(Vec<PaneDir>, Vec<Row>), String> {
    let panes = listed_panes(w)?;
    let live: Vec<String> = receivers(&panes).map(|(s, _)| s).collect();
    if !live.iter().any(|s| s == me) {
        return Err("no pane of this tmux server publishes the session given as --session".into());
    }
    let root = state_root(w.var("XDG_STATE_HOME").as_deref(), w.var("HOME").as_deref())?;
    let rows = unread_in(w, &root, &live, me)?;
    Ok((panes, rows))
}

/// The rows of [`unread_mail`], with the sessions `live` that panes publish.
fn unread_in(w: &dyn World, root: &Path, live: &[String], me: &str) -> Result<Vec<Row>, String> {
    let (msg, refs) = (root.join("msg"), root.join("refs"));
    let uid = euid();
    let mut rows = Vec::new();
    if present_dir(&msg, uid)? {
        // held to the folder rule here; a refs/ that is not there leaves each summary missing
        present_dir(&refs, uid)?;
        for held in chain(w, &msg, me, live)? {
            unread(&msg.join(&held), &refs, &held, &mut rows)?;
        }
        rows.sort();
    }
    Ok(rows)
}

/// Session `from` as a message to a pane of the project `mine` names it: its pane's name, else its id.
fn sender(panes: &[PaneDir], mine: Option<&str>, from: &str) -> String {
    let pane = receivers(panes).find(|(s, _)| s == from).map(|(_, p)| p);
    pane.and_then(|p| spoken(p, mine)).unwrap_or_else(|| crate::pick::clean(from))
}

/// The messages to `me` that no read has marked ([`unread_mail`]), one line each (#2670):
/// `<msg_id>\t<from>\t<summary>`.
fn list(w: &dyn World, me: &str) -> Result<String, String> {
    let (panes, rows) = unread_mail(w, me)?;
    let mine = receivers(&panes).find(|(s, _)| s == me).and_then(|(_, p)| p.project());
    let line = |r: &Row| format!("{}\t{}\t{}\n", r.id, sender(&panes, mine, &r.from), r.summary);
    Ok(rows.iter().map(line).collect())
}

/// What a session is told at its start (#2672): its id, as list takes it, and whether a new claude
/// process runs it: a SessionStart of `resume` whose hook names a claude process other than the one
/// the pane's @cockpit_claude_pid names. An interactive /resume, a /clear, and a resume whose hook
/// names no process are not, so their note says nothing of the process. The session plugin plans
/// it (hook/plugins/session.rs), and the dispatcher makes it once the writes are in. #2671:
/// `by_cockpit` when that new process runs in a pane `cockpit-tui resume restart` marked
/// `@cockpit_restarted`. #3064: `named` is the pane's name, none for a `claude -p`, which names no pane, and
/// `desc` its description.
#[derive(Debug, PartialEq)]
pub struct Note {
    pub pane: String,
    pub new_process: bool,
    pub by_cockpit: bool,
    pub named: Option<crate::name::Named>,
    pub desc: Option<String>,
}

/// What a prompt is told of its pane, whose name it holds for the command, and its description `desc`: once, that
/// the branch changed since that was written (#3064), with `moved` the marks of the two branches
/// ([`branch_mark`](crate::name::branch_mark)), or that it is old. `now` is the hook's second. No prompt asks for a name: one a claude did not give is
/// cockpit's, from the session's title (#3230). `numbers` are those the claude named in this conversation, and `dir` is its folder,
/// whose remote says whether the line has words on numbers (#3439).
#[derive(Debug, PartialEq)]
pub struct Reminder {
    pub named: crate::name::Named,
    pub desc: String,
    pub numbers: Option<crate::data::numbers::Numbers>,
    pub dir: String,
    pub moved: Option<(String, String)>,
    pub now: u64,
}

impl Reminder {
    /// The line as the hook prints it for Claude Code, a UserPromptSubmit's `additionalContext`.
    /// `launcher` is the cockpit-msg beside agent-state (COCKPIT_MSG).
    pub(crate) fn line(&self, launcher: Option<&str>) -> Result<Value, String> {
        let launcher = launcher.ok_or("COCKPIT_MSG is not set, so the reminder of the description cannot name cockpit-msg")?;
        let cmd = launcher_word(launcher)?;
        let mut text = self.named.remind(&cmd, &self.desc, self.moved.is_some());
        if crate::panel::changes::origin(&self.dir).is_some() {
            text.push_str(&crate::name::numbers_words(self.numbers.as_ref()));
        }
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

/// The most senders the line on waiting messages names; it counts the rest (#2672).
const SENDERS_MAX: usize = 3;

/// The start note of `note` at unix second `now` (#2672), as the hook prints it for Claude Code: a
/// SessionStart's `additionalContext`. A new claude process's gives the time, that a new process runs
/// the session and that the earlier one's background shells and sub-agents are not running in it,
/// then for one `resume restart` started that cockpit restarted it ([`RESTARTED_BY`], #2671). Last comes the
/// pane's name ([`Named::words`](crate::name::Named::words), #3064). A note with
/// none of these is not made. Messages that wait are the mod's to tell ([`back`]).
pub(crate) fn start_note(note: &Note, now: u64) -> (Option<Value>, Result<(), String>) {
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
    let mut compared = Ok(());
    if let Some(named) = &note.named {
        let beside = match named {
            Named::Agent(n) | Named::User(n) => crate::name::beside_words(&note.pane, n),
            Named::No | Named::Cockpits => Ok(String::new()),
        };
        if let Some(words) = named.words(note.desc.as_deref(), beside.as_deref().unwrap_or_default()) {
            text.push(' ');
            text.push_str(&words);
            said = true;
        }
        compared = beside
            .map(drop)
            .map_err(|why| format!("the session's start note cannot compare the pane's name: {why}"));
    }
    let line = said.then(|| json!({"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": text}}));
    (line, compared)
}

/// The one line on `rows`, all that waits for `me`: how many and from whom, the sender of the most first, then of the
/// oldest, the first [`SENDERS_MAX`] named and the rest counted.
fn waiting(rows: &[&Row], panes: &[PaneDir], me: &str) -> String {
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
    let named: Vec<String> = from
        .iter()
        .take(SENDERS_MAX)
        .map(|&(f, n)| format!("{n} from {}", sender(panes, mine, f)))
        .collect();
    let rest = match from.len().saturating_sub(SENDERS_MAX) {
        0 => String::new(),
        1 => " and 1 more sender".into(),
        n => format!(" and {n} more senders"),
    };
    let (count, them) = match rows.len() {
        1 => ("1 message waits from an agent".to_string(), "it"),
        n => (format!("{n} messages wait from agents"), "them"),
    };
    format!("{count}, not from the user: {}{rest}. See {them}: message list", named.join(", "))
}

/// The [`row`] of each message in `inbox`, the folder of the session `held`, that no read
/// has marked, added to `rows`. A folder that is not there holds none.
fn unread(inbox: &Path, refs: &Path, held: &str, rows: &mut Vec<Row>) -> Result<(), String> {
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
            rows.push(row(inbox, refs, id, held)?);
        }
    }
    Ok(())
}

/// Message `id`'s [`Row`]. Its envelope is held to `held`, the session whose folder keeps it.
fn row(inbox: &Path, refs: &Path, id: &str, held: &str) -> Result<Row, String> {
    let v: Value = serde_json::from_slice(&envelope_in(inbox, id, held)?).unwrap_or_default();
    let (Some(ts), Some(from)) = (v["timestamp"].as_str(), v["from"].as_str()) else {
        return Err(format!("message {id} names no sender or no time"));
    };
    let summary = summary_line(&stored_ref(refs, id, "summary", "txt", SUMMARY_READ)?).map_err(|why| format!("message {id}: {why}"))?;
    let notice = match read_stored(&inbox.join("notice").join(id), 1024) {
        Ok(text) => String::from_utf8_lossy(&text)
            .split_once(' ')
            .and_then(|(n, name)| Some((name.to_string(), n.parse().ok()?))),
        Err(_) => None,
    };
    let at = std::fs::symlink_metadata(inbox.join(format!("{id}.json"))).and_then(|m| m.modified());
    Ok(Row {
        held: held.to_string(),
        notice,
        ts: ts.to_string(),
        at: at.map_err(|e| format!("cannot read when message {id} was written: {e}"))?,
        id: id.to_string(),
        from: from.to_string(),
        summary,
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

/// The SessionEnd hook's sweep at unix second `now` of the store under `root` (#3406): a message goes [`READ_KEPT`] after
/// its first read, or [`UNREAD_KEPT`] after it was sent, with its summary, its body and its marks, and then the folder
/// that holds nothing and the link to one that is gone. What a broken send left goes after [`UNREAD_KEPT`] too. Only
/// what is that old is touched, so never a message that is being written. What can't be read or removed stays for the
/// next sweep.
pub(crate) fn sweep(root: &Path, now: u64) {
    let (msg, refs) = (root.join("msg"), root.join("refs"));
    let private = |d: &Path| matches!(present_dir(d, euid()), Ok(true));
    if !private(&msg) {
        return;
    }
    let now = UNIX_EPOCH + Duration::from_secs(now);
    let older = |p: &Path, kept: Duration| {
        let at = std::fs::symlink_metadata(p).and_then(|m| m.modified());
        at.is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age > kept))
    };
    let names = |d: &Path| -> Vec<String> {
        let all = std::fs::read_dir(d).into_iter().flatten().flatten();
        all.filter_map(|e| e.file_name().into_string().ok()).collect()
    };
    let gone = |p: PathBuf| drop(std::fs::remove_file(p));
    let mut kept = std::collections::HashSet::new();
    for name in names(&msg) {
        let inbox = msg.join(&name);
        if !is_id(&name) || !private(&inbox) {
            continue;
        }
        let idle = older(&inbox, READ_KEPT);
        for f in names(&inbox) {
            let file = inbox.join(&f);
            match f.strip_suffix(".json").filter(|id| is_id(id)) {
                Some(id) => {
                    let read = inbox.join("read").join(id);
                    if older(&read, READ_KEPT) || !read.exists() && older(&file, UNREAD_KEPT) {
                        // the envelope first: a list never finds one with no summary
                        for p in [file, refs.join(format!("{id}.txt")), refs.join(format!("{id}.md")), read] {
                            gone(p);
                        }
                    } else {
                        kept.insert(id.to_string());
                    }
                }
                None if f.ends_with(".new") && older(&file, UNREAD_KEPT) => gone(file),
                None => {}
            }
        }
        let marks = ["told", "name", "notice"].map(|d| inbox.join(d));
        for d in &marks {
            for mark in names(d).iter().map(|f| d.join(f)).filter(|m| older(m, UNREAD_KEPT)) {
                gone(mark);
            }
        }
        if idle {
            gone(inbox.join(CLOSING));
            // each goes only when it is empty
            for d in marks.into_iter().chain([inbox.join("read"), inbox]) {
                let _ = std::fs::remove_dir(d);
            }
        }
    }
    if private(&refs) {
        for f in names(&refs) {
            let id = f.strip_suffix(".txt").or_else(|| f.strip_suffix(".md")).filter(|id| is_id(id));
            let left = id.map_or(f.ends_with(".new"), |id| !kept.contains(id));
            if left && older(&refs.join(&f), UNREAD_KEPT) {
                gone(refs.join(&f));
            }
        }
    }
    for f in names(&msg).iter().filter(|f| f.ends_with(".prev")) {
        let link = msg.join(f);
        let text = read_stored(&link, LINK_READ).unwrap_or_default();
        let old = std::str::from_utf8(&text).ok().and_then(|t| t.strip_suffix('\n')).and_then(sid_hex);
        let leads = old.is_some_and(|o| msg.join(&o).exists() || msg.join(format!("{o}.prev")).exists());
        if !leads && older(&link, UNREAD_KEPT) {
            gone(link);
        }
    }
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

    /// Three messages, the first one read at once and the others never.
    #[test]
    fn the_sweep_takes_a_message_a_week_after_it_was_read_or_a_month_after_it_was_sent() {
        let t = Tmp::new("sweep");
        let (me, day) = ("ab".repeat(16), 24 * 3600);
        for d in ["refs", "msg"] {
            own_dir(&t.join(d), euid()).unwrap();
        }
        let ids = ["1", "2", "3"].map(|n| n.repeat(32));
        for id in &ids {
            store(&t, &me, id, [b"hi\n", b"body", b"{}"]).unwrap();
        }
        let inbox = t.join("msg").join(&me);
        own_dir(&inbox.join("read"), euid()).unwrap();
        put(&inbox.join("read"), &ids[0], b"").unwrap();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let left = || {
            ids.each_ref()
                .map(|id| inbox.join(format!("{id}.json")).exists() && t.join("refs").join(format!("{id}.md")).exists())
        };
        sweep(&t, now + 6 * day);
        assert_eq!(left(), [true, true, true]);
        sweep(&t, now + 8 * day);
        assert_eq!(left(), [false, true, true], "a read one goes");
        sweep(&t, now + 29 * day);
        assert_eq!(left(), [false, true, true]);
        sweep(&t, now + 31 * day);
        assert_eq!(left(), [false; 3]);
        assert!(!inbox.exists(), "an empty inbox goes too");
    }
}
