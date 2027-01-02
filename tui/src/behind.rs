//! What runs behind a pane's turn, and when that turn began and ended: the pane options the hooks write
//! ([`crate::panestate`]) and the board, the poller and the tabs read.
//!
//! - [`TURN`], `<start> <end>`: unix seconds, the end `-` while the turn runs, the start `-` when nobody saw it. An agent in
//!   `behind` counts from that end, or from a task that began later.
//! - [`BEHIND`], the tasks, `|` between two: `<kind> <start or -> <id> <words>`. A start that no hook saw is the time of
//!   the first Stop that listed the task, with a `+` behind it. The Stop that leaves the pane
//!   in `behind` writes it whole, in the order of time. While a turn runs each new task goes to
//!   its end, for the starts that Stop needs, and it may name a task that has ended: the board asks the transcript too
//!   (`data/fold.rs`), and shows the newest first ([`newest`]).
//! - [`MATES`], the ids of the session's teammates, a space around each: Claude Code lists a teammate at each Stop
//!   whether it works or not, and with an id that no other hook gives.
//! - [`QUIET`], the unix second of the last thing a running turn did, once that is [`QUIET_AFTER`] ago. The
//!   poller writes it, and only a running pane is read for it.
use crate::hook::subs::plain;

pub const TURN: &str = "@cockpit_turn";
pub const BEHIND: &str = "@cockpit_behind";
pub const MATES: &str = "@cockpit_mates";
pub const QUIET: &str = "@cockpit_quiet";
/// The unix second at which a client last opened the pane while it was in `behind` (`@cockpit_opened_mark` in cockpit.tmux).
pub const OPENED: &str = "@cockpit_opened";

/// The seconds without a line in its transcripts after which a running turn is quiet. A command in
/// the foreground ends after 10 minutes at most.
pub const QUIET_AFTER: u64 = 12 * 60;

/// The most tasks the record holds, and the most bytes. The older ones are one entry with their number, so the call that
/// writes it stays inside the 16384 bytes tmux's client takes.
pub const MAX: usize = 16;
pub const BYTES: usize = 1000;

/// The most characters of a task's words.
const WORDS_MAX: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Shell,
    /// An agent that the turn waits for, or that no result has named yet. Esc ends it.
    Call,
    /// A subagent in the background.
    Agent,
    /// A subagent in the background that another agent started. No Stop may list it.
    Child,
    Teammate,
    Monitor,
    Workflow,
    /// The tasks past [`MAX`], their number in the words.
    More,
}

const KINDS: [(Kind, &str); 8] = [
    (Kind::Shell, "shell"),
    (Kind::Call, "call"),
    (Kind::Agent, "agent"),
    (Kind::Child, "child"),
    (Kind::Teammate, "teammate"),
    (Kind::Monitor, "monitor"),
    (Kind::Workflow, "workflow"),
    (Kind::More, "more"),
];

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Behind {
    pub kind: Kind,
    pub start: Option<u64>,
    /// No hook saw the start: it is when cockpit first saw the task.
    pub seen: bool,
    pub id: String,
    pub words: String,
}

impl Kind {
    pub fn word(self) -> &'static str {
        KINDS.iter().find(|k| k.0 == self).map_or("", |k| k.1)
    }
}

impl Behind {
    /// The entry as [`BEHIND`] holds it.
    pub fn line(&self) -> String {
        let kind = self.kind.word();
        let start = self
            .start
            .map_or("-".into(), |s| format!("{s}{}", if self.seen { "+" } else { "" }));
        format!("{kind} {start} {} {}", self.id, self.words)
    }

    /// Whether the task is over by a notice of its end that the transcript took at second `at`. A shell, a monitor and a
    /// workflow run once under their id, so any notice ends them: the hook may note the start of a quick one after its end.
    /// A subagent, which is a teammate here while it starts after the lead's turn, runs again under its id when it gets more
    /// work. A notice older than its start told of the run before.
    pub fn over(&self, at: u64) -> bool {
        matches!(self.kind, Kind::Shell | Kind::Monitor | Kind::Workflow) || self.start.is_none_or(|s| at >= s)
    }

    /// The second before which nothing in the transcript tells of the task's end or its call. None where that is not known:
    /// a shell's call stands before its start.
    pub(crate) fn since(&self) -> Option<u64> {
        self.start.filter(|_| self.kind != Kind::Shell)
    }

    /// Whether the transcript gets a notice when the task ends.
    pub(crate) fn noted(&self) -> bool {
        matches!(self.kind, Kind::Shell | Kind::Agent | Kind::Monitor | Kind::Workflow)
    }

    fn parse(s: &str) -> Option<Behind> {
        let mut f = s.splitn(4, ' ');
        let word = f.next()?;
        let kind = KINDS.iter().find(|k| k.1 == word)?.0;
        let start = f.next()?;
        let (start, seen) = start.strip_suffix('+').map_or((start, false), |s| (s, true));
        let start = start.parse().ok();
        let id = f.next().filter(|i| plain(i))?.to_string();
        let words = f.next().unwrap_or("").to_string();
        Some(Behind {
            kind,
            start,
            seen,
            id,
            words,
        })
    }
}

/// [`BEHIND`]'s value read.
pub fn parse(raw: &str) -> Vec<Behind> {
    raw.split('|').filter_map(Behind::parse).collect()
}

/// The tasks of [`BEHIND`]'s value as the board shows them ([`sort`]). Of two that began in one second the later entry is newer.
pub fn newest(raw: &str) -> Vec<Behind> {
    let mut all = parse(raw);
    all.reverse();
    sort(&mut all);
    all
}

/// The newest start first, then those with none, and last the number of those that the record has no room for.
pub fn sort(all: &mut [Behind]) {
    all.sort_by_key(|b| (b.kind == Kind::More, b.start.is_none(), std::cmp::Reverse(b.start)));
}

/// [`BEHIND`]'s value for `all`, in the order the Stop lists them: the newest that fit, in the order of time. One with no start
/// keeps its place behind the one listed before it, so a monitor that just began is not the first to go.
pub fn record(all: Vec<Behind>) -> String {
    let mut last = None;
    let mut all: Vec<_> = all
        .into_iter()
        .map(|b| {
            last = b.start.or(last);
            (last, b)
        })
        .collect();
    all.sort_by_key(|(at, _)| *at);
    let mut bytes = 0;
    let fit = all.iter().rev().take(MAX).take_while(|(_, b)| {
        bytes += b.line().len() + 1;
        bytes <= BYTES
    });
    let rest = all.len() - fit.count();
    let more = (rest > 0).then(|| format!("{} - - {rest}", Kind::More.word()));
    let fit = all[rest..].iter().map(|(_, b)| b.line());
    more.into_iter().chain(fit).collect::<Vec<_>>().join("|")
}

/// [`TURN`]'s value read: the start and the end, each where it is known.
pub fn turn(raw: &str) -> (Option<u64>, Option<u64>) {
    let (start, end) = raw.split_once(' ').unwrap_or_default();
    (start.parse().ok(), end.parse().ok())
}

/// A task's own words as the record holds them: secrets hidden, on one line, without the record's `|` and
/// tmux's `#`, and cut to [`WORDS_MAX`].
pub fn words(text: &str) -> String {
    let (text, _) = crate::panel::redact::redact_clean(text);
    let text: String = crate::pick::clean(&text).chars().filter(|c| !matches!(c, '|' | '#')).collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(WORDS_MAX) {
        None => text,
        Some(_) => text.chars().take(WORDS_MAX - 1).chain(['…']).collect(),
    }
}
