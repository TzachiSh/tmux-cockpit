//! The hook's trace (#2119, epic #2112): one JSON line for a dispatched call, appended to
//! `trace/<session_id>.jsonl` in the hook's folders, by contracts/trace-line.schema.json. A line
//! holds ids, names, counts and times alone: no prompt, no tool input or response, and no error or
//! panic text. Which calls write one is `@cockpit_trace`'s [`Mode`], which a dispatched verb in a
//! tmux pane reads in its one tmux call, with the plugins' switches ([`super::dispatch::sub`]). A file
//! past 1 MiB moves to `.1` ([`Dir::cap`]), and SessionEnd sweeps the files nobody wrote for 7
//! days ([`sweep`]). `cockpit-tui trace` reads a session's lines back and writes nothing
//! ([`main`]), as text, as the file holds them, or as OTLP JSON ([`otlp`]).
use super::dispatch::{Fault, Ran};
use super::event::{Body, HookEvent};
use super::plan::{Dir, Op};
use super::plugin::{Scope, Switch};
use crate::panel::prompts::{fnv, fnv_from};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

/// The trace's folder in `tmux-cockpit/`.
pub const DIR: &str = "trace";
/// The contract's version, each line's `schema_version`: 5 since `msg` names the session
/// plugin's folder among a plugin's effects, where a /clear links the new session's inbox to the
/// old one's (#2676).
pub const VERSION: u32 = 5;
/// The longest built-in tool name a line writes: the schema's `[A-Z][A-Za-z]{0,63}`.
const TOOL_MAX: usize = 64;
/// The most digits a line's pane holds: the schema's `^%[0-9]{1,10}$`.
const PANE_DIGITS: usize = 10;
/// The tmux option that sets the [`Mode`].
pub const OPTION: &str = "@cockpit_trace";

/// Which calls write a line, as `@cockpit_trace` says (#2119).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// `off`: no call.
    Off,
    /// `on`: every call.
    On,
    /// `errors`, the default: a call whose plugin faulted or planned a write beyond its grant.
    Errors,
}

/// The mode tmux's answer `said` names. Unset is `errors`, the option's documented default
/// (ruling 6 on #2119). A value that names no mode is an error that says so.
pub fn named(said: &str) -> Result<Mode, String> {
    match said {
        "" | "errors" => Ok(Mode::Errors),
        "on" => Ok(Mode::On),
        "off" => Ok(Mode::Off),
        v => Err(format!("{OPTION} is {v:?}: off, on or errors")),
    }
}

/// One dispatched call, a sub verb's or `session`'s, as its line names it.
pub struct Call<'a> {
    /// The typed payload, which gives the session, the prompt, the event and the tool.
    pub ev: &'a HookEvent<'a>,
    /// The hook's pane ([`super::env::Env::pane`]).
    pub pane: Option<&'a str>,
    /// The call's unix second.
    pub now: u64,
    /// Whether the payload read stopped at its bound ([`super::input::cut`]).
    pub cut: bool,
    /// Microseconds from the call's start to its line, the payload read included.
    pub us: u64,
    /// The tmux client calls the call made.
    pub tmux_calls: u32,
}

