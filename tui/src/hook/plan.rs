//! What a verb writes ([`Op`]), and what the status line keeps for the pane's account ([`note`]): no IO and no
//! clock. [`super::apply`] makes the writes, in the hook's folders of the state folder. The sub
//! verbs' writes come from the subagent-log plugin ([`super::plugins`]).

use crate::data::accounts::due::Due;

/// A folder of the hook's own, in the state folder's `tmux-cockpit/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    /// `subs/`: the subagent log and its `.live` files ([`super::subs`]).
    Subs,
    /// `writes/`: each session's list of the files its Edit and Write calls named (#1658).
    /// `scripts/lib/writes.sh` appends to it, and `sub-end` drops it.
    Writes,
    /// `accounts/`: each listed account's newest status-line reading (#1603), which the status line
    /// replaces whole. Nothing sweeps it: it holds one small file per account.
    Accounts,
    /// `trace/`: a line for each dispatched call `@cockpit_trace` asks for, in `<session_id>.jsonl`
    /// ([`super::trace`], #2119). A file past its [`Dir::cap`] moves to `.1`, and `sub-end` sweeps
    /// both.
    Trace,
    /// `review/`: review-gate's rewake count and concession for each pane, named by
    /// [`super::review::key`], and tmux-review's sessions. `cockpit-tui concede` writes the
    /// concession (#52, #2112). Nothing sweeps it.
    Review,
    /// `msg/`: cockpit-msg's inboxes (crate::msg), where the session plugin links the inbox of a
    /// /clear's new session to the old one's, `<new hex>.prev` holding the old id (#2676).
    /// [`Op::Mail`] sweeps it.
    Msg,
    /// `used/`: the skills and MCP servers each session used ([`super::plugins::used`], #3238).
    Used,
}

impl Dir {
    /// Each folder, in the order the board looks for one the store refuses (#1921).
    pub const ALL: [Dir; 7] = [Dir::Subs, Dir::Writes, Dir::Accounts, Dir::Trace, Dir::Review, Dir::Msg, Dir::Used];

    /// The folder's name in `tmux-cockpit/`.
    pub fn name(self) -> &'static str {
        match self {
            Dir::Subs => super::subs::DIR,
            Dir::Writes => "writes",
            Dir::Accounts => crate::data::accounts::DIR,
            Dir::Trace => super::trace::DIR,
            Dir::Review => "review",
            Dir::Msg => "msg",
            Dir::Used => "used",
        }
    }

    /// The size past which a file of this folder moves to its name with `.1` added, by tui.log's
    /// rotation ([`crate::data::roll`], one generation kept): `trace/`'s alone, at
    /// [`crate::data::LOG_CAP`] (#2119).
    pub fn cap(self) -> Option<u64> {
        match self {
            Dir::Trace => Some(crate::data::LOG_CAP),
            Dir::Subs | Dir::Writes | Dir::Accounts | Dir::Review | Dir::Msg | Dir::Used => None,
        }
    }

    /// Whether `sub-end`'s sweep takes a file of this name. In `subs/` only the hook's own,
    /// `*.log`, `*.live` and a temp's `.*.live.*`. In `writes/` and `used/` every one: a list is named
    /// by its session id alone. In `trace/` a session's file and the one its cap moved,
    /// `*.jsonl` and `*.jsonl.1` (#2119). In `accounts/`, `review/` and `msg/` none.
    pub fn swept(self, name: &[u8]) -> bool {
        match self {
            Dir::Subs => {
                name.ends_with(b".log")
                    || name.ends_with(b".live")
                    || name.strip_prefix(b".").is_some_and(|r| r.windows(6).any(|w| w == b".live."))
            }
            Dir::Writes | Dir::Used => true,
            Dir::Trace => name.ends_with(b".jsonl") || name.ends_with(b".jsonl.1"),
            Dir::Accounts | Dir::Review | Dir::Msg => false,
        }
    }
}

/// One write in one of the hook's folders. A name is a plain session id, with a suffix in
/// `subs/`, `trace/` and `msg/`, so it names a file in that folder and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// `line`, its newline included, appended to `name` in one write.
    Append { dir: Dir, name: String, line: String },
    /// `name` replaced whole by `text`: written beside it, then renamed into place.
    Replace { dir: Dir, name: String, text: String },
    /// The files removed.
    Remove { dir: Dir, names: Vec<String> },
    /// The files [`Dir::swept`] takes, last written before `before`, a unix second, removed.
    Sweep { dir: Dir, before: u64 },
    /// `name` made with `text` when nothing is there, whole or not at all: a file, or a link, at
    /// the name stays as it is (#2676).
    Create { dir: Dir, name: String, text: String },
    /// The sweep of the message store at unix second `now` ([`crate::msg::sweep`], #3406).
    Mail { now: u64 },
    /// The notices to the agents whose messages `session`, closed in `pane`, did not read ([`crate::msg::closed`], #3406).
    Closed { session: String, pane: Option<String> },
}

impl Op {
    /// The folder the write is in, which a plugin's grant names ([`super::plugin::Scope`]).
    pub fn dir(&self) -> Dir {
        match self {
            Op::Append { dir, .. } | Op::Replace { dir, .. } | Op::Remove { dir, .. } | Op::Sweep { dir, .. } | Op::Create { dir, .. } => {
                *dir
            }
            Op::Mail { .. } | Op::Closed { .. } => Dir::Msg,
        }
    }
}

/// `sub-end` sweeps the hook files of `dir` nobody wrote for this many seconds, 7 days: a session that
/// never ended (a killed pane), or a temp a killed hook left. 30 days in `used/`, which a session
/// resumed later goes on in.
fn sweep_after(dir: Dir) -> u64 {
    24 * 3600 * if dir == Dir::Used { 30 } else { 7 }
}

