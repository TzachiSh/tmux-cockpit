//! An answer from the board to an open AskUserQuestion (#1507) or a finished plan (#3467): the board's send ([`put`]) and
//! the PermissionRequest hook's wait. The ask plugin plans a [`Wait`], and the dispatcher runs it last, once the pane's state is
//! written ([`crate::hook`]). While it waits, Claude Code's own dialog stays on the pane, and an
//! answer given there wins. docs/contributing/ask.md, "The answer channel", holds the store keys
//! and what was measured.
use crate::ask::model::{self, Ask};
use crate::data::transcript::{AskState, ask_state, open_ask};
use crate::store::{Key, LocalStore, PutError, Revision, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long an ask may be answered from the board: 10 s under the `timeout` that examples/claude-hooks.json's
/// PermissionRequest entry gives the hook, so the hook ends by itself first.
const WAIT: Duration = Duration::from_secs(3590);
/// How long `.wait` holds unless the hook writes it again, so that the board offers no answer once a hook was killed.
const HOLDS: Duration = Duration::from_secs(15);
/// Between two such writes, and between two looks at the pane ([`stands`]).
const BEAT: Duration = Duration::from_secs(5);
/// How long the transcript may take to name the ask: the measured rows came within 1 s. An ask it
/// never names, as one made from code, has no popup, so the hook leaves.
const FIND: Duration = Duration::from_secs(30);
/// Between two looks. A look is one stat of the transcript, read again only when it changed, and
/// one read of the answer's small file.
const LOOK: Duration = Duration::from_millis(500);

/// A signal came: Claude Code sends SIGTERM on an Escape in the dialog and at the hook's timeout.
static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

/// Whether `pane` still waits for the person with the plugin on: false when `@cockpit_plugin_ask` turned it off, and when
/// the pane's state is gone from the server. `None` when the server gave no answer.
fn stands(pane: &str) -> Option<bool> {
    use crate::hook::plugin::{Switch, option, switch};
    let ask = format!("#{{@panestate}} #{{{}}}", option("ask"));
    let said = crate::data::tmux(&["display-message", "-p", "-t", pane, &ask])?;
    let (state, on) = said.trim_end_matches('\n').split_once(' ')?;
    Some(!state.is_empty() && switch("ask", on) == Ok(Switch::On))
}

/// One ask's wait: the store's folder, the pane, the session as 32 hex, the transcript, and the call's
/// input, as JSON and as the ask it holds.
pub struct Wait {
    pub store: PathBuf,
    pub pane: String,
    pub session: String,
    pub transcript: PathBuf,
    pub input: Value,
    pub ask: Ask,
}

/// What the person answers to one question: options by their index, words of their own, or in a multiSelect both.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub picks: Vec<usize>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub own: String,
    /// the yes to a plan, in the words that the person saw
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub yes: String,
}

/// `answers` for `replies`, one per question, in order: each question's text to its picked label, or to the person's own
/// words in the label's place, as Claude Code's own dialog gives them. A multiSelect's are joined by `, `, the own words
/// last. `None` for replies that do not fit: another count of questions, an index past the options, a single-select
/// question without exactly one of a pick and own words, a multiSelect one with nothing or its picks out of ascending
/// order. `None` too when two questions have one text, as the map cannot hold both.
/// For a plan what its transcript says after the reply ([`crate::data::transcript::answers`]).
pub fn answers(ask: &Ask, replies: &[Reply]) -> Option<Map<String, Value>> {
    if ask.plan {
        let [r] = replies else { return None };
        let said = match (r.yes.as_str(), r.own.trim()) {
            _ if !r.picks.is_empty() => return None,
            ("", no) if !no.is_empty() => ("no", no),
            (yes, "") if model::mode(yes).is_some() => ("yes", ""),
            _ => return None,
        };
        return Some(Map::from_iter([(said.0.into(), said.1.into())]));
    }
    if replies.len() != ask.questions.len() {
        return None;
    }
    let mut map = Map::new();
    for (q, r) in ask.questions.iter().zip(replies) {
        let own = Some(r.own.trim()).filter(|o| !o.is_empty());
        let n = r.picks.len() + usize::from(own.is_some());
        let fits = if q.multi {
            n > 0 && r.picks.is_sorted_by(|a, b| a < b)
        } else {
            n == 1
        };
        let mut said: Vec<&str> = r
            .picks
            .iter()
            .map(|&i| q.options.get(i).map(|o| o.label.as_str()))
            .collect::<Option<_>>()?;
        said.extend(own);
        if !fits || map.insert(q.text.clone(), said.join(", ").into()).is_some() {
            return None;
        }
    }
    Some(map)
}

