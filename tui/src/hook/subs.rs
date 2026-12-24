//! The subagent log (#361) and the in-flight set beside it (#423): what the `sub-*` verbs write
//! and the board reads ([`crate::data::subagents`]), one format through [`Row`] and [`Set`].
//!
//! `<state folder>/tmux-cockpit/subs/<session_id>.log`, one row per event,
//! `<epoch>\t<event>\t<field>...`:
//! - `start|stop|idle <agent_id>`: SubagentStart, SubagentStop, TeammateIdle.
//! - `kill <agent_id>`: a TaskStop of a plain agent (#403).
//! - `kill-tm <name> <description>`: a TaskStop of a teammate, mapped by the reader.
//! - `bail <why>`: a Stop whose set it cannot take (#407), one word of [`set`]'s.
//!
//! `<session_id>.live` beside it: one line, `<epoch>\t<id>,<id>...\t<description>...`, the newest
//! Stop's in-flight set, replaced whole by a rename. Only the newest set is ever read, and as
//! rows in the log a busy lead's sets pushed the older events out of the reader's tail.
//!
//! The log is append-only, one write per row, each under PIPE_BUF (4096 bytes), so hooks
//! writing side by side lose nothing. Not a counter: SubagentStart also fires for a resumed
//! subagent and for every message an in-process teammate handles (#317), so only each agent's
//! newest event counts. That event says what the agent did last: a teammate's SubagentStop
//! ends a turn, not the agent, and no documented hook fires when TaskStop or a shutdown ends
//! one.
//!
//! The payload is read as JSON, member by member ([`Members`]), and each sub verb's fields are
//! typed from those members ([`super::event`], #2119). An id is a plain one ([`plain_id`]), a
//! description the JSON string's body with its escapes ([`desc`]).
use super::event::{PostToolUse, Stop};
use serde_json::value::RawValue;

/// The hook's folder in [`crate::store::state_root`]: the log and its `.live` files.
pub const DIR: &str = "subs";

