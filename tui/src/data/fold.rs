//! The board's transcript fold (#492): what `parse` reads from the rows, each fact
//! kept with the byte offset of the row that last set it. A window that starts at
//! `ws` holds the rows that start at or after `ws`, so `view(ws)` answers for that
//! window from a fold over a longer stretch: a fact whose row lies before `ws` is
//! one the window never saw.

use super::{Facts, State, activein, first_line, rfc3339, tasks, transcript, words};
use crate::ask::model::Ask;
use crate::behind::Behind;
use crate::panel::view::unmark;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::SystemTime;

use super::transcript::INTERRUPT;

/// A value and the offset of the row that set it.
type At<T> = Option<(u64, T)>;

/// An ask read whole, and its first question as it may be shown.
type Question = (Ask, words::Raw<Option<words::Asked>>);

/// What the newest turn row said of the turn.
#[derive(Clone, Copy, Default, PartialEq)]
enum Over {
    /// a prompt, a tool_result or an assistant row that keeps it going
    #[default]
    No,
    /// end_turn
    Ended,
    /// the interrupt marker
    Interrupted,
}

/// A call with no tool_result yet.
#[derive(Clone)]
struct Open {
    /// the offset of its row
    off: u64,
    id: String,
    call: words::Raw<words::Call>,
    at: Option<SystemTime>,
}

/// What is known of a task that runs in the background.
#[derive(Clone)]
enum Task {
    /// its Bash call, and when that was made
    Runs(words::Raw<words::Call>, Option<SystemTime>),
    /// the notice of its end, and the second of that
    Ended(u64),
    /// the transcript was looked through and has no Bash call and no end for it
    Lost,
}

#[derive(Clone, Default)]
pub(super) struct Fold {
    /// the newest text of the agent: its first line, and all of it
    text: At<(String, words::Raw<String>)>,
    /// when it said that
    text_at: Option<SystemTime>,
    /// whether a turn ended or began since it said that, or since the first row when it said nothing
    text_over: bool,
    /// the time of the first row with one
    oldest: Option<SystemTime>,
    /// what the API said when it ended the turn: the newest assistant row is that error
    failed: At<words::Raw<String>>,
    user: At<(String, Option<SystemTime>)>,
    /// the newest assistant row with a timestamp
    at: At<SystemTime>,
    /// the newest row of any type with a timestamp
    newest: At<SystemTime>,
    cwd: At<String>,
    /// #1330 A3: the newest turn row's verdict, kept apart from the interrupt that
    /// ends a turn as end_turn does, so the hooks' stale running can give way to it
    turn_over: At<Over>,
    /// the newest user or assistant row
    saw: Option<u64>,
    /// The calls with no tool_result yet, by id. An AskUserQuestion is open until a user row carries
    /// its tool_result: answers, dismissals and denials write one, an interrupt does not.
    open: Vec<Open>,
    /// By id, the background tasks that began or ended here, and those [`tasks`] looked for. No window hides one.
    tasks: HashMap<String, Task>,
    /// #453, #1506: the newest tool_use's id, its words and, for an AskUserQuestion, the ask read
    /// whole: the pane's open ask only while that ask is the one still open
    last_use: At<(String, words::Raw<words::Call>, Option<Question>)>,
    /// when the call of `last_use` was made
    used_at: Option<SystemTime>,
    /// the id of the newest tool_use that has its tool_result and how it ended, at that result's row
    over: At<(String, words::End)>,
    /// #1330 A2: the newest model call's (model, context), from its assistant row
    usage: At<(String, u64)>,
    /// #462: each folder a tool call worked in, the newest call's offset and time, oldest
    /// first, at most `activein::KEEP`
    active: Vec<(u64, String, SystemTime)>,
}

fn since<T>(a: &At<T>, ws: u64) -> Option<&T> {
    a.as_ref().filter(|(o, _)| *o >= ws).map(|(_, v)| v)
}

