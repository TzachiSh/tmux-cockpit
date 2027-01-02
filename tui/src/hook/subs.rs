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
use crate::behind::{self, Behind, Kind};
use serde_json::value::RawValue;

/// The hook's folder in [`crate::store::state_root`]: the log and its `.live` files.
pub const DIR: &str = "subs";

/// ASCII letters, digits, `-` and `_`, one at least: a name that can only be itself in a path.
/// [`plain_id`] takes an id by it, and the board finds a session's files by it
/// ([`crate::data::subagents`]). An account's name is one too ([`crate::data::accounts::find`]).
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

/// A tool name as an open ask holds it (#1403, #1489): a [`plain`] name of [`TOOL_MAX`]
/// bytes at most, the whole name or none, never a cut one, which two tools of one long prefix
/// share.
pub fn plain_tool(name: &str) -> Option<&str> {
    (plain(name) && name.len() <= TOOL_MAX).then_some(name)
}
/// The words of an ask for the call of `tool` (#1330): the tool's name, or for Bash the word Bash, a colon and its
/// [`program`] when it names one. None for a name [`plain_tool`] refuses.
pub fn asked(tool: &str, command: Option<&RawValue>) -> Option<String> {
    let tool = plain_tool(tool)?;
    let prog = if tool == "Bash" { program(command) } else { None };
    Some(prog.map_or_else(|| tool.to_string(), |p| format!("Bash: {p}")))
}

/// What tells the call of `tool` from another one with the same words: a hash of its `input`, as a PermissionRequest's payload
/// has no id of its call. None for a question and a plan, as each of them asks, and a question's input has the answers at its end.
pub fn call_mark(tool: Option<&str>, input: Option<&RawValue>) -> String {
    let asks = [crate::ask::model::ASK, crate::ask::model::PLAN];
    let input = input.filter(|_| !tool.is_some_and(|t| asks.contains(&t)));
    let Some(mut v) = input.and_then(|i| serde_json::from_str::<serde_json::Value>(i.get()).ok()) else {
        return String::new();
    };
    v.sort_all_objects();
    format!("{:016x}", crate::panel::prompts::fnv(&v.to_string()))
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

    /// Whether the read got to the object's end, so a member that is not here is not in the payload.
    pub fn whole(&self) -> bool {
        self.stop.is_none()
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
    body(v).and_then(plain_id_str)
}

/// `s` when it is a plain id: [`plain`], of [`ID_MAX`] bytes at most.
pub fn plain_id_str(s: &str) -> Option<&str> {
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
            Some(TEAMMATE) => set.descs.push(m.get("description").and_then(desc).ok_or("desc")?),
            Some(t) if TYPES.iter().any(|&(w, _)| w == t) => {}
            _ => return Err("type"),
        }
    }
    Ok(set)
}

/// A subagent's type, as its JSON string.
const SUBAGENT: &str = r#""subagent""#;

/// A teammate's.
const TEAMMATE: &str = r#""teammate""#;

