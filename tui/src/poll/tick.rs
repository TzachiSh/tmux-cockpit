//! One tick of the poller (#174, #448, #2255): it reads every pane of this server in its Claude
//! config dir, binds a claude pane whose screen shows a job marker to that background job, and
//! keeps each pane's agent-view state in step. What the next tick needs stays in [`Tick`].

use super::{DEADLINE, E_ASK, E_CAP, E_IVAL, E_LATE, E_PANES, IVAL_RETRY, Jobs, interval_read, jobs, read_interval, said};
use crate::branch::semi_esc;
use crate::data::agentid::claude_cmd;
use crate::data::agents::{E_FAIL, E_JSON, claude_agents, unrun};
use crate::data::transcript::{Notes, Steps};
use crate::data::{GLOB_FIELD, PANE_PID, Reread, TmuxError, WAITS_FOR_YOU, clean_option, pane_listing, runs_agent, tmux, tmux_set};
use crate::panestate::{self, State};
use std::collections::HashMap;
use std::time::Duration;

/// The waits, in ms, before each rescan while a claude pane may be redrawing its screen: a pane
/// with no marker whose title moved, or that holds a job, is read again, 0.8 s at most. A signal
/// does not cut them short: the tick ends whole, and the release follows it.
const RETRY: [u64; 5] = [50, 50, 100, 200, 400];

/// What display-message prints after each pane's capture in the one tmux call that reads them.
const US: &str = "\x1f";

/// The scan's fields for [`pane_listing`], tab-separated, the title last: the pane, its command,
/// whether @cockpit_agents_glob names it, its view mark, its foreground mark, its job's id, name,
/// state and session, @panestate, the poller slot `slot`, the pane's dir, its claude's mark,
/// `@cockpit_claude_pid`, what still runs behind its turn, `@cockpit_behind`, 1 when that claude named the pane (#3064), its transcript,
/// `@cockpit_transcript` (#1565), its turn's times, since when it is quiet, and its title. A newline left in a row splits it, and
/// [`pane_listing`] reads a split row as cut at each read (#2718), so the job's name and session,
/// the dir, that record and the transcript turn a newline, a tab and a `\037` into a space, in one
/// bracket class: tmux keeps an option's value as it was set, and an agent can set the last two.
/// tmux 3.8 cleans a command and a title (`clean_name` in tmux.c). The rest hold none:
/// [`GLOB_FIELD`] prints 1 or 0, the view mark is 1 (`panestate::view_part`), the foreground mark a
/// time (`panestate::own_part`), the job's id [`spaced`](crate::pick::spaced) and its state a
/// word (`Tick::apply`), @panestate a state word (`panestate::poll_call`), the slot a pid (`claim`
/// in tui/src/poll.rs), and the claude's mark `<digits>:<digits>`, with
/// `sandbox:` before it for one in a sandbox: its one writer, tui/src/hook/session.rs, sets what
/// `agents::hook_mark` gives. `agents::claude_ended` reads any other mark as no news.
fn pane_fmt(slot: &str) -> String {
    let owner = format!("#{{{slot}}}");
    [
        "#{pane_id}",
        // raw: tmux 3.8 cleans it (names.c:169-172, clean_name in tmux.c:303), cockpit.tmux:25 needs 3.8
        "#{pane_current_command}",
        GLOB_FIELD,
        "#{@cockpit_agentview}",
        "#{@cockpit_fg}",
        "#{@cockpit_job}",
        clean_option!("@cockpit_job_name"),
        "#{@cockpit_job_state}",
        clean_option!("@cockpit_job_session"),
        "#{@panestate}",
        &owner,
        clean_option!("@cockpit_cfg"),
        "#{@cockpit_claude_pid}",
        "#{@cockpit_agent_cmd}",
        PANE_PID,
        "#{pid}",
        clean_option!("@cockpit_behind"),
        crate::name::ITS,
        clean_option!("@cockpit_transcript"),
        clean_option!("@cockpit_turn"),
        "#{@cockpit_quiet}",
        "#{pane_title}",
    ]
    .join("\t")
}