impl Fold {
    /// Folds the row that starts at byte `off`.
    pub(super) fn step(&mut self, off: u64, raw: &str) {
        let Ok(v) = serde_json::from_str::<Value>(raw) else { return };
        // In case a future version inlines subagent rows.
        if v["isSidechain"].as_bool() == Some(true) || !v["agentId"].is_null() {
            return;
        }
        let ts = v["timestamp"].as_str().and_then(rfc3339);
        if let Some(t) = ts {
            self.newest = Some((off, t));
            self.oldest.get_or_insert(t);
        }
        if let Some(c) = v["cwd"].as_str().filter(|c| !c.is_empty()) {
            self.cwd = Some((off, c.to_string()));
        }
        match v["type"].as_str() {
            Some("user") => {
                self.saw = Some(off);
                let c = &v["message"]["content"];
                // a tool_result closes its ask, whatever else the row is
                for b in c.as_array().into_iter().flatten() {
                    let Some(id) = b["tool_use_id"].as_str() else { continue };
                    if let Some(task) = v["toolUseResult"]["backgroundTaskId"].as_str()
                        && let Some(o) = self.open.iter().find(|o| o.id == id)
                        // a quick command's end can stand before this row
                        && !matches!(self.tasks.get(task), Some(Task::Ended(_)))
                    {
                        self.tasks.insert(task.into(), Task::Runs(o.call.clone(), o.at));
                    }
                    self.open.retain(|o| o.id != id);
                    if self.last_use.as_ref().is_some_and(|(_, (u, _, _))| u == id) {
                        self.over = Some((off, (id.to_string(), words::End::of(&v, b))));
                    }
                }
                // trimmed as transcript::typed_text trims it, so the two agree
                let interrupt = |t: &str| t.trim_start().starts_with(INTERRUPT);
                let interrupted = match c.as_str() {
                    Some(t) => interrupt(t),
                    None => c.as_array().into_iter().flatten().filter_map(|b| b["text"].as_str()).any(interrupt),
                };
                // #477: one rule with the info screen for a typed prompt, which means
                // the human moved on from an interrupted ask
                let prompt = transcript::typed_prompt(&v);
                self.text_over |= interrupted || prompt.is_some() || c.as_str().is_some_and(transcript::starts_turn);
                if let Some(p) = prompt {
                    self.user = Some((off, (p, ts)));
                    self.turn_over = Some((off, Over::No));
                    self.open.clear();
                } else if interrupted || c.is_array() {
                    // the interrupt ends the turn; a tool_result keeps it going.
                    // Any other string is the harness's: not a turn and not `asked`.
                    let over = if interrupted { Over::Interrupted } else { Over::No };
                    self.turn_over = Some((off, over));
                } else if let Some((at, Over::Interrupted)) = self.turn_over
                    && c.as_str().is_some_and(transcript::starts_turn)
                {
                    // #1333: a harness row that starts a turn (a <task-notification>) makes the
                    // interrupt no longer the newest; a local command or shell mode does not.
                    // Still not `asked`, and the turn stays over at the interrupt's row, as for
                    // the panes no hook marks.
                    self.turn_over = Some((at, Over::Ended));
                }
            }
            Some("assistant") => {
                self.saw = Some(off);
                if let Some(t) = ts {
                    self.at = Some((off, t));
                }
                // end_turn rides the text row; attachment and custom-title rows
                // land after it and must not reopen the turn.
                let ended = v["message"]["stop_reason"].as_str() == Some("end_turn");
                self.turn_over = Some((off, if ended { Over::Ended } else { Over::No }));
                if let Some(n) = context(&v["message"]["usage"]) {
                    self.usage = Some((off, (model(v["message"]["model"].as_str().unwrap_or("")), n)));
                }
                self.failed = None;
                self.text_over |= ended;
                let Some(blocks) = v["message"]["content"].as_array() else {
                    return;
                };
                let failed = v["isApiErrorMessage"] == true;
                for b in blocks {
                    match b["type"].as_str() {
                        Some("tool_use") => {
                            let name = b["name"].as_str().unwrap_or("");
                            let id = b["id"].as_str().unwrap_or_default().to_string();
                            let ask = name == "AskUserQuestion";
                            let call = words::Raw::call(name, &b["input"]);
                            if !id.is_empty() {
                                self.open.retain(|o| o.id != id);
                                self.open.push(Open {
                                    off,
                                    id: id.clone(),
                                    call: call.clone(),
                                    at: ts,
                                });
                            }
                            let q = ask.then(|| crate::ask::model::parse(&id, &b["input"])).flatten();
                            let q = q.map(|a| (a.clone(), words::Raw::asked(&a)));
                            self.last_use = Some((off, (id, call, q)));
                            self.used_at = ts;
                            if let Some(t) = ts {
                                self.saw_dir(off, name, &b["input"], v["cwd"].as_str().unwrap_or(""), t);
                            }
                        }
                        Some("text") => {
                            let all = b["text"].as_str().unwrap_or("");
                            let t = unmark(&first_line(all));
                            if !t.is_empty() {
                                let all = words::Raw::text(all);
                                if failed {
                                    self.failed = Some((off, all.clone()));
                                }
                                self.text = Some((off, (t, all)));
                                self.text_at = ts;
                                self.text_over = ended || failed;
                            }
                        }
                        _ => {}
                    }
                }
            }
            Some("queue-operation") => {
                if let Some((id, at)) = transcript::task_end(&v) {
                    self.tasks.insert(id, Task::Ended(at));
                }
            }
            _ => {}
        }
    }