/// `d` in whole microseconds, as a line writes a time. It saturates at u64::MAX, which no call
/// reaches: `d` is a time since an Instant this process took, and u64::MAX microseconds is
/// 584 942 years.
pub fn micros(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

/// The trace write of call `c` in `mode`, whose plugins left the records `ran`: its line appended
/// to `trace/<session_id>.jsonl`, the file named by the session as sent, as `subs/` names a log.
/// None when the mode asks for no line: `off`, or `errors` with no record that holds a fault or a
/// drop. None too when [`line()`] gives no line.
pub fn op(c: &Call, ran: &[Ran], mode: Mode) -> Option<Op> {
    let faulted = ran.iter().any(|r| r.fault.is_some() || !r.dropped.is_empty());
    let wanted = match mode {
        Mode::Off => false,
        Mode::On => true,
        Mode::Errors => faulted,
    };
    if !wanted {
        return None;
    }
    Some(Op::Append {
        dir: Dir::Trace,
        name: format!("{}.jsonl", c.ev.head.session_id?),
        line: line(c, ran)? + "\n",
    })
}

/// The trace's sweep at SessionEnd ([`super::plan::sweep`]), in every mode, so `off` still clears
/// the old files (#2119). None at any other event.
pub fn sweep(ev: &HookEvent, now: u64) -> Option<Op> {
    matches!(ev.body, Body::SessionEnd(_)).then(|| super::plan::sweep(Dir::Trace, now))
}

/// The line of call `c` with the records `ran`, one JSON object by the contract: its keys in the
/// schema's order, and an optional key left out when it has no value, never null. None when the
/// session is no UUID: a line writes it as every contract id is written ([`crate::msg::sid_hex`]).
fn line(c: &Call, ran: &[Ran]) -> Option<String> {
    let head = &c.ev.head;
    let mut l = Map::new();
    l.insert("schema_version".into(), json!(VERSION));
    l.insert("at".into(), json!(crate::panel::changes::utc(c.now)));
    l.insert("session".into(), json!(crate::msg::sid_hex(head.session_id?)?));
    if let Some(p) = head.prompt_id.and_then(crate::msg::sid_hex) {
        l.insert("prompt_id".into(), json!(p));
    }
    if let Some(p) = c.pane.and_then(pane) {
        l.insert("pane".into(), json!(p));
    }
    l.insert("event".into(), json!(c.ev.body.event().name()));
    if let Some(t) = c.ev.tool().and_then(tool) {
        l.insert("tool".into(), json!(t));
    }
    l.insert("cut".into(), json!(c.cut));
    l.insert("us".into(), json!(c.us));
    l.insert("tmux_calls".into(), json!(c.tmux_calls));
    l.insert("plugins".into(), ran.iter().map(entry).collect());
    Some(Value::Object(l).to_string())
}

/// The entry of record `r`: its name, its `on`'s time, what it kept and what was dropped (the
/// folders of its writes, the pane's options, the state's sums and the board's wake), its switch
/// when it is `off` or `observe`, and its fault's kind, with a panic's place when [`place`] keeps
/// it. Never the fault's text.
fn entry(r: &Ran) -> Value {
    let names = |fx: &[Scope]| fx.iter().map(|e| e.name()).collect::<Vec<_>>();
    let mut e = json!({"name": r.name, "us": r.us, "effects": names(&r.kept), "dropped": names(&r.dropped)});
    if r.switch != Switch::On {
        e["switch"] = json!(r.switch.name());
    }
    let fault = match &r.fault {
        None => return e,
        Some(Fault::Error) => json!({"kind": "error"}),
        Some(Fault::Panic(at)) => match at.as_deref().filter(|at| place(at).is_some()) {
            Some(at) => json!({"kind": "panic", "at": at}),
            None => json!({"kind": "panic"}),
        },
    };
    e["fault"] = fault;
    e
}

/// A built-in tool's name as sent, when its first letter is A to Z and the rest are ASCII letters,
/// 64 at most, or `mcp` for every MCP tool (`mcp__<server>__<tool>`), its server and tool left out.
/// None for any other name: the schema's `^(mcp|[A-Z][A-Za-z]{0,63})$` (#2183).
fn tool(name: &str) -> Option<&str> {
    if name.starts_with("mcp__") {
        return Some("mcp");
    }
    let b = name.as_bytes();
    let built_in = b.first().is_some_and(u8::is_ascii_uppercase) && b.len() <= TOOL_MAX && b.iter().all(u8::is_ascii_alphabetic);
    built_in.then_some(name)
}

/// A panic's place `file:line:col` split into its file, line and column, when its file is under
/// the crate's `src/`, by the schema's `^src/[a-z0-9_/]{1,200}\.rs:[0-9]{1,9}:[0-9]{1,9}$`. None
/// for any other place: a dependency's file is an absolute path, which would name the user's home
/// folder. The line and the column are 1 to 9 decimal digits, read as numbers, so leading zeros go.
fn place(at: &str) -> Option<(&str, u32, u32)> {
    let mut parts = at.rsplitn(3, ':');
    let (col, row, file) = (parts.next()?, parts.next()?, parts.next()?);
    let path = file.strip_prefix("src/")?.strip_suffix(".rs")?;
    let digits = |s: &str| (1..=9).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    let value = |s: &str| s.bytes().fold(0, |n, b| n * 10 + u32::from(b - b'0'));
    let named = (1..=200).contains(&path.len()) && path.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'/'));
    (named && digits(row) && digits(col)).then(|| (file, value(row), value(col)))
}

/// The pane as a line writes it. `p` is [`super::env::Env::pane`]'s, which takes TMUX_PANE only
/// when [`crate::board::is_pane_id`] passes it, so it is `%` and one or more digits here. The
/// schema bounds the digits at 10, so a longer one writes no key.
fn pane(p: &str) -> Option<&str> {
    (p.len() <= 1 + PANE_DIGITS).then_some(p)
}

/// One line as the reader takes it ([`read`]): every key contracts/trace-line.schema.json names and
/// no other. The session is held only to keep that key set closed: `--otlp` takes its trace id
/// from the file's session, which is a UUID, while the key may hold 16 to 64 hex.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Line {
    schema_version: u32,
    at: String,
    #[serde(rename = "session")]
    _session: String,
    prompt_id: Option<String>,
    pane: Option<String>,
    event: String,
    tool: Option<String>,
    cut: bool,
    us: u64,
    tmux_calls: u32,
    plugins: Vec<Entry>,
}

/// One plugin's entry in a [`Line`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    us: u64,
    effects: Vec<String>,
    dropped: Vec<String>,
    switch: Option<String>,
    fault: Option<Said>,
}

/// An entry's fault as the line says it: its kind, and a panic's place.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Said {
    kind: String,
    at: Option<String>,
}

/// One session's trace as [`read`] found it: each kept line beside its text as the file holds it,
/// oldest first, and how many lines it skipped, for each printer of `cockpit-tui trace`.
#[derive(Default)]
pub(crate) struct Read {
    pub lines: Vec<(Line, String)>,
    pub skipped: usize,
}

/// `text` as a kept line, a [`Line`] of this schema's [`VERSION`]. Any other line is `None`: no
/// value, no repair and no failure, as contracts/README.md has a reader take a wrong payload.
fn parsed(text: &str) -> Option<Line> {
    serde_json::from_str::<Line>(text).ok().filter(|l| l.schema_version == VERSION)
}

/// Session `id`'s trace in `dir`, the hook's `trace/`, never written: `<id>.jsonl.1`, then
/// `<id>.jsonl`, oldest first. The folder is held to [`crate::store::present_dir`] and each file to
/// [`crate::data::subagents::regular`]. `None` when neither file is there, a missing folder too. A
/// refusal, a file that is no regular file and a failed read are the `Err`.
pub(crate) fn read(dir: &Path, id: &str) -> Result<Option<Read>, String> {
    if !crate::store::present_dir(dir, crate::store::euid())? {
        return Ok(None);
    }
    let mut found: Option<Read> = None;
    for name in [format!("{id}.jsonl.1"), format!("{id}.jsonl")] {
        let path = dir.join(name);
        if !crate::data::subagents::regular(&path)? {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|e| crate::data::subagents::cannot_read(&path, e))?;
        let r = found.get_or_insert_with(Read::default);
        let body = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
        for raw in body.split(|b| *b == b'\n').filter(|_| !body.is_empty()) {
            match std::str::from_utf8(raw).ok().and_then(|t| parsed(t).map(|l| (l, t))) {
                Some((l, t)) => r.lines.push((l, t.to_string())),
                None => r.skipped += 1,
            }
        }
    }
    Ok(found)
}