/// ASCII letters, digits, `-` and `_`, one at least: a name that can only be itself in a path.
/// [`plain_id`] takes an id by it, and the board finds a session's files by it
/// ([`crate::data::subagents`]).
pub fn plain(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The longest id: 81 bytes, the longest agent id Claude Code 2.1.331 builds. Its `Ab()` makes
/// `a`, the label cut to 63 of `[\w-]`, `-` and 16 hex digits, and checks
/// `^a(?:[\w-]{1,63}-)?[0-9a-f]{16}$` (#1473). The same bound takes session ids, a teammate's
/// name and the `hook-agent-<uuid>` form.
pub const ID_MAX: usize = 81;
/// The longest tool name: 128 bytes. Claude Code 2.1.332 builds an MCP tool name as
/// `mcp__<server>__<tool>` with no cut, and its own checks take a tool name of `[a-zA-Z0-9_-]` up
/// to 128 bytes (#1489).
pub const TOOL_MAX: usize = 128;

/// A tool name as a waiting ask's key holds it (#1403, #1489): a [`plain`] name of [`TOOL_MAX`]
/// bytes at most, the whole name or none, never a cut one, which two tools of one long prefix
/// share.
pub fn plain_tool(name: &str) -> Option<&str> {
    (plain(name) && name.len() <= TOOL_MAX).then_some(name)
}
/// A Stop's `background_tasks` array, its text between the brackets, is read up to 64 KB, and
/// up to [`ENTRIES_MAX`] entries (#423). The set is a part of the array, so the board reads a
/// `.live` file up to the same figure (#1472).
pub const ARRAY_MAX: usize = 64 * 1024;
/// The most entries a `background_tasks` array is read for.
pub const ENTRIES_MAX: usize = 256;
/// A description whole, as Claude Code 2.1.331 sends it: up to 1000 UTF-16 units (#1466).
pub const DESC_UNITS: usize = 1000;
/// 1000 units are 3000 bytes at most, but for hundreds of `\uXXXX` escapes, which no
/// description holds. This bounds the count, and keeps a `kill-tm` row under PIPE_BUF.
pub const DESC_BYTES: usize = 3000;

/// A row of the log. No field holds a tab or a newline: each is a plain id, one of [`set`]'s
/// words or a description, the JSON string's body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row<'a> {
    Start(&'a str),
    Stop(&'a str),
    Idle(&'a str),
    Kill(&'a str),
    KillTm { name: &'a str, desc: &'a str },
    Bail(&'a str),
}

impl<'a> Row<'a> {
    /// The row as the log holds it at unix second `t`, its newline included.
    pub fn line(&self, t: u64) -> String {
        match self {
            Row::Start(id) => format!("{t}\tstart\t{id}\n"),
            Row::Stop(id) => format!("{t}\tstop\t{id}\n"),
            Row::Idle(id) => format!("{t}\tidle\t{id}\n"),
            Row::Kill(id) => format!("{t}\tkill\t{id}\n"),
            Row::KillTm { name, desc } => format!("{t}\tkill-tm\t{name}\t{desc}\n"),
            Row::Bail(why) => format!("{t}\tbail\t{why}\n"),
        }
    }

    /// A line of the log read back, without its newline: its epoch and its row. None for a
    /// line of any other shape, the `live` rows #405's hook wrote among them.
    pub fn parse(l: &'a str) -> Option<(u64, Row<'a>)> {
        let f: Vec<&'a str> = l.split('\t').collect();
        let [t, e, rest @ ..] = f.as_slice() else { return None };
        let t = t.parse().ok()?;
        let row = match (*e, rest) {
            ("start", &[id]) => Row::Start(id),
            ("stop", &[id]) => Row::Stop(id),
            ("idle", &[id]) => Row::Idle(id),
            ("kill", &[id]) => Row::Kill(id),
            ("kill-tm", &[name, desc]) => Row::KillTm { name, desc },
            ("bail", &[why]) => Row::Bail(why),
            _ => return None,
        };
        Some((t, row))
    }
}

/// A Stop's in-flight set: its subagents by agent id, its teammates by description (a
/// teammate's id is a task id no file holds).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Set<'a> {
    pub ids: Vec<&'a str>,
    pub descs: Vec<&'a str>,
}

impl<'a> Set<'a> {
    /// The `.live` file's text at unix second `t`: the ids joined by commas, then a tab before
    /// each description, and a newline.
    pub fn line(&self, t: u64) -> String {
        let mut s = format!("{t}\t{}", self.ids.join(","));
        for d in &self.descs {
            s.push('\t');
            s.push_str(d);
        }
        s.push('\n');
        s
    }

    /// A `.live` line read back, without its newline: its epoch and its set, the empty ids
    /// dropped. None for a line with no epoch or no ids field.
    pub fn parse(l: &'a str) -> Option<(u64, Set<'a>)> {
        let mut f = l.split('\t');
        let t = f.next()?.parse().ok()?;
        let ids = f.next()?.split(',').filter(|i| !i.is_empty()).collect();
        Some((t, Set { ids, descs: f.collect() }))
    }
}

/// A JSON object's members, each value as its raw text, in order, up to the first that does
/// not parse. A payload the input cut (256 KB) keeps the members before the cut, as the shell's
/// patterns read the ids before it. A key is matched as written: one with an escape in it
/// names no member a verb reads.
#[derive(Debug)]
pub struct Members<'a> {
    text: &'a [u8],
    list: Vec<(&'a str, &'a RawValue)>,
    /// Where the read stopped short: the key whose value did not parse, with the offset that value
    /// starts at, if it got that far, and whether the text ran out (a cut) rather than broke.
    stop: Option<WalkStop<'a>>,
}

impl<'a> Members<'a> {
    /// `text`'s members. Text that is no object has none.
    pub fn of(text: &'a [u8]) -> Members<'a> {
        let mut list = Vec::new();
        let stop = walk(text, &mut list).err();
        Members { text, list, stop }
    }

    /// The first member named `key`.
    pub fn get(&self, key: &str) -> Option<&'a RawValue> {
        self.list.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }

    /// `key`'s value when it is a plain id ([`plain_id`]). None for anything else.
    pub fn id(&self, key: &str) -> Option<&'a str> {
        self.get(key).and_then(plain_id)
    }

    /// Whether the read stopped inside `key`'s value with text left after it: the value broke,
    /// and was not cut.
    pub fn broke_at(&self, key: &str) -> bool {
        matches!(self.stop, Some((Some((k, _)), false)) if k == key)
    }

    /// The text of `key`'s value, from its start to the end of the payload, when the payload was
    /// cut inside it. An object cut there keeps its members before the cut, read as [`Members`] in
    /// turn (#1658).
    pub fn cut_in(&self, key: &str) -> Option<&'a [u8]> {
        match self.stop {
            Some((Some((k, at)), true)) if k == key => self.text.get(at..),
            _ => None,
        }
    }
}

/// Where a walk stopped short: the key whose value did not parse with the offset that value starts
/// at, if it got that far, and whether the text ran out (a cut) rather than broke.
type WalkStop<'a> = (Option<(&'a str, usize)>, bool);