/// The second of the last thing a running turn did, `turn` its times, once that is
/// [`QUIET_AFTER`](crate::behind::QUIET_AFTER) ago at `now`: the newest step in its transcript, or in one of its
/// subagents', whose files are looked at only while the lead's own is still. None before that, and for a pane with no
/// transcript to go by.
fn quiet_since(roots: &[std::path::PathBuf], transcript: &str, turn: &str, now: u64, steps: &mut Steps) -> Option<u64> {
    // a start that no hook saw leaves the transcript alone to go by
    let start = crate::behind::turn(turn).map_or(0, |t| t.0);
    let old = |t: u64| now.saturating_sub(t) >= crate::behind::QUIET_AFTER;
    // most turns end before this, so their transcripts are not read here
    if !old(start) {
        return None;
    }
    let last = start.max(crate::data::transcript::stepped(roots, transcript, steps)?);
    if !old(last) {
        return None;
    }
    let agents = crate::data::subagents::stepped(roots, transcript, steps).unwrap_or(0);
    Some(last.max(agents)).filter(|t| old(*t))
}

/// One pane of this poller's dir, as the scan read it.
#[derive(Default)]
struct Row {
    id: String,
    job: String,
    jname: String,
    jstate: String,
    jsess: String,
    pstate: String,
    fg: String,
    marked: bool,
    title: String,
}

/// What one scan found.
#[derive(Default)]
struct Scan {
    /// The slot's pid, as every pane reads it, and whether any pane is this dir's.
    own: String,
    mine: bool,
    rows: Vec<Row>,
    /// The claude panes, by their index in rows.
    cl: Vec<usize>,
    /// The panes with a view mark, the bound panes whose marker holds, and the panes read again.
    live: Vec<String>,
    bound: Vec<String>,
    pend: Vec<String>,
    /// [`jobs`]'s panes: a line of pane TAB marker's session id for each pane that shows one.
    cand: String,
    /// Each claude pane and its marker's session id, empty for none, and each one's title.
    sig: Vec<(String, String)>,
    nt: HashMap<String, String>,
    /// The lines [`panestate::held_ended`] gave for held tasks of a status ending no hold (#1565).
    odd: Vec<String>,
    /// Each transcript read for a pane with held ids, by its `@cockpit_transcript` (#1565).
    notes: HashMap<String, Notes>,
    /// A pane holds a mark or a job, so a read error is said. The screens could not be read.
    serious: bool,
    skip: bool,
}

impl Scan {
    fn row(&self, id: &str) -> Option<&Row> {
        self.rows.iter().find(|r| r.id == id)
    }
}

/// The tick's state between ticks, and what it needs to read the panes.
pub(super) struct Tick {
    fmt: String,
    /// CLAUDE_CONFIG_DIR, empty for the default, and whether this is a dir poller.
    mydir: String,
    keyed: bool,
    /// The read error this tick wrote to @cockpit_poll_err, at first the one taken on.
    pub(super) lasterr: String,
    /// A tick ran: lasterr is a tick's.
    pub(super) ticked: bool,
    /// The last good scan's [`Scan::serious`]: a list-panes with no answer is said only then.
    serious: bool,
    /// The last read's [`Scan::sig`], the titles of the last scan and the ticks in a row with no
    /// pane of this dir: a dir poller leaves at 3.
    lastsig: Vec<(String, String)>,
    lt: HashMap<String, String>,
    idle: u32,
    /// The last scan's [`Scan::odd`]: a line is logged on the first tick that gives it (#1565).
    lastodd: Vec<String>,
    /// The last scan's [`Scan::notes`]: a transcript unchanged since is not read again (#1565).
    notes: HashMap<String, Notes>,
    /// The newest step of each transcript that a scan asked for.
    steps: std::cell::RefCell<Steps>,
}

