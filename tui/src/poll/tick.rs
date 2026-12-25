//! One tick of the poller (#174, #448, #2255): it reads every pane of this server in its Claude
//! config dir, binds a claude pane whose screen shows a job marker to that background job, and
//! keeps each pane's agent-view state in step. What the next tick needs stays in [`Tick`].

use super::{
    DEADLINE, E_ASK, E_CAP, E_CLAUDE, E_FAIL, E_IVAL, E_JSON, E_LATE, E_PANES, IVAL_RETRY, Jobs, interval_read, jobs, read_interval, said,
};
use crate::branch::semi_esc;
use crate::data::agentid::claude_cmd;
use crate::data::agents::{claude_agents, proc_root};
use crate::data::transcript::Notes;
use crate::data::{GLOB_FIELD, Reread, TmuxError, clean_option, pane_listing, runs_agent, tmux, tmux_set};
use crate::panestate::{self, State};
use std::collections::HashMap;
use std::io::ErrorKind;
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
/// `@cockpit_claude_pid`, the ids of the tasks that hold it, `@cockpit_bg_ids`, its transcript,
/// `@cockpit_transcript` (#1565), and its title. A newline left in a row splits it, and
/// [`pane_listing`] reads a split row as cut at each read (#2718), so the job's name and session,
/// the dir, the held ids and the transcript turn a newline, a tab and a `\037` into a space, in one
/// bracket class: tmux keeps an option's value as it was set, and an agent can set the last two.
/// tmux 3.8 cleans a command and a title (`clean_name` in tmux.c). The rest hold none:
/// [`GLOB_FIELD`] prints 1 or 0, the view mark is 1 (`panestate::view_part`), the foreground mark a
/// time (`panestate::own_part`), the job's id scrubbed (`scrub` in tui/src/poll.rs) and its state a
/// word (`Tick::apply`), @panestate a state word (`panestate::poll_call`), the slot a pid (`claim`
/// in tui/src/poll.rs), and the claude's mark `<digits>:<digits>`: its one writer,
/// tui/src/hook/session.rs:206, sets what `claude_of` (:43) gives, `agents::proc_mark`
/// (tui/src/data/agents.rs:231), which `start_of` makes only from a pid of digits (:195) and a
/// start time of digits (:205). `agents::mark_gone` (tui/src/data/agents.rs:218-220) already reads
/// a mark that is not `pid:start` as no news.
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
        clean_option!("@cockpit_bg_ids"),
        clean_option!("@cockpit_transcript"),
        "#{pane_title}",
    ]
    .join("\t")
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
    /// pane that runs no claude. A state whose claude is gone with no SessionEnd, on a pane that
    /// runs no agent, goes as the sweep's does ([`panestate::gone`], #2711). A pane held only by
    /// tasks that were each killed, as its transcript says, leaves running, and a held task of
    /// another status is kept for the log ([`panestate::held_ended`], #1565). The accounts'
    /// roots are read once per scan, and only for a pane with held ids.
    fn scan(&self) -> Result<Scan, Reread> {
        let rows = pane_listing("poll scan", &self.fmt, '\t')?;
        let mut s = Scan::default();
        let mut seen = false;
        let root = proc_root();
        let mut roots = None;
        for l in &rows {
            let f: Vec<&str> = l.splitn(16, '\t').collect();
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
                ids,
                transcript,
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
            if !r.pstate.is_empty()
                && let Some(c) = panestate::gone(&root, id, mark, glob, cmd)
            {
                tmux_set(&c.iter().map(String::as_str).collect::<Vec<_>>());
                r.pstate.clear();
            }
            if !r.pstate.is_empty() && !ids.is_empty() {
                let roots = roots.get_or_insert_with(|| crate::data::transcript::roots(&crate::data::accounts::listed()));
                if let Some(n) = crate::data::transcript::task_notes(roots, transcript, self.notes.get(transcript)) {
                    let (call, odd) = panestate::held_ended(id, ids, &n.tasks);
                    if let Some(c) = call {
                        tmux_set(&c.iter().map(String::as_str).collect::<Vec<_>>());
                    }
                    s.odd.extend(odd);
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
            Err(e) if e.kind() == ErrorKind::NotFound => Err(E_CLAUDE),
            Err(_) => Err(E_FAIL),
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
            asked &= self.state(st, p, Some(format!("{} needs you", b.name).as_str()));
        }
        let now = |id: &&String| !j.binds.iter().any(|b| b.pane == **id);
        for id in s.bound.iter().filter(now) {
            if let Some(r) = s.row(id) {
                self.unbind(r);
            }
        }
        let st = job_state(j.worst);
        for id in s.live.iter().filter(now) {
            asked &= self.state(st, id, Some(format!("{} needs you", j.wname).as_str()));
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

/// The session id of the last job marker on `screen`, a capture-pane -e: an OSC 8 link start
/// (`ESC ] 8 ; params ; cockpit-job:<id>`) whose id, 1 to 64 of `[A-Za-z0-9_-]` (lib/job.sh's
/// SID_RE), ends at any other byte or the end. lib/job.sh's job_mark writes it. The bare text
/// names nothing.
fn job_seen(screen: &str) -> Option<&str> {
    const TAG: &str = "cockpit-job:";
    let id_char = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'-';
    let mut end = screen.len();
    while let Some(at) = screen[..end].rfind(TAG) {
        end = at;
        let head = &screen.as_bytes()[..at];
        let link = head.iter().rposition(|&c| c == 0x1b).map(|e| &head[e..]);
        if link.is_some_and(|l| l.len() > 4 && l.starts_with(b"\x1b]8;") && l.ends_with(b";")) {
            let id = &screen[at + TAG.len()..];
            let n = id.bytes().take_while(|&c| id_char(c)).count();
            if (1..=64).contains(&n) {
                return Some(&id[..n]);
            }
        }
    }
    None
}

/// Whether `title` is claude's agent list, which shows no marker: "claude agents", or a title
/// ending " · claude agents", after a leading "✳ ", with control characters as blanks and blanks
/// run together.
fn list_title(title: &str) -> bool {
    let t: String = title
        .strip_prefix("✳ ")
        .unwrap_or(title)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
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
    use super::{RETRY, job_seen, job_state, list_title, pane_fmt, sig_news, unsaid};

    /// lib/job.sh's job_mark for `id`.
    fn mark(id: &str) -> String {
        format!("\x1b]8;;cockpit-job:{id}\x1b\\\u{b7}\x1b]8;;\x1b\\")
    }

    #[test]
    fn the_last_marker_on_a_screen_names_its_job() {
        assert_eq!(job_seen(&mark("a_1-Z")), Some("a_1-Z"));
        assert_eq!(job_seen(&format!("x {} y\n{} z", mark("one"), mark("two"))), Some("two"));
        assert_eq!(job_seen("\x1b]8;id=7:a;b;cockpit-job:s9 rest"), Some("s9"));
        assert_eq!(
            job_seen(&format!("{}\x1b]8;;cockpit-job:{}", mark("one"), "x".repeat(65))),
            Some("one")
        );
        assert_eq!(job_seen(&mark(&"x".repeat(64))).map(str::len), Some(64));
        assert_eq!(job_seen("\x1b]8;;cockpit-job:a.b"), Some("a"));
    }

    #[test]
    fn bare_text_or_a_broken_link_names_no_job() {
        for screen in [
            "cockpit-job:abc",
            ";cockpit-job:abc",
            "\x1b]8;cockpit-job:abc",
            "\x1b]8;;cockpit-job:",
            "\x1b]8;\x1b;cockpit-job:abc",
            "\x1b]9;;cockpit-job:abc",
            "\x1b]8;;xcockpit-job:abc",
            "",
        ] {
            assert_eq!(job_seen(screen), None, "{screen:?}");
        }
        assert_eq!(job_seen(&format!("\x1b]8;;cockpit-job:{}", "x".repeat(65))), None);
    }

    #[test]
    fn a_claude_state_maps_to_the_pane_state() {
        let rows = [
            ("blocked", "needs-input"),
            ("failed", "error"),
            ("working", "running"),
            ("done", "done"),
            ("idle", "off"),
            ("", "off"),
        ];
        for (s, want) in rows {
            assert_eq!(job_state(s).word(), want, "{s:?}");
        }
    }

    #[test]
    fn the_agent_list_title_is_known_through_its_prefix_and_blanks() {
        for t in [
            "claude agents",
            "✳ claude agents",
            "  claude\tagents ",
            "repo · claude agents",
            "a b\x07· claude  agents",
        ] {
            assert!(list_title(t), "{t:?}");
        }
        for t in [
            "claude",
            "claude agents x",
            "repo- claude agents",
            "✳claude agents",
            "claude\u{a0}agents",
        ] {
            assert!(!list_title(t), "{t:?}");
        }
    }

    #[test]
    fn a_marker_is_news_when_its_pane_is_new_or_it_names_another_job() {
        let v = |s: &[(&str, &str)]| s.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let last = v(&[("%1", "a"), ("%2", "")]);
        assert!(!sig_news(&v(&[("%1", "a"), ("%2", "")]), &last));
        assert!(!sig_news(&v(&[("%1", "")]), &last));
        assert!(sig_news(&v(&[("%1", "b")]), &last));
        assert!(sig_news(&v(&[("%2", "c")]), &last));
        assert!(sig_news(&v(&[("%3", "")]), &last));
        assert!(!sig_news(&[], &last));
    }

    /// #1565: a held task's odd status is logged on the tick that first gives it, and again only
    /// after a tick without it.
    #[test]
    fn an_odd_held_status_is_logged_once() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(unsaid(&l(&["a", "b"]), &l(&["a"])), [&"b".to_string()]);
        assert!(unsaid(&l(&["a"]), &l(&["a", "b"])).is_empty());
        assert_eq!(unsaid(&l(&["a"]), &[]), [&"a".to_string()]);
    }

    #[test]
    fn the_scan_reads_sixteen_fields_the_claude_mark_the_held_ids_and_the_title_last() {
        // a tab inside a field is in its strip's class, followed by no #
        let f = pane_fmt("@cockpit_poll_pid_7");
        assert_eq!(f.split("\t#").count(), 16);
        assert_eq!(f.split("\t#").nth(10), Some("{@cockpit_poll_pid_7}"));
        assert_eq!(f.split("\t#").nth(12), Some("{@cockpit_claude_pid}"));
        assert!(f.split("\t#").nth(13).is_some_and(|s| s.contains("{@cockpit_bg_ids}")), "{f}");
        assert!(f.split("\t#").nth(14).is_some_and(|s| s.contains("{@cockpit_transcript}")), "{f}");
        assert!(f.ends_with("\t#{pane_title}"));
    }

    /// The rescans' waits, which no row reads: a row sees only how many scans a tick made.
    #[test]
    fn the_rescans_wait_50_50_100_200_400_ms() {
        assert_eq!(RETRY, [50, 50, 100, 200, 400]);
    }
}