/// The members of the object in `b` onto `list`, until the object ends or the text stops being
/// one: then the key whose value did not parse with the offset it starts at, if any, and whether
/// the text ran out.
fn walk<'a>(b: &'a [u8], list: &mut Vec<(&'a str, &'a RawValue)>) -> Result<(), WalkStop<'a>> {
    let mut i = skip(b, 0);
    punct(b, &mut i, b'{').map_err(|eof| (None, eof))?;
    if b.get(skip(b, i)) == Some(&b'}') {
        return Ok(());
    }
    loop {
        let (k, j) = raw(b, i).map_err(|eof| (None, eof))?;
        let Some(key) = k.get().strip_prefix('"').and_then(|k| k.strip_suffix('"')) else {
            return Err((None, false));
        };
        i = skip(b, j);
        punct(b, &mut i, b':').map_err(|eof| (None, eof))?;
        let (v, j) = raw(b, i).map_err(|eof| (Some((key, i)), eof))?;
        list.push((key, v));
        i = skip(b, j);
        if b.get(i) == Some(&b'}') {
            return Ok(());
        }
        punct(b, &mut i, b',').map_err(|eof| (None, eof))?;
    }
}

/// Past JSON whitespace from `i`.
fn skip(b: &[u8], mut i: usize) -> usize {
    while matches!(b.get(i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        i += 1;
    }
    i
}

/// Past `c` at `i`: else whether the text ended there.
fn punct(b: &[u8], i: &mut usize, c: u8) -> Result<(), bool> {
    match b.get(*i) {
        Some(&x) if x == c => {
            *i += 1;
            Ok(())
        }
        x => Err(x.is_none()),
    }
}

/// The JSON value at `i` as raw text, and the offset past it; Err(true) when the text ends
/// inside it, Err(false) when it does not parse.
fn raw(b: &[u8], i: usize) -> Result<(&RawValue, usize), bool> {
    let mut s = serde_json::Deserializer::from_slice(&b[i..]).into_iter::<&RawValue>();
    match s.next() {
        Some(Ok(v)) => Ok((v, i + s.byte_offset())),
        Some(Err(e)) => Err(e.is_eof()),
        None => Err(true),
    }
}

/// A JSON string's body, escapes and all; None for any other value.
fn body(v: &RawValue) -> Option<&str> {
    v.get().strip_prefix('"')?.strip_suffix('"')
}

/// A plain id: a [`plain`] JSON string of [`ID_MAX`] bytes at most, its body as written, so a
/// string with an escape is no id. None for any other value. [`Members::id`] reads an id by it,
/// and so do the typed payloads ([`super::event`]).
pub fn plain_id(v: &RawValue) -> Option<&str> {
    let s = body(v)?;
    (plain(s) && s.len() <= ID_MAX).then_some(s)
}

/// A description: the JSON string's body, escapes and all, so it holds no tab, newline or
/// quote. None for one with a control byte, or longer than Claude Code sends whole:
/// [`DESC_UNITS`] UTF-16 units. Claude Code 2.1.331's Stop input holds `_d(description, Qqt)`
/// with `Qqt=1000`: the text as it is up to 1000 units as `String.length` counts them, and past
/// that cut to 1000 (999 rather than split a surrogate pair) with `… [+N chars]` after. A cut
/// one is no description a meta file holds, so a set with it would end a teammate that runs.
/// Units, not bytes: a byte bound wide enough for 1000 CJK characters lets a cut ASCII one
/// through (#1466). Each escape is one unit, a 4-byte character two.
pub fn desc(v: &RawValue) -> Option<&str> {
    let s = body(v)?;
    if s.len() > DESC_BYTES || s.bytes().any(|c| c < 0x20 || c == 0x7f) {
        return None;
    }
    let b = s.as_bytes();
    let (mut i, mut units) = (0, 0);
    while i < b.len() {
        if b[i] == b'\\' {
            let hex = b.get(i + 2..i + 6).is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit));
            i += if b.get(i + 1) == Some(&b'u') && hex { 6 } else { 2 };
            units += 1;
        } else {
            units += match b[i] {
                0x80..=0xbf => 0,
                0xf0..=0xf7 => 2,
                _ => 1,
            };
            i += 1;
        }
    }
    (units <= DESC_UNITS).then_some(s)
}