/// The replies of the board's value `v` when it is for the ask `use_id`.
fn replies(v: &Value, use_id: &str) -> Option<Vec<Reply>> {
    if v["schema_version"] != 1 || v["use_id"] != use_id {
        return None;
    }
    serde_json::from_value(v["replies"].clone()).ok()
}

/// Sleeps `d`, or less when a signal comes. True once Claude Code closed its end of the hook's
/// stdout, as it does when it ends: nobody reads an answer then. No pid is read, so none can be
/// another process's.
fn reader_gone(d: Duration) -> bool {
    let mut fd = libc::pollfd {
        fd: libc::STDOUT_FILENO,
        events: 0,
        revents: 0,
    };
    let ms = libc::c_int::try_from(d.as_millis()).unwrap_or(libc::c_int::MAX);
    // SAFETY: poll reads and writes the one pollfd it is given.
    unsafe { libc::poll(&mut fd, 1, ms) > 0 }
}

impl Wait {
    /// Waits for the board's answer to this ask and gives the decision to print, or `None` when the
    /// dialog decides: the ask got its result in the pane, its time is over, a signal came,
    /// Claude Code is gone, the pane no longer [`stands`], or its server is silent. The `.wait` key names the ask while it can be answered, and is ended on
    /// each of those. The error is a store that cannot be written, which no board can answer
    /// through.
    pub fn run(self) -> Result<Option<Value>, String> {
        crate::panics::catch_signals(&[libc::SIGHUP, libc::SIGINT, libc::SIGTERM], on_signal);
        let store = LocalStore::new(&self.store).map_err(|e| e.to_string())?;
        let key = |k: String| Key::new(&k).map_err(|e| e.to_string());
        let (answer, wait) = (key(format!("ask.{}", self.session))?, key(format!("ask.{}.wait", self.session))?);
        let start = SystemTime::now();
        let before = store.get(&answer).map(|(_, r)| r);
        let mut mine = None;
        let got = self.look(&store, (&answer, before), &wait, start, &mut mine);
        let ended = mine.map_or(Ok(()), |id| {
            let ended = publish(&store, &wait, &id, SystemTime::now(), true);
            empty(&store, &answer, &id);
            ended
        });
        let got = got?;
        ended?;
        Ok(got)
    }