    /// #462: the folder a tool call at `off`, stamped `t`, worked in, kept as that folder's
    /// newest; past `activein::KEEP` folders the oldest goes.
    fn saw_dir(&mut self, off: u64, name: &str, input: &Value, cwd: &str, t: SystemTime) {
        let home = std::env::var("HOME").unwrap_or_default();
        let Some(d) = activein::dir_of(name, input, cwd, &home) else {
            return;
        };
        self.active.retain(|(_, a, _)| *a != d);
        self.active.push((off, d, t));
        if self.active.len() > activein::KEEP {
            self.active.remove(0);
        }
    }

    /// The facts of the rows that start at or after `ws`.
    pub(super) fn view(&self, ws: u64) -> Facts {
        let open: Vec<&Open> = self.open.iter().filter(|o| o.off >= ws).collect();
        let asks: Vec<&str> = open.iter().filter(|o| o.call.shown().asks()).map(|o| o.id.as_str()).collect();
        let (text, said) = since(&self.text, ws)
            .map(|(t, all)| (t.clone(), all.shown().clone()))
            .unwrap_or_default();
        let (user, user_at) = since(&self.user, ws).cloned().unwrap_or_default();
        let saw = self.saw.is_some_and(|o| o >= ws);
        let over = since(&self.turn_over, ws).copied().unwrap_or_default();
        let last = since(&self.last_use, ws);
        let ask = last.filter(|(id, _, _)| asks.contains(&id.as_str()));
        let over_of = |u: &str| since(&self.over, ws).filter(|(o, _)| o == u).map(|(_, end)| *end);
        let call_end = last.and_then(|(u, _, _)| over_of(u)).unwrap_or_default();
        Facts {
            call: last.map(|(_, c, _)| c.shown().clone()),
            call_end,
            call_at: last.and(self.used_at),
            call_runs: last.is_some_and(|(u, _, _)| open.iter().any(|o| o.id == *u)),
            commands: open.iter().filter_map(|o| command(&o.call, o.at)).collect(),
            open: open.iter().map(|o| o.call.shown().clone()).collect(),
            text,
            said,
            failed: since(&self.failed, ws).map(|t| t.shown().clone()).unwrap_or_default(),
            user,
            at: since(&self.at, ws).copied(),
            user_at,
            newest: since(&self.newest, ws).copied(),
            // An open question outranks a finished turn: the interrupt that ended the
            // turn left the picker's tool_use open, and the human still owes an answer.
            state: match () {
                _ if !asks.is_empty() => State::NeedsInput,
                // an unknown state is unknown, never idle
                _ if !saw => State::Unknown,
                _ if over != Over::No => State::Done,
                _ => State::Running,
            },
            cwd: since(&self.cwd, ws).cloned().unwrap_or_default(),
            ask: ask.and_then(|(_, _, q)| q.as_ref()).map(|(a, _)| a.clone()),
            question: ask.and_then(|(_, _, q)| q.as_ref()).and_then(|(_, q)| q.shown().clone()),
            interrupted: over == Over::Interrupted,
            model: since(&self.usage, ws).map(|(m, _)| m.clone()).unwrap_or_default(),
            ctx: since(&self.usage, ws).map(|(_, n)| *n),
            active: self
                .active
                .iter()
                .rev()
                .filter(|(o, _, _)| *o >= ws)
                .map(|(_, d, t)| (d.clone(), *t))
                .collect(),
        }
    }
}