/// A kept line as `cockpit-tui trace` prints it, tab-separated: the second, the pane, the event,
/// the tool, `cut`, the call's time, its tmux calls and each plugin's [`entry_text`] joined by
/// `; `, `-` for one not there. Each field goes through [`crate::pick::clean`], so none starts
/// another.
fn text(l: &Line) -> String {
    let c = crate::pick::clean;
    let or_dash = |v: &Option<String>| v.as_deref().map_or_else(|| "-".to_string(), c);
    let plugins: Vec<String> = l.plugins.iter().map(entry_text).collect();
    let cut = if l.cut { "cut" } else { "-" };
    format!(
        "{}\t{}\t{}\t{}\t{cut}\t{}us\ttmux {}\t{}",
        c(&l.at),
        or_dash(&l.pane),
        c(&l.event),
        or_dash(&l.tool),
        l.us,
        l.tmux_calls,
        plugins.join("; ")
    )
}

/// One plugin's entry as [`text`] prints it: `<name> <us>us`, then `[<switch>]`, `kept` and
/// `dropped` with their folders when there are any, and `fault <kind>` with ` at <place>`.
fn entry_text(e: &Entry) -> String {
    let c = crate::pick::clean;
    let mut s = format!("{} {}us", c(&e.name), e.us);
    if let Some(sw) = &e.switch {
        s += &format!(" [{}]", c(sw));
    }
    if !e.effects.is_empty() {
        s += &format!(" kept {}", c(&e.effects.join(",")));
    }
    if !e.dropped.is_empty() {
        s += &format!(" dropped {}", c(&e.dropped.join(",")));
    }
    if let Some(f) = &e.fault {
        s += &format!(" fault {}", c(&f.kind));
        if let Some(at) = &f.at {
            s += &format!(" at {}", c(at));
        }
    }
    s
}

/// `cockpit-tui trace`'s usage line.
const USAGE: &str = "usage: cockpit-tui trace [%N|<session-id>] [--json|--otlp]";

/// How `cockpit-tui trace` prints the lines it keeps.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    /// One tab-separated line a call ([`text`]).
    Text,
    /// `--json`: each line as the file holds it.
    Json,
    /// `--otlp`: one OTLP JSON TracesData line for the whole read ([`otlp`]).
    Otlp,
}

/// Whose trace `cockpit-tui trace` reads.
enum Whose<'a> {
    /// No argument: the pane the caller runs in ([`crate::msg::in_pane`]).
    Caller,
    /// A pane id ([`crate::board::is_pane_id`]).
    Pane(&'a str),
    /// A session id as the hooks save it ([`crate::board::is_session_id`]), the trace file's name.
    Session(&'a str),
}

/// `cockpit-tui trace [%N|<session-id>] [--json|--otlp]` (#2119): the lines of a session, as text,
/// as the file holds them, or as OTLP JSON. A pane, or with no argument the caller's, names the
/// session it publishes in `@cockpit_session` ([`crate::msg::published`]). No trace file is exit 0
/// with a stderr line. Exit 2 for usage and 1 for a refusal, with why on stderr. It writes nothing.
pub fn main(args: &[String]) -> i32 {
    let (format, rest) = match args {
        [rest @ .., f] if f == "--json" => (Format::Json, rest),
        [rest @ .., f] if f == "--otlp" => (Format::Otlp, rest),
        rest => (Format::Text, rest),
    };
    let whose = match rest {
        [] => Whose::Caller,
        [a] if crate::board::is_pane_id(a) => Whose::Pane(a),
        [a] if crate::board::is_session_id(a) => Whose::Session(a),
        _ => {
            crate::out::err_line(USAGE);
            return 2;
        }
    };
    match shown(&whose, format) {
        Ok(()) => 0,
        Err(why) => {
            crate::out::err_line(format_args!("cockpit-tui: trace: {why}"));
            1
        }
    }
}

/// The session `whose` names: as given, or the one its pane publishes ([`crate::msg::published`]).
fn session(whose: &Whose) -> Result<String, String> {
    let pane = match whose {
        Whose::Session(id) => return Ok(id.to_string()),
        Whose::Pane(p) => p.to_string(),
        Whose::Caller => {
            let var = |k| std::env::var(k).ok();
            crate::msg::in_pane(var("TMUX").as_deref(), var("TMUX_PANE").as_deref())?
        }
    };
    crate::msg::published(&pane, |a| crate::data::tmux_said(a).ok())
}

/// [`main`]'s work: the session's trace in the hook's `trace/` of the environment's state folder
/// ([`crate::msg::state_root`]), printed, or why not.
fn shown(whose: &Whose, format: Format) -> Result<(), String> {
    let id = session(whose)?;
    let trace_id = crate::msg::hex_of(&id);
    if format == Format::Otlp && trace_id.bytes().all(|b| b == b'0') {
        return Err(format!("session {id} is all zero, which OTLP holds as no trace id"));
    }
    let var = |k| std::env::var(k).ok();
    let dir = crate::msg::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref())?.join(DIR);
    let Some(r) = read(&dir, &id)? else {
        let live = crate::store::shown(&dir.join(format!("{id}.jsonl")));
        crate::out::err_line(format_args!("cockpit-tui: trace: no trace for session {id}: {live} is not there"));
        return Ok(());
    };
    let (mut unheld, mut unplaced) = (0, 0);
    match format {
        Format::Text => r.lines.iter().for_each(|(l, _)| crate::out::line(text(l))),
        Format::Json => r.lines.iter().for_each(|(_, raw)| crate::out::line(raw)),
        Format::Otlp => {
            let (data, n, p) = otlp(&trace_id, &r);
            data.into_iter().for_each(crate::out::line);
            (unheld, unplaced) = (n, p);
        }
    }
    if r.skipped > 0 {
        crate::out::err_line(format_args!(
            "cockpit-tui: trace: skipped {} line(s) that are no trace line of schema_version {VERSION}",
            r.skipped
        ));
    }
    if unheld > 0 {
        crate::out::err_line(format_args!(
            "cockpit-tui: trace: skipped {unheld} line(s) whose time or id OTLP cannot hold"
        ));
    }
    if unplaced > 0 {
        crate::out::err_line(format_args!(
            "cockpit-tui: trace: wrote {unplaced} fault place(s) without code keys, as they are outside the schema's form"
        ));
    }
    Ok(())
}

