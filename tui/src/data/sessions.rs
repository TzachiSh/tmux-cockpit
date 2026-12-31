//! The session list behind `cockpit-tui sessions`: one pane listing,
//! grouped into sessions and their windows. Pure parsing apart from `fetch`.
use super::State;
use std::time::{SystemTime, UNIX_EPOCH};

const US: char = '\u{1f}';

/// One pane per line. The name fields come last and are split with a limit, so
/// a separator inside a name cannot shift the fields before it. An agent is a
/// pane whose command's basename is in `@cockpit_agents_glob`, the test agent-state
/// uses (#840: `./claude` is `claude`):
/// a stale `@panestate` on a shell is not believed, nor one of a claude behind the agent in front,
/// but for a claude's question (`@cockpit_pstate`, #3009, #3036). `@panestate_since` (#225) is
/// the epoch second a pane entered needs-input, written by agent-state alone.
fn format() -> String {
    let agent = "#{?#{m/i:*|#{b:pane_current_command}|*,#{@cockpit_agents_glob}},1,0}";
    let msg = concat!("#{?#{@panestate_msg},", super::clean_option!("E:@cockpit_ask"), ",}");
    [
        "#{session_id}",
        "#{session_attached}",
        "#{?session_last_attached,#{session_last_attached},#{session_created}}",
        "#{window_index}",
        "#{window_active}",
        "#{window_id}",
        super::PANE_PID,
        agent,
        "#{E:@cockpit_pstate}",
        msg,
        // a separator in a hand-set value must not shift the name fields after it
        "#{s/\u{1f}//:#{@panestate_since}}",
        "#{?#{@cockpit_quiet},1,}",
        "#{E:@cockpit_since_pane}",
        "#{@cockpit_num}",
        "#{window_name}",
        "#{session_name}",
    ]
    .join(&US.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Win {
    pub idx: String,
    pub name: String,
    pub active: bool,
    /// It is in another session too, by a session group or a link, so tmux keeps it when this
    /// session is killed (#3050).
    pub kept: bool,
    pub agents: usize,
    /// Agent panes waiting for you.
    pub waiting: usize,
    /// Agent panes at work.
    pub running: usize,
    /// Of those, the ones whose turn is quiet.
    pub quiet: usize,
    /// The oldest known start of what still runs behind an agent's turn.
    pub began: Option<u64>,
    /// The worst agent state in the window; `Unknown` with `agents > 0` is idle.
    pub state: State,
    /// The worst pane's message, when it waits for you or failed.
    pub ask: String,
    /// The oldest `@panestate_since` of its waiting agent panes (#225).
    pub since: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sess {
    pub id: String,
    pub name: String,
    /// Its number (#3287), 1 to 9. None when nine others had them all.
    pub num: Option<char>,
    pub attached: usize,
    /// Epoch seconds of the last attach, else of creation.
    pub last: u64,
    pub wins: Vec<Win>,
    /// The process of each pane that ends with the session ([`Win::kept`]'s do not), as
    /// [`PANE_PID`](super::PANE_PID) gives it, and whether tmux names the pane by an agent.
    pub panes: Vec<(String, bool)>,
}

/// #2978: the agents a kill of a session ends, off each pane's process tree, and its windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ends {
    pub agents: usize,
    /// Of those, the ones stopped behind the program in front, and the ones in the background.
    pub stopped: usize,
    pub background: usize,
    /// A pane's tree could not be read, so there may be more.
    pub unsure: bool,
    /// The windows that end, and the ones tmux keeps ([`Win::kept`], #3050).
    pub windows: usize,
    pub kept: usize,
}

impl Ends {
    /// The listing could not be read, so nothing was counted: a session listed has a window.
    pub fn unlisted(&self) -> bool {
        self.windows + self.kept == 0
    }
}

/// [`Ends`] of session `id`, off a fresh listing: [`Ends::unlisted`] without one. It forks tmux
/// and reads each tree, so no key loop and no refresh calls it.
pub fn ends(id: &str) -> Ends {
    let listed = fetch().ok().and_then(|v| v.into_iter().find(|s| s.id == id));
    listed.map(|s| ends_of(&s)).unwrap_or_default()
}

/// [`Ends`] of a session just listed.
pub fn ends_of(s: &Sess) -> Ends {
    let kept = s.wins.iter().filter(|w| w.kept).count();
    let mut e = Ends {
        windows: s.wins.len() - kept,
        kept,
        ..Ends::default()
    };
    let mut procs = None;
    for (pid, agent) in s.panes.iter().filter(|(pid, _)| pid != super::DEAD) {
        match super::behind(pid, *agent, &mut procs) {
            Ok(b) => {
                let stopped = b.others.iter().filter(|(_, stopped)| *stopped).count();
                e.agents += b.others.len() + usize::from(b.front.is_some() || *agent);
                e.stopped += stopped;
                e.background += b.others.len() - stopped;
            }
            Err(_) => {
                e.agents += usize::from(*agent);
                e.unsure = true;
            }
        }
    }
    e
}

impl Sess {
    pub fn agents(&self) -> usize {
        self.wins.iter().map(|w| w.agents).sum()
    }

    /// The worst agent state over every pane, `None` when there is no agent.
    pub fn state(&self) -> Option<State> {
        self.wins.iter().filter(|w| w.agents > 0).map(|w| w.state).min()
    }

    /// The sign of [`Sess::state`] and its color at `now`. None when there is no agent.
    pub fn sign(&self, th: &crate::theme::Theme, now: u64) -> Option<(&'static str, ratatui::style::Color)> {
        let state = self.state()?;
        let all: Vec<&Win> = self.wins.iter().filter(|w| w.agents > 0 && w.state == state).collect();
        Some(sign(&all, state, th, now))
    }

    /// Waiting for you, or failed: the band that sorts first.
    pub fn urgent(&self) -> bool {
        matches!(self.state(), Some(State::NeedsInput | State::Error))
    }

    /// When its longest-waiting pane entered needs-input; `None` when nothing waits
    /// or no waiting pane carries a stamp (one from before #225).
    pub fn since(&self) -> Option<u64> {
        if self.state() != Some(State::NeedsInput) {
            return None;
        }
        self.wins.iter().filter_map(|w| w.since).min()
    }

    /// Seconds its longest-waiting pane has waited. Wall clock: a stamp from the
    /// future (the clock went back) reads 0.
    pub fn wait(&self, now: u64) -> Option<u64> {
        self.since().map(|t| now.saturating_sub(t))
    }

    /// Seconds since last used.
    pub fn age(&self, now: u64) -> u64 {
        now.saturating_sub(self.last)
    }

    pub fn count(&self, s: State) -> usize {
        self.wins.iter().filter(|w| w.agents > 0 && w.state == s).count()
    }
}

/// The sign of the windows `all`, whose worst agent is in `state`: quiet when each running turn is.
pub fn sign(all: &[&Win], state: State, th: &crate::theme::Theme, now: u64) -> (&'static str, ratatui::style::Color) {
    let since = all.iter().filter_map(|w| w.began).min();
    th.sign(
        state,
        all.iter().all(|w| w.quiet == w.running),
        since.map(|t| now.saturating_sub(t)),
    )
}

/// `^[$][0-9]+$`: the only shape a session target takes on the action line.
pub fn is_sid(s: &str) -> bool {
    s.strip_prefix('$')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The sessions in the order tmux listed them. A line that does not split into
/// its fields is skipped, not guessed at. One whose session id breaks [`is_sid`] is dropped and
/// counted, in one line for the read ([`super::skipped_rows`], #2544).
pub fn parse(out: &str) -> Vec<Sess> {
    let (mut v, mut skipped): (Vec<Sess>, usize) = (vec![], 0);
    let rows: Vec<Vec<&str>> = out.lines().map(|l| l.splitn(16, US).collect()).collect();
    // each window, and a session it is in
    let mut homes = std::collections::HashMap::new();
    let mut shared = std::collections::HashSet::new();
    for f in rows.iter().filter(|f| f.len() == 16) {
        if *homes.entry(f[5]).or_insert(f[0]) != f[0] {
            shared.insert(f[5]);
        }
    }
    for f in &rows {
        let [
            id,
            att,
            last,
            widx,
            wact,
            wid,
            pid,
            agent,
            st,
            msg,
            since,
            quiet,
            began,
            num,
            wname,
            name,
        ] = f[..]
        else {
            continue;
        };
        let (Ok(att), Ok(last)) = (att.parse(), last.parse()) else {
            continue;
        };
        if !is_sid(id) {
            skipped += 1;
            continue;
        }
        let at = match v.iter().position(|s| s.id == id) {
            Some(i) => i,
            None => {
                v.push(Sess {
                    id: id.into(),
                    name: name.into(),
                    num: num.parse().ok(),
                    attached: att,
                    last,
                    wins: vec![],
                    panes: vec![],
                });
                v.len() - 1
            }
        };
        let s = &mut v[at];
        let kept = shared.contains(wid);
        if !kept {
            s.panes.push((pid.into(), agent == "1"));
        }
        let wi = match s.wins.iter().position(|w| w.idx == widx) {
            Some(i) => i,
            None => {
                s.wins.push(Win {
                    idx: widx.into(),
                    name: wname.into(),
                    active: wact == "1",
                    kept,
                    agents: 0,
                    waiting: 0,
                    running: 0,
                    quiet: 0,
                    began: None,
                    state: State::Unknown,
                    ask: String::new(),
                    since: None,
                });
                s.wins.len() - 1
            }
        };
        if agent != "1" && st != "needs-input" {
            continue;
        }
        let w = &mut s.wins[wi];
        let st: State = st.into();
        // the first pane of the worst state speaks for the window
        if w.agents == 0 || st < w.state {
            w.state = st;
            w.ask = if matches!(st, State::NeedsInput | State::Error) {
                msg.into()
            } else {
                String::new()
            };
        }
        w.agents += 1;
        w.waiting += usize::from(st == State::NeedsInput);
        w.running += usize::from(st == State::Running);
        w.quiet += usize::from(st == State::Running && quiet == "1");
        if let Some(t) = began.parse::<u64>().ok().filter(|_| st == State::Behind) {
            w.began = Some(w.began.map_or(t, |o| o.min(t)));
        }
        if st == State::NeedsInput
            && let Ok(t) = since.parse::<u64>()
        {
            w.since = Some(w.since.map_or(t, |o| o.min(t)));
        }
    }
    super::skipped_rows("sessions list-panes", skipped);
    v
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The sessions off the one pane listing ([`super::slot_listing`], #2718), which leaves out
/// cockpit's own pane, and reads a listing tmux's time limit cut again.
/// `Err` says why there is none ([`super::listing_why`]): no server, or a listing cut at each
/// read, is not "no sessions".
pub fn fetch() -> Result<Vec<Sess>, String> {
    super::slot_listing("sessions listing", &format(), US)
        .map(|rows| parse(&rows.join("\n")))
        .map_err(super::listing_why)
}

/// Waiting for you first (the longest wait first and the unstamped after
/// them, then failed), then the most recently used; the session this popup was
/// opened from goes last.
pub fn order(v: &mut [Sess], current: Option<&str>, now: u64) {
    let band = |s: &Sess| match s.state() {
        Some(State::NeedsInput) => 0,
        Some(State::Error) => 1,
        _ => 2,
    };
    // the earliest stamp is the longest wait; None sorts after every Some
    let wait = |s: &Sess| s.since().map_or((1, 0), |t| (0, t));
    v.sort_by_key(|s| (current == Some(s.id.as_str()), band(s), wait(s), s.age(now)));
}

/// The frozen order: the ids in the order of the first read. A refresh keeps
/// every session that is still there where it was, so the cursor keeps
/// its session, drops the ones that went, and puts new ones at the end.
/// `only` (the `--needs` view) takes no new ones.
pub fn freeze(ids: &[String], fresh: Vec<Sess>, only: bool) -> Vec<Sess> {
    let mut late = vec![];
    let mut at: Vec<Option<Sess>> = vec![None; ids.len()];
    for s in fresh {
        match ids.iter().position(|i| *i == s.id) {
            Some(k) => at[k] = Some(s),
            None if !only => late.push(s),
            None => {}
        }
    }
    at.into_iter().flatten().chain(late).collect()
}

/// The `--needs` set: sessions waiting or failed; when none is, every session
/// (`false` says so) rather than an empty popup.
pub fn needs(v: Vec<Sess>) -> (Vec<Sess>, bool) {
    if v.iter().any(Sess::urgent) {
        (v.into_iter().filter(Sess::urgent).collect(), true)
    } else {
        (v, false)
    }
}

/// A new session's name: tmux forbids `.` and `:`, reads a leading `-` as an
/// option, and an escape typed at the prompt must not become a byte of it. The
/// same rules as `clean()` in scripts/tm, which checks again before it acts:
/// each drops every character `pick::breaks_line` names (tm through
/// `plain_name`, the shell's copy of that rule), turns `.`, `:` and a space
/// into `_`, and strips a leading `-` (#1888).
pub fn clean_name(s: &str) -> String {
    let n: String = s
        .chars()
        .filter(|c| !crate::pick::breaks_line(*c))
        .map(|c| if matches!(c, '.' | ':' | ' ') { '_' } else { c })
        .collect();
    n.trim_start_matches('-').to_string()
}