/// The types a Stop's `background_tasks` names, each as its JSON string, the ones
/// code.claude.com/docs/en/hooks (Stop input) lists, and what a task of it is in the record (#1561). A task
/// is in it when Claude Code wakes the session as it ends or speaks: a subagent's report-back, a shell's end and
/// a monitor's event each arrive as a UserPromptSubmit. A workflow is by the same rule, though no payload of one
/// is recorded yet. For a teammate see [`held`]. A cloud session and an MCP task are not, until the owner rules
/// on them (D2 on #1560).
const TYPES: [(&str, Option<Kind>); 7] = [
    (SUBAGENT, Some(Kind::Agent)),
    (TEAMMATE, None),
    (r#""shell""#, Some(Kind::Shell)),
    (r#""monitor""#, Some(Kind::Monitor)),
    (r#""workflow""#, Some(Kind::Workflow)),
    (r#""cloud session""#, None),
    (r#""MCP task""#, None),
];

/// What a Stop leaves running (#310, #313, #1561): its subagents' number, and [`crate::behind::BEHIND`]'s value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Held {
    pub subs: u32,
    pub record: String,
    /// The ids of its subagents and of the teammates that work. None where the list is missing or cut, or the record has left
    /// out a task that may be a teammate at work.
    pub agents: Option<Vec<String>>,
}

/// What [`over`] reads of a pane.
macro_rules! asks_read {
    () => {
        "#{@panestate_ask}\u{1f}#{@cockpit_mates}\u{1f}#{@cockpit_behind}"
    };
}
pub(crate) use asks_read;

/// A moment that ends asks with no word of their own agents.
#[derive(Clone, Copy)]
pub enum Moment<'a> {
    /// A Stop, with the agents that it leaves running, none where nobody can tell ([`Held::agents`]).
    Stop(Option<&'a [String]>),
    /// A prompt that was typed in this terminal. An open ask has its keys, so none was open.
    Typed,
}

/// The agents in `read`, the pane's [`asks_read`], whose open asks are over at `m`, by whose they are (#3477). `""` is the main thread. An agent is in the background when the main thread's own call, or a Stop, said so. Any
/// other is not known, also one the turn waits for, as its start doesn't say who made it. Where nothing tells, an ask stays,
/// as a `!` that stays too long is better than one that goes too early.
pub fn over(read: &str, m: Moment) -> Vec<String> {
    let mut f = read.splitn(3, '\u{1f}');
    let (asks, mates, held) = (
        f.next().unwrap_or(""),
        f.next().unwrap_or(""),
        behind::parse(f.next().unwrap_or("")),
    );
    let ends = |id: &str| {
        let known = is_mate(mates, id) || held.iter().any(|b| b.id == id && b.kind == Kind::Agent);
        match m {
            _ if id.is_empty() => true,
            // a killed one fires no hook of its own
            Moment::Stop(run) => known && run.is_some_and(|run| !run.iter().any(|r| r == id)),
            Moment::Typed => !known,
        }
    };
    let mut ids: Vec<&str> = asks.split('|').filter_map(|a| a.split_once('/')).map(|a| a.0).collect();
    ids.sort();
    ids.dedup();
    ids.retain(|id| (id.is_empty() || plain_id_str(id).is_some()) && ends(id));
    ids.into_iter().map(String::from).collect()
}

/// Whether `id` is in `mates`, the pane's [`crate::behind::MATES`].
fn is_mate(mates: &str, id: &str) -> bool {
    mates.split_whitespace().any(|m| m == id)
}

/// How the description of a monitor starts that Claude Code itself runs for an open page. Nobody waits for one.
const WATCHES: [&str; 2] = ["live updates for artifact", "presence on artifact"];

/// What runs behind a Stop, by each entry's own `type`, with the starts that `was`, the pane's record of the turn,
/// saw. A task whose start nobody saw counts from `now`, and later Stops keep that. Where `was` had no room for all, a task that
/// it doesn't name can be an old one, so it has no start. Unlike [`set`] it reads every entry, past [`ARRAY_MAX`] and [`ENTRIES_MAX`], as a busy lead's Stop must
/// still hold its pane. An entry that is no object, or of a type [`TYPES`] does not hold, counts nothing. An array
/// the walk did not keep whole, such as one cut by the read's wait (10 s), counts none, and the Stop is done, as a
/// read that failed is (#320).
///
/// Claude Code lists a teammate for the life of its team, idle or not (#403). So one works only while `was` holds
/// a teammate: it started and did not stop. Those in `known`, the pane's [`crate::behind::MATES`], come first.
pub fn held(e: &Stop, was: &str, known: &str, now: u64) -> Held {
    let listed: Option<Vec<&RawValue>> = e.background_tasks.and_then(|a| serde_json::from_str(a.get()).ok());
    let mut told = listed.is_some();
    let mut was = behind::parse(was);
    let cut = was.iter().any(|b| b.kind == Kind::More);
    was.retain(|b| b.kind != Kind::More);
    let (mut subs, mut mates, mut all) = (0, 0, Vec::new());
    for t in listed.unwrap_or_default() {
        let m = Members::of(t.get().as_bytes());
        let ty = m.get("type").map(RawValue::get);
        mates += usize::from(ty == Some(TEAMMATE));
        let Some(kind) = TYPES.iter().find(|&&(w, _)| Some(w) == ty).and_then(|&(_, k)| k) else {
            continue;
        };
        let text = |k: &str| {
            m.get(k)
                .and_then(|v| serde_json::from_str::<String>(v.get()).ok())
                .unwrap_or_default()
        };
        let words = text("description");
        if kind == Kind::Monitor && WATCHES.iter().any(|w| words.trim_start().to_lowercase().starts_with(w)) {
            continue;
        }
        subs += u32::from(kind == Kind::Agent);
        let id = m.id("id").unwrap_or("-").to_string();
        let was = was.iter().position(|b| b.id == id).map(|at| was.remove(at));
        let (start, seen) = match was {
            Some(b) => (b.start, b.seen),
            None if cut => (None, false),
            None => (Some(now), true),
        };
        let words = match behind::words(&words) {
            w if w.is_empty() => program(m.get("command")).unwrap_or_default(),
            w => w,
        };
        all.push(Behind {
            kind,
            start,
            seen,
            id,
            words,
        });
    }
    // an agent that starts after the turn is in the record as a teammate too
    was.retain(|b| b.kind == Kind::Teammate);
    was.sort_by_key(|b| !is_mate(known, &b.id));
    told &= !(cut && mates > was.len());
    all.extend(was.into_iter().take(mates));
    let works = all.iter().filter(|b| matches!(b.kind, Kind::Agent | Kind::Teammate));
    Held {
        agents: told.then(|| works.map(|b| b.id.clone()).collect()),
        subs,
        record: behind::record(all),
    }
}

/// The background shell that a Bash call started at `now`, off its PostToolUse.
pub fn shell(e: &PostToolUse, now: u64) -> Option<Behind> {
    let id = e.tool_response.as_ref()?.background_task_id?;
    Some(Behind {
        kind: Kind::Shell,
        start: Some(now),
        seen: false,
        id: id.to_string(),
        words: String::new(),
    })
}

/// The agent that an Agent call left running, a teammate or a subagent in the background, off its PostToolUse.
/// No other hook says which of the two it is.
pub fn agent(e: &PostToolUse) -> Option<(String, Kind)> {
    let r = e.tool_response.as_ref()?;
    let kind = match r.status? {
        "teammate_spawned" => Kind::Teammate,
        "async_launched" => Kind::Agent,
        _ => return None,
    };
    Some((r.agent_id?.to_string(), kind))
}

/// The longest program name [`program`] gives.
const PROGRAM_MAX: usize = 32;

/// The program a Bash call's command runs (#1330, #1334): its first word, path dropped, cut to
/// [`PROGRAM_MAX`] bytes, and only when that whole word is ASCII letters, digits and `._/+-`. A
/// word with `=`, a quote, `(`, `;` or `$` may carry a value, an argument or a path, which the
/// board shows to anyone at the screen, so it names none, and `FOO=1 git` names none either
/// (#1334). The command is read as written in the JSON, up to its first quote: an escaped newline,
/// tab or return is a blank, and any other escape leaves a backslash, which names no program.
pub fn program(command: Option<&RawValue>) -> Option<String> {
    let s = command?.get().strip_prefix('"')?;
    let s = &s[..s.find('"').unwrap_or(s.len())];
    let mut t = String::with_capacity(s.len());
    let mut cs = s.chars().peekable();
    while let Some(c) = cs.next() {
        if c == '\\' && cs.next_if(|n| matches!(n, 'n' | 't' | 'r')).is_some() {
            t.push(' ');
        } else {
            t.push(c);
        }
    }
    let w = t.trim_start_matches([' ', '\t']).split([' ', '\t']).next()?;
    if !w.bytes().all(|b| b.is_ascii_alphanumeric() || b"._/+-".contains(&b)) {
        return None;
    }
    let w = w.rsplit('/').next()?;
    (!w.is_empty()).then(|| w[..w.len().min(PROGRAM_MAX)].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn members(s: &str) -> Members<'_> {
        Members::of(s.as_bytes())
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

    /// Twenty shells, one begun each minute, as the board lists them. Then a new one, and a monitor, whose start no hook tells.
    #[test]
    fn a_full_record_keeps_the_newest_tasks_and_an_old_one_never_comes_back_as_new() {
        let stop = |ids: std::ops::Range<u64>, was: &str, now: u64| {
            let tasks = ids.map(|i| format!(r#"{{"id":"b{i}","type":"shell","description":"Job {i}"}}"#));
            let new = (now > 9000).then(|| r#"{"id":"mon","type":"monitor","description":"New"}"#.to_string());
            let tasks = tasks.chain(new);
            let p = format!(r#"{{"background_tasks":[{}]}}"#, tasks.collect::<Vec<_>>().join(","));
            held(&serde_json::from_str(&p).unwrap(), was, "", now).record
        };
        let listed = |record: &str| -> Vec<(String, Option<u64>)> {
            let all = behind::newest(record).into_iter();
            all.map(|b| (if b.kind == Kind::More { b.words } else { b.id }, b.start)).collect()
        };
        let jobs = |ids: std::ops::Range<u64>| ids.rev().map(|i| (format!("b{i}"), Some(1000 + 60 * i)));
        let more = |n: u64| (n.to_string(), None);
        let mon = || ("mon".to_string(), None);
        let was: Vec<String> = (0..20).map(|i| format!("shell {} b{i} ", 1000 + 60 * i)).collect();
        let first = stop(0..20, &was.join("|"), 9000);
        assert_eq!(listed(&first), jobs(4..20).chain([more(4)]).collect::<Vec<_>>());
        let second = stop(0..21, &format!("{first}|shell {} b20 ", 1000 + 60 * 20), 9900);
        assert_eq!(listed(&second), jobs(6..21).chain([mon(), more(6)]).collect::<Vec<_>>());
        // most of them end: the old ones have their place, and no start that nobody saw
        let third = stop(3..7, &second, 9999);
        let old = ["mon", "b5", "b4", "b3"].map(|i| (i.to_string(), None));
        assert_eq!(listed(&third), jobs(6..7).chain(old).collect::<Vec<_>>());
    }
}