/// Hash `h` as a span id, 16 lowercase hex. None for zero, which OTLP holds as no span id
/// (trace.proto's `span_id`), so the line makes no span and is counted on stderr.
fn span_id(h: u64) -> Option<String> {
    (h != 0).then(|| format!("{h:016x}"))
}

/// A line's start and end in UNIX nanoseconds: its `at` second, read by the crate's one ISO date
/// parse ([`crate::data::transcript::epoch`]), then that plus its `us`. None for a time that
/// does not parse, falls before 1970 or overflows u64 nanoseconds.
fn nanos(l: &Line) -> Option<(u64, u64)> {
    let secs = u64::try_from(crate::data::transcript::epoch(&l.at)?).ok()?;
    let start = secs.checked_mul(1_000_000_000)?;
    Some((start, start.checked_add(l.us.checked_mul(1000)?)?))
}

/// An OTLP attribute: `key` with the AnyValue `value`.
fn kv(key: &str, value: Value) -> Value {
    json!({"key": key, "value": value})
}

/// `v`, a whole number in the int64 range written in decimal, as an OTLP int64 AnyValue: a decimal
/// string, as OTLP JSON writes 64-bit integers. Each caller holds the range: an i64, or a u32 such
/// as tmux_calls or a line or column of [`place`].
fn int(v: impl std::fmt::Display) -> Value {
    json!({"intValue": v.to_string()})
}

/// Plugin entry `e` as a span event at `at`, the span's start, since a line holds no plugin's
/// start: its name, time, folders, switch and fault, a panic's place in the `code.*` keys. A place
/// outside the schema's form, which [`place`] refuses, writes no `code.*` key, the fault's kind is
/// still written, and [`otlp`] counts the place on stderr ([`placeless`]). None when the plugin's
/// time is past i64::MAX, which OTLP's int64 cannot hold.
fn event(e: &Entry, at: u64) -> Option<Value> {
    let words = |v: &[String]| json!({"arrayValue": {"values": v.iter().map(|w| json!({"stringValue": w})).collect::<Vec<_>>()}});
    let mut a = vec![
        kv("cockpit.plugin.name", json!({"stringValue": e.name})),
        kv("cockpit.plugin.us", int(i64::try_from(e.us).ok()?)),
        kv("cockpit.plugin.effects", words(&e.effects)),
        kv("cockpit.plugin.dropped", words(&e.dropped)),
    ];
    if let Some(sw) = &e.switch {
        a.push(kv("cockpit.plugin.switch", json!({"stringValue": sw})));
    }
    if let Some(f) = &e.fault {
        a.push(kv("cockpit.fault.kind", json!({"stringValue": f.kind})));
        if let Some((file, row, col)) = f.at.as_deref().and_then(place) {
            a.push(kv("code.file.path", json!({"stringValue": file})));
            a.push(kv("code.line.number", int(row)));
            a.push(kv("code.column.number", int(col)));
        }
    }
    Some(json!({"timeUnixNano": at.to_string(), "name": "cockpit.plugin", "attributes": a}))
}

/// The error message of line `l`, or None when its status is unset: each fault as `<name> <kind>`
/// and each drop as `<name> dropped <folders>`, joined by `, `. An observed plugin's drops are
/// its switch at work, not a fault, so they set none.
fn status(l: &Line) -> Option<String> {
    let said: Vec<String> = l
        .plugins
        .iter()
        .flat_map(|e| {
            let fault = e.fault.as_ref().map(|f| format!("{} {}", e.name, f.kind));
            let observed = e.switch.as_deref() == Some(Switch::Observe.name());
            let drop = (!e.dropped.is_empty() && !observed).then(|| format!("{} dropped {}", e.name, e.dropped.join(",")));
            fault.into_iter().chain(drop)
        })
        .collect();
    (!said.is_empty()).then(|| said.join(", "))
}

/// Line `l` as an OTLP span of trace `trace_id` with id `span_id` from `start` to `end`: a root of
/// kind INTERNAL named by its event, its keys as attributes, a [`event`] per plugin, and an error
/// status when [`status`] gives one. No `flags`, so the Random trace flag is clear: the ids are
/// derived from the line, not random. None when a plugin's time is past i64.
fn span(trace_id: &str, span_id: &str, l: &Line, (start, end): (u64, u64)) -> Option<Value> {
    let mut a = Vec::new();
    for (k, v) in [
        ("cockpit.tool", &l.tool),
        ("cockpit.pane", &l.pane),
        ("cockpit.prompt_id", &l.prompt_id),
    ] {
        if let Some(v) = v {
            a.push(kv(k, json!({"stringValue": v})));
        }
    }
    a.push(kv("cockpit.cut", json!({"boolValue": l.cut})));
    a.push(kv("cockpit.tmux_calls", int(l.tmux_calls)));
    let events = l.plugins.iter().map(|e| event(e, start)).collect::<Option<Vec<_>>>()?;
    let mut s = json!({
        "traceId": trace_id,
        "spanId": span_id,
        "name": l.event,
        "kind": 1,
        "startTimeUnixNano": start.to_string(),
        "endTimeUnixNano": end.to_string(),
        "attributes": a,
        "events": events,
    });
    if let Some(m) = status(l) {
        s["status"] = json!({"code": 2, "message": m});
    }
    Some(s)
}