/// The sweep of `dir` at unix second `now`: the files [`Dir::swept`] takes that nobody wrote for
/// [`sweep_after`]. subagent-log's two sweeps, used's and the trace's are this one (#2119).
pub fn sweep(dir: Dir, now: u64) -> Op {
    Op::Sweep {
        dir,
        before: now.saturating_sub(sweep_after(dir)),
    }
}

/// #1603: the reading the status line wrote in `pane`'s `@panestate_rl`, kept whole in `accounts/` in the file of the pane's account.
/// `account` names that account, by the board's rule, and its outer `None` is no answer. Nothing for a
/// reading the board would not draw at `now`, or a pane with no listed account, the scrub's
/// unseen one included. `kept` reads the account's file as it is: a reading that gives a window a
/// lower share than the kept one under the same reset is not kept while the kept one is not [`OUTLIVED`], as it can be of an
/// answer that came before. `Err` when the next line has to ask again: tmux did not answer, or that file
/// cannot be read, which `cockpit-tui accounts` says on that account's line. A kept reading names the
/// closing edge (#1604) when it closes the account and the one it replaces did not, both as
/// [`said`](crate::data::accounts::said) reads them at `now`
/// ([`Said::closed`](crate::data::accounts::Said::closed)). A first reading, with nothing kept
/// before it, closes nothing before it: the board has just learned the account is closed.
/// `due` reads the edge kept for the account ([`due`](crate::data::accounts::due), #2952): one that
/// waits is tried again while the reading still closes the account, no sooner than a minute after
/// its last try, and dropped by a reading that does not. With no new `reading`, from a status line that is only drawn
/// again, the kept one decides on such an edge: a closed account gives no new answer.
pub fn note(
    pane: &str,
    reading: Option<&str>,
    now: u64,
    account: &dyn Fn(&str) -> Option<Option<String>>,
    kept: &dyn Fn(&str) -> crate::data::accounts::Kept,
    due: &dyn Fn(&str) -> Option<Due>,
) -> Result<Option<Note>, Again> {
    if reading.is_some_and(|new| crate::data::Allowance::parse(new, now, crate::data::Lines::NONE).is_none()) {
        return Ok(None);
    }
    let Some(name) = account(pane).ok_or(Again)?.filter(|n| n != crate::data::accounts::UNSEEN) else {
        return Ok(None);
    };
    let was = kept(&name);
    match (&was, reading) {
        (Err(_), _) => return Err(Again),
        (Ok(Some(k)), Some(new)) if lower(k, new, now) => return Ok(None),
        _ => {}
    }
    let closed = |k: crate::data::accounts::Kept| {
        crate::data::accounts::said(k, None, now, crate::data::Lines::NONE)
            .closed()
            .is_some()
    };
    let was_closed = closed(was);
    let edge = match (reading.map_or(was_closed, |new| closed(Ok(Some(new.to_string())))), due(&name)) {
        (true, _) if !was_closed => Edge::Try(false),
        (true, Some(d)) if d.again(now) => Edge::Try(d.told),
        // a line drawn again may come between another line's edge and its reading
        (false, Some(_)) if reading.is_some() => Edge::Drop,
        _ => Edge::None,
    };
    Ok(Some(Note {
        op: reading.map(|new| Op::Replace {
            dir: Dir::Accounts,
            name: name.clone(),
            text: format!("{new}\n"),
        }),
        name,
        edge,
    }))
}

/// [`note`] could not tell where the reading goes, so it is not filed yet.
#[derive(Debug)]
pub struct Again;

/// What [`note`] keeps for one reading.
#[derive(Debug, PartialEq)]
pub struct Note {
    /// The new reading, written whole into the file of the pane's account.
    pub op: Option<Op>,
    /// The account.
    pub name: String,
    pub edge: Edge,
}

/// What a kept reading does to its account's closing edge (#1604, #2952).
#[derive(Debug, PartialEq, Eq)]
pub enum Edge {
    /// Nothing: the account is open with no edge kept, or closed with nothing to try now.
    None,
    /// Auto mode is to move the account's idle panes: the reading closes the account, or an edge
    /// kept waits for another try. True when its failure was already said.
    Try(bool),
    /// The account is open again, so the edge kept goes.
    Drop,
}

/// How old a kept figure is once no answer can be older: `/usage` gives Claude Code's own, which are at most 60 minutes
/// old, and the kept time is cut to its minute. A lower share after that is a true one, as after a change of the plan.
pub(crate) const OUTLIVED: u64 = 61 * 60;

/// #1603: whether `new` gives a window a lower share than `kept` does under the same reset, and `kept` is not [`OUTLIVED`]
/// at `now`.
fn lower(kept: &str, new: &str, now: u64) -> bool {
    let (Some((at, k)), Some((_, n))) = (crate::data::reading_fields(kept), crate::data::reading_fields(new)) else {
        return false;
    };
    now < at + OUTLIVED && k.into_iter().zip(n).any(|(k, n)| lower_window(k, n))
}

/// [`lower`] of one window. The status line and `/usage` can write one reset a second apart.
pub(crate) fn lower_window(kept: Option<(u8, Option<u64>)>, new: Option<(u8, Option<u64>)>) -> bool {
    let same = |a: Option<u64>, b: Option<u64>| a.zip(b).map_or(a == b, |(a, b)| a.abs_diff(b) < 60);
    matches!((kept, new), (Some((ku, kr)), Some((nu, nr))) if same(kr, nr) && ku > nu)
}