    /// [`Wait::run`]'s looks. `mine` is the ask's `tool_use` id once `.wait` may name it. `answer`
    /// has the revision its key had as the hook began: only a later one can be for this ask.
    fn look(
        &self,
        store: &LocalStore,
        (answer, before): (&Key, Option<Revision>),
        wait: &Key,
        start: SystemTime,
        mine: &mut Option<String>,
    ) -> Result<Option<Value>, String> {
        let (mut seen, mut state) = (None, AskState::NotYet);
        // the equal ask the first look found open: ours, or one whose claude was killed
        let mut first = None;
        let mut looks = 0;
        let (mut beat, mut silent) = (Instant::now(), 0);
        loop {
            let waited = start.elapsed().unwrap_or(WAIT);
            if STOP.load(Ordering::SeqCst) || waited >= WAIT || (mine.is_none() && waited >= FIND) {
                return Ok(None);
            }
            let now = std::fs::metadata(&self.transcript)
                .ok()
                .map(|m| (m.ino(), m.len(), m.mtime(), m.mtime_nsec()));
            if now != seen {
                (seen, state) = (now, ask_state(&self.transcript, &self.input));
            }
            match (&state, mine.as_deref()) {
                (AskState::NotYet, _) => {}
                (AskState::Open { use_id }, Some(id)) if use_id == id => {}
                // a newer one than the first look's is ours. One found later is ours already, and
                // a newer equal ask is another hook's
                (AskState::Open { use_id }, id) if id.is_none() || id == first.as_deref() => {
                    first = (looks == 0).then(|| use_id.clone());
                    publish(store, wait, use_id, holds(start), false)?;
                    *mine = Some(use_id.clone());
                }
                // an equal ask answered before this hook began is an older one: ours is not in yet
                (AskState::Closed { at: Some(at) }, None) if secs(*at) < secs(start) => {}
                _ => return Ok(None),
            }
            if let Some(id) = mine.as_deref()
                && let Some((v, r)) = store.get(answer)
                && Some(r) > before
                && let Some(said) = replies(&v, id).and_then(|r| decision(&self.ask, &self.input, &r))
            {
                // the pane may have answered since this look's read
                let open = matches!(ask_state(&self.transcript, &self.input), AskState::Open { use_id } if use_id == id);
                return Ok(open.then_some(said));
            }
            looks += 1;
            if beat.elapsed() >= BEAT {
                beat = Instant::now();
                silent = match stands(&self.pane) {
                    Some(true) => 0,
                    // a busy server may miss one look
                    None if silent == 0 => 1,
                    _ => return Ok(None),
                };
                if let Some(id) = mine.as_deref() {
                    publish(store, wait, id, holds(start), true)?;
                }
            }
            if reader_gone(LOOK) {
                return Ok(None);
            }
        }
    }
}