/// The command of a Bash call made `at`.
fn command(call: &words::Raw<words::Call>, at: Option<SystemTime>) -> Option<words::Command> {
    let at = at.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs());
    call.shown().command.clone().map(|c| words::Command { at, ..c })
}

/// #1330 A2: what the model call read, input + cache_read + cache_creation tokens. Output
/// is what it wrote, not what it read (the subagent parser adds it: it counts spend). A sum
/// of 0 is no model call (a row the harness writes itself may carry an all-zero usage) and
/// is `None`, so it never hides the last real one.
fn context(u: &Value) -> Option<u64> {
    let keys = ["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"];
    // saturating: the numbers are the harness's, and a debug build panics on overflow
    let n = keys.iter().fold(0u64, |a, k| a.saturating_add(u[k].as_u64().unwrap_or(0)));
    (n > 0).then_some(n)
}

/// #1330 A2: `opus` for `claude-opus-…`, the word after `claude-` when it is all a-z.
/// Any other id is kept raw, its control and bidi characters dropped, and the board cuts
/// it: never a guessed name. Capped, as one row is written by the agent's harness.
fn model(id: &str) -> String {
    let id = crate::pick::clean(id);
    let word = id.strip_prefix("claude-").and_then(|r| r.split('-').next());
    match word.filter(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase())) {
        Some(w) => w.to_string(),
        None => id.trim().chars().take(64).collect(),
    }
}

/// One transcript's fold and where it stands in the file.
struct Track {
    /// tells it from every other, one of the same file too
    id: u64,
    /// (device, inode): another file at the path starts the fold over
    file: (u64, u64),
    len: u64,
    mtime: SystemTime,
    /// the fold holds every row that starts at or after `base`
    base: u64,
    /// just past the last newline folded: a partial row starts here
    pos: u64,
    /// the bytes from `pos` to the next newline end a row that started before `base`
    skip: bool,
    /// (length, hash) of the up to `PRINT` bytes before `pos`: another file
    /// written in place under the same inode, longer, differs there
    print: (u64, u64),
    /// whether [`said_since`] has looked further back for it
    looked: bool,
    /// whether its words come from the whole file
    whole: bool,
    fold: Fold,
}

/// The bytes before `pos` a read checks again, as a hash.
const PRINT: u64 = 1024;