impl Tick {
    pub(super) fn new(slot: &str, mydir: String, keyed: bool, takeon: String) -> Tick {
        Tick {
            fmt: pane_fmt(slot),
            mydir,
            keyed,
            lasterr: takeon,
            ticked: false,
            serious: false,
            lastsig: Vec::new(),
            lt: HashMap::new(),
            idle: 0,
            lastodd: Vec::new(),
            notes: HashMap::new(),
            steps: Default::default(),
        }
    }

    /// One tick for the poller `me`, or "once" for --once, which owns no slot: the wait to the
    /// next tick and whether the timed save is due, or None when the poller is to stop:
    /// @cockpit_bg_poll says off, tmux gave no panes ([`Tick::panes`]), the slot is another's, or a
    /// dir poller saw no pane of its dir three ticks in a row. A list-panes with no answer ends the
    /// tick only. Its first read is the [`super::INTERVAL`] read, so the tick's one rule for
    /// @cockpit_poll_err covers it ([`Tick::err`]): one with no answer in TMUX_WAIT writes
    /// [`E_IVAL`] and ends the tick, with the wait [`IVAL_RETRY`] and no timed save, and a later
    /// good tick takes it back, as any read error (#2377). One that tmux refuses ends the poller, as
    /// a refused list-panes does: its server is going, and a start that follows says E_IVAL. The
    /// release takes back an E_IVAL an earlier tick left, as it does every read error. The timed
    /// save is the default poller's alone, as a dir poller comes and goes.
    pub(super) fn run(&mut self, me: &str) -> Option<(Duration, bool)> {
        self.ticked = true;
        let next = match interval_read() {
            Ok(r) => match read_interval(&r, !self.keyed) {
                (Some(secs), due) => (Duration::from_secs(secs), due),
                (None, _) => return None,
            },
            Err(e) => {
                said(format_args!("cannot read the interval: {e}"));
                return match e {
                    TmuxError::NoAnswer => {
                        self.err(E_IVAL);
                        Some((IVAL_RETRY, false))
                    }
                    TmuxError::Failed(_) | TmuxError::Unreachable => None,
                };
            }
        };
        let mut s = match self.panes() {
            Ok(s) => s,
            Err(goes_on) => return goes_on.then_some(next),
        };
        if me != "once" && s.own != me {
            return None;
        }
        if self.keyed && !s.mine {
            self.idle += 1;
            return (self.idle < 3).then_some(next);
        }
        self.idle = 0;
        for ms in RETRY {
            if s.pend.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(ms));
            s = match self.panes() {
                Ok(again) => again,
                Err(goes_on) => return goes_on.then_some(next),
            };
        }
        if !s.serious {
            self.err("");
        }
        if s.skip {
            if s.serious {
                self.err(E_CAP);
            }
            return Some(next);
        }
        self.lt = std::mem::take(&mut s.nt);
        for k in s.pend.iter().filter(|k| !s.bound.contains(*k)) {
            if let Some(r) = s.row(k)
                && !r.job.is_empty()
            {
                self.unbind(r);
            }
        }
        if let Some(j) = self.read(&s) {
            self.apply(&s, &j);
        }
        Some(next)
    }

    /// [`Tick::scan`], or what [`Tick::run`] returns when tmux gave no panes, after it says why on
    /// stderr. A list-panes with no answer in TMUX_WAIT (data.rs, #2372), or one tmux's format time
    /// limit cut at each of [`pane_listing`]'s reads (#2700), ends the tick only: the poller keeps its
    /// slot and wake and lists again at its next tick or poke. It writes E_LATE ([`Tick::err`])
    /// while the last good scan was serious, as for any read error (#2272). Any other failure
    /// ([`TmuxError::Failed`], [`TmuxError::Unreachable`]) or a listing of none ends the poller
    /// with E_PANES, which outlives it: its release leaves E_PANES (#2356).
    fn panes(&mut self) -> Result<Scan, bool> {
        match self.scan() {
            Ok(mut s) => {
                self.serious = s.serious;
                for l in unsaid(&s.odd, &self.lastodd) {
                    crate::data::log(&format!("poll: {l}"));
                }
                self.lastodd = s.odd.clone();
                self.notes = std::mem::take(&mut s.notes);
                self.steps.get_mut().next();
                Ok(s)
            }
            Err(e) => {
                let (why, late) = match e {
                    Reread::Tmux(e) => (e.to_string(), matches!(e, TmuxError::NoAnswer)),
                    Reread::Cut(why) => (why, true),
                    Reread::Bad(why) => (why, false),
                };
                said(format_args!("cannot list the panes: {why}"));
                if late {
                    if self.serious {
                        self.err(E_LATE);
                    }
                    Err(true)
                } else {
                    self.err(E_PANES);
                    Err(false)
                }
            }
        }
    }

    /// The panes of this dir, or why tmux gave none: its words, that it cut the listing at each
    /// read, or that it listed none, off [`pane_listing`], which reads a listing tmux cut again
    /// (#2700, #2718). Only a listing whole in every row is acted on. A
    /// view mark or a foreground mark on a pane that runs no agent goes, and so does a job on a
    /// pane that runs no claude. A running turn is marked quiet, or no longer ([`quiet_since`]). A state or an agent's name whose claude is gone with no SessionEnd, whatever
    /// runs in the pane, goes as the sweep's does ([`panestate::gone`], #2711). A task behind an ended
    /// turn that was killed, as its transcript says, leaves the pane's record, and a held task of
    /// another status is kept for the log ([`panestate::held_ended`], #1565), as is why auto mode did
    /// not start after such an end ([`panestate::end_held`]). The accounts'
    /// roots are read once per scan, and only for a pane that runs a turn or has a task behind one.
    fn scan(&self) -> Result<Scan, Reread> {
        let rows = pane_listing("poll scan", &self.fmt, '\t')?;
        let mut s = Scan::default();
        let mut seen = false;
        let mut roots = None;
        for l in &rows {
            let f: Vec<&str> = l.splitn(22, '\t').collect();
            let [
                id,
                cmd,
                glob,
                view,
                fg,
                job,
                jname,
                jstate,
                jsess,
                pstate,
                owner,
                cfg,
                mark,
                stored,
                pane_pid,
                server,
                behind,
                named,
                transcript,
                turn,
                quiet,
                title,
            ] = f[..]
            else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            seen = true;
            s.own = owner.to_string();
            if cfg != self.mydir {
                continue;
            }
            s.mine = true;
            let agent = runs_agent(glob, cmd);
            let mut r = Row {
                id: id.into(),
                job: job.into(),
                jname: jname.into(),
                jstate: jstate.into(),
                jsess: jsess.into(),
                pstate: pstate.into(),
                fg: fg.into(),
                marked: view == "1",
                title: title.into(),
            };
            if r.marked && !agent {
                tmux_set(&["set-option", "-pu", "-t", id, "@cockpit_agentview"]);
                r.marked = false;
            }
            if !r.fg.is_empty() && !agent {
                tmux_set(&["set-option", "-pu", "-t", id, "@cockpit_fg"]);
                r.fg.clear();
            }
            if !(r.pstate.is_empty() && named != "1")
                && let Some(c) = panestate::gone(id, [pane_pid, server, mark, stored])
            {
                // tried once: after a failure no writer hears of this end, and the messages stay stored
                let _ = crate::msg::crashed(id);
                panestate::end_gone(&c);
                crate::name::window_looks(id);
                r.pstate.clear();
            }
            if r.pstate == State::Running.word() {
                let roots = roots.get_or_insert_with(|| crate::data::transcript::roots(&crate::data::accounts::listed()));
                // the transcript is the claude's that the hooks named: a job, the agent view or another agent has none here
                let since = (agent && !mark.is_empty() && r.job.is_empty() && !r.marked)
                    .then(|| quiet_since(roots, transcript, turn, crate::data::sessions::now(), &mut self.steps.borrow_mut()))
                    .flatten();
                if quiet != since.map_or(String::new(), |t| t.to_string()) {
                    panestate::quiet(id, since);
                }
            }
            if r.pstate == "behind" {
                let roots = roots.get_or_insert_with(|| crate::data::transcript::roots(&crate::data::accounts::listed()));
                if let Some(n) = crate::data::transcript::task_notes(roots, transcript, self.notes.get(transcript)) {
                    let (call, odd) = panestate::held_ended(id, behind, &n.tasks);
                    s.odd.extend(odd);
                    s.odd.extend(call.and_then(|c| panestate::end_held(id, &c).err()));
                    s.notes.insert(transcript.to_string(), n);
                }
            }
            if r.marked {
                s.live.push(r.id.clone());
                s.serious = true;
            }
            let kept = agent && claude_cmd(cmd);
            if kept {
                s.cl.push(s.rows.len());
            }
            if !r.job.is_empty() && !kept {
                self.unbind(&r);
                (r.job, r.jname, r.jstate, r.jsess) = Default::default();
            }
            s.rows.push(r);
        }
        if !seen {
            return Err(Reread::Bad("tmux listed no pane".into()));
        }
        self.bind(&mut s);
        Ok(s)
    }

    /// Reads each claude pane's screen for a marker, in one tmux call. A pane with no marker and no
    /// foreground mark whose title is no agent list goes to pend while it holds a job or its title
    /// moved: its screen may be mid-redraw. A job whose pane shows no marker and is not read again
    /// goes. When the call fails, skip, and serious if any of these panes holds a job.
    fn bind(&self, s: &mut Scan) {
        if s.cl.is_empty() {
            return;
        }
        let mut args = Vec::new();
        for &i in &s.cl {
            args.extend(["capture-pane", "-p", "-e", "-t", s.rows[i].id.as_str()]);
            args.extend([";", "display-message", "-p", US, ";"]);
        }
        args.pop();
        let Some(caps) = tmux(&args) else {
            s.skip = true;
            s.serious |= s.cl.iter().any(|&i| !s.rows[i].job.is_empty());
            return;
        };
        let mut caps = caps.split(US);
        for &i in &s.cl {
            let r = &s.rows[i];
            let sid = job_seen(caps.next().unwrap_or("")).unwrap_or("");
            s.nt.insert(r.id.clone(), r.title.clone());
            if sid.is_empty()
                && r.fg.is_empty()
                && !list_title(&r.title)
                && (!r.job.is_empty() || self.lt.get(&r.id).map_or("", String::as_str) != r.title)
            {
                s.pend.push(r.id.clone());
            }
            s.sig.push((r.id.clone(), sid.to_string()));
            if !sid.is_empty() {
                s.cand.push_str(&format!("{}\t{sid}\n", r.id));
                if !r.job.is_empty() {
                    s.bound.push(r.id.clone());
                    s.serious = true;
                }
            } else if !r.job.is_empty() && !s.pend.contains(&r.id) {
                self.unbind(r);
            }
        }
    }

    /// The jobs, from claude agents --json --all, when a pane is serious or a marker is new since the
    /// last read. A read that fails writes its error while serious.
    fn read(&mut self, s: &Scan) -> Option<Jobs> {
        if !s.serious {
            let news = sig_news(&s.sig, &self.lastsig);
            self.lastsig = s.sig.clone();
            if !news {
                return None;
            }
        }
        let got = match claude_agents(true, DEADLINE) {
            Err(e) => Err(unrun(&e)),
            Ok(a) => match a.out.filter(|_| a.ok) {
                Some(json) => jobs(&json, &s.cand).ok_or(E_JSON),
                None => Err(E_FAIL),
            },
        };
        match got {
            Ok(j) => Some(j),
            Err(why) => {
                if s.serious {
                    self.err(why);
                }
                None
            }
        }
    }

    /// A good read: each pane binds its job, a bound pane that binds none now unbinds, and each
    /// marked pane that binds none takes the worst job's state. Then the read error, decided once
    /// for the whole apply by the poller's one rule ([`Tick::err`]): E_ASK when a pane's ask read
    /// failed, else none. Set and taken back in the same tick, a held E_ASK would be said again at
    /// each tick (#2112).
    fn apply(&mut self, s: &Scan, j: &Jobs) {
        self.lastsig = s.sig.clone();
        let mut asked = true;
        for b in &j.binds {
            let st = job_state(&b.state);
            let p = b.pane.as_str();
            if s.row(p)
                .is_none_or(|r| r.job != b.id || r.jname != b.name || r.jstate != st.word() || r.jsess != b.sid)
            {
                let name = semi_esc(b.name.clone());
                let mut a = vec!["set-option", "-p", "-t", p, "@cockpit_job", b.id.as_str(), ";"];
                a.extend(["set-option", "-p", "-t", p, "@cockpit_job_name", name.as_str(), ";"]);
                a.extend(["set-option", "-p", "-t", p, "@cockpit_job_state", st.word(), ";"]);
                if b.sid.is_empty() {
                    a.extend(["set-option", "-pu", "-t", p, "@cockpit_job_session", ";"]);
                } else {
                    a.extend(["set-option", "-p", "-t", p, "@cockpit_job_session", b.sid.as_str(), ";"]);
                }
                a.extend(["set-option", "-pu", "-t", p, "@cockpit_fg"]);
                tmux_set(&a);
            }
            asked &= self.state(st, p, Some(format!("{} is {WAITS_FOR_YOU}", b.name).as_str()));
        }
        let now = |id: &&String| !j.binds.iter().any(|b| b.pane == **id);
        for id in s.bound.iter().filter(now) {
            if let Some(r) = s.row(id) {
                self.unbind(r);
            }
        }
        let st = job_state(j.worst);
        for id in s.live.iter().filter(now) {
            asked &= self.state(st, id, Some(format!("{} is {WAITS_FOR_YOU}", j.wname).as_str()));
        }
        self.err(if asked { "" } else { E_ASK });
    }

    /// Drops the pane's job. Its state goes off too when the job set it: no view mark, no
    /// foreground mark, and @panestate (off when unset) is the job's state.
    fn unbind(&self, r: &Row) {
        let p = r.id.as_str();
        let mut a = Vec::new();
        for o in ["@cockpit_job_name", "@cockpit_job_state", "@cockpit_job_session", "@cockpit_job"] {
            a.extend(["set-option", "-pu", "-t", p, o, ";"]);
        }
        a.pop();
        tmux_set(&a);
        if r.marked || !r.fg.is_empty() {
            return;
        }
        let pstate = if r.pstate.is_empty() { "off" } else { r.pstate.as_str() };
        if !r.jstate.is_empty() && pstate == r.jstate {
            panestate::write(p, State::Off);
        }
    }

    /// The pane's state and, for needs-input, its ask, written in process ([`panestate::poll`]).
    /// false when the read of the ask failed, which is said on stderr here and in E_ASK by
    /// [`Tick::apply`], once for the tick.
    fn state(&self, st: State, pane: &str, ask: Option<&str>) -> bool {
        match panestate::poll(pane, st, ask) {
            Ok(()) => true,
            Err(e) => {
                said(format_args!("cannot read the ask of {pane}: {e}"));
                false
            }
        }
    }

    /// @cockpit_poll_err for a read, by the poller's one rule ([`super::err`]): `why`, or "" when
    /// the read was good.
    fn err(&mut self, why: &str) {
        super::err(why, &self.lasterr);
        self.lasterr = why.to_string();
    }
}