/// Claude Code's hook JSON that answers the ask: the whole `tool_input` with `answers` in it, as
/// `updatedInput` replaces the input (<https://code.claude.com/docs/en/hooks>, "PermissionRequest
/// decision control"). A plan's has the mode of the yes that the person saw, and a no has their words as its reason.
/// `None` for `replies` that do not fit.
fn decision(ask: &Ask, input: &Value, replies: &[Reply]) -> Option<Value> {
    let answers = answers(ask, replies)?;
    let said = match replies {
        [r] if ask.plan => match model::mode(&r.yes) {
            Some(mode) => {
                let to = json!({"type": "setMode", "mode": mode, "destination": "session"});
                json!({"behavior": "allow", "updatedInput": input, "updatedPermissions": [to]})
            }
            None => json!({"behavior": "deny", "message": r.own.trim()}),
        },
        _ => {
            let mut input = input.clone();
            input["answers"] = Value::Object(answers);
            json!({"behavior": "allow", "updatedInput": input})
        }
    };
    Some(json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": said}}))
}

/// Until when `.wait` holds, written now by a hook that began at `start`.
fn holds(start: SystemTime) -> SystemTime {
    (SystemTime::now() + HOLDS).min(start + WAIT)
}

fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// `.wait` naming the ask `use_id` until `until`. With `own`, only while the key still names it: a
/// second claude on the session may have put its own ask there.
fn publish(store: &LocalStore, key: &Key, use_id: &str, until: SystemTime, own: bool) -> Result<(), String> {
    let v = json!({"schema_version": 1, "use_id": use_id, "until": crate::panel::changes::utc(secs(until))});
    write(store, key, &v, |now| !own || now.is_some_and(|v| v["use_id"] == use_id))
        .map(|_| ())
        .map_err(|e| format!("the ask cannot be answered from the board: {e}"))
}

/// `v` in `key`, over whatever it holds while `may` takes that. False when it did not.
fn write(store: &LocalStore, key: &Key, v: &Value, may: impl Fn(Option<&Value>) -> bool) -> Result<bool, String> {
    loop {
        let now = store.get(key);
        if !may(now.as_ref().map(|(v, _)| v)) {
            return Ok(false);
        }
        match store.put_if_revision(key, v, now.map(|(_, r)| r)) {
            Ok(_) => return Ok(true),
            // another writer came between the read and the put
            Err(PutError::Conflict { .. }) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Whether the board can answer an ask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Open {
    /// a hook waits for it
    Yes,
    /// a hook did, and has ended
    Over,
    /// none did, as with the plugin off
    #[default]
    No,
}

/// The session a transcript is of, as the store keys name it: Claude Code names the file by its id.
fn session_of(transcript: &Path) -> Option<String> {
    crate::msg::sid_hex(transcript.file_stem()?.to_str()?)
}

/// Whether a hook waits now on the ask `use_id` of `transcript`'s session, so an answer put in `store` is taken.
pub fn open(store: &LocalStore, transcript: &Path, use_id: &str) -> Open {
    let key = session_of(transcript).and_then(|s| Key::new(&format!("ask.{s}.wait")).ok());
    match key.and_then(|k| store.get(&k)) {
        Some((v, _)) if v["use_id"] == use_id => {
            // one form of UTC time, so the texts order as the times do
            let now = crate::panel::changes::utc(secs(SystemTime::now()));
            if v["until"].as_str().is_some_and(|u| *u > *now) {
                Open::Yes
            } else {
                Open::Over
            }
        }
        _ => Open::No,
    }
}

impl Ask {
    /// Whether the board can answer it now, `at` being the transcript it is read from.
    pub fn takes(&self, at: Option<&Path>) -> Open {
        match (LocalStore::at_default_root(), at) {
            // a plan whose window in the pane has no answer that the board knows gets none here
            _ if self.plan && self.questions[0].options.is_empty() => Open::No,
            (Some(store), Some(at)) => open(&store, at, &self.use_id),
            _ => Open::No,
        }
    }
}

/// Why [`put`] handed nothing over.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// the ask is answered, or a newer one took its place
    MovedOn,
    /// the plan is open, and its window in the pane has other answers now
    Changed,
    /// the plan is open, and its window does not show in the pane
    Hidden,
    /// no hook waits any more
    TooLate,
    /// another answer went out already, as from a second board. The first one counts
    Answered,
    Failed(String),
}

/// Takes the person's words out of the answer to `use_id`, once nobody reads them any more. The id stays, so that no second
/// answer goes out for it.
fn empty(store: &LocalStore, key: &Key, use_id: &str) {
    let v = json!({"schema_version": 1, "use_id": use_id, "replies": []});
    let theirs = |now: Option<&Value>| now.is_some_and(|n| n["use_id"] == use_id && *n != v);
    if let Err(e) = write(store, key, &v, theirs) {
        crate::data::log(&format!("cockpit-tui: ask: the answer's words stay in the store: {e}"));
    }
}

/// [`empty`] for the ask `use_id` of `transcript`, from a board that saw it end.
pub fn clear(store: &LocalStore, transcript: &Path, use_id: &str) {
    if let Some(key) = session_of(transcript).and_then(|s| Key::new(&format!("ask.{s}")).ok()) {
        empty(store, &key, use_id);
    }
}

/// Hands `replies` to the hook that waits on the ask `use_id`. It must be open in `transcript` and waited on as this is
/// called, whatever the board last drew: the pane may have answered, or a newer ask come.
pub fn put(store: &LocalStore, transcript: &Path, use_id: &str, replies: &[Reply]) -> Result<(), Refused> {
    if open_ask(transcript).is_none_or(|o| o.use_id != use_id) {
        return Err(Refused::MovedOn);
    }
    let waits = open(store, transcript, use_id) == Open::Yes;
    let session = session_of(transcript).filter(|_| waits).ok_or(Refused::TooLate)?;
    let key = Key::new(&format!("ask.{session}")).map_err(|e| Refused::Failed(e.to_string()))?;
    let v = json!({"schema_version": 1, "use_id": use_id, "replies": replies});
    match write(store, &key, &v, |now| now.is_none_or(|v| v["use_id"] != use_id)) {
        Ok(true) => {
            // the hook ended meanwhile, with or without it, so it empties nothing any more
            if open(store, transcript, use_id) != Open::Yes {
                empty(store, &key, use_id);
            }
            Ok(())
        }
        Ok(false) => Err(Refused::Answered),
        Err(e) => Err(Refused::Failed(e)),
    }
}
