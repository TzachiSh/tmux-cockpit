//! The commands that run in the background of an agent (#3281). [`crate::behind::BEHIND`] has only their ids, as a command
//! may hold a secret: the command itself is the Bash call in the transcript whose result has that id as `backgroundTaskId`.
//! A new one comes through the board's fold ([`super::fold`]). One that began before what the fold holds can be hours back,
//! so it is looked for once, from the file's end, off the board's own threads: one transcript at a time, first that of
//! the agent the board is on. What is found stays in memory.
use super::transcript::{row_second, task_end};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// The least time between two looks through one transcript: one that is rewritten again and again starts no more.
const LEAST: Duration = Duration::from_secs(30);

/// What the transcript says of a task.
pub(super) enum Found {
    /// the input of its Bash call, and when that was made
    Call(Value, Option<SystemTime>),
    /// the notice of its end, and the second of that
    Ended(u64),
}

/// An id to look for, and the second before which nothing tells of it, where that is known.
type Wanted = (String, Option<u64>);

/// The ids to look for in the transcript at `path`.
pub(super) struct Look {
    pub path: String,
    /// the pane it is for
    pub pane: String,
    /// the fold that asks: what is found in a file that was replaced since is no other fold's
    pub fold: u64,
    pub ids: Vec<Wanted>,
}

/// Each id looked for, with what was found.
pub(super) type Landed = Vec<(String, Option<Found>)>;

#[derive(Default)]
struct Desk {
    /// the pane the board is on
    on: String,
    todo: Vec<Look>,
    /// whether the thread runs
    busy: bool,
    /// by path: the fold that asked, and its answer
    landed: HashMap<String, (u64, Landed)>,
    /// when each transcript was last looked through
    last: HashMap<String, Instant>,
}

static DESK: LazyLock<Mutex<Desk>> = LazyLock::new(Mutex::default);

fn desk() -> MutexGuard<'static, Desk> {
    DESK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Says which pane the board is on.
pub fn on(pane: &str) {
    let mut d = desk();
    if d.on != pane {
        d.on = pane.into();
    }
}

/// Puts `look` on the list, in place of an older one for its transcript, unless that was looked through just now.
pub(super) fn ask(look: Look) {
    let mut d = desk();
    d.todo.retain(|l| l.path != look.path);
    if d.last.get(&look.path).is_none_or(|t| t.elapsed() >= LEAST) {
        d.todo.push(look);
    }
}

/// What was found for the fold `fold` of `path`, once.
pub(super) fn landed(path: &str, fold: u64) -> Landed {
    let got = desk().landed.remove(path);
    got.filter(|(of, _)| *of == fold).map(|(_, l)| l).unwrap_or_default()
}

/// Starts to look for what the last read asked. The board and the panel's `/doing` call it once what they read is handed over, and no one-shot read does.
pub fn start() {
    let mut d = desk();
    if d.busy || d.todo.is_empty() {
        return;
    }
    d.busy = true;
    std::thread::spawn(|| {
        loop {
            let mut d = desk();
            if d.todo.is_empty() {
                d.busy = false;
                return;
            }
            let i = d.todo.iter().position(|l| l.pane == d.on).unwrap_or(0);
            let l = d.todo.remove(i);
            d.last.insert(l.path.clone(), Instant::now());
            drop(d);
            let got = back(&l.path, l.ids);
            desk().landed.insert(l.path, (l.fold, got));
        }
    });
}

/// How much of the file is read at a time.
const PART: u64 = 1 << 20;

/// Looks for `ids` in the transcript at `path` from its end. The first row that names one decides: the notice of its end, or
/// the result of its call, and then the call is looked for too. One that nothing older can tell of is looked for no further.
fn back(path: &str, ids: Vec<Wanted>) -> Landed {
    let (mut left, mut calls, mut out) = (ids, vec![], vec![]);
    let _ = look_back(path, &mut left, &mut calls, &mut out);
    let lost = left.into_iter().map(|(id, _)| id).chain(calls.into_iter().map(|(_, id)| id));
    out.extend(lost.map(|id| (id, None)));
    out
}

/// [`back`]: `left` the ids that no row named yet, `calls` the calls still to find, each with its task's id.
fn look_back(path: &str, left: &mut Vec<Wanted>, calls: &mut Vec<(String, String)>, out: &mut Landed) -> std::io::Result<()> {
    let mut f = File::open(path)?;
    let mut pos = f.metadata()?.len();
    // the end of a row whose start is not read yet
    let mut rest: Vec<u8> = vec![];
    let mut part = PART;
    while pos > 0 && !(left.is_empty() && calls.is_empty()) {
        let n = pos.min(part);
        pos -= n;
        f.seek(SeekFrom::Start(pos))?;
        let mut buf = vec![0; n as usize];
        f.read_exact(&mut buf)?;
        let new = buf.iter().position(|b| *b == b'\n');
        buf.append(&mut rest);
        let from = match new {
            _ if pos == 0 => 0,
            Some(i) => i + 1,
            // a row longer than the part: a larger one next, so that it is not copied again and again
            None => {
                (rest, part) = (buf, part * 2);
                continue;
            }
        };
        part = PART;
        let rows = String::from_utf8_lossy(&buf[from..]);
        let any = |calls: &[(String, String)]| calls.iter().any(|(c, _)| rows.contains(c.as_str()));
        if rows.contains("\"backgroundTaskId\"") || rows.contains("queue-operation") || any(calls) {
            rows.lines().rev().for_each(|r| row(r, left, calls, out));
        }
        if !left.is_empty()
            && let Some(at) = rows.lines().find_map(row_second)
        {
            let gone = left.extract_if(.., |(_, since)| since.is_some_and(|s| at < s));
            out.extend(gone.map(|(id, _)| (id, None)));
        }
        buf.truncate(from);
        rest = buf;
    }
    Ok(())
}

/// One row of [`look_back`].
fn row(raw: &str, left: &mut Vec<Wanted>, calls: &mut Vec<(String, String)>, out: &mut Landed) {
    let has = |i: &String| raw.contains(i.as_str());
    let names = left.iter().any(|(id, _)| has(id)) || calls.iter().any(|(call, id)| has(call) || has(id));
    let Some(v) = names.then(|| serde_json::from_str::<Value>(raw).ok()).flatten() else {
        return;
    };
    let mut take = |id: &str| left.iter().position(|(i, _)| i == id).map(|i| left.remove(i).0);
    if let Some((id, at)) = task_end(&v) {
        // a quick command's end can stand before the result of its call
        let called = calls.extract_if(.., |(_, i)| *i == id).next().map(|(_, i)| i);
        out.extend(take(&id).or(called).map(|id| (id, Some(Found::Ended(at)))));
        return;
    }
    let blocks = v["message"]["content"].as_array().map(Vec::as_slice).unwrap_or_default();
    match v["type"].as_str() {
        Some("user") => {
            let call = blocks.iter().find_map(|b| b["tool_use_id"].as_str());
            if let Some((id, call)) = v["toolUseResult"]["backgroundTaskId"].as_str().zip(call) {
                calls.extend(take(id).map(|id| (call.to_string(), id)));
            }
        }
        Some("assistant") => {
            for b in blocks {
                let Some(i) = calls.iter().position(|(c, _)| b["id"] == c.as_str()) else {
                    continue;
                };
                let at = v["timestamp"].as_str().and_then(super::rfc3339);
                let bash = b["name"] == "Bash";
                out.push((calls.remove(i).1, bash.then(|| Found::Call(b["input"].clone(), at))));
            }
        }
        _ => {}
    }
}