/// The row a TaskStop's PostToolUse writes. A plain agent's `tool_response.task_id` is its
/// agent id. Any other task's is a task id no file holds, so a teammate's row carries what the
/// reader maps it by: `tool_input.task_id`, the name the model gave when plain, and
/// `tool_response.command`, the description. Only a teammate's: a shell's or any other task's
/// description could name one. A failed TaskStop fires no hook. The payload's `tool_response`
/// is not documented: a change to it drops the rows. subagent-log's grant runs it for TaskStop
/// alone (#2119).
pub fn taskstop<'a>(e: &PostToolUse<'a>) -> Option<Row<'a>> {
    let (input, output) = (e.tool_input.as_ref()?, e.tool_response.as_ref()?);
    match output.task_type? {
        "local_agent" => Some(Row::Kill(output.task_id?)),
        "in_process_teammate" => {
            let name = input.task_id.unwrap_or_default();
            let desc = output.command.and_then(desc).unwrap_or_default();
            (!name.is_empty() || !desc.is_empty()).then_some(Row::KillTm { name, desc })
        }
        _ => None,
    }
}

/// Whether `t`, JSON text, holds `open` or `close` outside its strings.
fn holds(t: &str, open: u8, close: u8) -> bool {
    let (mut quoted, mut escaped) = (false, false);
    for c in t.bytes() {
        if quoted {
            (quoted, escaped) = match (escaped, c) {
                (true, _) => (true, false),
                (false, b'\\') => (true, true),
                (false, b'"') => (false, false),
                _ => (true, false),
            };
        } else if c == b'"' {
            quoted = true;
        } else if c == open || c == close {
            return true;
        }
    }
    false
}