/// Read `r` as one OTLP JSON TracesData line of trace `trace_id`, one span per kept line, how
/// many lines make no span, and how many faults of the spans have a place written without code keys
/// ([`placeless`]). A span's id is derived, not random: [`fnv_from`] over the line as the
/// file holds it, then over how many earlier lines of this read hold the same text, as 8
/// little-endian bytes. So two reads print the same ids. The cap's move to `.1` keeps them too,
/// unless an identical line was in the `.1` the cap dropped: that shifts the count of the lines
/// after it. A line whose hash is zero ([`span_id`]), whose time does not convert ([`nanos`]) or
/// whose plugin's time is past i64::MAX ([`event`]) makes no span. None when no line makes one, as
/// OTLP asks no sender for an empty envelope.
fn otlp(trace_id: &str, r: &Read) -> (Option<String>, usize, usize) {
    let mut seen: HashMap<&str, u64> = HashMap::new();
    let mut spans = Vec::new();
    let mut unplaced = 0;
    for (l, raw) in &r.lines {
        let n = seen.entry(raw.as_str()).or_insert(0);
        let id = span_id(fnv_from(fnv(raw), &n.to_le_bytes()));
        *n += 1;
        let made = id.zip(nanos(l)).and_then(|(id, t)| span(trace_id, &id, l, t));
        unplaced += made.as_ref().map_or(0, |_| placeless(l));
        spans.extend(made);
    }
    let unheld = r.lines.len() - spans.len();
    if spans.is_empty() {
        return (None, unheld, unplaced);
    }
    let service = kv("service.name", json!({"stringValue": "cockpit-tui"}));
    let data = json!({"resourceSpans": [{
        "resource": {"attributes": [service]},
        "scopeSpans": [{"scope": {"name": "cockpit.hook"}, "spans": spans}],
    }]});
    (Some(data.to_string()), unheld, unplaced)
}

/// How many faults of line `l` have a place that [`place`] refuses, outside the schema's form, so
/// their events write no `code.*` key. A fault with no place is not counted.
fn placeless(l: &Line) -> usize {
    let refused = |f: &Said| f.at.as_deref().is_some_and(|at| place(at).is_none());
    l.plugins.iter().filter_map(|e| e.fault.as_ref()).filter(|f| refused(f)).count()
}

#[cfg(test)]
pub(in crate::hook) mod tests {
    use super::*;
    use crate::hook::Verb;
    use crate::hook::event::read;

    /// The examples' session, as a payload sends it.
    pub(in crate::hook) const SESSION: &str = "3fd5f063-a82e-4ed9-9645-b1d2864fe1a3";
    /// The examples' prompt, as a payload sends it.
    const PROMPT: &str = "550e8400-e29b-41d4-a716-446655440000";
    /// 2026-12-06T05:05:57Z, the examples' second.
    const AT: u64 = 1_796_533_557;
    /// The canary's panic, at its place in the crate's `src/`.
    const CANARY_AT: &str = "src/hook/plugins/canary.rs:29:9";
    /// A panic's place in a dependency's source, which no line writes.
    const OUTSIDE: &str = "/usr/local/cargo/registry/src/index.crates.io-1949cf8c6b5b557f/serde_json-1.0.151/src/de.rs:2417:9";

    fn ran(name: &'static str, us: u64, kept: &[Dir], dropped: &[Dir], fault: Option<Fault>) -> Ran {
        Ran {
            name,
            us,
            kept: kept.iter().copied().map(Scope::Files).collect(),
            dropped: dropped.iter().copied().map(Scope::Files).collect(),
            fault,
            switch: Switch::On,
        }
    }