fn hash(b: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

thread_local! {
    /// One per transcript path, like `TAILS`, and like it never evicted: a Track
    /// is small, its open calls pruned to the 2 MB window.
    static TRACKS: RefCell<HashMap<String, Track>> = RefCell::new(HashMap::new());
}

impl Track {
    fn new(file: (u64, u64), len: u64, mtime: SystemTime, base: u64) -> Self {
        let fold = Fold::default();
        let skip = base > 0;
        static IDS: AtomicU64 = AtomicU64::new(0);
        Track {
            id: IDS.fetch_add(1, Relaxed),
            file,
            len,
            mtime,
            base,
            pos: base,
            skip,
            print: (0, 0),
            looked: false,
            whole: base == 0,
            fold,
        }
    }

    /// What the agent said last in the turn that began at unix second `start`: empty when nothing, `None` when the rows read
    /// here can't tell.
    fn said_since(&self, start: Option<u64>) -> Option<String> {
        let after = |t: SystemTime| {
            let t = t.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
            Some(t > start?)
        };
        let Fold {
            text,
            text_at,
            text_over,
            oldest,
            ..
        } = &self.fold;
        let Some((_, (_, all))) = text else {
            let before = *text_over && oldest.and_then(after) == Some(false);
            return (before || self.whole).then(String::new);
        };
        // A prompt typed while the agent works writes a new start, and the agent goes on with its step until it takes it:
        // no turn is over then. The words of a turn that is over can be as old as the next one's start.
        if !text_over || text_at.and_then(after) == Some(true) {
            return Some(all.shown().clone());
        }
        start.map(|_| String::new())
    }

    /// Reads `[pos, len)`, folds each whole row and returns the partial last one.
    /// None when the bytes before `pos` are not the ones the last read ended on, or
    /// the byte before it is no longer a newline: the file was rewritten.
    fn advance(&mut self, f: &mut File) -> Option<Vec<u8>> {
        let back = if self.print.0 > 0 { self.print.0 } else { self.pos.min(1) };
        let from = self.pos - back;
        f.seek(SeekFrom::Start(from)).ok()?;
        let mut buf = Vec::new();
        f.take(self.len - from).read_to_end(&mut buf).ok()?;
        if (buf.len() as u64) < back {
            return None;
        }
        let (head, mut rest) = buf.split_at(back as usize);
        if self.print.0 > 0 && hash(head) != self.print.1 {
            return None;
        }
        if let Some(b) = head.last() {
            match (*b == b'\n', self.skip) {
                (true, _) => self.skip = false,
                (false, false) => return None,
                (false, true) => {}
            }
        }
        if self.skip {
            let Some(i) = rest.iter().position(|b| *b == b'\n') else {
                self.pos = self.len;
                self.mark(&buf);
                return Some(vec![]);
            };
            (self.pos, rest, self.skip) = (self.pos + i as u64 + 1, &rest[i + 1..], false);
        }
        while let Some(i) = rest.iter().position(|b| *b == b'\n') {
            let line = String::from_utf8_lossy(&rest[..i]);
            self.fold.step(self.pos, line.strip_suffix('\r').unwrap_or(&line));
            (self.pos, rest) = (self.pos + i as u64 + 1, &rest[i + 1..]);
        }
        self.mark(&buf[..(self.pos - from) as usize]);
        Some(rest.to_vec())
    }

    /// Remembers the up to `PRINT` bytes at the end of `upto`, which ends at `pos`.
    fn mark(&mut self, upto: &[u8]) {
        let tail = &upto[upto.len().saturating_sub(PRINT as usize)..];
        self.print = (tail.len() as u64, hash(tail));
    }

    /// The window from `ws`, the partial row counted as `tail` counts it.
    fn view(&self, ws: u64, partial: &[u8]) -> Facts {
        if partial.is_empty() {
            return self.fold.view(ws);
        }
        let mut f = self.fold.clone();
        f.step(self.pos, &String::from_utf8_lossy(partial));
        f.view(ws)
    }
}

/// What `parse(tail(f, len, first))` says, widened to `max` when that window holds
/// no assistant row, from the bytes appended since the last call (#492). The fold
/// starts over when another file stands at the path, the file shrank, it was
/// rewritten at the same length, or the window reaches back past the fold.
pub(super) fn windowed(path: &str, f: &mut File, md: &Metadata, first: u64, max: u64) -> Facts {
    let (file, len) = ((md.dev(), md.ino()), md.len());
    let mtime = md.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let ws = |cap: u64| len.saturating_sub(cap);
    let fresh = |cap: u64| Track::new(file, len, mtime, ws(cap));
    let kept = TRACKS.with(|c| c.borrow_mut().remove(path)).filter(|t| {
        let grew = len > t.len || (len == t.len && mtime == t.mtime);
        let near = len.checked_sub(t.pos).is_some_and(|d| d <= max);
        t.file == file && grew && near && t.base <= ws(first)
    });
    let mut t = kept.map(|t| Track { len, mtime, ..t }).unwrap_or_else(|| fresh(first));
    let mut partial = match t.advance(f) {
        Some(p) => p,
        None => {
            t = fresh(first);
            let Some(p) = t.advance(f) else { return Facts::default() };
            p
        }
    };
    let mut fa = t.view(ws(first), &partial);
    if fa.call.is_none() && fa.text.is_empty() && len > first && first < max {
        if t.base > ws(max) {
            t = fresh(max);
            let Some(p) = t.advance(f) else { return Facts::default() };
            partial = p;
        }
        fa = t.view(ws(max), &partial);
    }
    // No window starts before `len - max`: an ask older than that is never seen again.
    t.fold.open.retain(|o| o.off >= ws(max));
    TRACKS.with(|c| c.borrow_mut().insert(path.to_string(), t));
    fa
}

/// What the agent of the transcript at `path` said last in the turn that began at unix second `start`
/// ([`crate::behind::TURN`]): empty when nothing, `None` when that isn't known. Where the rows of the window can't tell, it
/// reads from `max` bytes before the end, once for each fold. The last [`windowed`] of `path` is what it goes by.
pub(super) fn said_since(path: &str, start: Option<u64>, max: u64) -> Option<String> {
    TRACKS.with(|c| {
        let mut c = c.borrow_mut();
        let t = c.get_mut(path)?;
        let said = t.said_since(start);
        let from = t.len.saturating_sub(max);
        if said.is_some() || t.fold.text.is_some() || t.looked || t.base <= from {
            return said;
        }
        t.looked = true;
        let mut far = Track::new(t.file, t.len, t.mtime, from);
        far.advance(&mut File::open(path).ok()?)?;
        let said = far.said_since(start);
        // all else of `t` stays as its own rows have it
        (t.fold.text, t.fold.text_at, t.fold.text_over) = (far.fold.text, far.fold.text_at, far.fold.text_over);
        (t.fold.oldest, t.whole) = (far.fold.oldest, far.whole);
        said
    })
}

/// For how long a new task waits for its rows to reach the fold before it is looked for.
const NEW: u64 = 5;

/// Takes out of `behind`, the tasks of `pane` as its hooks noted them, those whose end the transcript at `path` holds, and
/// returns the commands it has of the others, each with its start from the agent's call where no hook saw it. One it doesn't know yet is asked of [`tasks`]. The last [`windowed`] of
/// `path` is what it goes by.
pub(super) fn commands(path: &str, pane: &str, behind: &mut Vec<Behind>, now: u64) -> Vec<words::Command> {
    TRACKS.with(|c| {
        let mut c = c.borrow_mut();
        let Some(t) = c.get_mut(path) else { return vec![] };
        for (id, found) in tasks::landed(path, t.id) {
            // what the fold saw meanwhile is newer
            t.fold.tasks.entry(id).or_insert_with(|| match found {
                Some(tasks::Found::Call(input, at)) => Task::Runs(words::Raw::call("Bash", &input), at),
                Some(tasks::Found::Ended(at)) => Task::Ended(at),
                None => Task::Lost,
            });
        }
        let known = &t.fold.tasks;
        behind.retain(|b| !matches!(known.get(&b.id), Some(Task::Ended(at)) if b.over(*at)));
        let old = |b: &&Behind| b.start.is_none_or(|s| s + NEW <= now);
        let ids: Vec<(String, Option<u64>)> = behind
            .iter()
            .filter(|b| b.noted() && !known.contains_key(&b.id))
            .filter(old)
            .map(|b| (b.id.clone(), b.since()))
            .collect();
        if !ids.is_empty() {
            tasks::ask(tasks::Look {
                path: path.into(),
                pane: pane.into(),
                fold: t.id,
                ids,
            });
        }
        let of = |b: &Behind| match known.get(&b.id)? {
            Task::Runs(call, at) => command(call, *at).map(|c| words::Command { id: b.id.clone(), ..c }),
            _ => None,
        };
        let found: Vec<words::Command> = behind.iter().filter_map(of).collect();
        // a start that no hook saw is the agent's call
        for b in behind.iter_mut().filter(|b| b.seen || b.start.is_none()) {
            if let Some(at) = found.iter().find(|c| c.id == b.id).and_then(|c| c.at) {
                (b.start, b.seen) = (Some(at), false);
            }
        }
        found
    })
}