/// A Stop's `background_tasks`, the set still in flight at the parent's turn end. Only
/// Stop's: SubagentStop's lists the agent that is stopping as running. A list it cannot read
/// whole, an entry of a type it does not know, or an array past the bound is no set: a short
/// set would end live agents, and no set ends none. Then the word that says why:
/// - `array`: no whole array: no key, a payload cut short, or an array inside an entry
/// - `nested`: an object inside an entry, an entry that is no object, or bytes between the
///   entries that are not JSON
/// - `bound`: past [`ARRAY_MAX`] or [`ENTRIES_MAX`]
/// - `type`: an entry with no type, or a type it does not know
/// - `id`: a subagent whose id is not plain
/// - `desc`: a teammate whose description it cannot take
///
/// The type list is closed (#423): a type renamed by a Claude Code update would otherwise drop
/// its agents from the set, and the set would end them all. The skipped labels are the
/// non-agent ones [`TYPES`] names; a raw discriminant, the fallback for a type it does not know,
/// is not one of them.
pub fn set<'a>(e: &Stop<'a>) -> Result<Set<'a>, &'static str> {
    let Some(arr) = e.background_tasks else {
        return Err(if e.broke { "nested" } else { "array" });
    };
    let a = arr.get();
    let Some(inner) = a
        .strip_prefix('[')
        .and_then(|a| a.strip_suffix(']'))
        .filter(|i| !holds(i, b'[', b']'))
    else {
        return Err("array");
    };
    if inner.len() > ARRAY_MAX {
        return Err("bound");
    }
    let entries: Vec<&'a RawValue> = serde_json::from_str(a).map_err(|_| "array")?;
    let mut set = Set::default();
    for (n, e) in entries.into_iter().enumerate() {
        let t = e.get();
        if t.strip_prefix('{')
            .and_then(|t| t.strip_suffix('}'))
            .is_none_or(|i| holds(i, b'{', b'}'))
        {
            return Err("nested");
        }
        if n >= ENTRIES_MAX {
            return Err("bound");
        }
        let m = Members::of(t.as_bytes());
        match m.get("type").map(RawValue::get) {
            Some(SUBAGENT) => set.ids.push(m.id("id").ok_or("id")?),
            Some(r#""teammate""#) => set.descs.push(m.get("description").and_then(desc).ok_or("desc")?),
            Some(t) if TYPES.iter().any(|&(w, _)| w == t) => {}
            _ => return Err("type"),
        }
    }
    Ok(set)
}

/// A subagent's type, as its JSON string.
const SUBAGENT: &str = r#""subagent""#;

/// A background shell's and a monitor's types, as their JSON strings: the kinds whose stop in
/// /tasks the poller reads (#1565).
const SHELL: &str = r#""shell""#;
const MONITOR: &str = r#""monitor""#;

/// The most ids [`Held::ids`] keeps: a Stop that holds more shells and monitors records none, so
/// the ids stay well inside the 16384 bytes tmux's client takes for the held Stop's call, which
/// holds them four times, and the poller's (`panestate::held_ended`), which holds them twice.
pub const IDS_MAX: usize = 16;

/// The types a Stop's `background_tasks` names, each as its JSON string, the ones
/// code.claude.com/docs/en/hooks (Stop input) lists, and whether a task of it holds the pane
/// (#1561). A task holds when Claude Code wakes the session as it ends or speaks: a subagent's
/// report-back, a shell's end and a monitor's event each arrive as a UserPromptSubmit, so that
/// Stop ends the turn, not the work. A workflow holds by the same rule, though no payload of one is
/// recorded yet. A teammate does not: an idle one stays running in claude's registry for the life
/// of its team (#403). A cloud session and an MCP task do not either, until the owner rules on them
/// (D2 on #1560).
const TYPES: [(&str, bool); 7] = [
    (SUBAGENT, true),
    (r#""teammate""#, false),
    (SHELL, true),
    (MONITOR, true),
    (r#""workflow""#, true),
    (r#""cloud session""#, false),
    (r#""MCP task""#, false),
];

/// What a Stop's `background_tasks` lists in flight (#310, #313, #1561): its subagents, the
/// tasks that hold the pane ([`TYPES`]), and `ids`, the held tasks' ids `.` apart when each
/// entry is a shell or a monitor with a plain id ([`plain_id`]) or of a type that holds nothing,
/// at most [`IDS_MAX`], else empty (#1565). A stop of such a task in /tasks fires no hook, and the
/// poller ends the hold once the transcript says each of them was killed (`panestate::held_ended`).
/// Any other entry, a subagent, a workflow, a type [`TYPES`] does not name or no type, may still
/// run once the shells are killed, so it records none, and that pane waits for its next prompt as
/// before.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Held {
    pub subs: u32,
    pub held: u32,
    pub ids: String,
}

/// The count of a Stop's `background_tasks`, by each entry's own `type`. Unlike [`set`] it reads
/// every entry, past [`ARRAY_MAX`] and [`ENTRIES_MAX`], as a busy lead's Stop must still hold its
/// pane. An entry that is no object, or of a type [`TYPES`] does not hold, counts nothing. An array
/// the walk did not keep whole, such as one cut by the read's wait (10 s), counts none, and the
/// Stop is done, as a read that failed is (#320).
pub fn held(e: &Stop) -> Held {
    let entries: Vec<&RawValue> = e
        .background_tasks
        .and_then(|a| serde_json::from_str(a.get()).ok())
        .unwrap_or_default();
    let mut h = Held::default();
    let mut ids = Some(Vec::new());
    for t in entries {
        let m = Members::of(t.get().as_bytes());
        let ty = m.get("type").map(RawValue::get);
        let holds = TYPES.iter().find(|&&(w, _)| Some(w) == ty).map(|&(_, holds)| holds);
        if holds == Some(true) {
            h.held += 1;
            h.subs += u32::from(ty == Some(SUBAGENT));
        }
        // #1565: only a type known to hold nothing leaves the ids as they are
        if holds != Some(false) {
            let id = m.id("id").filter(|_| matches!(ty, Some(SHELL | MONITOR)));
            ids = ids.zip(id).map(|(mut v, i)| {
                v.push(i);
                v
            });
        }
    }
    h.ids = ids.filter(|v| v.len() <= IDS_MAX).map(|v| v.join(".")).unwrap_or_default();
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::Verb;
    use crate::hook::event::{Body, HookEvent, read};

    fn members(s: &str) -> Members<'_> {
        Members::of(s.as_bytes())
    }

    fn stop(tasks: &str) -> String {
        format!(r#"{{"session_id":"s1","hook_event_name":"Stop","background_tasks":[{tasks}],"session_crons":[]}}"#)
    }

    /// `s` typed as a Stop's payload, as `sub-reconcile` reads it.
    fn stop_of(s: &str) -> Stop<'_> {
        match read(Verb::SubReconcile, s.as_bytes()) {
            Ok(HookEvent { body: Body::Stop(e), .. }) => e,
            other => panic!("not a Stop: {other:?}"),
        }
    }

    /// `s` typed as a PostToolUse payload, as `post-tool` reads it.
    fn tool_of(s: &str) -> PostToolUse<'_> {
        match read(Verb::PostTool, s.as_bytes()) {
            Ok(HookEvent {
                body: Body::PostToolUse(e),
                ..
            }) => e,
            other => panic!("not a PostToolUse: {other:?}"),
        }
    }

    fn words(tasks: &str) -> Result<String, &'static str> {
        let p = stop(tasks);
        set(&stop_of(&p)).map(|s| s.line(0))
    }

    #[test]
    fn a_cut_payload_keeps_the_members_before_the_cut() {
        let p = r#"{"session_id":"s1","agent_id":"near1","m":"xxxx"#;
        let m = members(p);
        assert_eq!((m.id("session_id"), m.id("agent_id")), (Some("s1"), Some("near1")));
        assert_eq!(m.stop, Some((Some(("m", p.find("\"xxxx").expect("the cut value"))), true)));
        assert_eq!((m.cut_in("m"), m.cut_in("agent_id")), (Some(&b"\"xxxx"[..]), None));
        assert_eq!(members("garbage").id("session_id"), None);
        assert_eq!(members(r#"{"session_id" :  "s1"}"#).id("session_id"), Some("s1"));
    }

    /// #1489: a tool name is the whole name of up to 128 plain bytes, or none.
    #[test]
    fn a_tool_name_is_plain_and_128_bytes_at_most() {
        let (whole, past) = ("t".repeat(TOOL_MAX), "t".repeat(TOOL_MAX + 1));
        assert_eq!(plain_tool(&whole), Some(whole.as_str()));
        for name in [past.as_str(), "mcp.x", "a b", ""] {
            assert_eq!(plain_tool(name), None, "{name}");
        }
    }

    #[test]
    fn an_id_is_plain_and_81_bytes_at_most() {
        let long = format!("a{}-0123456789abcdef", "x".repeat(63));
        let past = format!("a{}-0123456789abcdef", "x".repeat(64));
        for (v, want) in [(long.as_str(), true), (&past, false), ("../x", false), ("a b", false), ("", false)] {
            let p = format!(r#"{{"agent_id":"{v}"}}"#);
            assert_eq!(members(&p).id("agent_id").is_some(), want, "{v}");
        }
        assert_eq!(members(r#"{"agent_id":7}"#).id("agent_id"), None);
    }

    #[test]
    fn rows_and_sets_read_back_as_written() {
        for r in [
            Row::Start("a1"),
            Row::Kill("a1"),
            Row::KillTm {
                name: "",
                desc: r#"say \"hi\""#,
            },
            Row::Bail("nested"),
        ] {
            let l = r.line(5);
            assert_eq!(Row::parse(l.trim_end_matches('\n')), Some((5, r)));
        }
        assert_eq!(Row::parse("5\tlive\ta1"), None);
        let s = Set {
            ids: vec!["a1", "a2"],
            descs: vec!["d one"],
        };
        let l = s.line(5);
        assert_eq!(Set::parse(l.trim_end_matches('\n')), Some((5, s)));
    }

    #[test]
    fn a_set_lists_subagents_then_teammates_and_skips_the_rest() {
        let t = r#"{"id":"a1","type":"subagent"},{"id":"t1","type":"teammate","description":"i1 } named]"},{"id":"b1","type":"shell"}"#;
        assert_eq!(words(t), Ok("0\ta1\ti1 } named]\n".into()));
        assert_eq!(words(""), Ok("0\t\n".into()));
    }

    #[test]
    fn a_set_it_cannot_take_says_why() {
        let many = vec![r#"{"type":"shell"}"#; ENTRIES_MAX + 1].join(",");
        for (tasks, why) in [
            (r#"{"id":"a1","type":"subagent","tags":[]}"#, "array"),
            (r#"{"id":"a1","type":"subagent","m":{"k":1}}"#, "nested"),
            (r#"{"id":"a1","type":"subagent"} x {"id":"a2","type":"subagent"}"#, "nested"),
            (r#""a1""#, "nested"),
            (many.as_str(), "bound"),
            (r#"{"id":"a2","type":"local_agent"}"#, "type"),
            (r#"{"id":"a2"}"#, "type"),
            (r#"{"id":"../x","type":"subagent"}"#, "id"),
            (r#"{"id":"t1","type":"teammate"}"#, "desc"),
        ] {
            assert_eq!(words(tasks), Err(why), "{tasks}");
        }
        assert_eq!(set(&stop_of(r#"{"session_id":"s1"}"#)), Err("array"));
        let cut = stop(r#"{"id":"a1","type":"subagent"}"#);
        assert_eq!(set(&stop_of(&cut[..cut.len() - 30])), Err("array"));
    }

    /// #310, #313, #1561, #403: a Stop's count reads each entry's own type. A subagent, a shell, a
    /// monitor and a workflow hold the pane, and a subagent counts as one; a teammate, a cloud
    /// session, an MCP task, a type it does not know and an entry that is no object hold nothing.
    #[test]
    fn a_stops_count_holds_by_each_entrys_own_type() {
        let held = |tasks: &str| super::held(&stop_of(&stop(tasks)));
        let h = |subs, held, ids: &str| Held {
            subs,
            held,
            ids: ids.into(),
        };
        assert_eq!(held(r#"{"id":"a1","type":"subagent"},{"id":"a2","type": "subagent"}"#), h(2, 2, ""));
        for (t, ids) in [("shell", "b1"), ("monitor", "b1"), ("workflow", "")] {
            assert_eq!(held(&format!(r#"{{"id":"b1","type":"{t}"}}"#)), h(0, 1, ids), "{t}");
        }
        for t in ["teammate", "cloud session", "MCP task", "local_agent"] {
            assert_eq!(held(&format!(r#"{{"id":"t1","type":"{t}"}}"#)), h(0, 0, ""), "{t}");
        }
        assert_eq!(held(r#""a1",{"id":"t1"},{"m":{"type":"subagent"}}"#), h(0, 0, ""));
        assert_eq!(held(""), h(0, 0, ""));
    }

    /// #1565: a held Stop records the ids of its shells and monitors, `.` apart, and none when a
    /// subagent, a workflow, a type no row of [`TYPES`] names or an entry with no type is listed
    /// beside them, when one has no plain id, or past [`IDS_MAX`].
    #[test]
    fn a_stop_records_its_shell_and_monitor_ids_only_when_they_alone_hold() {
        let ids = |tasks: &str| super::held(&stop_of(&stop(tasks))).ids;
        let b1 = r#"{"id":"b1","type":"shell","status":"running"}"#;
        let m1 = r#"{"id":"m1","type":"monitor"}"#;
        assert_eq!(ids(&format!("{b1},{m1}")), "b1.m1");
        let mate = r#"{"id":"t1","type":"teammate","description":"d"}"#;
        assert_eq!(ids(&format!("{b1},{mate}")), "b1", "a teammate holds nothing");
        assert_eq!(ids(&format!(r#"{b1},{{"id":"w1","type":"workflow"}}"#)), "");
        assert_eq!(ids(&format!(r#"{{"id":"a1","type":"subagent"}},{m1}"#)), "");
        let odd = format!(r#"{b1},{{"id":"x1","type":"some new kind"}}"#);
        assert_eq!(super::held(&stop_of(&stop(&odd))).held, 1, "an unknown type holds nothing");
        assert_eq!(ids(&odd), "", "but it may still run");
        assert_eq!(ids(&format!(r#"{b1},{{"id":"x1"}}"#)), "", "no type");
        assert_eq!(ids(&format!(r#"{b1},"x1""#)), "", "no object");
        let dotted = r#"{"id":"m.1","type":"monitor"}"#;
        assert_eq!(ids(&format!("{b1},{dotted}")), "", "an id that is not plain");
        assert_eq!(ids(r#"{"type":"shell"}"#), "", "no id");
        let many = |n: usize| {
            (0..n)
                .map(|i| format!(r#"{{"id":"b{i}","type":"shell"}}"#))
                .collect::<Vec<_>>()
                .join(",")
        };
        assert_eq!(ids(&many(IDS_MAX)).split('.').count(), IDS_MAX);
        assert_eq!(ids(&many(IDS_MAX + 1)), "");
    }

    /// The count reads past the set's bounds, so a busy lead still holds its pane (Q3 of #2112's
    /// S3f), and an array the walk did not keep, missing or cut, counts none (#320).
    #[test]
    fn a_stops_count_reads_past_the_sets_bound_and_none_of_a_cut_array() {
        let shells = vec![r#"{"id":"b1","type":"shell","command":"tail -f x"}"#; ENTRIES_MAX + 44];
        let many = [shells, vec![r#"{"id":"a1","type":"subagent"}"#]].concat().join(",");
        assert!(many.matches(r#""shell""#).count() > ENTRIES_MAX);
        let p = stop(&many);
        assert_eq!(set(&stop_of(&p)), Err("bound"));
        let all = u32::try_from(ENTRIES_MAX + 45).expect("a count");
        let ids = String::new();
        assert_eq!(held(&stop_of(&p)), Held { subs: 1, held: all, ids });
        assert_eq!(held(&stop_of(r#"{"session_id":"s1"}"#)), Held::default());
        let cut = stop(r#"{"id":"a1","type":"subagent"}"#);
        assert_eq!(held(&stop_of(&cut[..cut.len() - 30])), Held::default());
    }

    #[test]
    fn a_description_counts_utf16_units() {
        let raw = |s: &str| serde_json::from_str::<Box<RawValue>>(&format!("\"{s}\"")).unwrap();
        for (s, want) in [
            ("x".repeat(1000), true),
            ("x".repeat(1001), false),
            ("\u{4e2d}".repeat(1000), true),
            ("\u{1f600}".repeat(500), true),
            ("\u{1f600}".repeat(501), false),
            (format!("{}\\\"\\u001f", "x".repeat(998)), true),
            (format!("{}\\\\u001f", "x".repeat(998)), false),
            ("a\u{7f}b".to_string(), false),
        ] {
            assert_eq!(desc(&raw(&s)).is_some(), want, "{s}");
        }
    }

    #[test]
    fn a_taskstop_keys_an_agent_by_its_id_and_a_teammate_by_name_and_description() {
        let ts = |input: &str, id: &str, ty: &str| {
            format!(
                r#"{{"session_id":"s1","tool_name":"TaskStop","tool_input":{{{input}}},"tool_response":{{"task_id":"{id}","task_type":"{ty}","command":"i1 named"}}}}"#
            )
        };
        let p = ts(r#""task_id":"x""#, "a1", "local_agent");
        assert_eq!(taskstop(&tool_of(&p)), Some(Row::Kill("a1")));
        let p = ts(r#""task_id":"tm1""#, "t0sm6hcnt", "in_process_teammate");
        assert_eq!(
            taskstop(&tool_of(&p)),
            Some(Row::KillTm {
                name: "tm1",
                desc: "i1 named"
            })
        );
        let p = ts("", "t0sm6hcnt", "in_process_teammate");
        assert_eq!(
            taskstop(&tool_of(&p)),
            Some(Row::KillTm {
                name: "",
                desc: "i1 named"
            })
        );
        let p = ts(r#""task_id":"b1""#, "b1", "local_bash");
        assert_eq!(taskstop(&tool_of(&p)), None);
        let p = r#"{"session_id":"s1","tool_name":"TaskStop","tool_input":{"task_id":"a1"},"tool_response":"Error: no task"}"#;
        assert_eq!(taskstop(&tool_of(p)), None);
    }
}