    /// A call at the examples' second on the typed payload `ev` in `pane`, with its cut, time and
    /// tmux calls.
    fn call<'a>(ev: &'a HookEvent<'a>, pane: Option<&'a str>, (cut, us, tmux_calls): (bool, u64, u32)) -> Call<'a> {
        Call {
            ev,
            pane,
            now: AT,
            cut,
            us,
            tmux_calls,
        }
    }

    /// The line of `verb`'s call on the payload `p` in `pane`, with the call's cut, time and tmux
    /// calls, and the records `ran`.
    fn built(verb: Verb, p: &str, pane: Option<&str>, c: (bool, u64, u32), ran: &[Ran]) -> Option<String> {
        let ev = read(verb, p.as_bytes()).expect("the payload types");
        line(&call(&ev, pane, c), ran)
    }

    /// An example file as the writer writes it: one line, its keys in the file's order.
    fn compact(text: &str) -> String {
        serde_json::from_str::<Value>(text).expect("the example is JSON").to_string()
    }

    /// #2119: the writer's line for each valid example's inputs is that example, its key order
    /// included. Each line is built from a payload through the typed read.
    #[test]
    fn the_writers_lines_are_the_contracts_valid_examples() {
        let said = format!(r#"{{"session_id":"{SESSION}","prompt_id":"{PROMPT}"}}"#);
        let bare = format!(r#"{{"session_id":"{SESSION}"}}"#);
        let tool = |t: &str| format!(r#"{{"session_id":"{SESSION}","prompt_id":"{PROMPT}","tool_name":"{t}"}}"#);
        let log = |us: u64| ran("subagent-log", us, &[Dir::Subs], &[], None);
        let panic = |at: &str| [ran("canary", 38, &[], &[], Some(Fault::Panic(Some(at.into())))), log(4)];
        let dropped = ran("subagent-log", 61, &[Dir::Subs, Dir::Writes], &[Dir::Accounts], None);
        let failed = ran("subagent-log", 3, &[], &[], Some(Fault::Error));
        let woke = Ran {
            kept: vec![Scope::Board],
            ..ran("wake", 1, &[], &[], None)
        };
        let state = Ran {
            kept: vec![Scope::PaneOpts, Scope::FleetOpts, Scope::Board],
            ..ran("pane-state", 1, &[], &[], None)
        };
        let (stop, mcp) = (tool("TaskStop"), tool("mcp__memory__create_entities"));
        let failed_tool =
            format!(r#"{{"session_id":"{SESSION}","prompt_id":"{PROMPT}","hook_event_name":"PostToolUseFailure","tool_name":"Bash"}}"#);
        let failed_turn =
            format!(r#"{{"session_id":"{SESSION}","prompt_id":"{PROMPT}","hook_event_name":"StopFailure","error":"rate_limit"}}"#);
        let off = Ran {
            switch: Switch::Off,
            ..ran("subagent-log", 0, &[], &[], None)
        };
        let observed = Ran {
            switch: Switch::Observe,
            ..ran("subagent-log", 4, &[], &[Dir::Subs], None)
        };
        let cleared = format!(r#"{{"session_id":"{SESSION}","hook_event_name":"SessionStart","source":"clear"}}"#);
        let linked = Ran {
            kept: vec![Scope::Files(Dir::Msg), Scope::PaneOpts],
            ..ran("session", 41, &[], &[], None)
        };
        let cases = [
            (
                include_str!("../../../contracts/examples/trace-line/valid-clean.json"),
                built(Verb::SubStart, &said, Some("%5"), (false, 2140, 1), &[log(4)]),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-dropped.json"),
                built(Verb::SubEnd, &bare, Some("%5"), (true, 1870, 1), &[dropped]),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-error.json"),
                built(Verb::SubStop, &said, Some("%5"), (false, 1930, 1), &[failed]),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-panic.json"),
                built(Verb::SubStart, &bare, None, (false, 2210, 0), &panic(CANARY_AT)),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-panic-no-at.json"),
                built(Verb::SubStart, &bare, None, (false, 2210, 0), &panic(OUTSIDE)),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-taskstop.json"),
                built(Verb::PostTool, &stop, Some("%5"), (false, 1990, 1), &[log(5)]),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-stop-wake.json"),
                built(Verb::SubReconcile, &said, Some("%5"), (false, 2050, 1), &[log(4), woke]),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-permission-request.json"),
                built(
                    Verb::NeedsInput,
                    &tool("Bash"),
                    Some("%5"),
                    (false, 1640, 2),
                    std::slice::from_ref(&state),
                ),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-notification.json"),
                built(Verb::Notify, &said, Some("%5"), (false, 1520, 2), std::slice::from_ref(&state)),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-tool-failure.json"),
                built(
                    Verb::Error,
                    &failed_tool,
                    Some("%5"),
                    (false, 1710, 2),
                    std::slice::from_ref(&state),
                ),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-stop-failure.json"),
                built(
                    Verb::Error,
                    &failed_turn,
                    Some("%5"),
                    (false, 1730, 2),
                    std::slice::from_ref(&state),
                ),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-teammate-idle-wake.json"),
                built(Verb::SubIdle, &said, Some("%5"), (false, 2310, 2), &[log(4), state]),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-mcp.json"),
                built(Verb::PostTool, &mcp, Some("%5"), (false, 1990, 1), &[log(5)]),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-switch-off.json"),
                built(Verb::SubStart, &said, Some("%5"), (false, 2140, 1), &[off]),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-switch-observe.json"),
                built(Verb::SubStart, &said, Some("%5"), (false, 2140, 1), &[observed]),
            ),
            (
                include_str!("../../../contracts/examples/trace-line/valid-session-clear.json"),
                built(Verb::Session, &cleared, Some("%5"), (false, 3310, 2), &[linked]),
            ),
        ];
        for (file, got) in cases {
            assert_eq!(got, Some(compact(file)));
        }
    }

    /// #2119: a line's `schema_version` is the schema's const.
    #[test]
    fn the_line_names_the_schemas_version() {
        let schema: Value = serde_json::from_str(include_str!("../../../contracts/trace-line.schema.json")).expect("the schema is JSON");
        assert_eq!(schema["properties"]["schema_version"]["const"], json!(VERSION));
    }

    /// #2676: each of the hook's folders is a name the schema's `effect` enum holds, so no line
    /// names a folder the contract refuses.
    #[test]
    fn each_hook_folder_is_an_effect_the_schema_holds() {
        let schema: Value = serde_json::from_str(include_str!("../../../contracts/trace-line.schema.json")).expect("the schema is JSON");
        let names = schema["$defs"]["effect"]["enum"].as_array().expect("an enum");
        for d in Dir::ALL {
            assert!(names.contains(&json!(d.name())), "{}", d.name());
        }
    }

    /// #2119: an `off` plugin's entry names its switch with no time, folder or fault, an observed
    /// one's names it beside its drops, and an `on` one's names none.
    #[test]
    fn an_off_or_observed_plugins_entry_names_its_switch() {
        let off = Ran {
            switch: Switch::Off,
            ..ran("subagent-log", 0, &[], &[], None)
        };
        let off_want = json!({"name": "subagent-log", "us": 0, "effects": [], "dropped": [], "switch": "off"});
        assert_eq!(entry(&off), off_want);
        let observed = Ran {
            switch: Switch::Observe,
            ..ran("subagent-log", 6, &[], &[Dir::Subs], None)
        };
        let observed_want = json!({"name": "subagent-log", "us": 6, "effects": [], "dropped": ["subs"], "switch": "observe"});
        assert_eq!(entry(&observed), observed_want);
        let on = entry(&ran("subagent-log", 4, &[Dir::Subs], &[], None));
        assert_eq!(on, json!({"name": "subagent-log", "us": 4, "effects": ["subs"], "dropped": []}));
    }

    /// #2183: every MCP tool is `mcp`, a built-in's name is kept as sent, and any other name writes
    /// no key: lower case, a space, a digit, none, or past 64 letters.
    #[test]
    fn an_mcp_tool_is_written_as_mcp_alone_and_an_odd_name_not_at_all() {
        assert_eq!(tool("mcp__memory__create_entities"), Some("mcp"));
        let longest = "A".repeat(64);
        for kept in ["TaskStop", "Bash", longest.as_str()] {
            assert_eq!(tool(kept), Some(kept));
        }
        let long = "A".repeat(65);
        for odd in ["bash", "a b", "Task Stop", "Bash2", "", long.as_str()] {
            assert_eq!(tool(odd), None, "{odd}");
        }
    }

    /// A panic's place is kept only under the crate's `src/`, split into its file, line and column,
    /// read as numbers with no leading zeros: a dependency's absolute path, or a place of another
    /// shape, writes no `at`.
    #[test]
    fn a_panic_outside_the_crates_src_keeps_no_place() {
        assert_eq!(place(CANARY_AT), Some(("src/hook/plugins/canary.rs", 29, 9)));
        assert_eq!(place("src/x.rs:007:09"), Some(("src/x.rs", 7, 9)));
        for odd in [
            OUTSIDE,
            "src/hook/Canary.rs:29:9",
            "src/.rs:29:9",
            "src/x.rs:29",
            "lib/x.rs:29:9",
            "src/x.rs:29:1234567890",
        ] {
            assert_eq!(place(odd), None, "{odd}");
        }
    }

    /// No free text of a payload or a fault reaches a line: a marker in each of the payload's
    /// fields and in a panic's place, read through the typed read for every sub verb, is nowhere in
    /// the line, and the line names the session. An error fault holds no text.
    #[test]
    fn no_prompt_or_tool_content_reaches_a_line() {
        let p = format!(
            r#"{{"session_id":"{SESSION}","prompt_id":"zzmark","prompt":"zzmark","cwd":"/zzmark","transcript_path":"/zzmark.jsonl","agent_id":"zzmark","agent_type":"zzmark","last_assistant_message":"zzmark","tool_name":"zzmark","tool_input":{{"command":"zzmark","task_id":"zzmark"}},"tool_response":{{"task_id":"zzmark","task_type":"zzmark","command":"zzmark","stdout":"zzmark"}},"background_tasks":[{{"id":"zzmark","description":"zzmark"}}],"message":"zzmark","notification_type":"zzmark"}}"#
        );
        let faults = [
            ran("fails", 1, &[], &[], Some(Fault::Error)),
            ran("panics", 1, &[], &[], Some(Fault::Panic(Some("/zzmark/src/x.rs:1:1".into())))),
        ];
        let session = crate::msg::hex_of(SESSION);
        for verb in [
            Verb::SubStart,
            Verb::SubStop,
            Verb::SubIdle,
            Verb::SubEnd,
            Verb::PostTool,
            Verb::SubReconcile,
            Verb::Notify,
        ] {
            let l = built(verb, &p, Some("%5"), (false, 1, 0), &faults).expect("a line");
            assert!(!l.contains("zzmark") && l.contains(&session), "{verb:?}: {l}");
        }
    }

    /// The longest line the bounds allow is under PIPE_BUF, 4096 bytes, so it lands whole beside
    /// another hook's (apply's append): an entry for each plugin in [`crate::hook::plugins::ALL`]
    /// and one for the canary, which the default build leaves out, with every field at its bound:
    /// each folder, the pane, the sums and the board both kept and dropped, and the longer switch,
    /// `observe`.
    /// A tool name or a pane past its bound writes no key.
    #[test]
    fn the_longest_line_the_bounds_allow_is_under_4096_bytes() {
        let at = format!("src/{}.rs:999999999:999999999", "a".repeat(200));
        let name = "abcdefghijklmnopqrstuvwxyz-01234";
        let record = |_| {
            let mut r = Ran {
                switch: Switch::Observe,
                ..ran(name, u64::MAX, &Dir::ALL, &Dir::ALL, Some(Fault::Panic(Some(at.clone()))))
            };
            r.kept.extend([Scope::PaneOpts, Scope::FleetOpts, Scope::Board]);
            r.dropped.extend([Scope::PaneOpts, Scope::FleetOpts, Scope::Board]);
            r
        };
        let records: Vec<Ran> = (0..=crate::hook::plugins::ALL.len()).map(record).collect();
        let longest = |tool: &str, pane: &str| {
            let p = format!(r#"{{"session_id":"{SESSION}","prompt_id":"{PROMPT}","tool_name":"{tool}"}}"#);
            let ev = read(Verb::PostTool, p.as_bytes()).expect("the payload types");
            let l = line(&call(&ev, Some(pane), (true, u64::MAX, u32::MAX)), &records).expect("a line");
            serde_json::from_str::<Value>(&l).expect("the line is JSON")
        };
        let bounded = longest(&"A".repeat(64), &format!("%{}", "9".repeat(10)));
        assert!(bounded.get("tool").is_some() && bounded.get("pane").is_some(), "{bounded}");
        assert!(bounded.to_string().len() < 4096, "{}", bounded.to_string().len());
        let past = longest(&"A".repeat(5000), &format!("%{}", "9".repeat(5000)));
        assert_eq!((past.get("tool"), past.get("pane")), (None, None));
        assert!(past.to_string().len() < 4096, "{}", past.to_string().len());
    }

    /// A session that is no UUID writes no line, as a line names its session as every contract id
    /// is written. The same call on a UUID session appends one line to `trace/<session_id>.jsonl`.
    #[test]
    fn a_session_that_is_no_uuid_writes_no_line() {
        let failed = [ran("fails", 1, &[], &[], Some(Fault::Error))];
        let traced = |p: &str| {
            let ev = read(Verb::SubStart, p.as_bytes()).expect("the payload types");
            op(&call(&ev, None, (false, 1, 0)), &failed, Mode::Errors)
        };
        assert_eq!(traced(r#"{"session_id":"s1"}"#), None);
        let Some(Op::Append { dir, name, line }) = traced(&format!(r#"{{"session_id":"{SESSION}"}}"#)) else {
            panic!("no line for a UUID session")
        };
        assert_eq!((dir, name, line.matches('\n').count()), (Dir::Trace, format!("{SESSION}.jsonl"), 1));
    }

    /// #2119: `@cockpit_trace` is `off`, `on` or `errors`, and unset is `errors` (ruling 6). Any
    /// other value is an error that names the option and the three modes (ruling 7).
    #[test]
    fn a_mode_is_off_on_or_errors_and_unset_reads_as_errors() {
        for (answer, mode) in [("", Mode::Errors), ("errors", Mode::Errors), ("on", Mode::On), ("off", Mode::Off)] {
            assert_eq!(named(answer), Ok(mode), "{answer:?}");
        }
        assert_eq!(named("loud"), Err(r#"@cockpit_trace is "loud": off, on or errors"#.into()));
    }

    /// #2119: `on` writes a line for every call, `errors` only for one with a fault or a drop, and
    /// `off` for none.
    #[test]
    fn each_mode_writes_the_lines_it_names() {
        let p = format!(r#"{{"session_id":"{SESSION}"}}"#);
        let ev = read(Verb::SubStart, p.as_bytes()).expect("the payload types");
        let clean = [ran("subagent-log", 1, &[Dir::Subs], &[], None)];
        let failed = [ran("fails", 1, &[], &[], Some(Fault::Error))];
        let wrote = |records: &[Ran], mode| op(&call(&ev, None, (false, 1, 1)), records, mode).is_some();
        for (mode, want) in [(Mode::On, [true, true]), (Mode::Errors, [false, true]), (Mode::Off, [false, false])] {
            assert_eq!([wrote(&clean, mode), wrote(&failed, mode)], want, "{mode:?}");
        }
    }

    /// #2119: the reader keeps each valid example, and skips a line of another schema_version
    /// (invalid-version-1.json, invalid-version-2.json since #2112, and invalid-version-4.json
    /// since #2676) and one with a key the
    /// schema does not hold (invalid-tool-input.json, whose `tool_input` the closed key set
    /// refuses).
    #[test]
    fn the_reader_keeps_each_valid_example_and_skips_another_version_or_key() {
        for file in [
            include_str!("../../../contracts/examples/trace-line/valid-clean.json"),
            include_str!("../../../contracts/examples/trace-line/valid-dropped.json"),
            include_str!("../../../contracts/examples/trace-line/valid-error.json"),
            include_str!("../../../contracts/examples/trace-line/valid-mcp.json"),
            include_str!("../../../contracts/examples/trace-line/valid-panic-no-at.json"),
            include_str!("../../../contracts/examples/trace-line/valid-panic.json"),
            include_str!("../../../contracts/examples/trace-line/valid-permission-request.json"),
            include_str!("../../../contracts/examples/trace-line/valid-stop-failure.json"),
            include_str!("../../../contracts/examples/trace-line/valid-stop-wake.json"),
            include_str!("../../../contracts/examples/trace-line/valid-switch-observe.json"),
            include_str!("../../../contracts/examples/trace-line/valid-switch-off.json"),
            include_str!("../../../contracts/examples/trace-line/valid-taskstop.json"),
            include_str!("../../../contracts/examples/trace-line/valid-teammate-idle-wake.json"),
            include_str!("../../../contracts/examples/trace-line/valid-tool-failure.json"),
            include_str!("../../../contracts/examples/trace-line/valid-session-clear.json"),
        ] {
            assert!(parsed(&compact(file)).is_some(), "{file}");
        }
        for file in [
            include_str!("../../../contracts/examples/trace-line/invalid-version-1.json"),
            include_str!("../../../contracts/examples/trace-line/invalid-version-2.json"),
            include_str!("../../../contracts/examples/trace-line/invalid-version-4.json"),
            include_str!("../../../contracts/examples/trace-line/invalid-tool-input.json"),
        ] {
            assert!(parsed(&compact(file)).is_none(), "{file}");
        }
    }

    /// #2119: a hash of zero is no span id, as OTLP holds an all-zero id as none. Any other hash is
    /// 16 lowercase hex.
    #[test]
    fn a_zero_hash_is_no_span_id() {
        assert_eq!(span_id(0), None);
        assert_eq!(span_id(1), Some("0000000000000001".into()));
        assert_eq!(span_id(0xaf63_dc4c_8601_ec8c), Some("af63dc4c8601ec8c".into()));
    }
}