/// The lines of `odd` that `last`, the tick before's, did not hold: a held task's odd status is
/// logged once, not at each tick while the pane stays held (#1565).
fn unsaid<'a>(odd: &'a [String], last: &[String]) -> Vec<&'a String> {
    odd.iter().filter(|l| !last.contains(l)).collect()
}

/// claude's job state as the pane's state.
fn job_state(s: &str) -> State {
    match s {
        "blocked" => State::NeedsInput,
        "failed" => State::Error,
        "working" => State::Running,
        "done" => State::Done,
        _ => State::Off,
    }
}

/// The job marker's link (#2255), before its session id.
const TAG: &str = "cockpit-job:";

/// The bytes at the start of `s` that a marker's session id can hold, `[A-Za-z0-9_-]`, when there are
/// 1 to 64 of them: it goes into a terminal and a path.
fn job_id(s: &str) -> Option<&str> {
    let id_char = |c: &u8| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-';
    let n = s.bytes().take_while(id_char).count();
    (1..=64).contains(&n).then(|| &s[..n])
}

/// The marker a background worker's status line prints for its session `id`, or none for an id that
/// is not [`job_id`] whole: an OSC 8 link on one `·`. ST (ESC \) ends each sequence, as the OSC 8 spec
/// asks (<https://gist.github.com/egmontkob/eb114294efbcd5adb1944c9f3cb5feda>, "The escape sequence").
pub(crate) fn job_mark(id: &str) -> Option<String> {
    (job_id(id)? == id).then(|| format!("\x1b]8;;{TAG}{id}\x1b\\·\x1b]8;;\x1b\\"))
}

/// The session id of the last job marker ([`job_mark`]) on `screen`, a capture-pane -e: an OSC 8 link
/// start (`ESC ] 8 ; params ; cockpit-job:<id>`) whose id ([`job_id`]) ends at any other byte or the
/// end. The bare text names nothing.
fn job_seen(screen: &str) -> Option<&str> {
    let mut end = screen.len();
    while let Some(at) = screen[..end].rfind(TAG) {
        end = at;
        let head = &screen.as_bytes()[..at];
        let link = head.iter().rposition(|&c| c == 0x1b).map(|e| &head[e..]);
        if link.is_some_and(|l| l.len() > 4 && l.starts_with(b"\x1b]8;") && l.ends_with(b";"))
            && let Some(id) = job_id(&screen[at + TAG.len()..])
        {
            return Some(id);
        }
    }
    None
}

/// Whether `title` is claude's agent list, which shows no marker: "claude agents", or a title
/// ending " · claude agents", after a leading "✳ ", with control characters as blanks and blanks
/// run together.
fn list_title(title: &str) -> bool {
    let t = crate::pick::spaced(title.strip_prefix("✳ ").unwrap_or(title));
    let words = t.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    words == "claude agents" || words.ends_with(" · claude agents")
}

/// Whether a marker in `sig` is new since `last`: a pane not there, or one that shows another
/// marker now. A pane whose marker went is no news.
fn sig_news(sig: &[(String, String)], last: &[(String, String)]) -> bool {
    sig.iter()
        .any(|p| !last.contains(p) && (!p.1.is_empty() || !last.iter().any(|(id, _)| *id == p.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Claude Code adds rows with no time while a command runs, and the row of a message it queues: neither ends a quiet
    /// turn (seen with 2.1.358). A row of the turn does.
    #[test]
    fn a_turn_stays_quiet_while_only_records_are_written() {
        let dir = std::env::temp_dir().join(format!("cockpit-quiet-{}", std::process::id()));
        let t = dir.join("projects/-p/s.jsonl");
        std::fs::create_dir_all(t.parent().unwrap()).unwrap();
        let row = |ty: &str, ts: &str| format!("{{\"type\":\"{ty}\"{ts}}}\n");
        let at = |m: u32| format!(",\"timestamp\":\"2026-12-31T08:{m:02}:00.000Z\"");
        let quiet = |rows: &str, now: u64| {
            std::fs::write(&t, rows).unwrap();
            quiet_since(
                std::slice::from_ref(&dir),
                t.to_str().unwrap(),
                "1798704000 -",
                now,
                &mut Steps::default(),
            )
        };
        // 08:01:00, and 08:14:00
        let (began, now) = (1_798_704_060, 1_798_704_840);
        let mut rows = row("user", &at(0)) + &row("assistant", &at(1)) + &row("mode", "") + &row("last-prompt", "");
        assert_eq!(quiet(&rows, now), Some(began));
        rows += &row("queue-operation", &at(13));
        assert_eq!(quiet(&rows, now), Some(began));
        rows += &row("user", &at(13));
        assert_eq!(quiet(&rows, now), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
